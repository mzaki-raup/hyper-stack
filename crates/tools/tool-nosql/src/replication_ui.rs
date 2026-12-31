//! The Replication tab of a CouchDB connection and its dialogs
//! (docs/tools/nosql.md, *CouchDB replication*, FEAT-0214).

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use crate::couch_run::{CouchCmd, CouchShared, NewReplication};
use crate::index_ui::Answer;
use crate::profile::NoSqlFields;
use crate::replication::{self, Replication, Side, State};
use crate::runner::Load;
use crate::store::StoreKind;

/// How often the list is read again while one is on its way.
const EVERY: std::time::Duration = std::time::Duration::from_secs(5);

pub enum Ask {
    Send(CouchCmd),
    New,
    Stop(Replication),
}

#[derive(Default)]
pub struct ReplicationTab {
    table: TableState,
    seen_run: u64,
    rows: Vec<Vec<String>>,
    /// Each row's document: a list read again may be in another order, and
    /// the selection stays on its replication, not on its place.
    ids: Vec<String>,
    asked: Option<std::time::Instant>,
}

fn state_word(s: &Services, state: State) -> String {
    s.t(match state {
        State::Initializing => "nosql-repl-initializing",
        State::Running => "nosql-repl-running",
        State::Pending => "nosql-repl-pending",
        State::Crashing => "nosql-repl-crashing",
        State::Completed => "nosql-repl-completed",
        State::Failed => "nosql-repl-failed",
        State::Error => "nosql-repl-error",
        State::Unknown => "nosql-repl-unknown",
    })
}

fn state_colour(theme: &Theme, state: State) -> egui::Color32 {
    match state {
        State::Failed | State::Crashing | State::Error => theme.error,
        State::Pending | State::Initializing => theme.warning,
        State::Running | State::Completed => theme.success,
        State::Unknown => theme.text_muted,
    }
}

/// Where the row that was selected is in the list read since.
fn moved(selected: Option<usize>, was: &[String], now: &[String]) -> Option<usize> {
    let id = was.get(selected?)?;
    now.iter().position(|x| x == id)
}

fn cells(s: &Services, r: &Replication) -> Vec<String> {
    let written = r.written.map(|n| n.to_string()).unwrap_or_default();
    vec![
        state_word(s, r.state),
        r.source.clone(),
        r.target.clone(),
        match r.continuous {
            Some(true) => s.t("nosql-repl-continuous"),
            Some(false) => s.t("nosql-repl-once"),
            None => String::new(),
        },
        if r.refused > 0 {
            s.i18n.t_args(
                "nosql-repl-refused",
                &[("n", &written), ("refused", &r.refused.to_string())],
            )
        } else {
            written
        },
        r.updated.clone(),
    ]
}

