//! One command on many hosts (docs/tools/ssh-sftp.md, FEAT-0249): a job for
//! each host, a few at a time, and the answers side by side with those that
//! differ from the rest marked.
//!
//! What a shell line does cannot be told from its text, so it is a write:
//! never sent to a read-only connection, and to a protected environment only
//! after the question that names it.

use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::jobs::JobHandle;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::runbook::{line_for, program};

/// Hosts worked on at once.
const AT_ONCE: usize = 5;

/// The most of one host's output that is kept.
const KEPT: usize = 1 << 20;

/// The most of it that is drawn: egui lays a text out whole.
const SHOWN: usize = 20_000;

#[derive(Debug, Clone, PartialEq)]
enum Outcome {
    Waiting,
    Running(Instant),
    Done {
        status: u32,
        text: String,
        cut: bool,
        took: Duration,
    },
    /// No answer: not reached, not signed in, refused.
    Failed(String),
    Stopped,
}

impl Outcome {
    fn ended(&self) -> bool {
        !matches!(self, Outcome::Waiting | Outcome::Running(_))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Verdict {
    /// Nothing to say: no answer yet, or no answer most hosts share.
    None,
    Same,
    Odd,
}

struct Run {
    command: String,
    hosts: Vec<String>,
    outcomes: Arc<Mutex<Vec<Outcome>>>,
    /// Counts every change of `outcomes`, so they are compared once each.
    changes: Arc<AtomicUsize>,
    compared: (usize, Vec<Verdict>),
    jobs: Vec<JobHandle>,
}

#[derive(Default)]
pub struct Many {
    pub open: bool,
    command: String,
    picked: BTreeSet<String>,
    run: Option<Run>,
    /// The protected environments the question names, while it is open.
    ask: Option<Vec<String>>,
    table: TableState,
}

/// Which answers are the odd ones: an answer more hosts gave than any other
/// is what the rest are held against. Where no two agree (`hostname`), or
/// two groups are as large, none is.
fn compare(outcomes: &[Outcome]) -> Vec<Verdict> {
    let mut count: HashMap<(u32, &str), usize> = HashMap::new();
    let answer = |o: &'_ Outcome| match o {
        Outcome::Done { status, text, .. } => Some((*status, text.trim_end().to_string())),
        _ => None,
    };
    let answers: Vec<Option<(u32, String)>> = outcomes.iter().map(answer).collect();
    for (status, text) in answers.iter().flatten() {
        *count.entry((*status, text)).or_default() += 1;
    }
    let most = count.values().copied().max().unwrap_or(0);
    let mut leaders = count.iter().filter(|(_, n)| **n == most);
    let usual = match (leaders.next(), leaders.next()) {
        (Some((a, _)), None) if most > 1 => Some(*a),
        _ => None,
    };
    answers
        .iter()
        .map(|a| match (a, usual) {
            (Some((status, text)), Some(usual)) if (*status, text.as_str()) == usual => {
                Verdict::Same
            }
            (Some(_), Some(_)) => Verdict::Odd,
            _ => Verdict::None,
        })
        .collect()
}

/// Why `c` is not sent a command now, given the protected environments the
/// user has just agreed to.
fn refusal(s: &Services, c: &ConnectionProfile, agreed: &[String]) -> Option<String> {
    if c.read_only {
        return Some(s.t("ssh-refused-read-only"));
    }
    let envs = s.environments.read();
    let env = envs.write_lock(c.environment.as_deref(), None)?;
    (!agreed.iter().any(|a| a == env)).then(|| s.i18n.t_args("ssh-many-refused", &[("env", env)]))
}

impl Many {
    fn running(&self) -> bool {
        self.run
            .as_ref()
            .is_some_and(|r| !r.outcomes.lock().iter().all(Outcome::ended))
    }

    /// Run, or ask first where a picked host is protected.
    fn go(&mut self, s: &Services) {
        if self.running() || self.command.trim().is_empty() || self.picked.is_empty() {
            return;
        }
        let protected: BTreeSet<String> = {
            let (conns, envs) = (s.connections.read(), s.environments.read());
            conns
                .of_kind("ssh")
                .filter(|c| self.picked.contains(&c.id) && !c.read_only)
                .filter_map(|c| envs.write_lock(c.environment.as_deref(), None))
                .map(str::to_string)
                .collect()
        };
        if protected.is_empty() {
            self.start(s, Vec::new());
        } else {
            self.ask = Some(protected.into_iter().collect());
        }
    }

