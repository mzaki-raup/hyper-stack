//! The editor's Tests panel and the marks beside the tests of a file
//! (docs/tools/editor.md §18.10, FEAT-0254). What runs is in `testrun`.

use std::collections::HashSet;
use std::sync::Arc;

use hs_core::jobs::JobHandle;
use hs_editor::TestMark;
use hs_editor::view::RunMark;
use hs_ui::form;
use parking_lot::Mutex;

use super::*;
use crate::testrun::{self, Case, Failure, Plan, Run, RustPlace, Status};

/// The run the panel shows, the last one.
struct Current {
    plan: Plan,
    /// The file its tests are in.
    file: PathBuf,
    state: Arc<Mutex<Run>>,
    job: JobHandle,
    /// The state as it was last laid out.
    seen: Seen,
    /// The case whose output is showing; `None` is all of the output.
    selected: Option<usize>,
    folded: HashSet<String>,
}

#[derive(Default)]
struct Seen {
    version: u64,
    /// The cases by group, a group's failed ones first.
    groups: Vec<(String, Vec<usize>)>,
    cases: Vec<Case>,
    done: Option<Result<(), Failure>>,
    took: Duration,
}

/// What the marks of a file were made from: the tests found in it, and the
/// run they were compared with.
struct Marked {
    file: PathBuf,
    found: Arc<Vec<TestMark>>,
    run: Option<Arc<Mutex<Run>>>,
    version: u64,
    marks: Vec<(usize, RunMark)>,
}

#[derive(Default)]
pub(crate) struct Tests {
    pub open: bool,
    current: Option<Current>,
    /// What waits for the unsaved files to be saved, or not.
    pub waiting: Option<Wanted>,
    /// The place of the Rust file in front, read once.
    place: Option<(PathBuf, Option<RustPlace>)>,
    /// The marks of the file in front.
    marked: Option<Marked>,
}

/// What was asked to run.
#[derive(Debug, Clone)]
pub(crate) enum Wanted {
    /// A test or a group of the file.
    Mark(PathBuf, TestMark),
    File(PathBuf),
    /// The last run.
    Again,
}

impl Drop for Tests {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Tests {
    fn stop(&self) {
        if let Some(c) = &self.current {
            c.job.cancel_token().cancel();
        }
    }

    pub fn rust_place(&mut self, file: &Path) -> Option<RustPlace> {
        if self.place.as_ref().is_none_or(|(p, _)| p != file) {
            self.place = Some((file.to_path_buf(), testrun::rust_place(file)));
        }
        self.place.as_ref()?.1.clone()
    }

    fn start(&mut self, plan: Plan, file: PathBuf, s: &Services) {
        self.stop();
        self.open = true;
        let state = Arc::new(Mutex::new(Run::default()));
        let title = s.i18n.t_args("editor-tests-job", &[("name", &plan.title)]);
        let job = {
            let (plan, state, runtime) = (plan.clone(), state.clone(), s.runtime.clone());
            s.jobs.spawn(title, "editor", move |job| async move {
                let waker = runtime.waker();
                let work = {
                    let state = state.clone();
                    runtime.spawn_blocking(move || {
                        testrun::run(
                            &plan,
                            &state,
                            || job.is_cancelled(),
                            || waker.request_repaint(),
                        );
                    })
                };
                work.await.map_err(|e| e.to_string())?;
                let st = state.lock();
                match st
                    .cases
                    .iter()
                    .filter(|c| c.status == Status::Failed)
                    .count()
                {
                    0 if matches!(st.done, Some(Ok(()))) => Ok(()),
                    n => Err(format!("{n} failed")),
                }
            })
        };
        self.current = Some(Current {
            plan,
            file,
            state,
            job,
            seen: Seen::default(),
            selected: None,
            folded: HashSet::new(),
        });
    }

    fn running(&self) -> bool {
        self.current.as_ref().is_some_and(|c| c.seen.done.is_none())
    }

    /// Take over what has changed in the run since the last frame.
    pub fn poll(&mut self) {
        let Some(c) = &mut self.current else {
            return;
        };
        let st = c.state.lock();
        if st.version == c.seen.version {
            return;
        }
        let ended = st.done.is_some() && c.seen.done.is_none();
        let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
        for (i, case) in st.cases.iter().enumerate() {
            match groups.iter_mut().find(|(g, _)| *g == case.group) {
                Some((_, list)) => list.push(i),
                None => groups.push((case.group.clone(), vec![i])),
            }
        }
        for (_, list) in &mut groups {
            list.sort_by_key(|&i| st.cases[i].status != Status::Failed);
        }
        c.seen = Seen {
            version: st.version,
            groups,
            cases: st.cases.clone(),
            done: st.done.clone(),
            took: st.took,
        };
        drop(st);
        if ended {
            // The first that failed is what one looks for.
            let cases = &c.seen.cases;
            c.selected = cases
                .iter()
                .position(|c| c.status == Status::Failed)
                .or((cases.len() == 1).then_some(0));
        }
    }

