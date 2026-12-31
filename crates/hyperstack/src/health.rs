//! Home's environment health (FEAT-0232): which of the active environment's
//! connections answer, asked through the code behind Test Connection
//! ([`crate::conn_test`]).
//!
//! A check signs in to a server, so none is made unasked: the user presses
//! Check Now, or picks how often it repeats. A repeat leaves out what failed
//! last time - a password that is wrong now is wrong in a minute too, and
//! asking again is how an account gets locked.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::i18n::I18n;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use crate::conn_test::{self, Outcome};

/// Checks under way at once.
const AT_ONCE: usize = 4;
/// How long a server has to answer.
const LIMIT: Duration = Duration::from_secs(10);
/// An answer that took this long is slow.
const SLOW: Duration = Duration::from_secs(1);
/// What the repeat can be set to, in minutes; 0 is off.
const REPEATS: [u32; 4] = [0, 1, 5, 15];

/// A check under way: the real one, or a test's.
pub trait Probe: Send {
    /// What came of it and how long it took, once it has ended.
    fn answer(&self) -> Option<(Outcome, Duration)>;
}

impl Probe for (conn_test::Test, conn_test::Took) {
    fn answer(&self) -> Option<(Outcome, Duration)> {
        match self.0.outcome() {
            Outcome::Running => None,
            o => Some((o, *self.1.lock())),
        }
    }
}

enum Check {
    Waiting,
    Running(Box<dyn Probe>, Instant),
    Done(Outcome, Duration),
    /// No answer within [`LIMIT`].
    Silent,
}

/// How a connection stands, for its card and the counts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Standing {
    Unchecked,
    Checking,
    Up,
    Slow,
    Down,
    /// Nothing was asked: the vault is locked, a variable is not set.
    Blocked,
}

struct Entry {
    /// As it was when it was checked: an edited connection is a new one.
    profile: ConnectionProfile,
    check: Check,
}

#[derive(Default)]
pub struct Board {
    env: Option<String>,
    entries: HashMap<String, Entry>,
    last_round: Option<Instant>,
    /// The connections on show and when they were read: copied and sorted
    /// once a second, not for every frame.
    list: Arc<Vec<ConnectionProfile>>,
    listed: Option<Instant>,
}

const LIST_KEPT: Duration = Duration::from_secs(1);

/// The connections the board shows: those of the active environment, and
/// those of none, which every environment shares. By kind, then by name.
pub fn shown<'a>(all: &'a [ConnectionProfile], env: Option<&str>) -> Vec<&'a ConnectionProfile> {
    let mut list: Vec<_> = all
        .iter()
        .filter(|c| conn_test::testable(&c.kind))
        .filter(|c| c.environment.is_none() || c.environment.as_deref() == env)
        .collect();
    list.sort_by_cached_key(|c| (c.kind.clone(), c.name.to_lowercase(), c.id.clone()));
    list
}

impl Board {
    /// Drop what no longer holds: another environment's answers, and those
    /// of a connection that was edited or removed.
    fn follow(&mut self, env: Option<&str>, list: &[&ConnectionProfile]) {
        if self.env.as_deref() != env {
            *self = Self {
                env: env.map(str::to_string),
                ..Self::default()
            };
        }
        self.entries
            .retain(|id, e| list.iter().any(|c| c.id == *id && **c == e.profile));
    }

    pub fn ask(&mut self, c: &ConnectionProfile) {
        let under_way = self
            .entries
            .get(&c.id)
            .is_some_and(|e| matches!(e.check, Check::Waiting | Check::Running(..)));
        if !under_way {
            self.entries.insert(
                c.id.clone(),
                Entry {
                    profile: c.clone(),
                    check: Check::Waiting,
                },
            );
        }
    }

    pub fn ask_all(&mut self, list: &[&ConnectionProfile], now: Instant) {
        self.last_round = Some(now);
        list.iter().for_each(|c| self.ask(c));
    }

    /// Ask again those that answered, when their time has come.
    fn repeat(&mut self, list: &[&ConnectionProfile], every: Option<Duration>, now: Instant) {
        let (Some(every), Some(last)) = (every, self.last_round) else {
            return;
        };
        if now.duration_since(last) < every {
            return;
        }
        self.last_round = Some(now);
        for c in list {
            if matches!(self.standing(&c.id), Standing::Up | Standing::Slow) {
                self.ask(c);
            }
        }
    }