    fn start(&mut self, s: &Services, agreed: Vec<String>) {
        let command = self.command.trim().to_string();
        let hosts: Vec<ConnectionProfile> = s
            .connections
            .read()
            .of_kind("ssh")
            .filter(|c| self.picked.contains(&c.id))
            .cloned()
            .collect();
        let outcomes = Arc::new(Mutex::new(vec![Outcome::Waiting; hosts.len()]));
        let changes = Arc::new(AtomicUsize::new(1));
        let turn = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
        let title = program(&command);
        let jobs = hosts
            .iter()
            .enumerate()
            .map(|(i, host)| {
                let (outcomes, changes) = (outcomes.clone(), changes.clone());
                let waker = s.runtime.waker();
                let set = move |o: Outcome| {
                    outcomes.lock()[i] = o;
                    changes.fetch_add(1, Ordering::Relaxed);
                    waker.request_repaint();
                };
                let (s2, id) = (s.clone(), host.id.clone());
                let (command, agreed, turn) = (command.clone(), agreed.clone(), turn.clone());
                s.jobs.spawn(
                    format!("{title} · {}", host.name),
                    "ssh",
                    |job| async move {
                        let cancel = job.cancel_token();
                        let work = async {
                            let _turn = turn.acquire().await.map_err(|e| e.to_string())?;
                            let started = Instant::now();
                            set(Outcome::Running(started));
                            one(&s2, &id, &command, &agreed)
                                .await
                                .map(|o| (o, started.elapsed()))
                        };
                        let did = tokio::select! {
                            r = work => r,
                            () = cancel.cancelled() => {
                                set(Outcome::Stopped);
                                return Err(s2.t("runbook-stopped"));
                            }
                        };
                        match did {
                            Ok(((status, text), took)) => {
                                let (text, cut) = keep(text);
                                set(Outcome::Done {
                                    status,
                                    text,
                                    cut,
                                    took,
                                });
                                match status {
                                    0 => Ok(()),
                                    n => Err(s2
                                        .i18n
                                        .t_args("runbook-exit", &[("code", &n.to_string())])),
                                }
                            }
                            Err(e) => {
                                set(Outcome::Failed(e.clone()));
                                Err(e)
                            }
                        }
                    },
                )
            })
            .collect();
        self.table = TableState::default();
        self.run = Some(Run {
            command,
            hosts: hosts.into_iter().map(|h| h.name).collect(),
            outcomes,
            changes,
            compared: (0, Vec::new()),
            jobs,
        });
    }