    /// The marks beside the tests of `file`, as the last run left them.
    pub fn marks(&mut self, file: &Path, found: &Arc<Vec<TestMark>>) -> Vec<(usize, RunMark)> {
        let version = self.current.as_ref().map_or(0, |c| c.seen.version);
        let run = self.current.as_ref().map(|c| c.state.clone());
        if let Some(m) = &self.marked
            && m.file == file
            && Arc::ptr_eq(&m.found, found)
            && m.run.as_ref().map(Arc::as_ptr) == run.as_ref().map(Arc::as_ptr)
            && m.version == version
        {
            return m.marks.clone();
        }
        let module = self.rust_place(file).map(|p| p.module).unwrap_or_default();
        let marks: Vec<(usize, RunMark)> = found
            .iter()
            .map(|m| (m.line, self.mark(file, &module, m)))
            .collect();
        self.marked = Some(Marked {
            file: file.to_path_buf(),
            found: found.clone(),
            run,
            version,
            marks: marks.clone(),
        });
        marks
    }

    fn mark(&self, file: &Path, module: &str, m: &TestMark) -> RunMark {
        let Some(c) = self.current.as_ref().filter(|c| c.file == file) else {
            return RunMark::Ready;
        };
        if m.group {
            return RunMark::Ready;
        }
        let mut mark = RunMark::Ready;
        for case in c.seen.cases.iter().filter(|c| c.is_mark(module, &m.name)) {
            match case.status {
                Status::Failed => return RunMark::Failed,
                Status::Passed => mark = RunMark::Passed,
                Status::Skipped => {}
            }
        }
        mark
    }

    /// The panel. A failure that was clicked: its file and 1-based line.
    pub fn panel_ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
    ) -> Option<(PathBuf, u32)> {
        let mut again = false;
        let mut stop = false;
        let mut close = false;
        let running = self.running();
        // A panel takes the height of what is in it: without this, "no test
        // has run yet" would leave one line for the first result.
        ui.set_min_height(ui.available_height());
        ui.add_space(4.0);
        form::centred_row_wrapped(ui, |ui| {
            ui.label(egui::RichText::new(s.t("editor-tests")).strong());
            if let Some(c) = &self.current {
                self::counts(ui, s, theme, &c.seen);
            }
            let button = |ui: &mut egui::Ui, on: bool, glyph: &str, key: &str| {
                let label = s.t(key);
                ui.add_enabled(on, |ui: &mut egui::Ui| {
                    form::button(ui, theme, glyph, &label)
                })
                .clicked()
            };
            again = button(
                ui,
                self.current.is_some() && !running,
                ph::ARROW_CLOCKWISE,
                "editor-tests-again",
            );
            stop = button(ui, running, ph::STOP, "editor-tests-stop");
            close = button(ui, true, ph::X, "close");
        });
        ui.add_space(4.0);
        ui.separator();
        if again {
            self.waiting = Some(Wanted::Again);
        }
        if stop {
            self.stop();
        }
        if close {
            self.open = false;
        }
        let Some(c) = &mut self.current else {
            form::note(ui, theme, ph::INFO, &s.t("editor-tests-empty"));
            return None;
        };
        let what = match &c.seen.done {
            Some(Err(Failure::NotFound(program))) => Some(
                s.i18n
                    .t_args("editor-tests-not-found", &[("program", program)]),
            ),
            Some(Err(Failure::Broken(e))) => {
                Some(s.i18n.t_args("editor-tests-broken", &[("error", e)]))
            }
            Some(Err(Failure::NoTests)) => Some(s.t("editor-tests-none")),
            Some(Err(Failure::Stopped)) => Some(s.t("editor-tests-stopped")),
            Some(Ok(())) | None => None,
        };
        if let Some(text) = what {
            form::note(ui, theme, ph::WARNING_CIRCLE, &text);
            ui.add_space(form::PANE_GAP);
        }
        let mut picked = None;
        if !c.seen.cases.is_empty() {
            egui::Panel::left(egui::Id::new("editor-tests-list"))
                .default_size(340.0)
                .size_range(180.0..=(ui.available_width() * 0.6).max(180.0))
                .resizable(true)
                .show(ui, |ui| picked = list(ui, s, theme, c));
        }
        output(ui, theme, c);
        let case = &c.seen.cases[picked?];
        let (named, line) = case.at.as_ref()?;
        Some((testrun::place(&c.plan, &c.file, named)?, *line))
    }
}