    /// Take the answers that came, give up on the silent, and start as many
    /// of the waiting as may run.
    fn advance(
        &mut self,
        list: &[&ConnectionProfile],
        now: Instant,
        mut start: impl FnMut(&ConnectionProfile) -> Box<dyn Probe>,
    ) {
        let mut running = 0;
        for e in self.entries.values_mut() {
            let Check::Running(probe, since) = &e.check else {
                continue;
            };
            if let Some((outcome, took)) = probe.answer() {
                e.check = Check::Done(outcome, took);
            } else if now.duration_since(*since) >= LIMIT {
                e.check = Check::Silent;
            } else {
                running += 1;
            }
        }
        for c in list {
            if running >= AT_ONCE {
                break;
            }
            if let Some(e) = self.entries.get_mut(&c.id)
                && matches!(e.check, Check::Waiting)
            {
                e.check = Check::Running(start(c), now);
                running += 1;
            }
        }
    }

    pub fn standing(&self, id: &str) -> Standing {
        match self.entries.get(id).map(|e| &e.check) {
            None => Standing::Unchecked,
            Some(Check::Waiting | Check::Running(..)) => Standing::Checking,
            Some(Check::Silent) => Standing::Down,
            Some(Check::Done(o, took)) => match o {
                Outcome::Ok(_) if *took >= SLOW => Standing::Slow,
                Outcome::Ok(_) => Standing::Up,
                Outcome::Failed(_) => Standing::Down,
                _ => Standing::Blocked,
            },
        }
    }

    fn busy(&self) -> bool {
        self.entries
            .values()
            .any(|e| matches!(e.check, Check::Waiting | Check::Running(..)))
    }

    /// The card's second line, and the whole of what was said for its
    /// tooltip.
    fn words(&self, id: &str, i18n: &I18n) -> (String, Option<String>) {
        let ms = |d: &Duration| d.as_millis().to_string();
        let plain = |key: &str| (i18n.t(key), None);
        match self.entries.get(id).map(|e| &e.check) {
            None => plain("health-unchecked"),
            Some(Check::Waiting | Check::Running(..)) => plain("health-checking"),
            Some(Check::Silent) => {
                let secs = LIMIT.as_secs().to_string();
                let text = i18n.t_args("health-silent", &[("secs", &secs)]);
                (text.clone(), Some(text))
            }
            Some(Check::Done(o, took)) => match o {
                Outcome::Ok(detail) => {
                    let key = if *took >= SLOW {
                        "health-slow"
                    } else {
                        "health-up"
                    };
                    let text = i18n.t_args(key, &[("ms", &ms(took))]);
                    (text, (!detail.is_empty()).then(|| detail.clone()))
                }
                Outcome::Failed(e) => {
                    let e = hs_core::fmt::sentence(e);
                    (i18n.t_args("health-down", &[("error", &e)]), Some(e))
                }
                other => {
                    let text = conn_test::blocked_words(other, i18n);
                    (text.clone(), Some(text))
                }
            },
        }
    }
}

/// What the board asks Home to do.
pub enum Asked {
    Open { kind: String, id: String },
    AddConnection,
    Compare,
    Timeline,
}

