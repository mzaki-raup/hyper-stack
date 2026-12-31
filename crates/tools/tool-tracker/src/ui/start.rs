//! Start work on an item (docs/tools/tracker.md, FEAT-0256): a branch named
//! after it in one of the user's repositories, its status moved, and the
//! project opened - in that order, so nothing is moved for a branch that
//! was not made.

use std::path::PathBuf;

use hs_core::branches::{Started, name_for};

use super::*;
use crate::driver::Transition;

/// What the form holds.
#[derive(Debug, Clone, Default)]
pub(super) struct StartDraft {
    key: String,
    branch: String,
    /// The status to move to, by its transition's id. `None` leaves it.
    to: Option<String>,
    /// The transition was picked, or suggested once: not suggested again.
    to_set: bool,
    open: bool,
    busy: bool,
}

/// What is left to do once the branch is there.
#[derive(Debug, Clone)]
pub(super) struct Rest {
    key: String,
    branch: String,
    root: PathBuf,
    to: Option<Transition>,
    open: bool,
}

pub(super) type Done = (Rest, Result<Started, String>);

/// A branch on its way: drawn again until it is answered.
pub(super) type StartSlot = Arc<Mutex<Option<Done>>>;

/// The folders a branch can be started in, by name: the Editor's projects
/// and the Git activity's repositories, each once.
fn places(s: &Services) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    let projects = s.projects.read();
    let repos = s.git_repos.read();
    let all = (projects.all().iter().map(|p| (&p.name, &p.root)))
        .chain(repos.all().iter().map(|r| (&r.name, &r.path)));
    for (name, root) in all {
        if !out.iter().any(|(_, r)| r == root) {
            out.push((name.clone(), root.clone()));
        }
    }
    out.sort_by_key(|(name, _)| name.to_lowercase());
    out
}

/// The transition that says work has begun, where the tracker has one.
fn begun(list: &[Transition]) -> Option<&Transition> {
    list.iter().find(|t| {
        let n = t.name.to_lowercase();
        n.contains("progress") || n.contains("doing")
    })
}

impl TrackerTool {
    pub(super) fn open_start(&mut self, cx: &mut ToolContext) {
        if self.is_pages() {
            return;
        }
        let Some(d) = self.detail() else {
            cx.toast(ToastLevel::Info, cx.services.t("tracker-select-first"));
            return;
        };
        self.start = StartDraft {
            branch: name_for(&d.item.key, &d.item.summary),
            key: d.item.key.clone(),
            open: true,
            ..Default::default()
        };
        self.pane = Pane::Start;
        if self.shared.lock().caps.transition && !self.read_only() {
            self.send(Cmd::Transitions(d.item.key));
        }
    }