fn count(seen: &Seen, status: Status) -> usize {
    seen.cases.iter().filter(|c| c.status == status).count()
}

fn look(theme: &Theme, status: Status) -> (&'static str, egui::Color32) {
    match status {
        Status::Passed => (ph::CHECK_CIRCLE, theme.success),
        Status::Failed => (ph::X_CIRCLE, theme.error),
        Status::Skipped => (ph::MINUS_CIRCLE, theme.text_muted),
    }
}

fn counts(ui: &mut egui::Ui, s: &Services, theme: &Theme, seen: &Seen) {
    if seen.done.is_none() {
        ui.spinner();
        ui.label(s.t("editor-tests-running"));
        return;
    }
    for (status, key) in [
        (Status::Passed, "editor-tests-passed"),
        (Status::Failed, "editor-tests-failed"),
        (Status::Skipped, "editor-tests-skipped"),
    ] {
        let n = count(seen, status);
        if n > 0 {
            let (glyph, colour) = look(theme, status);
            let text = s.i18n.t_args(key, &[("count", &n.to_string())]);
            ui.colored_label(colour, format!("{glyph} {text}"));
        }
    }
    ui.colored_label(theme.text_muted, time(seen.took.as_secs_f64()));
}

fn time(secs: f64) -> String {
    if secs < 1.0 {
        format!("{:.0} ms", secs * 1000.0)
    } else {
        format!("{secs:.1} s")
    }
}

/// The groups and their tests, one line each; the case that was clicked.
fn list(ui: &mut egui::Ui, s: &Services, theme: &Theme, c: &mut Current) -> Option<usize> {
    enum Row {
        All,
        Group(usize),
        Case(usize),
    }
    let mut rows = vec![Row::All];
    for (g, (name, cases)) in c.seen.groups.iter().enumerate() {
        rows.push(Row::Group(g));
        if !c.folded.contains(name) {
            rows.extend(cases.iter().map(|&i| Row::Case(i)));
        }
    }
    let mut picked = None;
    let height = form::field_height(ui);
    egui::ScrollArea::vertical()
        .id_salt("editor-tests-rows")
        .auto_shrink([false, false])
        .show_rows(ui, height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let size = egui::vec2(ui.available_width(), height);
                let mut line = |on: bool, indent: f32, glyph: &str, colour, text: &str| {
                    let mut job = egui::text::LayoutJob::default();
                    let font = egui::TextStyle::Button.resolve(ui.style());
                    let mut add = |t: &str, space: f32, colour| {
                        job.append(t, space, egui::TextFormat::simple(font.clone(), colour));
                    };
                    add(glyph, indent, colour);
                    add(text, 6.0, theme.text);
                    let b = egui::Button::selectable(on, job).truncate().min_size(size);
                    form::add_selectable(ui, b).clicked()
                };
                match row {
                    Row::All => {
                        let on = c.selected.is_none();
                        let text = s.t("editor-tests-all-output");
                        if line(on, 0.0, ph::TERMINAL_WINDOW, theme.accent, &text) {
                            c.selected = None;
                        }
                    }
                    Row::Group(g) => {
                        let (name, cases) = &c.seen.groups[*g];
                        let shut = c.folded.contains(name);
                        let status = |s| cases.iter().any(|&i| c.seen.cases[i].status == s);
                        let status = [Status::Failed, Status::Passed]
                            .into_iter()
                            .find(|s| status(*s))
                            .unwrap_or(Status::Skipped);
                        let colour = look(theme, status).1;
                        let caret = if shut {
                            ph::CARET_RIGHT
                        } else {
                            ph::CARET_DOWN
                        };
                        let shown = if name.is_empty() { &c.plan.title } else { name };
                        let text = format!("{shown}  ({})", cases.len());
                        if line(false, 0.0, caret, colour, &text) {
                            if shut {
                                c.folded.remove(name);
                            } else {
                                c.folded.insert(name.clone());
                            }
                        }
                    }
                    Row::Case(i) => {
                        let case = &c.seen.cases[*i];
                        let (glyph, colour) = look(theme, case.status);
                        let text = match case.secs {
                            Some(t) => format!("{}  {}", case.name, time(t)),
                            None => case.name.clone(),
                        };
                        if line(c.selected == Some(*i), 18.0, glyph, colour, &text) {
                            c.selected = Some(*i);
                            picked = Some(*i);
                        }
                    }
                }
            }
        });
    picked
}