    fn stop(&self) {
        for job in self.run.iter().flat_map(|r| &r.jobs) {
            job.cancel_token().cancel();
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        self.question(ui.ctx(), s, theme);
        form::pane(ui, |ui| {
            form::page_title_marked(
                ui,
                theme,
                form::Mark::glyph(ph::TREE_STRUCTURE, Some(theme.accent)),
                &s.t("ssh-many"),
                Some(&s.t("ssh-many-sub")),
            );
            let running = self.running();
            form::centred_row_wrapped(ui, |ui| {
                let run = s.t("ssh-many-run");
                let (stop, back) = (s.t("ssh-many-stop"), s.t("ssh-many-back"));
                let room = form::button_width(ui, ph::PLAY, &run)
                    + form::button_width(ui, ph::STOP, &stop)
                    + form::button_width(ui, ph::ARROW_LEFT, &back)
                    + 4.0 * form::BUTTON_GAP;
                let field = ui.add(
                    form::line_edit(&mut self.command)
                        .hint_text(s.t("ssh-many-command"))
                        .font(egui::TextStyle::Monospace)
                        .desired_width((ui.available_width() - room).max(form::FIELD_MIN_WIDTH)),
                );
                let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let ready = !running && !self.command.trim().is_empty() && !self.picked.is_empty();
                let clicked = ui
                    .add_enabled(ready, |ui: &mut egui::Ui| {
                        form::button(ui, theme, ph::PLAY, &run)
                    })
                    .tip_disabled(s.t("ssh-many-run-off"))
                    .clicked();
                if ready && (clicked || enter) {
                    self.go(s);
                }
                if ui
                    .add_enabled(running, |ui: &mut egui::Ui| {
                        form::button(ui, theme, ph::STOP, &stop)
                    })
                    .clicked()
                {
                    self.stop();
                }
                if form::button(ui, theme, ph::ARROW_LEFT, &back).clicked() {
                    self.open = false;
                }
            });
            ui.add_space(form::PANE_GAP);
            ui.separator();
            ui.add_space(form::PANE_GAP);
            let height = ui.available_height();
            ui.horizontal_top(|ui| {
                let list = (ui.available_width() * 0.28).clamp(200.0, 340.0);
                ui.allocate_ui_with_layout(
                    egui::vec2(list, height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.hosts(ui, s, theme),
                );
                ui.separator();
                ui.allocate_ui_with_layout(
                    egui::vec2(ui.available_width(), height),
                    egui::Layout::top_down(egui::Align::Min),
                    |ui| self.results(ui, s, theme),
                );
            });
        });
    }

    fn question(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) {
        let Some(envs) = self.ask.clone() else { return };
        let mut line: String = self.command.trim().chars().take(300).collect();
        if line.len() < self.command.trim().len() {
            line.push('…');
        }
        let body = s.i18n.t_args(
            "ssh-many-ask-body",
            &[
                ("command", &line),
                ("hosts", &self.picked.len().to_string()),
                ("envs", &envs.join(", ")),
            ],
        );
        match hs_ui::dialog::confirm(
            ctx,
            theme,
            "ssh-many-protected",
            &s.t("ssh-many-ask-title"),
            &body,
            &format!("{} {}", ph::PLAY, s.t("ssh-many-run")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                self.ask = None;
                self.start(s, envs);
            }
            hs_ui::dialog::DialogResult::Cancel => self.ask = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }

    fn hosts(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let hosts: Vec<ConnectionProfile> = s.connections.read().of_kind("ssh").cloned().collect();
        // A host deleted meanwhile is not picked any more, nor is one that
        // has become read-only.
        self.picked
            .retain(|id| hosts.iter().any(|h| h.id == *id && !h.read_only));
        let count = s.i18n.t_args(
            "ssh-many-picked",
            &[
                ("picked", &self.picked.len().to_string()),
                ("all", &hosts.len().to_string()),
            ],
        );
        form::subsection(ui, theme, &count);
        form::centred_row_wrapped(ui, |ui| {
            if form::button(ui, theme, ph::CHECK_SQUARE, &s.t("ssh-many-all")).clicked() {
                let all = hosts.iter().filter(|h| !h.read_only);
                self.picked = all.map(|h| h.id.clone()).collect();
            }
            if form::button(ui, theme, ph::SQUARE, &s.t("ssh-many-none")).clicked() {
                self.picked.clear();
            }
        });
        ui.add_space(form::ROW_GAP);
        if hosts.is_empty() {
            form::hint(ui, theme, &s.t("dash-no-connections"));
        }
        let envs = s.environments.read();
        egui::ScrollArea::vertical()
            .id_salt("ssh-many-hosts")
            .auto_shrink([false; 2])
            .show(ui, |ui| {
                for h in &hosts {
                    form::centred_row(ui, |ui| {
                        let mut on = self.picked.contains(&h.id);
                        let tick = ui
                            .add_enabled(!h.read_only, egui::Checkbox::without_text(&mut on))
                            .tip_disabled(s.t("ssh-refused-read-only"));
                        form::Mark::conn(hs_ui::icons::profile_conn_icon(h), theme).show(ui);
                        let name = ui.add(
                            egui::Label::new(&h.name)
                                .truncate()
                                .selectable(false)
                                .sense(egui::Sense::click()),
                        );
                        if name.clicked() && !h.read_only {
                            on = !on;
                        }
                        if tick.changed() || name.clicked() {
                            if on {
                                self.picked.insert(h.id.clone());
                            } else {
                                self.picked.remove(&h.id);
                            }
                        }
                        if h.read_only {
                            ui.label(egui::RichText::new(ph::LOCK).color(theme.text_muted));
                        } else if let Some(env) = envs
                            .effective(h.environment.as_deref())
                            .filter(|e| e.protected)
                        {
                            let (glyph, colour) = hs_ui::envmark::env_mark(env, theme);
                            ui.label(egui::RichText::new(glyph).color(colour))
                                .tip(env.name.clone());
                        }
                    });
                    ui.add_space(form::MENU_ROW_GAP);
                }
            });
    }

    fn results(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let Some(run) = &mut self.run else {
            form::hint(ui, theme, &s.t("ssh-many-empty"));
            return;
        };
        let outcomes = run.outcomes.lock();
        let changes = run.changes.load(Ordering::Relaxed);
        if run.compared.0 != changes {
            run.compared = (changes, compare(&outcomes));
        }
        let verdicts = &run.compared.1;
        let odd = verdicts.iter().filter(|v| **v == Verdict::Odd).count();
        let ended = outcomes.iter().filter(|o| o.ended()).count();
        ui.add(egui::Label::new(egui::RichText::new(&run.command).monospace().strong()).truncate());
        ui.horizontal_wrapped(|ui| {
            if ended < outcomes.len() {
                ui.spinner();
            }
            ui.label(s.i18n.t_args(
                "ssh-many-progress",
                &[
                    ("ended", &ended.to_string()),
                    ("all", &outcomes.len().to_string()),
                ],
            ));
            if odd > 0 {
                let text = s
                    .i18n
                    .t_args("ssh-many-odd", &[("count", &odd.to_string())]);
                ui.colored_label(theme.warning, format!("{} {text}", ph::WARNING));
            }
        });
        ui.add_space(form::PANE_GAP);
        let columns = [
            ColumnSpec::new(s.t("ssh-many-host"), 180.0),
            ColumnSpec::new(s.t("ssh-many-result"), 130.0),
            ColumnSpec::new(s.t("ssh-many-compared"), 130.0),
            ColumnSpec::new(s.t("ssh-many-time"), 90.0),
            ColumnSpec::new(s.t("ssh-many-output"), 320.0),
        ];
        let rows: Vec<Vec<String>> = outcomes
            .iter()
            .zip(&run.hosts)
            .zip(verdicts)
            .map(|((o, host), v)| {
                let first = |t: &str| -> String {
                    let line = t.lines().find(|l| !l.trim().is_empty()).unwrap_or("");
                    line.chars().take(200).collect()
                };
                let (result, time, line) = match o {
                    Outcome::Waiting => (s.t("ssh-many-waiting"), String::new(), String::new()),
                    Outcome::Running(_) => (s.t("ssh-many-running"), String::new(), String::new()),
                    Outcome::Stopped => (s.t("ssh-many-stopped"), String::new(), String::new()),
                    Outcome::Failed(e) => (s.t("ssh-many-failed"), String::new(), first(e)),
                    Outcome::Done {
                        status, text, took, ..
                    } => (
                        s.i18n
                            .t_args("ssh-many-exit", &[("code", &status.to_string())]),
                        hs_term::widget::short_time(*took),
                        first(text),
                    ),
                };
                let compared = match v {
                    Verdict::None => String::new(),
                    Verdict::Same => s.t("ssh-many-same"),
                    Verdict::Odd => s.t("ssh-many-differs"),
                };
                vec![host.clone(), result, compared, time, line]
            })
            .collect();
        let copy = s.t("table-copy-row");
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &copy,
            built_in_menu: true,
            row_icons: None,
            empty_hint: None,
        };
        let colour = |row: usize, col: usize| match (col, &outcomes[row]) {
            (1, Outcome::Done { status: 0, .. }) => Some(theme.success),
            (1, Outcome::Done { .. } | Outcome::Failed(_)) => Some(theme.error),
            (2, _) if verdicts[row] == Verdict::Odd => Some(theme.warning),
            _ => None,
        };
        let wanted = hs_ui::table::header_height()
            + (rows.len() as f32 + 1.0)
                * (hs_ui::table::row_height() + ui.spacing().item_spacing.y);
        let room = wanted.min(ui.available_height() * 0.55);
        ui.allocate_ui_with_layout(
            egui::vec2(ui.available_width(), room),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                ui.set_min_height(room);
                table.show_coloured(ui, &mut self.table, &colour);
            },
        );
        ui.add_space(form::PANE_GAP);
        let Some(row) = self.table.selected.filter(|r| *r < outcomes.len()) else {
            form::hint(ui, theme, &s.t("ssh-many-pick"));
            return;
        };
        let (text, cut) = match &outcomes[row] {
            Outcome::Done { text, cut, .. } => (text.as_str(), *cut),
            Outcome::Failed(e) => (e.as_str(), false),
            _ => ("", false),
        };
        form::centred_row_wrapped(ui, |ui| {
            ui.strong(&run.hosts[row]);
            if ui
                .add_enabled(!text.is_empty(), |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::COPY, &s.t("terminal-copy-output"))
                })
                .clicked()
            {
                ui.ctx().copy_text(text.to_string());
            }
            if cut || text.len() > SHOWN {
                ui.label(
                    egui::RichText::new(s.t(if cut { "ssh-many-cut" } else { "ssh-many-long" }))
                        .color(theme.text_muted),
                );
            }
        });
        ui.add_space(form::ROW_GAP);
        form::scroll_well(ui, theme, ("ssh-many-output", row), None, |ui| {
            if text.is_empty() {
                form::hint(ui, theme, &s.t("ssh-many-nothing"));
            } else {
                let shown = &text[..text.floor_char_boundary(SHOWN)];
                ui.add(egui::Label::new(egui::RichText::new(shown).monospace()).wrap());
            }
        });
    }
}