    pub(super) fn start_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let key = self.start.key.clone();
        ui.strong(s.i18n.t_args("tracker-start-title", &[("key", &key)]));
        ui.add_space(4.0);
        form::hint(ui, theme, &s.t("tracker-start-about"));
        ui.add_space(form::ROW_GAP);
        let places = places(s);
        // The one used last in this tab, while it is still saved.
        if !(places.iter()).any(|(_, r)| Some(r) == self.state.work_root.as_ref()) {
            self.state.work_root = match places.as_slice() {
                [(_, only)] => Some(only.clone()),
                _ => None,
            };
        }
        let read_only = self.read_only();
        let (moves, list) = {
            let sh = self.shared.lock();
            let list = (sh.transitions.as_ref())
                .filter(|t| t.key == key)
                .map(|t| t.result.clone());
            (sh.caps.transition, list)
        };
        let (list, why) = match list {
            Some(Ok(l)) => (l, None),
            Some(Err(e)) => (Vec::new(), Some(hs_core::fmt::sentence(&e))),
            None => (Vec::new(), None),
        };
        if !self.start.to_set && !list.is_empty() {
            self.start.to_set = true;
            self.start.to = begun(&list).map(|t| t.id.clone());
        }
        let folder = |i: usize| form::Mark::glyph(ph::FOLDER, Some(hs_ui::palette8::by_index(i)));
        form::field_grid(ui, "tracker-start", |ui| {
            form::label(ui, &s.t("tracker-start-branch"));
            form::text_field(ui, &mut self.start.branch, "42-fix-the-login");
            ui.end_row();

            form::label(ui, &s.t("tracker-start-place"));
            let at = (places.iter()).position(|(_, r)| Some(r) == self.state.work_root.as_ref());
            let shown = at.map_or_else(|| s.t("tracker-start-choose"), |i| places[i].0.clone());
            let combo = form::growing_combo(ui, egui::Id::new("tracker-start-place"))
                .width(form::FIELD_MIN_WIDTH);
            form::mark_combo(ui, combo, folder(at.unwrap_or(0)), shown, |ui| {
                for (i, (name, root)) in places.iter().enumerate() {
                    let value = Some(root.clone());
                    form::mark_selectable_value(
                        ui,
                        &mut self.state.work_root,
                        value,
                        folder(i),
                        name,
                    )
                    .tip(root.display().to_string());
                }
            });
            ui.end_row();

            if moves {
                form::label(ui, &s.t("tracker-status-move-to"));
                let stay = s.t("tracker-start-stay");
                let shown = (list.iter())
                    .find(|t| Some(&t.id) == self.start.to.as_ref())
                    .map_or_else(|| stay.clone(), |t| t.name.clone());
                ui.add_enabled_ui(!read_only && !list.is_empty(), |ui| {
                    form::growing_combo(ui, egui::Id::new("tracker-start-status"))
                        .width(form::FIELD_MIN_WIDTH)
                        .selected_text(shown)
                        .show_ui(ui, |ui| {
                            let to = &mut self.start.to;
                            form::selectable_value(ui, to, None, stay);
                            for t in &list {
                                form::selectable_value(ui, to, Some(t.id.clone()), &t.name);
                            }
                        });
                });
                ui.end_row();
                let why = read_only.then(|| self.refusal(s)).or(why);
                if let Some(why) = why {
                    form::row_hint(ui, theme, &why);
                }
            }

            form::label(ui, &s.t("tracker-start-open"));
            ui.checkbox(&mut self.start.open, s.t("tracker-start-open-editor"));
            ui.end_row();
        });
        if places.is_empty() {
            ui.add_space(form::ROW_GAP);
            form::note(ui, theme, ph::INFO, &s.t("tracker-start-no-place"));
        }
        ui.add_space(form::PANE_GAP);
        let can = !self.start.busy
            && !self.start.branch.trim().is_empty()
            && self.state.work_root.is_some();
        let (mut go, mut back) = (false, false);
        form::centred_row_wrapped(ui, |ui| {
            let label = format!("{} {}", ph::PLAY, s.t("tracker-start"));
            go = ui
                .add_enabled(can, |ui: &mut egui::Ui| {
                    form::primary_button(ui, theme, &label)
                })
                .clicked();
            back = form::button(ui, theme, ph::X, &s.t("cancel")).clicked();
            if self.start.busy {
                ui.spinner();
            }
        });
        if back {
            self.pane = Pane::View;
        }
        if go {
            let to = (list.into_iter()).find(|t| Some(&t.id) == self.start.to.as_ref());
            self.begin(to, ui.ctx(), cx);
        }
    }

    /// Make the branch on a worker; [`Self::started`] does the rest.
    fn begin(&mut self, to: Option<Transition>, ctx: &egui::Context, cx: &mut ToolContext) {
        let s = cx.services;
        let (Some(git), Some(root)) = (s.branches.get(), self.state.work_root.clone()) else {
            return;
        };
        let rest = Rest {
            key: self.start.key.clone(),
            branch: self.start.branch.trim().to_string(),
            root,
            to,
            open: self.start.open,
        };
        self.start.busy = true;
        let (slot, ctx) = (self.start_slot.clone(), ctx.clone());
        let audit = s.audit_scope("git", "");
        s.runtime.handle().spawn_blocking(move || {
            let r = git.start(&rest.root, &rest.branch);
            let target = rest.root.display().to_string();
            let r = audit.through("start branch", &target, &rest.branch, r);
            *slot.lock() = Some((rest, r));
            ctx.request_repaint();
        });
    }

    /// Take the branch's answer, if it is there, and do what is left.
    pub(super) fn poll_start(&mut self, cx: &mut ToolContext) {
        let done = self.start_slot.lock().take();
        if let Some((rest, r)) = done {
            self.started(rest, r, cx);
        }
    }

    fn started(&mut self, rest: Rest, r: Result<Started, String>, cx: &mut ToolContext) {
        let s = cx.services;
        self.start.busy = false;
        let how = match r {
            Ok(how) => how,
            // The form stays, to be put right: nothing else was done.
            Err(e) => return cx.toast(ToastLevel::Error, hs_core::fmt::sentence(&e)),
        };
        let key = match how {
            Started::Created => "tracker-start-created",
            Started::Switched => "tracker-start-switched",
        };
        cx.toast(
            ToastLevel::Success,
            s.i18n.t_args(key, &[("branch", &rest.branch)]),
        );
        if self.pane == Pane::Start && self.start.key == rest.key {
            self.pane = Pane::View;
        }
        // Asked again here: the environment may have become protected
        // while git ran.
        if let Some(to) = rest.to
            && self.guard(cx, "change status", &rest.key)
        {
            self.send(Cmd::Transition(rest.key, to));
        }
        if rest.open {
            let uri = rest.root.to_string_lossy().into_owned();
            cx.open("editor", Some(OpenRequest::File { uri, line: None }));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, name: &str) -> Transition {
        Transition {
            id: id.into(),
            name: name.into(),
        }
    }

    #[test]
    fn work_that_began_is_suggested_and_nothing_else() {
        let jira = [t("1", "To Do"), t("2", "In Progress"), t("3", "Done")];
        assert_eq!(begun(&jira).map(|t| t.id.as_str()), Some("2"));
        assert_eq!(begun(&[t("closed", "Closed")]), None);
    }
}