/// Draw the board, and carry its checks on. `ask` starts a round, as Check
/// Now does (the palette's command).
pub fn show(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    board: &mut Board,
    ask: bool,
) -> Option<Asked> {
    let now = Instant::now();
    let (env, env_name) = {
        let envs = s.environments.read();
        let active = envs.active_env();
        (active.map(|e| e.id.clone()), active.map(|e| e.name.clone()))
    };
    let fresh = board
        .listed
        .is_some_and(|at| now.duration_since(at) < LIST_KEPT);
    if ask || !fresh || board.env != env {
        let conns = s.connections.read();
        let list = shown(conns.all(), env.as_deref());
        board.follow(env.as_deref(), &list);
        board.list = Arc::new(list.into_iter().cloned().collect());
        board.listed = Some(now);
    }
    let kept = board.list.clone();
    let list: Vec<&ConnectionProfile> = kept.iter().collect();
    if ask {
        board.ask_all(&list, now);
    }
    let minutes = s.settings.read().general.health_every;
    let every = (minutes > 0).then(|| Duration::from_secs(u64::from(minutes) * 60));
    board.repeat(&list, every, now);

    let mut asked = None;
    let open = |c: &ConnectionProfile| Asked::Open {
        kind: c.kind.clone(),
        id: c.id.clone(),
    };
    let title = match &env_name {
        Some(name) => s.i18n.t_args("health-title-env", &[("env", name)]),
        None => s.t("health-title"),
    };
    hs_ui::form::centred_row_wrapped(ui, |ui| {
        ui.label(
            egui::RichText::new(title)
                .strong()
                .size(13.5)
                .color(theme.text_muted),
        );
        ui.add_space(hs_ui::form::BUTTON_GAP);
        if hs_ui::form::button(ui, theme, ph::ARROWS_LEFT_RIGHT, &s.t("compare-button"))
            .tip(s.t("compare-button-tip"))
            .clicked()
        {
            asked = Some(Asked::Compare);
        }
        ui.add_space(hs_ui::form::BUTTON_GAP);
        let history = ph::CLOCK_COUNTER_CLOCKWISE;
        if hs_ui::form::button(ui, theme, history, &s.t("timeline-button"))
            .tip(s.t("timeline-button-tip"))
            .clicked()
        {
            asked = Some(Asked::Timeline);
        }
        if list.is_empty() {
            return;
        }
        ui.add_space(hs_ui::form::BUTTON_GAP);
        let label = s.t("health-check-now");
        let button = |ui: &mut egui::Ui| hs_ui::form::button(ui, theme, ph::HEARTBEAT, &label);
        if ui
            .add_enabled(!board.busy(), button)
            .tip(s.t("health-check-now-tip"))
            .clicked()
        {
            board.ask_all(&list, now);
        }
        ui.add_space(hs_ui::form::BUTTON_GAP);
        hs_ui::toolbar::label(ui, s.t("health-repeat"));
        let mut chosen = minutes;
        egui::ComboBox::from_id_salt("health-repeat")
            .width(120.0)
            .selected_text(repeat_label(&s.i18n, minutes))
            .show_ui(ui, |ui| {
                for m in REPEATS {
                    hs_ui::form::selectable_value(ui, &mut chosen, m, repeat_label(&s.i18n, m));
                }
            })
            .response
            .tip(s.t("health-repeat-tip"));
        if chosen != minutes {
            s.settings.write().general.health_every = chosen;
            if let Err(e) = s.save_settings() {
                tracing::error!("saving the settings failed: {e}");
            }
        }
        ui.add_space(hs_ui::form::BUTTON_GAP);
        counts(ui, theme, s, board, &list);
    });
    ui.add_space(hs_ui::form::ROW_GAP);
    if list.is_empty() {
        ui.colored_label(theme.text_muted, s.t("health-empty"));
        ui.add_space(hs_ui::form::ROW_GAP);
        if hs_ui::form::button(ui, theme, ph::PLUGS_CONNECTED, &s.t("home-new-connection"))
            .clicked()
        {
            asked = Some(Asked::AddConnection);
        }
        ui.add_space(hs_ui::form::ROW_GAP);
        return asked;
    }

    let gap = 10.0;
    let avail = ui.available_width();
    let cols = ((avail + gap) / (CARD_MIN + gap)).floor().max(1.0) as usize;
    let width = (avail - gap * (cols as f32 - 1.0)) / cols as f32;
    let mut again = None;
    for row in list.chunks(cols) {
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = gap;
            for c in row {
                let r = card(ui, theme, s, board, c, width);
                if r.clicked() {
                    asked = Some(open(c));
                }
                r.context_menu(|ui| {
                    let item = |icon: &str, key: &str| format!("{icon} {}", s.t(key));
                    if ui
                        .button(item(ph::ARROW_SQUARE_OUT, "health-open"))
                        .clicked()
                    {
                        asked = Some(open(c));
                        ui.close();
                    }
                    let free = board.standing(&c.id) != Standing::Checking;
                    let check = egui::Button::new(item(ph::HEARTBEAT, "health-check-one"));
                    if ui.add_enabled(free, check).clicked() {
                        again = Some((*c).clone());
                        ui.close();
                    }
                });
            }
        });
        ui.add_space(gap);
    }
    if let Some(c) = again {
        board.ask(&c);
    }

    board.advance(&list, now, |c| Box::new(conn_test::start_timed(s, c)));
    if board.busy() {
        ui.ctx().request_repaint_after(Duration::from_millis(250));
    } else if let (Some(every), Some(last)) = (every, board.last_round) {
        ui.ctx()
            .request_repaint_after((last + every).saturating_duration_since(now));
    }
    asked
}

const CARD_MIN: f32 = 250.0;
const CARD_HEIGHT: f32 = 56.0;