impl ReplicationTab {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        shared: &CouchShared,
        refusal: Option<&str>,
    ) -> Option<Ask> {
        let list = shared.replications.ready().map(Vec::as_slice);
        if shared.replications_run != self.seen_run {
            self.seen_run = shared.replications_run;
            self.rows = list
                .unwrap_or_default()
                .iter()
                .map(|r| cells(s, r))
                .collect();
            let ids = list
                .unwrap_or_default()
                .iter()
                .map(|r| r.doc_id.clone())
                .collect();
            let was = std::mem::replace(&mut self.ids, ids);
            self.table.selected = moved(self.table.selected, &was, &self.ids);
        }
        let picked = self.table.selected.and_then(|i| list?.get(i)).cloned();
        let mut ask = None;
        ui.add_space(form::PANE_GAP);
        hs_ui::toolbar::sub_strip(ui, |ui| {
            let why = |r: egui::Response, tip: &str| {
                let text = refusal.map_or_else(|| s.t(tip), str::to_string);
                r.tip_disabled(text.clone()).tip(text)
            };
            let on = refusal.is_none();
            let new = s.t("nosql-repl-new");
            let r = hs_ui::toolbar::btn_enabled(ui, theme, on, ph::PLUS_SQUARE, &new);
            if why(r, "nosql-repl-new-tip").clicked() {
                ask = Some(Ask::New);
            }
            // One that has ended has nothing to cancel, only its record.
            let ended = picked.as_ref().is_some_and(|p| p.state.ended());
            let (icon, label, tip) = if ended {
                (ph::TRASH, "nosql-repl-remove", "nosql-repl-remove-tip")
            } else {
                (
                    ph::STOP_CIRCLE,
                    "nosql-repl-cancel",
                    "nosql-repl-cancel-tip",
                )
            };
            let able = on && picked.is_some();
            let r = hs_ui::toolbar::btn_enabled(ui, theme, able, icon, &s.t(label));
            if why(r, tip).clicked()
                && let Some(p) = &picked
            {
                ask = Some(Ask::Stop(p.clone()));
            }
            let label = s.t("nosql-repl-refresh");
            if hs_ui::toolbar::btn(ui, theme, ph::ARROWS_CLOCKWISE, &label).clicked() {
                self.asked = None;
            }
        });
        ui.add_space(form::PANE_GAP);
        // The first look, Refresh, and while one is on its way.
        let moving = list.unwrap_or_default().iter().any(|r| !r.state.ended());
        let due = self.asked.is_none_or(|t| moving && t.elapsed() >= EVERY);
        if due && ask.is_none() {
            self.asked = Some(std::time::Instant::now());
            ask = Some(Ask::Send(CouchCmd::Replications));
        }
        if moving {
            ui.ctx().request_repaint_after(EVERY);
        }
        match &shared.replications {
            Load::Failed(e) => {
                form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
                return ask;
            }
            Load::Ready(_) => {}
            _ => {
                ui.spinner();
                return ask;
            }
        }
        if let Some(p) = &picked {
            self.detail(ui, theme, s, p);
        }
        let columns = [
            ColumnSpec::new(s.t("nosql-repl-state"), 110.0),
            ColumnSpec::new(s.t("nosql-repl-source"), 260.0),
            ColumnSpec::new(s.t("nosql-repl-target"), 260.0),
            ColumnSpec::new(s.t("nosql-repl-kind"), 110.0),
            ColumnSpec::new(s.t("nosql-repl-documents"), 130.0),
            ColumnSpec::new(s.t("nosql-repl-updated"), 170.0),
        ];
        let empty = s.t("nosql-repl-none");
        let copy = s.t("nosql-copy-row");
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &self.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &copy,
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        };
        let r = ui
            .push_id("nosql-replications", |ui| {
                table.show_coloured(ui, &mut self.table, &|row, col| {
                    let r = list?.get(row).filter(|_| col == 0)?;
                    Some(state_colour(theme, r.state))
                })
            })
            .inner;
        if let Some(text) = r.copied {
            ui.ctx().copy_text(text);
        }
        ask
    }

    /// The clicked one, whole: its state in colour, and the server's reason.
    fn detail(&self, ui: &mut egui::Ui, theme: &Theme, s: &Services, p: &Replication) {
        let word = egui::RichText::new(state_word(s, p.state));
        ui.horizontal_wrapped(|ui| {
            ui.label(word.strong().color(state_colour(theme, p.state)));
            ui.label(format!("{} → {}", p.source, p.target));
        });
        if let Some(why) = &p.why {
            ui.add_space(form::ROW_GAP);
            ui.add(egui::Label::new(hs_core::fmt::sentence(why)).wrap());
        }
        ui.add_space(form::PANE_GAP);
    }
}

/// One side as it is filled in.
#[derive(Clone, Default)]
struct End {
    conn: String,
    address: String,
    database: String,
}

fn profile(s: &Services, id: &str) -> Option<ConnectionProfile> {
    s.connections.read().by_id(id).cloned()
}

fn is_couch(p: &ConnectionProfile) -> bool {
    p.kind == StoreKind::Couch.connection_kind()
}

/// A saved connection's settings with its variables and password filled in.
fn resolved(s: &Services, p: &ConnectionProfile) -> Result<crate::couch::ConnectConfig, String> {
    let envs = s.environments.read().clone();
    let env = p.environment.clone();
    let lookup = move |v: &str| envs.substitute(v, env.as_deref(), &[]);
    NoSqlFields::from_table(&p.kind, &p.fields)
        .resolve_couch(p.read_only, s.secrets.as_ref(), &lookup)
        .map_err(|e| crate::open::words(s, e))
}

