//! Home's Compare Environments page (docs/04, FEAT-0233): two environments
//! side by side, what differs between them by default.
//!
//! Variables and connections are compared as soon as the page is seen.
//! Servers are only read when the user asks, each read being a sign-in, and
//! through what the tools registered on [`Services::compare`].

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::Duration;

use hs_core::Services;
use hs_core::compare::{self, Cell, Pair, Read, Reading, Row, Standing};
use hs_core::connections::{is_container_kind, is_redis_kind};
use hs_core::jobs::{JobHandle, Progress};
use hs_core::runtime::Offload;
use hs_ui::form::{self, Mark};
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

/// Servers read at once, and how long each has to answer.
const AT_ONCE: usize = 4;
const LIMIT: Duration = Duration::from_secs(30);
/// The most lines drawn: the table sorts them on every frame.
const SHOWN: usize = 5_000;
/// The height of the chosen line's values, under the table.
const DETAIL: f32 = 84.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Part {
    Variables,
    Connections,
    Containers,
    Redis,
    Queues,
}

impl Part {
    const ALL: [Part; 5] = [
        Part::Variables,
        Part::Connections,
        Part::Containers,
        Part::Redis,
        Part::Queues,
    ];

    fn key(self) -> &'static str {
        match self {
            Part::Variables => "compare-variables",
            Part::Connections => "compare-connections",
            Part::Containers => "compare-containers",
            Part::Redis => "compare-redis",
            Part::Queues => "compare-queues",
        }
    }

    fn of_kind(kind: &str) -> Part {
        if is_container_kind(kind) {
            Part::Containers
        } else if is_redis_kind(kind) {
            Part::Redis
        } else {
            Part::Queues
        }
    }
}

/// A connection a line is about: its kind and id.
type Conn = Option<(String, String)>;

struct Line {
    part: Part,
    row: Row,
    /// The pair of connections a server's line was read through.
    through: String,
    conns: [Conn; 2],
}

fn conns(p: &Pair) -> [Conn; 2] {
    [&p.left, &p.right].map(|c| c.as_ref().map(|c| (c.kind.clone(), c.id.clone())))
}

/// What the servers were found to hold, filled in by the job.
#[derive(Default)]
struct Servers {
    lines: Vec<Arc<Line>>,
    /// The parts an answer came for, one with nothing in it too.
    parts: BTreeSet<Part>,
    /// Goes up with every answer, so the page knows to look again.
    version: u64,
}

/// What the table shows, worked out when something it depends on changes.
#[derive(Default)]
struct View {
    of: Option<(u64, u64, Option<Part>, bool, String)>,
    lines: Vec<Arc<Line>>,
    rows: Vec<Vec<String>>,
    /// How many lines differ, by part, and how many match the filter.
    differ: [usize; Part::ALL.len()],
    read: BTreeSet<Part>,
    found: usize,
}

#[derive(Default)]
pub struct Page {
    /// The two environments, by id.
    sides: Option<[String; 2]>,
    part: Option<Part>,
    all: bool,
    filter: String,
    table: TableState,
    local: Vec<Arc<Line>>,
    local_version: u64,
    working: Option<Offload<Vec<Line>>>,
    /// Whether the vault was locked when `local` was worked out.
    locked: bool,
    /// The last pass the page was drawn in.
    seen: u64,
    servers: Arc<Mutex<Servers>>,
    job: Option<JobHandle>,
    view: View,
}

/// An environment as the page's pickers draw it.
struct Env {
    id: String,
    name: String,
    mark: (&'static str, egui::Color32),
}

pub enum Asked {
    Back,
    Open { kind: String, id: String },
    AddEnvironment,
}

impl Page {
    /// Start over with two environments: what was read belongs to others.
    fn choose(&mut self, sides: [String; 2]) {
        self.stop();
        *self = Self {
            sides: Some(sides),
            part: self.part,
            all: self.all,
            filter: std::mem::take(&mut self.filter),
            local_version: self.local_version + 1,
            seen: self.seen,
            ..Self::default()
        };
    }

    fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel_token().cancel();
        }
    }

    /// How far the read is; the job is let go of when it has ended.
    fn reading(&mut self, s: &Services) -> Option<Progress> {
        let id = self.job.as_ref()?.id();
        let mut jobs = s.jobs.snapshot().into_iter();
        let now = jobs.find(|j| j.id == id && j.finished.is_none());
        if now.is_none() {
            self.job = None;
        }
        now.map(|j| j.progress)
    }

    /// Compare the variables and connections, off the UI thread.
    fn work_out(&mut self, s: &Services) {
        let Some([left, right]) = self.sides.clone() else {
            return;
        };
        self.locked = s.secrets.is_locked();
        let envs = s.environments.read().clone();
        let all = s.connections.read().all().to_vec();
        let secrets = s.secrets.clone();
        self.working = Some(s.runtime.offload(move || {
            let mut out: Vec<Line> = compare::variables(&envs, &left, &right, secrets.as_ref())
                .into_iter()
                .map(|row| Line {
                    part: Part::Variables,
                    row,
                    through: String::new(),
                    conns: [None, None],
                })
                .collect();
            for p in compare::pairs(&all, &envs, &left, &right) {
                out.extend(
                    compare::connection(&p, &envs, secrets.as_ref())
                        .into_iter()
                        .map(|row| Line {
                            part: Part::Connections,
                            row,
                            through: String::new(),
                            conns: conns(&p),
                        }),
                );
            }
            out
        }));
    }

    /// Read what the servers of every pair hold.
    fn read_servers(&mut self, s: &Services) {
        let Some([left, right]) = &self.sides else {
            return;
        };
        let pairs = {
            let conns = s.connections.read();
            compare::pairs(conns.all(), &s.environments.read(), left, right)
        };
        let reads: Vec<_> = pairs
            .into_iter()
            .filter_map(|p| {
                let c = s.compare.for_kind(&p.kind)?;
                let (l, r) = (p.left.as_ref()?, p.right.as_ref()?);
                let (l, r) = (c.read(s, l), c.read(s, r));
                Some((p, l, r))
            })
            .collect();
        self.servers = Arc::default();
        let found = self.servers.clone();
        let waker = s.runtime.waker();
        self.job = Some(
            s.jobs
                .spawn(s.t("compare-job"), "home", move |job| async move {
                    let turn = Arc::new(tokio::sync::Semaphore::new(AT_ONCE));
                    let total = reads.len();
                    let mut work = tokio::task::JoinSet::new();
                    for (p, l, r) in reads {
                        let turn = turn.clone();
                        work.spawn(async move {
                            let (l, r) = tokio::join!(answer(l, &turn), answer(r, &turn));
                            (compare::servers(&p.name, &l, &r), p)
                        });
                    }
                    let mut done = 0;
                    let stop = job.cancel_token();
                    loop {
                        // Leaving here drops `work`, which ends what is
                        // still being read.
                        let next = tokio::select! {
                            _ = stop.cancelled() => return Err("stopped".into()),
                            next = work.join_next() => next,
                        };
                        let Some(next) = next else {
                            return Ok(());
                        };
                        let (rows, p) = next.map_err(|e| e.to_string())?;
                        done += 1;
                        job.set_progress(Progress::Fraction(done as f32 / total as f32));
                        let mut f = found.lock();
                        f.version += 1;
                        f.parts.insert(Part::of_kind(&p.kind));
                        f.lines.extend(rows.into_iter().map(|row| {
                            Arc::new(Line {
                                part: Part::of_kind(&p.kind),
                                through: if row.standing == Standing::Failed {
                                    String::new()
                                } else {
                                    p.name.clone()
                                },
                                row,
                                conns: conns(&p),
                            })
                        }));
                        drop(f);
                        waker.request_repaint();
                    }
                }),
        );
    }

    /// Fill in the view when what it is made of has changed.
    fn look(&mut self, s: &Services) {
        let servers = self.servers.lock();
        let of = (
            self.local_version,
            servers.version,
            self.part,
            self.all,
            self.filter.to_lowercase(),
        );
        if self.view.of.as_ref() == Some(&of) {
            return;
        }
        let mut v = View {
            read: servers.parts.clone(),
            ..View::default()
        };
        let mut lines: Vec<&Arc<Line>> = self.local.iter().chain(&servers.lines).collect();
        // What needs a look first, in each part.
        lines.sort_by_key(|l| {
            let st = l.row.standing;
            (l.part, st == Standing::Same, st != Standing::Failed)
        });
        for l in lines {
            let same = l.row.standing == Standing::Same;
            if !same {
                v.differ[l.part as usize] += 1;
            }
            if (same && !self.all) || self.part.is_some_and(|p| p != l.part) {
                continue;
            }
            let row = cells(l, s);
            if !of.4.is_empty() && !row.iter().any(|c| c.to_lowercase().contains(&of.4)) {
                continue;
            }
            v.found += 1;
            if v.found <= SHOWN {
                v.lines.push(l.clone());
                v.rows.push(row);
            }
        }
        v.of = Some(of);
        drop(servers);
        self.view = v;
        self.table.selected = None;
    }
}

