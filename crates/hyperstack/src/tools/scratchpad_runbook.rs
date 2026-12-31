//! The preview of a note with steps that run (docs/tools/scratchpad.md
//! §7): the note's own Markdown, and under each step its Run button and
//! what it last came to. Results are kept in memory only.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::jobs::JobHandle;
use hs_core::runbook::{Answer, Ready, Step};
use hs_editor::markdown::{self, MarkdownDoc, MarkdownStyle};
use hs_ui::egui;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

/// The tallest a result is drawn before it scrolls.
const RESULT_MAX: f32 = 260.0;

enum Part {
    Prose(MarkdownDoc),
    Step {
        key: u64,
        step: Step,
        code: MarkdownDoc,
    },
}

type Slot = Arc<Mutex<Option<Result<Answer, String>>>>;

enum State {
    Running {
        job: JobHandle,
        stops: bool,
        slot: Slot,
    },
    Done(Result<Answer, String>),
}

struct Outcome {
    /// The local time it was started.
    at: String,
    began: Instant,
    took: Duration,
    state: State,
    table: TableState,
}

#[derive(Default)]
pub struct Runbook {
    /// What `parts` was made of.
    seen: u64,
    parts: Vec<Part>,
    outcomes: HashMap<u64, Outcome>,
    /// The step being asked about, and what it would do.
    asking: Option<(u64, Step, String)>,
    /// The step *Run Next Step* went to, kept in view until it is done.
    follow: Option<u64>,
}

impl Drop for Runbook {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Runbook {
    /// Another note is shown: what ran in this one is let go of.
    pub fn clear(&mut self) {
        self.stop();
        self.outcomes.clear();
        self.asking = None;
        self.follow = None;
    }

    fn stop(&self) {
        for o in self.outcomes.values() {
            if let State::Running {
                job, stops: true, ..
            } = &o.state
            {
                job.cancel_token().cancel();
            }
        }
    }

    fn running(&self) -> bool {
        self.outcomes
            .values()
            .any(|o| matches!(o.state, State::Running { .. }))
    }

    /// Take the note apart again when it, a variable or the theme changed.
    ///
    /// The steps are found in the note as it is written and the variables
    /// put into the prose between them afterwards, so a variable's value
    /// never becomes a step.
    fn read(&mut self, text: &str, s: &Services, style: &MarkdownStyle) {
        let envs = s.environments.read();
        let shown = envs.substitute_lenient(text, None);
        let mut h = DefaultHasher::new();
        (
            text,
            &shown,
            style.dark,
            style.text.to_array(),
            style.link.to_array(),
        )
            .hash(&mut h);
        let seen = h.finish();
        if self.seen == seen {
            return;
        }
        self.seen = seen;
        self.parts.clear();
        let prose = |parts: &mut Vec<Part>, t: &str| {
            if !t.trim().is_empty() {
                let t = envs.substitute_lenient(t, None);
                parts.push(Part::Prose(markdown::parse_doc(&t, style)));
            }
        };
        let (mut at, mut twins) = (0, HashMap::<u64, u64>::new());
        for f in markdown::fences(text) {
            let Some(step) = Step::parse(&f.info, &f.code) else {
                continue;
            };
            prose(&mut self.parts, &text[at..f.range.start]);
            at = f.range.end;
            let mut h = DefaultHasher::new();
            step.hash(&mut h);
            // The same step twice in one note is two steps.
            let twin = twins.entry(h.finish()).or_default();
            twin.hash(&mut h);
            *twin += 1;
            let code = markdown::code_doc(&step.lang, &step.code);
            self.parts.push(Part::Step {
                key: h.finish(),
                step,
                code,
            });
        }
        prose(&mut self.parts, &text[at..]);
        // An edited step is another one; its old result says nothing of it.
        let here: Vec<u64> = self.steps().map(|(k, _)| k).collect();
        self.outcomes
            .retain(|k, o| here.contains(k) || matches!(o.state, State::Running { .. }));
        if self
            .asking
            .as_ref()
            .is_some_and(|(k, ..)| !here.contains(k))
        {
            self.asking = None;
        }
    }

    fn steps(&self) -> impl Iterator<Item = (u64, &Step)> {
        self.parts.iter().filter_map(|p| match p {
            Part::Step { key, step, .. } => Some((*key, step)),
            Part::Prose(_) => None,
        })
    }

    /// The first step without a result: what *Run Next Step* runs.
    pub fn run_next(&mut self, text: &str, s: &Services, style: &MarkdownStyle) {
        self.read(text, s, style);
        let next = self
            .steps()
            .find(|(k, _)| !self.outcomes.contains_key(k))
            .map(|(k, step)| (k, step.clone()));
        if let Some((key, step)) = next
            && !self.running()
        {
            self.follow = Some(key);
            self.ask(key, step, s);
        }
    }