impl End {
    /// This connection, at the address the app itself uses: the server may
    /// need another, which is why it can be changed.
    fn of(s: &Services, conn: &str) -> Self {
        let mut end = End {
            conn: conn.into(),
            ..Default::default()
        };
        end.fill(s);
        end
    }

    fn fill(&mut self, s: &Services) {
        let cfg = profile(s, &self.conn).and_then(|p| resolved(s, &p).ok());
        self.address = cfg
            .map(|c| replication::without_login(&c.url))
            .unwrap_or_default();
    }

    fn side(&self, s: &Services) -> Result<Side, String> {
        let p = profile(s, &self.conn).ok_or_else(|| s.t("nosql-copy-pick"))?;
        let cfg = resolved(s, &p)?;
        Ok(Side {
            address: self.address.clone(),
            database: self.database.clone(),
            user: cfg.user,
            password: cfg.password.unwrap_or_default(),
        })
    }
}

/// New Replication.
pub(crate) struct ReplicationForm {
    /// The connection whose server runs it, and its databases.
    here: String,
    databases: Vec<String>,
    source: End,
    target: End,
    continuous: bool,
    create: bool,
    /// The target's protected environment, typed to write to it.
    typed: String,
    error: Option<String>,
}

impl ReplicationForm {
    pub fn new(s: &Services, here: String, databases: Vec<String>, open: Option<String>) -> Self {
        let source = End {
            database: open.unwrap_or_default(),
            ..End::of(s, &here)
        };
        Self {
            target: End::of(s, &here),
            source,
            databases,
            here,
            continuous: false,
            create: true,
            typed: String::new(),
            error: None,
        }
    }

    pub fn failed(&mut self, error: String) {
        self.error = Some(error);
    }

    /// What stands in its way, in words; asked again when it is sent.
    fn problem(&self, s: &Services) -> Option<String> {
        let target = profile(s, &self.target.conn);
        let (Some(_), Some(target)) = (profile(s, &self.source.conn), target) else {
            return Some(s.t("nosql-copy-pick"));
        };
        if [&self.source, &self.target]
            .iter()
            .any(|e| e.address.trim().is_empty() || e.database.trim().is_empty())
        {
            return Some(s.t("nosql-repl-incomplete"));
        }
        if target.read_only {
            return Some(s.t("nosql-refused-read-only"));
        }
        crate::copy_ui::lock(&s.environments.read(), &target, &self.typed)
            .map(|env| s.i18n.t_args("nosql-copy-locked", &[("env", &env)]))
    }

    /// The document to send, with the passwords read now and kept nowhere.
    pub fn command(&mut self, s: &Services) -> Option<CouchCmd> {
        self.error = self.problem(s);
        if self.error.is_some() {
            return None;
        }
        let doc = self.source.side(s).and_then(|source| {
            let target = self.target.side(s)?;
            replication::document(&source, &target, self.continuous, self.create)
                .map_err(|e| e.to_string())
        });
        match doc {
            Ok(doc) => Some(CouchCmd::Replicate(NewReplication(doc))),
            Err(e) => {
                self.error = Some(e);
                None
            }
        }
    }