async fn answer(
    read: Result<Read, String>,
    turn: &tokio::sync::Semaphore,
) -> Result<Reading, String> {
    let read = read?;
    let _turn = turn.acquire().await.map_err(|e| e.to_string())?;
    tokio::time::timeout(LIMIT, read)
        .await
        .map_err(|_| format!("no answer in {} s", LIMIT.as_secs()))?
}

fn cells(l: &Line, s: &Services) -> Vec<String> {
    let r = &l.row;
    let fact = match l.part {
        Part::Variables | Part::Connections => r.fact.clone(),
        _ if r.fact.is_empty() => String::new(),
        _ => s.t(&r.fact),
    };
    let name = match (&l.conns, l.through.as_str()) {
        ([Some((kind, _)), _] | [_, Some((kind, _))], "") => format!("{} · {kind}", r.name),
        (_, "") => r.name.clone(),
        (_, through) => format!("{through} · {}", r.name),
    };
    vec![
        s.t(l.part.key()),
        name,
        fact,
        cell(&r.left, s),
        cell(&r.right, s),
        s.t(match r.standing {
            Standing::Failed => "compare-failed",
            Standing::Different => "compare-different",
            Standing::OnlyLeft => "compare-only-left",
            Standing::OnlyRight => "compare-only-right",
            Standing::Unknown => "compare-unknown",
            Standing::Same => "compare-same",
        }),
    ]
}

fn cell(c: &Cell, s: &Services) -> String {
    match c {
        Cell::Missing => "—".into(),
        Cell::Secret => s.t("compare-secret"),
        Cell::Text(t) => t.clone(),
    }
}

fn colour(st: Standing, theme: &Theme) -> egui::Color32 {
    match st {
        Standing::Failed => theme.error,
        Standing::Different => theme.warning,
        Standing::OnlyLeft | Standing::OnlyRight => theme.accent,
        Standing::Unknown => theme.text_muted,
        Standing::Same => theme.success,
    }
}