fn repeat_label(i18n: &I18n, minutes: u32) -> String {
    match minutes {
        0 => i18n.t("health-repeat-off"),
        1 => i18n.t("health-repeat-one"),
        m => i18n.t_args("health-repeat-minutes", &[("n", &m.to_string())]),
    }
}

fn mark(theme: &Theme, st: Standing) -> (&'static str, egui::Color32) {
    match st {
        Standing::Unchecked => (ph::CIRCLE_DASHED, theme.text_muted),
        Standing::Checking => (ph::SPINNER_GAP, theme.accent),
        Standing::Up => (ph::CHECK_CIRCLE, theme.success),
        Standing::Slow => (ph::HOURGLASS_MEDIUM, theme.warning),
        Standing::Down => (ph::X_CIRCLE, theme.error),
        Standing::Blocked => (ph::WARNING_CIRCLE, theme.warning),
    }
}

fn counts(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    board: &Board,
    list: &[&ConnectionProfile],
) {
    for (st, key) in [
        (Standing::Down, "health-count-down"),
        (Standing::Slow, "health-count-slow"),
        (Standing::Blocked, "health-count-blocked"),
        (Standing::Up, "health-count-up"),
    ] {
        let n = list.iter().filter(|c| board.standing(&c.id) == st).count();
        if n > 0 {
            let (icon, colour) = mark(theme, st);
            let text = s.i18n.t_args(key, &[("n", &n.to_string())]);
            ui.colored_label(colour, format!("{icon} {text}"));
        }
    }
}