    /// Run was pressed: ask first, or start one that only reads.
    fn ask(&mut self, key: u64, step: Step, s: &Services) {
        match s.runbook.ready(s, &step) {
            Err(why) => self.failed(key, why),
            Ok(ready) => match &ready.ask {
                Some(what) => self.asking = Some((key, step, what.clone())),
                None => self.start(key, &step, ready, s),
            },
        }
    }

    /// The question was answered. It is worked out again: the environment
    /// may have become protected, or a variable changed, meanwhile.
    fn agreed(&mut self, key: u64, step: Step, agreed: &str, s: &Services) {
        match s.runbook.ready(s, &step) {
            Err(why) => self.failed(key, why),
            Ok(r) if r.ask.as_deref().is_none_or(|a| a == agreed) => self.start(key, &step, r, s),
            Ok(r) => self.asking = r.ask.map(|a| (key, step, a)),
        }
    }

    fn failed(&mut self, key: u64, why: String) {
        self.outcomes.insert(
            key,
            Outcome {
                at: now(),
                began: Instant::now(),
                took: Duration::ZERO,
                state: State::Done(Err(why)),
                table: TableState::default(),
            },
        );
    }

    fn start(&mut self, key: u64, step: &Step, ready: Ready, s: &Services) {
        let slot: Slot = Default::default();
        let (out, waker) = (slot.clone(), s.runtime.waker());
        let title = s
            .i18n
            .t_args("runbook-job", &[("lang", &step.lang), ("name", &step.on)]);
        let run = ready.run;
        let job = s.jobs.spawn(title, "scratchpad", move |h| async move {
            let did = run(h.cancel_token()).await;
            let said = match &did {
                Ok(a) if a.failed => Err(a.summary.clone()),
                Ok(_) => Ok(()),
                Err(e) => Err(e.clone()),
            };
            *out.lock() = Some(did);
            waker.request_repaint();
            said
        });
        self.outcomes.insert(
            key,
            Outcome {
                at: now(),
                began: Instant::now(),
                took: Duration::ZERO,
                state: State::Running {
                    job,
                    stops: ready.stops,
                    slot,
                },
                table: TableState::default(),
            },
        );
    }

    /// Take the results that arrived. Called every frame the tab is drawn.
    fn arrive(&mut self) {
        for o in self.outcomes.values_mut() {
            if let State::Running { slot, .. } = &o.state
                && let Some(did) = { slot.lock().take() }
            {
                o.took = o.began.elapsed();
                o.state = State::Done(did);
            }
        }
    }

    /// The note, rendered; a link the reader clicked is returned.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        text: &str,
        style: &MarkdownStyle,
    ) -> Option<String> {
        self.arrive();
        self.read(text, s, style);
        let busy = self.running();
        let (mut link, mut run) = (None, None);
        for part in &self.parts {
            match part {
                Part::Prose(doc) => {
                    link = markdown::render_doc(ui, doc, style).link_clicked.or(link);
                }
                Part::Step { key, step, code } => {
                    let card = ui.push_id(key, |ui| {
                        let o = self.outcomes.get_mut(key);
                        if step_card(ui, theme, s, step, code, style, o, busy) {
                            run = Some((*key, step.clone()));
                        }
                    });
                    if self.follow == Some(*key) {
                        ui.scroll_to_rect(card.response.rect, None);
                        // Its result makes the card taller: once more then.
                        if !busy && self.asking.is_none() {
                            self.follow = None;
                        }
                    }
                }
            }
        }
        if let Some((key, step)) = run {
            self.ask(key, step, s);
        }
        self.question(ui.ctx(), theme, s);
        link
    }

    fn question(&mut self, ctx: &egui::Context, theme: &Theme, s: &Services) {
        let Some((key, step, what)) = &self.asking else {
            return;
        };
        let mut answer = None;
        let id = egui::Id::new(("runbook-ask", key));
        let modal = egui::Modal::new(id).show(ctx, |ui| {
            ui.set_width(560.0);
            ui.heading(match step.on.is_empty() {
                true => s.t("runbook-ask-title"),
                false => s.i18n.t_args("runbook-ask-on", &[("name", &step.on)]),
            });
            ui.add_space(form::ROW_GAP);
            ui.label(s.t("runbook-ask-body"));
            ui.add_space(form::ROW_GAP);
            let lines = what.lines().count().clamp(2, 14) as f32;
            let row = ui.text_style_height(&egui::TextStyle::Monospace);
            form::scroll_well(
                ui,
                theme,
                "runbook-ask-code",
                Some(lines * row + 8.0),
                |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(what).monospace()).wrap());
                },
            );
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let run = format!("{} {}", ph::PLAY, s.t("runbook-run"));
                if form::primary_button(ui, theme, &run).clicked() {
                    answer = Some(true);
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    answer = Some(false);
                }
            });
        });
        if modal.should_close() && answer.is_none() {
            answer = Some(false);
        }
        if let Some(yes) = answer
            && let Some((key, step, what)) = self.asking.take()
            && yes
        {
            self.agreed(key, step, &what, s);
        }
    }
}