/// What the selected test wrote, or all of the run's output.
fn output(ui: &mut egui::Ui, theme: &Theme, c: &Current) {
    let case = c.selected.and_then(|i| c.seen.cases.get(i));
    let command = format!("> {}", c.plan.command());
    let state = c.state.lock();
    let own: Option<Vec<&str>> = case
        .filter(|c| !c.output.is_empty())
        .map(|c| c.output.lines().collect());
    let count = own.as_ref().map_or(state.lines.len() + 1, Vec::len);
    let line_at = |i: usize| match (&own, i) {
        (Some(own), i) => own[i],
        (None, 0) => &command,
        (None, i) => &state.lines[i - 1],
    };
    let font = egui::TextStyle::Monospace.resolve(ui.style());
    let height = ui.text_style_height(&egui::TextStyle::Monospace);
    egui::ScrollArea::both()
        .id_salt(("editor-tests-output", c.selected))
        .auto_shrink([false, false])
        .stick_to_bottom(case.is_none())
        .show_rows(ui, height, count, |ui, range| {
            for line in range.map(line_at) {
                let span = hs_core::loglevel::level_span(line);
                let job =
                    hs_ui::loglevel::line_job(theme, line, span.as_ref(), font.clone(), theme.text);
                ui.add(egui::Label::new(job).extend());
            }
        });
}

impl EditorTool {
    /// The test or group the cursor is in: the last one that begins at or
    /// before its line.
    pub(crate) fn test_at_cursor(&mut self) -> Option<Wanted> {
        let d = self.doc_mut();
        let path = d.path.clone()?;
        let line = d.buf.char_to_line_col(d.cursors.primary().head).0;
        let found = d.view.tests(&d.buf);
        let at = found
            .iter()
            .rev()
            .find(|m| m.line <= line)
            .or_else(|| found.first())?;
        Some(Wanted::Mark(path, at.clone()))
    }

    /// Run it once the unsaved files are saved, or the user says to run
    /// without them.
    pub(crate) fn want_tests(&mut self, wanted: Option<Wanted>, cx: &mut ToolContext) {
        let Some(wanted) = wanted else {
            cx.toast(ToastLevel::Info, cx.services.t("editor-tests-none-here"));
            return;
        };
        self.tests.waiting = Some(wanted);
        if self.dirty_names(cx.services).is_empty() {
            self.tests_now(cx);
        } else {
            self.confirm_unsaved = Some(UnsavedFor::Tests);
        }
    }

    pub(crate) fn tests_now(&mut self, cx: &mut ToolContext) {
        let s = cx.services;
        let (plan, file) = match self.tests.waiting.take() {
            None => return,
            Some(Wanted::Again) => match &self.tests.current {
                Some(c) => (Some(c.plan.clone()), c.file.clone()),
                None => return,
            },
            Some(Wanted::Mark(file, m)) => (self.test_plan(&file, Some(&m), s), file),
            Some(Wanted::File(file)) => (self.test_plan(&file, None, s), file),
        };
        match plan {
            Some(plan) => self.tests.start(plan, file, s),
            None => cx.toast(ToastLevel::Info, s.t("editor-tests-no-build")),
        }
    }

    fn test_plan(&mut self, file: &Path, mark: Option<&TestMark>, s: &Services) -> Option<Plan> {
        let entry = self
            .root()
            .and_then(|r| s.projects.read().by_root(r).map(|p| p.run.clone()))
            .unwrap_or_default();
        let mut plan = if file.extension().is_some_and(|e| e == "rs") {
            testrun::cargo_plan(&self.tests.rust_place(file)?, mark)
        } else {
            let (model, project) = match self.rb.sub_of(Some(file)) {
                Some(b) => (Arc::new(b.model.clone()), b.project.clone()),
                None => (self.tw.model()?.clone(), self.project()?),
            };
            let tool = project::tool(&project, &s.settings.read().editor);
            let class = match mark {
                Some(m) => m.name.clone(),
                // The file's own class, the first.
                None => {
                    let (pi, di) = self.find_doc(file)?;
                    let d = &mut self.projects[pi].docs[di];
                    let found = d.view.tests(&d.buf);
                    found.iter().find(|m| m.group)?.name.clone()
                }
            };
            testrun::java_plan(&model, file, &class, &tool, &entry.build_profiles)?
        };
        plan.env.extend(entry.environment());
        Some(plan)
    }

    /// Run what the cursor is in, the file's tests, or the last run again.
    pub(crate) fn test_command(&mut self, id: &str, cx: &mut ToolContext) {
        let wanted = match id {
            "editor.run_test" => self.test_at_cursor(),
            "editor.run_file_tests" => {
                let d = self.doc_mut();
                let any = !d.view.tests(&d.buf).is_empty();
                d.path.clone().filter(|_| any).map(Wanted::File)
            }
            _ => self.tests.current.is_some().then_some(Wanted::Again),
        };
        self.want_tests(wanted, cx);
    }
}