/// `text`, cut to what is kept.
fn keep(mut text: String) -> (String, bool) {
    let cut = text.len() > KEPT;
    if cut {
        text.truncate(text.floor_char_boundary(KEPT));
        text.shrink_to_fit();
    }
    (text, cut)
}

/// Run `command` on one host. Whether it may be is asked here, when it is
/// sent: a host can wait for its turn, and be protected meanwhile.
async fn one(
    s: &Services,
    id: &str,
    command: &str,
    agreed: &[String],
) -> Result<(u32, String), String> {
    let host = s.connections.read().by_id(id).cloned();
    let host = host.ok_or_else(|| s.t("ssh-many-gone"))?;
    let audit = s.audit_scope("ssh", id);
    let what = program(command);
    let line = line_for(s, command, &host)?;
    if let Some(why) = refusal(s, &host, agreed) {
        audit.refused("run", &what, "", &why);
        return Err(why);
    }
    let answer = s.tunnels.exec(id, &line, None);
    // Dropped before its end, by Stop, it is still on record.
    let mut sent = Sent(Some((audit, what)));
    let did = answer
        .await
        .map_err(|e| e.to_string())
        .and_then(|r| r.map_err(|e| e.to_string()));
    let recorded = match &did {
        Ok(o) if o.status != 0 => Err(format!("exit status {}", o.status)),
        Ok(_) => Ok(()),
        Err(e) => Err(e.clone()),
    };
    if let Some((audit, what)) = sent.0.take() {
        audit.done("run", &what, "", &recorded);
    }
    let mut out = did?;
    if !out.stderr.trim().is_empty() {
        if !out.stdout.is_empty() && !out.stdout.ends_with('\n') {
            out.stdout.push('\n');
        }
        out.stdout.push_str(&out.stderr);
    }
    Ok((out.status, out.stdout))
}