fn card(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    board: &Board,
    c: &ConnectionProfile,
    width: f32,
) -> egui::Response {
    use hs_core::presentation::shown;
    let (rect, r) = ui.allocate_exact_size(egui::vec2(width, CARD_HEIGHT), egui::Sense::click());
    let (fill, edge) = if r.hovered() {
        (theme.surface_hover, theme.accent)
    } else {
        (theme.surface, theme.border)
    };
    let radius = egui::CornerRadius::same(8);
    let p = ui.painter().with_clip_rect(rect.intersect(ui.clip_rect()));
    p.rect_filled(rect, radius, fill);
    p.rect_stroke(
        rect,
        radius,
        egui::Stroke::new(1.0, edge),
        egui::StrokeKind::Inside,
    );
    let icon = hs_ui::icons::profile_conn_icon(c);
    let at = egui::Rect::from_center_size(
        egui::pos2(rect.left() + 24.0, rect.center().y),
        egui::Vec2::splat(22.0),
    );
    match icon.image {
        Some(uri) => egui::Image::from_uri(uri).paint_at(ui, at),
        None => {
            p.text(
                at.center(),
                egui::Align2::CENTER_CENTER,
                icon.glyph,
                egui::FontId::proportional(20.0),
                icon.glyph_colour(theme, crate::launcher::kind_colour(theme, &c.kind)),
            );
        }
    }
    let st = board.standing(&c.id);
    let (glyph, colour) = mark(theme, st);
    let (line, whole) = board.words(&c.id, &s.i18n);
    let name = shown(&c.name).into_owned();
    let text_at = rect.left() + 46.0;
    let one_line = |text: String, size: f32, colour: egui::Color32| {
        let mut job = egui::text::LayoutJob::simple_singleline(
            text,
            egui::FontId::proportional(size),
            colour,
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width(rect.right() - 12.0 - text_at);
        p.layout_job(job)
    };
    let top = one_line(name.clone(), 14.5, theme.text);
    let under = one_line(format!("{glyph} {}", shown(&line)), 12.0, colour);
    let mid = rect.center().y;
    p.galley(
        egui::pos2(text_at, mid - 1.0 - top.size().y),
        top,
        theme.text,
    );
    p.galley(egui::pos2(text_at, mid + 3.0), under, colour);
    let said = format!("{name}, {line}");
    r.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &said));
    let tip = match whole {
        Some(w) => format!("{}\n{}", shown(&w), s.t("health-open-tip")),
        None => s.t("health-open-tip"),
    };
    r.on_hover_cursor(egui::CursorIcon::PointingHand).tip(tip)
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::Mutex;

    type Slot = Arc<Mutex<Option<(Outcome, Duration)>>>;

    struct Fake(Slot);
    impl Probe for Fake {
        fn answer(&self) -> Option<(Outcome, Duration)> {
            self.0.lock().clone()
        }
    }

    fn conn(id: &str, kind: &str, env: Option<&str>) -> ConnectionProfile {
        ConnectionProfile {
            id: id.into(),
            name: id.into(),
            kind: kind.into(),
            environment: env.map(str::to_string),
            ..Default::default()
        }
    }

    /// Start every check that may start, each with this answer.
    fn answered(b: &mut Board, list: &[&ConnectionProfile], now: Instant, o: Outcome, ms: u64) {
        let slot: Slot = Arc::new(Mutex::new(Some((o, Duration::from_millis(ms)))));
        b.advance(list, now, |_| Box::new(Fake(slot.clone())));
        b.advance(list, now, |_| Box::new(Fake(slot.clone())));
    }

    #[test]
    fn the_active_environments_connections_and_the_shared_ones_are_shown() {
        let all = [
            conn("z", "redis", Some("dev")),
            conn("a", "db", Some("dev")),
            conn("b", "db", Some("prod")),
            conn("c", "ssh", None),
            conn("d", "api", Some("dev")),
        ];
        let ids = |env| -> Vec<&str> { shown(&all, env).iter().map(|c| c.id.as_str()).collect() };
        assert_eq!(ids(Some("dev")), ["a", "z", "c"], "an API has no server");
        assert_eq!(ids(None), ["c"]);
    }

    #[test]
    fn an_answer_is_up_slow_down_or_blocked() {
        let c = conn("a", "db", None);
        let list = [&c];
        let now = Instant::now();
        for (outcome, ms, want) in [
            (Outcome::Ok("16".into()), 20, Standing::Up),
            (Outcome::Ok("16".into()), 1000, Standing::Slow),
            (Outcome::Failed("refused".into()), 5, Standing::Down),
            (Outcome::VaultLocked, 0, Standing::Blocked),
            (Outcome::MissingVariables("x".into()), 0, Standing::Blocked),
        ] {
            let mut b = Board::default();
            assert_eq!(b.standing("a"), Standing::Unchecked);
            b.ask_all(&list, now);
            assert_eq!(b.standing("a"), Standing::Checking);
            answered(&mut b, &list, now, outcome, ms);
            assert_eq!(b.standing("a"), want);
        }
    }

    #[test]
    fn a_few_run_at_once_and_a_silent_one_makes_room() {
        let conns: Vec<_> = (0..6).map(|i| conn(&i.to_string(), "db", None)).collect();
        let list: Vec<_> = conns.iter().collect();
        let now = Instant::now();
        let mut b = Board::default();
        b.ask_all(&list, now);
        let mut started = 0;
        let mut go = |b: &mut Board, at: Instant| {
            b.advance(&list, at, |_| {
                started += 1;
                Box::new(Fake(Slot::default()))
            });
            started
        };
        assert_eq!(go(&mut b, now), AT_ONCE);
        assert_eq!(go(&mut b, now), AT_ONCE);
        assert_eq!(go(&mut b, now + LIMIT), 6);
        assert_eq!(b.standing("0"), Standing::Down);
        assert_eq!(b.standing("5"), Standing::Checking);
    }

    #[test]
    fn a_repeat_asks_only_those_that_answered() {
        let (up, down) = (conn("up", "db", None), conn("down", "db", None));
        let list = [&up, &down];
        let now = Instant::now();
        let every = Duration::from_secs(60);
        let mut b = Board::default();
        b.repeat(&list, Some(every), now);
        assert!(!b.busy(), "nothing is asked before the first Check Now");
        b.ask_all(&list, now);
        answered(&mut b, &[&up], now, Outcome::Ok(String::new()), 5);
        answered(
            &mut b,
            &[&down],
            now,
            Outcome::Failed("wrong password".into()),
            5,
        );
        b.repeat(&list, None, now + every);
        b.repeat(&list, Some(every), now + every / 2);
        assert!(!b.busy());
        b.repeat(&list, Some(every), now + every);
        assert_eq!(b.standing("up"), Standing::Checking);
        assert_eq!(b.standing("down"), Standing::Down);
    }

    #[test]
    fn answers_go_with_their_environment_and_their_connection() {
        let mut c = conn("a", "db", None);
        let now = Instant::now();
        let mut b = Board::default();
        b.ask_all(&[&c], now);
        answered(&mut b, &[&c], now, Outcome::Ok(String::new()), 5);
        b.follow(None, &[&c]);
        assert_eq!(b.standing("a"), Standing::Up);
        c.name = "renamed".into();
        b.follow(None, &[&c]);
        assert_eq!(b.standing("a"), Standing::Unchecked);
        b.ask(&c);
        b.follow(Some("prod"), &[&c]);
        assert_eq!(b.standing("a"), Standing::Unchecked);
    }
}