    pub fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme, busy: bool) -> Answer {
        let mut answer = Answer::Open;
        egui::Modal::new(egui::Id::new("nosql-replication")).show(ctx, |ui| {
            ui.set_width(680.0);
            ui.heading(s.t("nosql-repl-new"));
            form::hint(ui, theme, &s.t("nosql-repl-hint"));
            ui.add_space(form::ROW_GAP);
            let room = (ctx.content_rect().height() - 260.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(room)
                .show(ui, |ui| self.fields(ui, s, theme));
            ui.add_space(form::ROW_GAP);
            form::note(ui, theme, ph::WARNING, &s.t("nosql-repl-password"));
            ui.add_space(form::ROW_GAP);
            let problem = self.problem(s);
            match (&self.error, &problem) {
                (Some(e), None) => {
                    let text = hs_core::fmt::sentence(e);
                    ui.add(egui::Label::new(egui::RichText::new(text).color(theme.error)).wrap());
                }
                (_, p) => form::hint(ui, theme, p.as_deref().unwrap_or(" ")),
            }
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::PLAY, s.t("nosql-repl-start"));
                if ui
                    .add_enabled(problem.is_none() && !busy, |ui: &mut egui::Ui| {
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

    fn fields(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        for (end, title, id) in [
            (&mut self.source, "nosql-repl-source", "nosql-repl-from"),
            (&mut self.target, "nosql-repl-target", "nosql-repl-to"),
        ] {
            form::subsection(ui, theme, &s.t(title));
            ui.add_space(form::ROW_GAP);
            form::field_grid(ui, id, |ui| {
                form::label(ui, &s.t("nosql-repl-connection"));
                let was = end.conn.clone();
                crate::copy_ui::connection_combo(ui, s, theme, id, &mut end.conn, &is_couch);
                if end.conn != was {
                    end.fill(s);
                }
                ui.end_row();
                form::label(ui, &s.t("nosql-repl-address"));
                form::text_field(ui, &mut end.address, "http://couchdb:5984");
                ui.end_row();
                form::row_hint(ui, theme, &s.t("nosql-repl-address-hint"));
                form::label(ui, &s.t("nosql-repl-database"));
                let known: &[String] = if end.conn == self.here {
                    &self.databases
                } else {
                    &[]
                };
                form::pick_field(ui, theme, &mut end.database, known, "orders");
                ui.end_row();
            });
            ui.add_space(form::ROW_GAP);
        }
        form::field_grid(ui, "nosql-repl-how", |ui| {
            form::label(ui, &s.t("nosql-repl-kind"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.continuous, false, s.t("nosql-repl-once"));
                ui.add_space(form::OPTION_GAP);
                ui.radio_value(&mut self.continuous, true, s.t("nosql-repl-continuous"));
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("nosql-repl-kind-hint"));
            let env = profile(s, &self.target.conn)
                .and_then(|p| crate::copy_ui::lock(&s.environments.read(), &p, ""));
            if let Some(env) = env {
                form::label(ui, &s.t("nosql-copy-protected"));
                form::text_field(ui, &mut self.typed, &env);
                ui.end_row();
                let hint = s.i18n.t_args("nosql-copy-protected-hint", &[("env", &env)]);
                form::row_hint(ui, theme, &hint);
            }
        });
        ui.add_space(form::ROW_GAP);
        ui.checkbox(&mut self.create, s.t("nosql-repl-create"));
    }
}

/// A replication waiting for a yes before it is cancelled or removed.
pub(crate) struct ReplicationStop(pub Replication);

impl ReplicationStop {
    pub fn show(&self, ctx: &egui::Context, s: &Services, theme: &Theme) -> Answer {
        let mut answer = Answer::Open;
        let (title, body, icon) = if self.0.state.ended() {
            ("nosql-repl-remove", "nosql-repl-remove-body", ph::TRASH)
        } else {
            (
                "nosql-repl-cancel",
                "nosql-repl-cancel-body",
                ph::STOP_CIRCLE,
            )
        };
        egui::Modal::new(egui::Id::new("nosql-replication-stop")).show(ctx, |ui| {
            ui.set_width(460.0);
            ui.heading(s.t(title));
            ui.add_space(form::ROW_GAP);
            let args = [("source", &*self.0.source), ("target", &*self.0.target)];
            ui.add(egui::Label::new(s.i18n.t_args(body, &args)).wrap());
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{icon} {}", s.t(title));
                if form::danger_button(ui, theme, &label).clicked() {
                    answer = Answer::Create;
                }
                // "Cancel" would read as the replication's own cancel here.
                if form::button(ui, theme, ph::X, &s.t("nosql-repl-keep")).clicked() {
                    answer = Answer::Cancel;
                }
            });
        });
        answer
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The list is read again every five seconds, the last changed first:
    /// Cancel must not end up on another one.
    #[test]
    fn a_selection_stays_on_its_replication() {
        let ids = |v: &[&str]| v.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let was = ids(&["a", "b", "c"]);
        assert_eq!(moved(Some(0), &was, &ids(&["c", "a", "b"])), Some(1));
        assert_eq!(moved(Some(1), &was, &ids(&["c", "a"])), None, "it is gone");
        assert_eq!(moved(None, &was, &was), None);
    }
}