/// Draw the page. It stays where it was left when Home shows its own.
pub fn show(ui: &mut egui::Ui, theme: &Theme, s: &Services, page: &mut Page) -> Option<Asked> {
    let mut asked = None;
    form::pane(ui, |ui| {
        form::page_title_marked(
            ui,
            theme,
            Mark::glyph(ph::ARROWS_LEFT_RIGHT, Some(theme.accent)),
            &s.t("compare-title"),
            Some(&s.t("compare-sub")),
        );
        let envs: Vec<Env> = s
            .environments
            .read()
            .all()
            .iter()
            .map(|e| Env {
                id: e.id.clone(),
                name: e.name.clone(),
                mark: hs_ui::envmark::env_mark(e, theme),
            })
            .collect();
        if envs.len() < 2 {
            ui.colored_label(theme.text_muted, s.t("compare-too-few"));
            ui.add_space(form::ROW_GAP);
            form::centred_row_wrapped(ui, |ui| {
                if form::button(ui, theme, ph::ARROW_LEFT, &s.t("compare-back")).clicked() {
                    asked = Some(Asked::Back);
                }
                ui.add_space(form::BUTTON_GAP);
                if form::button(
                    ui,
                    theme,
                    ph::GLOBE_HEMISPHERE_WEST,
                    &s.t("home-environments"),
                )
                .clicked()
                {
                    asked = Some(Asked::AddEnvironment);
                }
            });
            return;
        }
        let known = |id: &String| envs.iter().any(|e| e.id == *id);
        if !page.sides.as_ref().is_some_and(|x| x.iter().all(known)) {
            let active = s.environments.read().active.clone();
            let at = envs
                .iter()
                .position(|e| Some(&e.id) == active.as_ref())
                .unwrap_or(0);
            let next = (at + 1) % envs.len();
            page.choose([envs[at].id.clone(), envs[next].id.clone()]);
        }
        let Some(mut sides) = page.sides.clone() else {
            return;
        };

        let running = page.reading(s);
        form::centred_row_wrapped(ui, |ui| {
            if form::button(ui, theme, ph::ARROW_LEFT, &s.t("compare-back")).clicked() {
                asked = Some(Asked::Back);
            }
            ui.add_space(form::BUTTON_GAP);
            for (i, key) in ["compare-left", "compare-right"].iter().enumerate() {
                hs_ui::toolbar::label(ui, s.t(key));
                let now = envs.iter().find(|e| e.id == sides[i]);
                let (glyph, tint) = now.map_or((ph::GLOBE, theme.text_muted), |e| e.mark);
                let name = now.map(|e| e.name.clone()).unwrap_or_default();
                let combo = form::growing_combo(ui, egui::Id::new(("compare-env", i))).width(170.0);
                form::mark_combo(ui, combo, Mark::glyph(glyph, Some(tint)), name, |ui| {
                    for e in &envs {
                        let mark = Mark::glyph(e.mark.0, Some(e.mark.1));
                        let picked = form::mark_selectable(ui, sides[i] == e.id, mark, &e.name);
                        if picked.clicked() {
                            // The other side's choice: the two change places.
                            if sides[1 - i] == e.id {
                                sides.swap(0, 1);
                            } else {
                                sides[i] = e.id.clone();
                            }
                            ui.close();
                        }
                    }
                });
            }
            if form::button(ui, theme, ph::SWAP, &s.t("compare-swap")).clicked() {
                sides.swap(0, 1);
            }
            ui.add_space(form::BUTTON_GAP);
            if running.is_some() {
                if form::button(ui, theme, ph::STOP, &s.t("compare-stop")).clicked() {
                    page.stop();
                }
            } else if form::button(ui, theme, ph::HARD_DRIVES, &s.t("compare-read"))
                .tip(s.t("compare-read-tip"))
                .clicked()
            {
                page.read_servers(s);
            }
        });
        if page.sides.as_ref() != Some(&sides) {
            page.choose(sides.clone());
        }

        // Worked out again when the page comes back into view, since a
        // variable or a connection may have been edited meanwhile, and when
        // the vault is locked or unlocked.
        let pass = ui.ctx().cumulative_pass_nr();
        let back = page.seen == 0 || pass > page.seen + 1;
        page.seen = pass;
        let fresh = page.local.is_empty() && page.view.of.is_none();
        if page.working.is_none() && (back || fresh || page.locked != s.secrets.is_locked()) {
            page.work_out(s);
        }
        if let Some(lines) = page.working.as_ref().and_then(Offload::take) {
            page.working = None;
            page.local = lines.into_iter().map(Arc::new).collect();
            page.local_version += 1;
        }
        page.look(s);

        ui.add_space(form::PANE_GAP);
        form::centred_row_wrapped(ui, |ui| {
            let total: usize = page.view.differ.iter().sum();
            let mut choose = |ui: &mut egui::Ui, part: Option<Part>, text: String| {
                if form::selectable_button(ui, page.part == part, &text).clicked() {
                    page.part = part;
                }
            };
            choose(ui, None, format!("{} · {total}", s.t("compare-all")));
            for p in Part::ALL {
                // A part of servers nobody read yet has no figure.
                let known = p <= Part::Connections || page.view.read.contains(&p);
                let text = if known {
                    format!("{} · {}", s.t(p.key()), page.view.differ[p as usize])
                } else {
                    s.t(p.key())
                };
                choose(ui, Some(p), text);
            }
            ui.add_space(form::BUTTON_GAP);
            ui.checkbox(&mut page.all, s.t("compare-show-same"));
            ui.add_space(form::BUTTON_GAP);
            ui.add(
                form::line_edit(&mut page.filter)
                    .desired_width(200.0)
                    .hint_text(s.t("compare-filter")),
            );
        });
        ui.add_space(form::PANE_GAP);

        let name = |i: usize| {
            envs.iter()
                .find(|e| e.id == sides[i])
                .map(|e| e.name.clone())
                .unwrap_or_default()
        };
        let sides = [name(0), name(1)];
        let columns = [
            ColumnSpec::new(s.t("compare-col-part"), 110.0),
            ColumnSpec::new(s.t("compare-col-name"), 230.0),
            ColumnSpec::new(s.t("compare-col-setting"), 140.0),
            ColumnSpec::new(sides[0].clone(), 210.0),
            ColumnSpec::new(sides[1].clone(), 210.0),
            ColumnSpec::new(s.t("compare-col-result"), 120.0),
        ];
        let busy = page.working.is_some() || running.is_some();
        let hint = s.t(if busy {
            "compare-working"
        } else if !page.filter.is_empty() {
            "compare-no-match"
        } else if page
            .part
            .is_some_and(|p| p > Part::Connections && !page.view.read.contains(&p))
        {
            "compare-not-read"
        } else {
            "compare-nothing"
        });
        let line_height = ui.text_style_height(&egui::TextStyle::Body) + 2.0 * form::PANE_GAP;
        let chosen = page.table.selected.is_some();
        let below = line_height
            + if chosen {
                DETAIL + 3.0 * form::PANE_GAP
            } else {
                0.0
            };
        let height = (ui.available_height() - below).max(140.0);
        let view = &page.view;
        ui.allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
            ui.set_min_height(height);
            let table = DataTable {
                theme,
                columns: &columns,
                rows: &view.rows,
                row_height: hs_ui::table::row_height(),
                show_filter: false,
                copy_row_label: &s.t("compare-copy-row"),
                built_in_menu: false,
                row_icons: None,
                empty_hint: Some(&hint),
            };
            let tint = |row: usize, col: usize| {
                let l = view.lines.get(row)?;
                (col == 5).then(|| colour(l.row.standing, theme))
            };
            let mut menu = |ui: &mut egui::Ui, row: usize| {
                let Some(l) = view.lines.get(row) else {
                    return;
                };
                if form::menu_item(ui, ph::COPY, &s.t("compare-copy-row")).clicked() {
                    ui.ctx().copy_text(view.rows[row].join("\t"));
                    ui.close();
                }
                for (env, c) in sides.iter().zip(&l.conns) {
                    let Some((kind, id)) = c else {
                        continue;
                    };
                    let text = s.i18n.t_args("compare-open", &[("env", env)]);
                    if form::menu_item(ui, ph::ARROW_SQUARE_OUT, &text).clicked() {
                        asked = Some(Asked::Open {
                            kind: kind.clone(),
                            id: id.clone(),
                        });
                        ui.close();
                    }
                }
            };
            table.show_with_menu(ui, &mut page.table, &tint, &mut menu);
        });
        if let Some(l) = page.table.selected.and_then(|i| view.lines.get(i)) {
            ui.add_space(form::PANE_GAP);
            let (a, b) = (cell(&l.row.left, s), cell(&l.row.right, s));
            form::scroll_well(ui, theme, "compare-detail", Some(DETAIL), |ui| {
                form::detail_table(
                    ui,
                    theme,
                    "compare-detail-table",
                    [
                        (sides[0].as_str(), a.as_str()),
                        (sides[1].as_str(), b.as_str()),
                    ],
                );
            });
        }
        ui.add_space(form::PANE_GAP);
        ui.colored_label(theme.text_muted, status(page, s, running));
    });
    asked
}