fn now() -> String {
    chrono::Local::now().format("%H:%M:%S").to_string()
}

/// One step: what it is, its buttons, its code and its result. `true`
/// when Run was pressed.
#[allow(clippy::too_many_arguments)] // reason: one card's parts, each drawn
fn step_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    s: &Services,
    step: &Step,
    code: &MarkdownDoc,
    style: &MarkdownStyle,
    outcome: Option<&mut Outcome>,
    busy: bool,
) -> bool {
    let mut run = false;
    let on = s.runbook.connection(s, step);
    ui.add_space(form::PANE_GAP);
    egui::Frame::new()
        .stroke(egui::Stroke::new(1.0, theme.border))
        .corner_radius(egui::CornerRadius::same(6))
        .inner_margin(egui::Margin::same(8))
        .show(ui, |ui| {
            ui.set_min_width(ui.available_width());
            form::centred_row_wrapped(ui, |ui| {
                let running = match outcome.as_ref().map(|o| &o.state) {
                    Some(State::Running { job, stops, .. }) => Some((job, *stops)),
                    _ => None,
                };
                match running {
                    Some((job, true)) => {
                        if form::button(ui, theme, ph::STOP, &s.t("runbook-stop")).clicked() {
                            job.cancel_token().cancel();
                        }
                    }
                    _ => {
                        let can = on.is_ok() && !busy;
                        let r = ui.add_enabled(can, |ui: &mut egui::Ui| {
                            form::button(ui, theme, ph::PLAY, &s.t("runbook-run"))
                        });
                        run = r.tip(s.t("runbook-run-tip")).clicked();
                    }
                }
                match &on {
                    Ok(Some(c)) => {
                        form::Mark::conn(hs_ui::icons::profile_conn_icon(c), theme).show(ui);
                        ui.label(egui::RichText::new(&c.name).strong());
                    }
                    Ok(None) => {
                        let envs = s.environments.read();
                        let (mark, name) = match envs.active_env() {
                            Some(e) => (hs_ui::envmark::env_mark(e, theme), e.name.clone()),
                            None => ((ph::GLOBE, theme.text_muted), s.t("env-none")),
                        };
                        form::Mark::glyph(mark.0, Some(mark.1)).show(ui);
                        ui.label(egui::RichText::new(name).strong());
                    }
                    Err(why) => {
                        ui.colored_label(theme.error, why);
                    }
                }
                ui.colored_label(theme.text_muted, &step.lang);
            });
            ui.add_space(form::PANE_GAP);
            markdown::render_doc(ui, code, style);
            if let Some(o) = outcome {
                result(ui, theme, s, o);
            }
        });
    ui.add_space(form::PANE_GAP);
    run
}