/// A command on its way, recorded as stopped if its job goes first.
struct Sent(Option<(hs_core::audit::Scope, String)>);

impl Drop for Sent {
    fn drop(&mut self) {
        if let Some((audit, what)) = self.0.take() {
            audit.done::<(), _>("run", &what, "", &Err("stopped"));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn done(status: u32, text: &str) -> Outcome {
        Outcome::Done {
            status,
            text: text.into(),
            cut: false,
            took: Duration::ZERO,
        }
    }

    #[test]
    fn the_answer_most_hosts_gave_is_what_the_rest_are_held_against() {
        use Verdict::{None as Un, Odd, Same};
        let failed = Outcome::Failed("no route".into());
        for (outcomes, want) in [
            (
                vec![done(0, "9.6\n"), done(0, "9.6"), done(0, "9.2"), failed],
                vec![Same, Same, Odd, Un],
            ),
            // The same words with another exit code are another answer.
            (
                vec![done(0, "x"), done(1, "x"), done(0, "x")],
                vec![Same, Odd, Same],
            ),
            // Every host says its own name: none is odd.
            (vec![done(0, "a"), done(0, "b"), done(0, "c")], vec![Un; 3]),
            // Two against two.
            (
                vec![done(0, "a"), done(0, "a"), done(0, "b"), done(0, "b")],
                vec![Un; 4],
            ),
            (vec![done(0, "a"), Outcome::Waiting], vec![Un; 2]),
        ] {
            assert_eq!(compare(&outcomes), want, "{outcomes:?}");
        }
    }

    #[test]
    fn a_long_answer_is_cut_and_says_so() {
        let (text, cut) = keep("é".repeat(KEPT));
        assert!(cut && text.len() <= KEPT);
        assert!(!keep("short".into()).1);
    }
}