/// The line under the table.
fn status(page: &Page, s: &Services, running: Option<Progress>) -> String {
    if let Some(p) = running {
        let n = p.percent().unwrap_or(0).to_string();
        return s.i18n.t_args("compare-reading", &[("n", &n)]);
    }
    if page.view.found > page.view.rows.len() {
        let (n, of) = (
            page.view.rows.len().to_string(),
            page.view.found.to_string(),
        );
        return s
            .i18n
            .t_args("compare-cut", &[("n", n.as_str()), ("of", of.as_str())]);
    }
    if page.locked {
        return s.t("compare-locked");
    }
    s.i18n
        .t_args("compare-lines", &[("n", &page.view.found.to_string())])
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;
    use hs_core::connections::ConnectionProfile;
    use hs_core::environments::Environment;
    use hs_core::paths::DataDir;
    use hs_core::runtime::NoopWaker;
    use hs_core::secrets::KdfParams;
    use secrecy::SecretString;

    fn holds(dir: &std::path::Path, needle: &[u8]) -> bool {
        std::fs::read_dir(dir).unwrap().flatten().any(|e| {
            let p = e.path();
            if p.is_dir() {
                holds(&p, needle)
            } else {
                std::fs::read(&p).is_ok_and(|b| b.windows(needle.len()).any(|w| w == needle))
            }
        })
    }

    /// The page with a secret on each side and a server that is not there:
    /// the secret is on no line, in no copied row and in no file, the
    /// server is an error, and a line's menu opens its connection.
    #[test]
    fn the_page_shows_no_secret_and_opens_a_connection() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        s.secrets
            .initialize(&SecretString::from("made-up"))
            .unwrap();
        for (id, name, secret) in [("l", "Dev", "zq7-one"), ("r", "Blue", "zq7-two")] {
            let secret = s.secrets.create("t", &SecretString::from(secret)).unwrap();
            let e = Environment {
                id: id.into(),
                name: name.into(),
                variables: [("login".to_string(), secret.to_string_ref())].into(),
                ..Default::default()
            };
            s.environments.write().upsert(e).unwrap();
            let c = ConnectionProfile {
                id: format!("cache-{id}"),
                name: format!("Cache {name}"),
                kind: "redis".into(),
                environment: Some(id.into()),
                // Port 1 on this machine: refused at once.
                fields: "redis = { host = '127.0.0.1', port = 1, password = '{{login}}' }"
                    .parse()
                    .unwrap(),
                ..Default::default()
            };
            s.connections.write().upsert(c).unwrap();
        }
        let theme = Theme::dark();
        let mut asked = None;
        let mut page = Page::default();
        page.choose(["l".into(), "r".into()]);
        let mut h = Harness::builder()
            .with_size(egui::vec2(1300.0, 800.0))
            .build_ui(|ui| {
                if let Some(a) = show(ui, &theme, s, &mut page) {
                    asked = Some(a);
                }
            });
        let until = |h: &mut Harness<'_>, text: &str| {
            for _ in 0..500 {
                h.step();
                if h.query_all_by_label_contains(text).next().is_some() {
                    return;
                }
                std::thread::sleep(Duration::from_millis(20));
            }
            panic!("“{text}” never came");
        };
        until(&mut h, "login");
        h.get_by_label_contains(&s.t("compare-read")).click();
        until(&mut h, &s.t("compare-failed"));
        assert!(h.query_all_by_label("Secret").count() >= 2);
        assert!(h.query_all_by_label_contains("zq7").next().is_none());

        h.get_by_label("login").click_secondary();
        h.run_steps(4);
        h.get_by_label_contains(&s.t("compare-copy-row")).click();
        let mut copied = String::new();
        for _ in 0..4 {
            h.step();
            for c in &h.output().platform_output.commands {
                if let egui::OutputCommand::CopyText(t) = c {
                    copied.push_str(t);
                }
            }
        }
        assert!(copied.contains("login") && copied.contains("Secret"));
        assert!(!copied.contains("zq7"));

        h.get_by_label("redis.password").click_secondary();
        h.run_steps(4);
        h.get_by_label_contains("Open in Blue").click();
        h.run_steps(4);
        drop(h);
        assert!(matches!(asked, Some(Asked::Open { ref id, .. }) if id == "cache-r"));
        for secret in ["zq7-one", "zq7-two"] {
            assert!(!holds(tmp.path(), secret.as_bytes()), "a secret is on disk");
        }
    }
}