fn result(ui: &mut egui::Ui, theme: &Theme, s: &Services, o: &mut Outcome) {
    let (icon, colour, said) = match &o.state {
        State::Running { .. } => {
            // The seconds go up while it runs.
            ui.ctx().request_repaint_after(Duration::from_secs(1));
            let n = o.began.elapsed().as_secs().to_string();
            let text = s.i18n.t_args("runbook-running", &[("n", &n)]);
            (ph::HOURGLASS, theme.text_muted, text)
        }
        State::Done(Err(e)) => (ph::X_CIRCLE, theme.error, e.clone()),
        State::Done(Ok(a)) if a.failed => (ph::X_CIRCLE, theme.error, a.summary.clone()),
        State::Done(Ok(a)) => (ph::CHECK_CIRCLE, theme.success, a.summary.clone()),
    };
    form::centred_row_wrapped(ui, |ui| {
        ui.colored_label(colour, format!("{icon} {said}"));
        let mut when = o.at.clone();
        if !o.took.is_zero() {
            when.push_str(&format!(" · {} ms", o.took.as_millis()));
        }
        ui.colored_label(theme.text_muted, when);
        if let State::Done(Ok(a)) = &o.state
            && !(a.text.is_empty() && a.rows.is_empty())
            && form::button(ui, theme, ph::COPY, &s.t("runbook-copy")).clicked()
        {
            ui.ctx().copy_text(copied(a));
        }
    });
    let State::Done(Ok(a)) = &o.state else {
        return;
    };
    if !a.columns.is_empty() {
        ui.add_space(form::PANE_GAP);
        let columns: Vec<ColumnSpec> = a
            .columns
            .iter()
            .map(|c| ColumnSpec::new(c.clone(), 140.0))
            .collect();
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &a.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &s.t("compare-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&s.t("runbook-no-rows")),
        };
        let rows = a.rows.len().clamp(1, 12) as f32;
        let high = hs_ui::table::header_height() + rows * (hs_ui::table::row_height() + 3.0) + 16.0;
        ui.allocate_ui(
            egui::vec2(ui.available_width(), high.min(RESULT_MAX)),
            |ui| {
                ui.set_min_height(high.min(RESULT_MAX));
                table.show(ui, &mut o.table);
            },
        );
    }
    if !a.text.trim().is_empty() {
        ui.add_space(form::PANE_GAP);
        let row = ui.text_style_height(&egui::TextStyle::Monospace);
        let high = a.text.lines().take(20).count() as f32 * row + 8.0;
        form::scroll_well(
            ui,
            theme,
            "runbook-text",
            Some(high.min(RESULT_MAX)),
            |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&a.text).monospace()).wrap());
            },
        );
    }
    if a.cut {
        ui.add_space(form::PANE_GAP);
        ui.colored_label(theme.text_muted, s.t("runbook-cut"));
    }
}

/// A result as text: the rows with tabs between their cells.
fn copied(a: &Answer) -> String {
    let mut out = String::new();
    for line in std::iter::once(&a.columns).chain(&a.rows) {
        if !line.is_empty() {
            out.push_str(&line.join("\t"));
            out.push('\n');
        }
    }
    out.push_str(&a.text);
    out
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

    fn until(h: &mut Harness<'_>, text: &str) {
        for _ in 0..500 {
            h.step();
            if h.query_all_by_label_contains(text).next().is_some() {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!("“{text}” never came");
    }

    /// A note is shown without anything running; Run on a read answers
    /// under it, Run on a write asks and Cancel sends nothing; and a
    /// variable that holds a fence makes no step.
    #[test]
    fn a_note_runs_only_what_is_pressed() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let block = "\n```sql run on=shop\ncreate table evil (id int)\n```\n";
        let e = Environment {
            id: "dev".into(),
            name: "Dev".into(),
            variables: [("notes".to_string(), block.to_string())].into(),
            ..Default::default()
        };
        s.environments.write().upsert(e).unwrap();
        s.environments.write().active = Some("dev".into());
        // An empty file is an empty database; a read does not make one.
        std::fs::write(tmp.path().join("shop.db"), "").unwrap();
        let c = ConnectionProfile {
            name: "shop".into(),
            kind: "db".into(),
            fields: format!(
                "db = {{ engine = 'sqlite', path = '{}' }}",
                tmp.path().join("shop.db").display()
            )
            .parse()
            .unwrap(),
            ..Default::default()
        };
        s.connections.write().upsert(c).unwrap();
        let read = "# Look\n\n{{notes}}\n\n```sql run on=shop\nselect 41 + 1 as answer\n```\n";
        let write = "```sql run on=shop\ncreate table t (id int)\n```\n";
        let theme = Theme::dark();
        let style = crate::tools::scratchpad::preview_style(&theme);
        let mut book = Runbook::default();
        let text = std::cell::RefCell::new(read.to_string());
        let mut h = Harness::builder()
            .with_size(egui::vec2(900.0, 700.0))
            .build_ui(|ui| {
                book.show(ui, &theme, s, &text.borrow(), &style);
            });
        h.run_steps(5);
        assert_eq!(h.query_all_by_label("Run").count(), 1, "one step");
        assert!(s.jobs.snapshot().is_empty(), "nothing ran by itself");
        h.get_by_label("Run").click();
        until(&mut h, "Rows: 1");
        assert!(h.query_all_by_label("42").next().is_some());

        // The edited note: another step, without the old result.
        *text.borrow_mut() = write.into();
        h.run_steps(3);
        assert!(h.query_all_by_label_contains("Rows: 1").next().is_none());
        h.get_by_label("Run").click();
        until(&mut h, "This is what will be sent");
        h.get_by_label("Cancel").click();
        h.run_steps(5);
        assert_eq!(
            s.jobs.snapshot().len(),
            1,
            "a cancelled question sends nothing"
        );
        assert!(s.audit.read().unwrap().0.is_empty());
    }
}
