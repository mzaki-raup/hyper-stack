//! The editor's second toolbar (FEAT-0186): the project's branch with
//! Update, Commit and Push, the run configuration with Run, Debug, Stop
//! and Build, and Search Everywhere - IntelliJ's main toolbar, under the
//! editor's own.
//!
//! The configurations come from [`crate::runconfigs`]: the file in
//! front, the ones the user saved (FEAT-0188) and the ones the build
//! files imply (FEAT-0187). The list is kept between frames and made
//! again only when something it is made from changes.

use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use hs_core::Services;
use hs_core::projects::{ConfigKind, RunConfig, SavedConfig};
use hs_core::tool::{Action, ToastLevel, ToolContext};
use hs_ui::egui;
use hs_ui::form::Mark;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt as _;

use crate::EditorTool;
use crate::runconfigs::{self, CURRENT_FILE, Config, Facts, Found, SubBuild};
use crate::toolwindows::Side;

/// The state of one editor tab's run toolbar.
#[derive(Default)]
pub(crate) struct RunBar {
    /// The project folder the rest belongs to.
    root: Option<PathBuf>,
    /// The id of the configuration Run starts; empty is the default.
    config: String,
    /// The list, and what it was made from.
    cache: Option<(u64, Arc<Vec<Config>>)>,
    /// What each module's files say about running it.
    pub facts: Vec<(PathBuf, Facts)>,
    /// The debug configurations the folder's own files imply (a Cargo
    /// package, a Go module), read with the modules off the UI thread.
    pub root_launches: Vec<hs_dap::adapters::LaunchConfig>,
    /// The debug configurations made from the build files, in the
    /// user's order: the Debug button lists them (FEAT-0197).
    pub(crate) launches: Vec<hs_dap::adapters::LaunchConfig>,
    /// Edit Debug Configurations, while it is open.
    pub(crate) debug_dialog: Option<crate::debugconfigs::Dialog>,
    /// The profiles the build's files name.
    pub found: Found,
    /// The Java builds in the folders below the project's (FEAT-0230).
    pub subs: Vec<SubBuild>,
    /// Bumped when the build's modules are read again.
    pub model_gen: u64,
    dialog: Option<Dialog>,
}

impl RunBar {
    /// The build below the project's folder that `path` is in.
    pub(crate) fn sub_of(&self, path: Option<&Path>) -> Option<&SubBuild> {
        let path = path?;
        self.subs.iter().find(|b| path.starts_with(&b.dir))
    }
}

/// Edit Configurations: the saved list as it is being changed.
struct Dialog {
    root: PathBuf,
    /// The project's own run settings: what Run and the configurations
    /// made from the build files run with.
    run: RunConfig,
    configs: Vec<SavedConfig>,
    /// The configurations the build files imply, as they were when the
    /// dialog opened: listed to be looked at, copied and chosen, not
    /// changed (CR-0118).
    generated: Vec<Config>,
    /// The row in front: 0 is the project's defaults, then the saved
    /// configurations in order, then the generated ones ([`row_at`]).
    at: usize,
    /// The profiles the profile fields offer.
    found: Found,
    /// The module folders the Folder field offers.
    folders: Vec<String>,
    /// The row Delete was clicked on, until it is confirmed.
    deleting: Option<usize>,
    /// The kinds of generated configuration whose rows are folded away,
    /// by [`kind_index`]; for as long as the dialog is open.
    collapsed: [bool; 3],
    /// A generated row was dragged: Save keeps the new order.
    reordered: bool,
}

/// The kinds in the order every list has them: Run, Build, Debug.
const KINDS: [ConfigKind; 3] = [ConfigKind::Run, ConfigKind::Build, ConfigKind::Debug];

fn kind_index(kind: ConfigKind) -> usize {
    KINDS.iter().position(|k| *k == kind).unwrap_or(0)
}

/// Move a row of one kind's group, which starts at `base` of the list
/// and is `len` long, from `from` to the boundary `to` of the group
/// (FEAT-0196): a generated configuration moves among its own kind only.
fn move_in_group<T>(list: &mut Vec<T>, base: usize, len: usize, from: usize, to: usize) {
    if base + len > list.len() {
        return;
    }
    let mut group: Vec<T> = list.drain(base..base + len).collect();
    hs_ui::reorder::move_item(&mut group, from, to);
    list.splice(base..base, group);
}

/// What a row of the dialog's list is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Row {
    Defaults,
    /// A saved configuration, by its place among them.
    Saved(usize),
    /// One the build files imply, by its place among those.
    Generated(usize),
}

/// The row `at` is, with `saved` saved configurations before the
/// generated ones.
fn row_at(at: usize, saved: usize) -> Row {
    match at {
        0 => Row::Defaults,
        n if n <= saved => Row::Saved(n - 1),
        n => Row::Generated(n - saved - 1),
    }
}

/// The height of the dialog's list and form; a longer form scrolls.
const FORM_HEIGHT: f32 = 490.0;

/// Wide enough for a profile field to show its hint whole (owner,
/// 2026-12-24).
const DIALOG_WIDTH: f32 = 960.0;
/// The dialog's list: a grip, a mark and "Build shop-parent" whole.
const LIST_WIDTH: f32 = 250.0;

/// Kept clear at the form's right for its scroll bar.
const SCROLL_ROOM: f32 = 14.0;

/// A comma-separated list of profiles, the known ones behind a caret.
fn profiles_field(
    ui: &mut egui::Ui,
    theme: &Theme,
    value: &mut String,
    options: &[String],
    hint: &str,
) {
    let width = ui
        .available_width()
        .clamp(hs_ui::form::FIELD_MIN_WIDTH, hs_ui::form::FIELD_MAX_WIDTH);
    hs_ui::form::multi_pick_field_width(ui, theme, value, options, hint, width);
}

fn mark(kind: ConfigKind, file: bool, theme: &Theme) -> Mark {
    if file {
        return Mark::glyph(ph::FILE_CODE, Some(theme.accent));
    }
    match kind {
        ConfigKind::Run => Mark::glyph(ph::PLAY, Some(theme.success)),
        ConfigKind::Build => Mark::glyph(ph::HAMMER, Some(theme.warning)),
        ConfigKind::Debug => Mark::glyph(ph::BUG, Some(theme.error)),
    }
}

/// What the dropdown calls a configuration: its own name when saved,
/// else what it does to which module.
fn label(s: &Services, c: &Config) -> String {
    if c.saved {
        return c.name.clone();
    }
    let key = match (c.id.as_str(), c.kind) {
        (CURRENT_FILE, _) => "editor-config-file",
        (_, ConfigKind::Run) => "editor-config-run",
        (_, ConfigKind::Build) => "editor-config-build",
        (_, ConfigKind::Debug) => "editor-config-debug",
    };
    s.i18n.t_args(key, &[("name", &c.name)])
}

/// The dropdown's rows: the ones listed in it directly, then the sub
/// menus, Run, Build, Debug. A Maven or Gradle build has a Run, a Build
/// and a Debug for every module, so what its build files imply goes
/// into a sub menu a kind (CR-0119, FEAT-0193); the file in front and the saved ones stay
/// in the list itself, and so does everything of another project.
fn menu_rows(list: &[Config], grouped: bool) -> (Vec<&Config>, Vec<(ConfigKind, Vec<&Config>)>) {
    let direct = |c: &&Config| !grouped || c.saved || c.id == CURRENT_FILE;
    let top = list.iter().filter(direct).collect();
    let groups = [ConfigKind::Run, ConfigKind::Build, ConfigKind::Debug]
        .into_iter()
        .map(|k| {
            let rows: Vec<&Config> = list.iter().filter(|c| !direct(c) && c.kind == k).collect();
            (k, rows)
        })
        .filter(|(_, rows)| !rows.is_empty())
        .collect();
    (top, groups)
}

impl EditorTool {
    /// Everything Run can start for the project in front: the file in
    /// front when it runs on its own, the saved configurations, then the
    /// ones the build files imply.
    pub(crate) fn configs(&mut self, s: &Services) -> Arc<Vec<Config>> {
        let root = self.projects[self.active].root.clone();
        let entry = root
            .as_ref()
            .and_then(|r| s.projects.read().by_root(r).cloned());
        if root != self.rb.root {
            self.rb.root = root.clone();
            self.rb.cache = None;
            self.rb.config = entry.as_ref().map(|e| e.config.clone()).unwrap_or_default();
        }
        let project = self.projects[self.active].detected();
        let file = self.doc().path.clone();
        let key = {
            let st = s.settings.read();
            let mut h = std::collections::hash_map::DefaultHasher::new();
            root.hash(&mut h);
            file.hash(&mut h);
            self.rb.model_gen.hash(&mut h);
            self.rb.root_launches.len().hash(&mut h);
            entry
                .as_ref()
                .map(|e| (&e.run, &e.configs, &e.config_order, &e.debug_order))
                .hash(&mut h);
            project
                .as_ref()
                .map(|p| (p.kind as u8, p.spring_boot, p.web, &p.wrapper))
                .hash(&mut h);
            st.editor.maven_command.hash(&mut h);
            st.editor.gradle_command.hash(&mut h);
            st.editor.prefer_wrapper.hash(&mut h);
            h.finish()
        };
        if let Some((k, list)) = &self.rb.cache
            && *k == key
        {
            return list.clone();
        }
        let st = s.settings.read();
        let mut out = Vec::new();
        let mut launches = Vec::new();
        // The project the file is of: the build below that holds it, else
        // the folder itself.
        let (own_root, own_project) = match self.rb.sub_of(file.as_deref()) {
            Some(b) => (Some(b.dir.as_path()), Some(&b.project)),
            None => (root.as_deref(), project.as_ref()),
        };
        if let Some(path) = &file
            && let Some((cwd, command)) =
                crate::run_plan_with(path, own_root, own_project, &st.editor)
            // A file the project owns runs as the project, below.
            && !(own_project.is_some() && own_root == Some(cwd.as_path()))
        {
            out.push(Config {
                id: CURRENT_FILE.into(),
                name: path
                    .file_name()
                    .map(|n| n.to_string_lossy().to_string())
                    .unwrap_or_default(),
                kind: ConfigKind::Run,
                cwd,
                command,
                env: Vec::new(),
                web: false,
                saved: false,
            });
        }
        if let Some(r) = &root {
            if let Some(e) = &entry {
                out.extend(e.configs.iter().map(|c| {
                    let sub = self.rb.sub_of(Some(&r.join(c.folder.trim())));
                    let of = sub.map(|b| &b.project).or(project.as_ref());
                    runconfigs::from_saved(r, of, c)
                }));
            }
            let order = entry
                .as_ref()
                .map(|e| e.config_order.clone())
                .unwrap_or_default();
            let debug_order = entry
                .as_ref()
                .map(|e| e.debug_order.clone())
                .unwrap_or_default();
            let first_generated = out.len();
            let run = entry.map(|e| e.run).unwrap_or_default();
            if let Some(p) = &project {
                let model = self
                    .tw
                    .model()
                    .filter(|m| m.root.dir == *r)
                    .map(|m| m.as_ref());
                out.extend(runconfigs::generated(
                    r,
                    p,
                    model,
                    &self.rb.facts,
                    &st.editor,
                    &run,
                ));
            }
            let several = self.rb.subs.len() > 1;
            for b in &self.rb.subs {
                out.extend(runconfigs::generated_sub(r, b, several, &st.editor, &run));
            }
            // A folder that is no project still debugs the file in front.
            let model = self
                .tw
                .model()
                .filter(|m| m.root.dir == *r)
                .map(|m| m.as_ref());
            // Listed by the Debug button, not here (FEAT-0197).
            launches.extend(
                runconfigs::generated_debug(
                    r,
                    project.as_ref(),
                    model,
                    &self.rb.facts,
                    &self.rb.root_launches,
                    file.as_deref(),
                )
                .into_iter()
                .map(|(_, launch)| launch),
            );
            for b in &self.rb.subs {
                launches.extend(runconfigs::generated_sub_debug(r, b, several));
            }
            // The order the user dragged them into (FEAT-0196).
            runconfigs::in_order(&mut out[first_generated..], &order);
            crate::debugconfigs::in_order(&mut launches, &debug_order);
        }
        self.rb.launches = launches;
        let list = Arc::new(out);
        self.rb.cache = Some((key, list.clone()));
        list
    }

    /// The configuration Run starts: the chosen one, else the file in
    /// front, else the first the build files imply.
    pub(crate) fn selected_config(&mut self, s: &Services) -> Option<Config> {
        let list = self.configs(s);
        list.iter()
            .find(|c| c.id == self.rb.config)
            .or_else(|| list.iter().find(|c| !c.saved))
            .or_else(|| list.first())
            .cloned()
    }

    /// Choose the configuration Run starts, and remember it with the
    /// project when the project is a saved one.
    fn pick_config(&mut self, cx: &mut ToolContext, id: &str) {
        self.rb.config = id.to_string();
        let Some(root) = self.rb.root.clone() else {
            return;
        };
        let entry = cx.services.projects.read().by_root(&root).cloned();
        if let Some(mut e) = entry
            && e.config != id
        {
            e.config = id.to_string();
            if let Err(err) = cx.services.projects.write().upsert(e) {
                cx.toast(ToastLevel::Error, err.to_string());
            }
        }
    }

    /// The second row of the editor's toolbar.
    pub(crate) fn run_bar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let root = self.projects[self.active].root.clone();
        if let Some(commit) = self.git.toolbar_ui(ui, s, &theme, root.as_deref()) {
            if commit && self.side() != Side::Commit {
                self.toggle_side(Side::Commit);
            } else if commit {
                self.tw.closed = false;
                self.show_column = true;
            }
            ui.separator();
        }
        let list = self.configs(s);
        let selected = self.selected_config(s);
        let mut pick: Option<String> = None;
        let mut edit = false;
        let grouped = !self.rb.subs.is_empty()
            || self.project().is_some_and(|p| {
                matches!(
                    p.kind,
                    crate::project::Kind::Maven | crate::project::Kind::Gradle
                )
            });
        if let Some(sel) = &selected {
            // A dropdown never moves to the next row of a wrapping
            // toolbar on its own; its caption does, and takes it along.
            hs_ui::toolbar::label(ui, s.t("editor-config-caption"));
            let combo = hs_ui::form::growing_combo(ui, self.id.with("run-config"))
                .width(230.0)
                .height(420.0);
            hs_ui::form::mark_combo(
                ui,
                combo,
                mark(sel.kind, sel.id == CURRENT_FILE, &theme),
                label(s, sel),
                |ui| {
                    ui.spacing_mut().item_spacing.y = hs_ui::form::MENU_ROW_GAP;
                    let (top, groups) = menu_rows(&list, grouped);
                    let mut row = |ui: &mut egui::Ui, c: &Config| {
                        let r = hs_ui::form::mark_selectable(
                            ui,
                            c.id == sel.id,
                            mark(c.kind, c.id == CURRENT_FILE, &theme),
                            label(s, c),
                        )
                        .tip(c.command.clone());
                        if r.clicked() {
                            pick = Some(c.id.clone());
                        }
                        r.clicked()
                    };
                    for c in top {
                        row(ui, c);
                    }
                    for (kind, rows) in groups {
                        let name = s.t(match kind {
                            ConfigKind::Run => "editor-config-group-run",
                            ConfigKind::Build => "editor-config-group-build",
                            ConfigKind::Debug => "editor-config-group-debug",
                        });
                        hs_ui::form::mark_menu_button(ui, mark(kind, false, &theme), name, |ui| {
                            ui.spacing_mut().item_spacing.y = hs_ui::form::MENU_ROW_GAP;
                            for c in rows {
                                if row(ui, c) {
                                    ui.close();
                                }
                            }
                        });
                    }
                    ui.separator();
                    if hs_ui::form::mark_selectable(
                        ui,
                        false,
                        Mark::glyph(ph::SLIDERS, Some(theme.secondary)),
                        s.t("editor-configs-edit"),
                    )
                    .clicked()
                    {
                        edit = true;
                    }
                },
            )
            .response
            .tip(sel.command.clone());
        }
        let run_tip = match &selected {
            Some(c) => s.i18n.t_args("editor-run-tip", &[("command", &c.command)]),
            None => s.t("editor-run-none"),
        };
        if ui
            .add_enabled(selected.is_some(), |ui: &mut egui::Ui| {
                hs_ui::toolbar::btn(ui, &theme, ph::PLAY, &s.t("editor-run"))
            })
            .tip(run_tip)
            .clicked()
        {
            self.run_current(cx);
        }
        let file = self.doc().path.clone();
        let in_session = self.debug.active();
        self.debug.toolbar(
            ui,
            s,
            &theme,
            root.as_deref(),
            file.as_deref(),
            &self.rb.launches,
        );
        // A debug session has a Stop of its own among its controls.
        if !in_session
            && ui
                .add_enabled(self.terminal.can_stop(), |ui: &mut egui::Ui| {
                    hs_ui::toolbar::btn(ui, &theme, ph::STOP, &s.t("editor-stop"))
                })
                .tip(s.t("editor-stop-tip"))
                .clicked()
        {
            self.terminal.stop();
        }
        // Build, for a folder that is a project: the command says which
        // build tool was found. Owner's requirement, 2026-10-17.
        if let Some((_, p)) = self.build_target() {
            let cmd = crate::project::build_command(&p, &s.settings.read().editor);
            if hs_ui::toolbar::btn(ui, &theme, ph::HAMMER, &s.t("editor-build"))
                .tip(s.i18n.t_args(
                    "editor-build-tip",
                    &[("tool", p.kind.label()), ("command", &cmd)],
                ))
                .clicked()
            {
                self.build_now(cx);
            }
        }
        ui.separator();
        if hs_ui::toolbar::btn(ui, &theme, ph::BINOCULARS, &s.t("cmd-search-everywhere"))
            .tip(s.t("editor-search-everywhere-tip"))
            .clicked()
        {
            cx.actions.push(Action::RunCommand {
                id: "palette.everywhere".into(),
            });
        }
        if let Some(id) = pick {
            self.pick_config(cx, &id);
        }
        if edit {
            self.edit_configs(cx);
        }
    }

    /// Stop what Run started: the debug session when there is one, else
    /// the program in the run's shell.
    pub(crate) fn stop_run(&mut self) {
        if self.debug.active() {
            self.debug.stop();
        } else {
            self.terminal.stop();
        }
    }

    /// Open Edit Configurations for the project in front. Configurations
    /// are saved with the project, so the folder has to be a saved one.
    pub(crate) fn edit_configs(&mut self, cx: &mut ToolContext) {
        let s = cx.services;
        let root = self.projects[self.active].root.clone();
        let entry = root
            .as_ref()
            .and_then(|r| s.projects.read().by_root(r).cloned());
        let (Some(root), Some(entry)) = (root, entry) else {
            cx.toast(ToastLevel::Info, s.t("editor-configs-need-project"));
            return;
        };
        let folders = self
            .tw
            .model()
            .filter(|m| m.root.dir == root)
            .map(|m| m.as_ref())
            .into_iter()
            .chain(self.rb.subs.iter().map(|b| &b.model))
            .flat_map(|m| m.modules())
            .filter_map(|module| module.dir.strip_prefix(&root).ok())
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .filter(|p| !p.is_empty())
            .collect();
        let mut generated: Vec<Config> = self
            .configs(s)
            .iter()
            .filter(|c| !c.saved && c.id != CURRENT_FILE)
            .cloned()
            .collect();
        // A kind's rows together, each kind in its own order.
        generated.sort_by_key(|c| kind_index(c.kind));
        // The row in front is the configuration the toolbar shows.
        let at = entry
            .configs
            .iter()
            .position(|c| c.id == self.rb.config)
            .map(|i| i + 1)
            .or_else(|| {
                generated
                    .iter()
                    .position(|c| c.id == self.rb.config)
                    .map(|i| entry.configs.len() + 1 + i)
            })
            .unwrap_or(0);
        self.rb.dialog = Some(Dialog {
            root,
            run: entry.run,
            configs: entry.configs,
            generated,
            at,
            found: self.rb.found.clone(),
            folders,
            deleting: None,
            collapsed: [false; 3],
            reordered: false,
        });
    }

    /// The Edit Configurations dialog, while it is open.
    pub(crate) fn configs_dialog(&mut self, ui: &egui::Ui, cx: &mut ToolContext) {
        let Some(mut d) = self.rb.dialog.take() else {
            return;
        };
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let current = self.selected_config(s);
        let mut save = false;
        let mut cancel = false;
        let id = self.id.with("run-configurations");
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            ui.set_width(DIALOG_WIDTH);
            ui.heading(s.t("editor-configs-title"));
            ui.add_space(hs_ui::form::ROW_GAP / 2.0);
            hs_ui::form::hint(ui, &theme, &s.t("editor-configs-about"));
            ui.add_space(hs_ui::form::ROW_GAP);
            ui.horizontal_wrapped(|ui| {
                if hs_ui::form::button(ui, &theme, ph::PLUS, &s.t("editor-configs-add")).clicked() {
                    d.configs.push(runconfigs::copy_of(
                        &d.root,
                        None,
                        s.t("editor-configs-new-name"),
                    ));
                    d.at = d.configs.len();
                }
                ui.add_space(hs_ui::form::BUTTON_GAP - ui.spacing().item_spacing.x);
                if ui
                    .add_enabled(current.is_some(), |ui: &mut egui::Ui| {
                        hs_ui::form::button(ui, &theme, ph::COPY, &s.t("editor-configs-copy"))
                    })
                    .tip(s.t("editor-configs-copy-tip"))
                    .clicked()
                    && let Some(c) = &current
                {
                    let name = s
                        .i18n
                        .t_args("editor-configs-copy-name", &[("name", &label(s, c))]);
                    d.configs.push(runconfigs::copy_of(&d.root, Some(c), name));
                    d.at = d.configs.len();
                }
            });
            ui.add_space(hs_ui::form::PANE_GAP);
            ui.separator();
            ui.add_space(hs_ui::form::PANE_GAP);
            {
                d.at = d.at.min(d.configs.len() + d.generated.len());
                // A set height: a modal has no height of its own to give,
                // and the rule between the columns would take all of it.
                let size = egui::vec2(ui.available_width(), FORM_HEIGHT);
                let across = egui::Layout::left_to_right(egui::Align::Min);
                ui.allocate_ui_with_layout(size, across, |ui| {
                    ui.vertical(|ui| {
                        ui.set_width(LIST_WIDTH);
                        egui::ScrollArea::vertical()
                            .id_salt("run-configs-list")
                            .max_height(FORM_HEIGHT)
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.spacing_mut().item_spacing.y = hs_ui::form::MENU_ROW_GAP;
                                if hs_ui::form::mark_selectable(
                                    ui,
                                    d.at == 0,
                                    Mark::glyph(ph::SLIDERS, Some(theme.secondary)),
                                    s.t("editor-configs-defaults"),
                                )
                                .clicked()
                                {
                                    d.at = 0;
                                }
                                // The row in front, by its id: a row
                                // that is dragged stays the one in front.
                                let front = match row_at(d.at, d.configs.len()) {
                                    Row::Defaults => None,
                                    Row::Saved(i) => d.configs.get(i).map(|c| c.id.clone()),
                                    Row::Generated(i) => d.generated.get(i).map(|c| c.id.clone()),
                                };
                                let mut moved = false;
                                let mut pick = None;
                                // The user's own: dragged into any order,
                                // whatever their kinds.
                                let mut own = hs_ui::reorder::Reorder::new("run-configs-saved");
                                for (i, c) in d.configs.iter().enumerate() {
                                    let name = if c.name.trim().is_empty() {
                                        s.t("editor-configs-unnamed")
                                    } else {
                                        c.name.clone()
                                    };
                                    let clicked = own.row(ui, i, |ui| {
                                        hs_ui::form::mark_selectable(
                                            ui,
                                            i + 1 == d.at,
                                            mark(c.kind, false, &theme),
                                            name,
                                        )
                                        .clicked()
                                    });
                                    if clicked {
                                        pick = Some(i + 1);
                                    }
                                }
                                if let Some((from, to)) = own.finish(ui, theme.accent) {
                                    hs_ui::reorder::move_item(&mut d.configs, from, to);
                                    moved = true;
                                }
                                if !d.generated.is_empty() {
                                    ui.add_space(hs_ui::form::ROW_GAP);
                                    hs_ui::form::subsection(
                                        ui,
                                        &theme,
                                        &s.t("editor-configs-generated"),
                                    );
                                    hs_ui::form::centred_row(ui, |ui| {
                                        for (icon, key, fold) in [
                                            (
                                                ph::ARROWS_OUT_LINE_VERTICAL,
                                                "editor-expand-all",
                                                false,
                                            ),
                                            (
                                                ph::ARROWS_IN_LINE_VERTICAL,
                                                "editor-collapse-all",
                                                true,
                                            ),
                                        ] {
                                            if hs_ui::form::icon_button(
                                                ui, &theme, icon, 16.0, false,
                                            )
                                            .tip(s.t(key))
                                            .clicked()
                                            {
                                                d.collapsed = [fold; 3];
                                            }
                                        }
                                    });
                                }
                                // The ones made from the build files: a
                                // group a kind that folds, and a row is
                                // dragged among its own kind.
                                let mut regroup = None;
                                for kind in KINDS {
                                    let rows: Vec<usize> = (0..d.generated.len())
                                        .filter(|i| d.generated[*i].kind == kind)
                                        .collect();
                                    let Some(base) = rows.first().copied() else {
                                        continue;
                                    };
                                    ui.separator();
                                    let k = kind_index(kind);
                                    let caret = if d.collapsed[k] {
                                        ph::CARET_RIGHT
                                    } else {
                                        ph::CARET_DOWN
                                    };
                                    let name = s.t(match kind {
                                        ConfigKind::Run => "editor-config-group-run",
                                        ConfigKind::Build => "editor-config-group-build",
                                        ConfigKind::Debug => "editor-config-group-debug",
                                    });
                                    if hs_ui::form::mark_selectable(
                                        ui,
                                        false,
                                        Mark::glyph(caret, Some(theme.text_muted)),
                                        egui::RichText::new(format!("{name} ({})", rows.len()))
                                            .strong(),
                                    )
                                    .clicked()
                                    {
                                        d.collapsed[k] = !d.collapsed[k];
                                    }
                                    if d.collapsed[k] {
                                        continue;
                                    }
                                    let mut group =
                                        hs_ui::reorder::Reorder::new(("run-configs-generated", k));
                                    for (n, gi) in rows.iter().enumerate() {
                                        let c = &d.generated[*gi];
                                        let at = d.configs.len() + 1 + gi;
                                        let clicked = group.row(ui, n, |ui| {
                                            hs_ui::form::mark_selectable(
                                                ui,
                                                at == d.at,
                                                mark(c.kind, false, &theme),
                                                label(s, c),
                                            )
                                            .tip(c.command.clone())
                                            .clicked()
                                        });
                                        if clicked {
                                            pick = Some(at);
                                        }
                                    }
                                    if let Some((from, to)) = group.finish(ui, theme.accent) {
                                        regroup = Some((base, rows.len(), from, to));
                                    }
                                }
                                if let Some((base, len, from, to)) = regroup {
                                    move_in_group(&mut d.generated, base, len, from, to);
                                    d.reordered = true;
                                    moved = true;
                                }
                                if let Some(at) = pick {
                                    d.at = at;
                                } else if moved && let Some(id) = front {
                                    d.at = d
                                        .configs
                                        .iter()
                                        .position(|c| c.id == id)
                                        .map(|i| i + 1)
                                        .or_else(|| {
                                            d.generated
                                                .iter()
                                                .position(|c| c.id == id)
                                                .map(|i| d.configs.len() + 1 + i)
                                        })
                                        .unwrap_or(0);
                                }
                            });
                    });
                    ui.separator();
                    // A column of its own: the row beside the list lays its
                    // parts out sideways, and a scroll area keeps that.
                    ui.vertical(|ui| {
                        let form = egui::ScrollArea::vertical()
                            .id_salt(("run-config-form", d.at == 0))
                            .max_height(FORM_HEIGHT)
                            .auto_shrink([false, true]);
                        if let Row::Generated(i) = row_at(d.at, d.configs.len()) {
                            // Read, not edited: it follows the build files.
                            let mut copy = false;
                            form.show(ui, |ui| {
                                ui.set_width(ui.available_width() - SCROLL_ROOM);
                                let c = &d.generated[i];
                                hs_ui::form::hint(
                                    ui,
                                    &theme,
                                    &s.t("editor-configs-generated-about"),
                                );
                                ui.add_space(hs_ui::form::ROW_GAP);
                                let kind = match c.kind {
                                    ConfigKind::Run => s.t("editor-run"),
                                    ConfigKind::Build => s.t("editor-build"),
                                    ConfigKind::Debug => s.t("debug-button"),
                                };
                                let folder = c.cwd.to_string_lossy();
                                let env = c
                                    .env
                                    .iter()
                                    .map(|(k, v)| format!("{k}={v}"))
                                    .collect::<Vec<_>>()
                                    .join("\n");
                                let (name_l, kind_l, folder_l, command_l, env_l) = (
                                    s.t("editor-configs-name"),
                                    s.t("editor-configs-kind"),
                                    s.t("editor-configs-folder"),
                                    s.t("editor-configs-command"),
                                    s.t("editor-configs-env"),
                                );
                                let name = label(s, c);
                                let mut rows = vec![
                                    (name_l.as_str(), name.as_str()),
                                    (kind_l.as_str(), kind.as_str()),
                                    (folder_l.as_str(), folder.as_ref()),
                                    (command_l.as_str(), c.command.as_str()),
                                ];
                                if !env.is_empty() {
                                    rows.push((env_l.as_str(), env.as_str()));
                                }
                                hs_ui::form::detail_table(ui, &theme, "run-config-generated", rows);
                                ui.add_space(hs_ui::form::ROW_GAP);
                                copy = hs_ui::form::button(
                                    ui,
                                    &theme,
                                    ph::COPY,
                                    &s.t("editor-configs-copy-edit"),
                                )
                                .tip(s.t("editor-configs-copy-edit-tip"))
                                .clicked();
                            });
                            if copy {
                                let c = &d.generated[i];
                                let name = s
                                    .i18n
                                    .t_args("editor-configs-copy-name", &[("name", &label(s, c))]);
                                d.configs.push(runconfigs::copy_of(&d.root, Some(c), name));
                                d.at = d.configs.len();
                            }
                            return;
                        }
                        if d.at == 0 {
                            form.show(ui, |ui| {
                                ui.set_width(ui.available_width() - SCROLL_ROOM);
                                let run = &mut d.run;
                                hs_ui::form::hint(
                                    ui,
                                    &theme,
                                    &s.t("editor-configs-defaults-about"),
                                );
                                ui.add_space(hs_ui::form::ROW_GAP);
                                hs_ui::form::field_grid(ui, "run-defaults-form", |ui| {
                                    hs_ui::form::label(ui, &s.t("settings-project-run-profiles"));
                                    profiles_field(
                                        ui,
                                        &theme,
                                        &mut run.build_profiles,
                                        &d.found.build_profiles,
                                        &s.t("settings-project-run-profiles-hint"),
                                    );
                                    ui.end_row();
                                    hs_ui::form::label(ui, &s.t("settings-project-run-spring"));
                                    profiles_field(
                                        ui,
                                        &theme,
                                        &mut run.spring_profiles,
                                        &d.found.spring_profiles,
                                        &s.t("settings-project-run-spring-hint"),
                                    );
                                    ui.end_row();
                                    hs_ui::form::label(ui, &s.t("settings-project-run-goal"));
                                    hs_ui::form::text_field(
                                        ui,
                                        &mut run.goal,
                                        &s.t("settings-project-run-goal-hint"),
                                    );
                                    ui.end_row();
                                    hs_ui::form::label(ui, &s.t("settings-project-run-args"));
                                    hs_ui::form::text_field(
                                        ui,
                                        &mut run.args,
                                        &s.t("settings-project-run-args-hint"),
                                    );
                                    ui.end_row();
                                    hs_ui::form::label(ui, &s.t("settings-project-run-jvm"));
                                    hs_ui::form::text_field(
                                        ui,
                                        &mut run.jvm_args,
                                        &s.t("settings-project-run-jvm-hint"),
                                    );
                                    ui.end_row();
                                    hs_ui::form::label(ui, &s.t("settings-project-run-skip-tests"));
                                    ui.checkbox(&mut run.skip_tests, "");
                                    ui.end_row();
                                    hs_ui::form::label(ui, &s.t("settings-project-run-env"));
                                    hs_ui::form::code_field(ui, &mut run.env, 4);
                                    ui.end_row();
                                    hs_ui::form::row_hint(
                                        ui,
                                        &theme,
                                        &s.t("settings-project-run-env-hint"),
                                    );
                                    ui.end_row();
                                });
                            });
                            return;
                        }
                        form.show(ui, |ui| {
                            ui.set_width(ui.available_width() - SCROLL_ROOM);
                            let at = d.at - 1;
                            let c = &mut d.configs[at];
                            hs_ui::form::field_grid(ui, "run-config-form", |ui| {
                                hs_ui::form::label(ui, &s.t("editor-configs-name"));
                                hs_ui::form::text_field(ui, &mut c.name, "");
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("editor-configs-kind"));
                                let kind_name = |k: ConfigKind| match k {
                                    ConfigKind::Run => s.t("editor-run"),
                                    ConfigKind::Build => s.t("editor-build"),
                                    ConfigKind::Debug => s.t("debug-button"),
                                };
                                hs_ui::form::mark_combo(
                                    ui,
                                    egui::ComboBox::from_id_salt("run-config-kind").width(160.0),
                                    mark(c.kind, false, &theme),
                                    kind_name(c.kind),
                                    |ui| {
                                        for k in [ConfigKind::Run, ConfigKind::Build] {
                                            hs_ui::form::mark_selectable_value(
                                                ui,
                                                &mut c.kind,
                                                k,
                                                mark(k, false, &theme),
                                                kind_name(k),
                                            );
                                        }
                                    },
                                );
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("editor-configs-folder"));
                                hs_ui::form::pick_field(
                                    ui,
                                    &theme,
                                    &mut c.folder,
                                    &d.folders,
                                    &s.t("editor-configs-folder-hint"),
                                );
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("editor-configs-command"));
                                hs_ui::form::text_field(
                                    ui,
                                    &mut c.command,
                                    &s.t("editor-configs-command-hint"),
                                );
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("settings-project-run-profiles"));
                                profiles_field(
                                    ui,
                                    &theme,
                                    &mut c.build_profiles,
                                    &d.found.build_profiles,
                                    &s.t("editor-configs-profiles-hint"),
                                );
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("settings-project-run-spring"));
                                profiles_field(
                                    ui,
                                    &theme,
                                    &mut c.spring_profiles,
                                    &d.found.spring_profiles,
                                    &s.t("settings-project-run-spring-hint"),
                                );
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("settings-project-run-jvm"));
                                hs_ui::form::text_field(
                                    ui,
                                    &mut c.jvm_args,
                                    &s.t("settings-project-run-jvm-hint"),
                                );
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("settings-project-run-skip-tests"));
                                ui.checkbox(&mut c.skip_tests, "");
                                ui.end_row();
                                hs_ui::form::label(ui, &s.t("editor-configs-env"));
                                hs_ui::form::code_field(ui, &mut c.env, 4);
                                ui.end_row();
                                hs_ui::form::row_hint(ui, &theme, &s.t("editor-configs-env-hint"));
                                ui.end_row();
                            });
                            ui.add_space(hs_ui::form::ROW_GAP);
                            if hs_ui::form::danger_button(
                                ui,
                                &theme,
                                &format!("{} {}", ph::TRASH, s.t("delete")),
                            )
                            .clicked()
                            {
                                d.deleting = Some(at);
                            }
                        });
                    });
                });
            }
            ui.add_space(hs_ui::form::ROW_GAP);
            let complete = d
                .configs
                .iter()
                .all(|c| !c.name.trim().is_empty() && !c.command.trim().is_empty());
            if !complete {
                hs_ui::form::hint(ui, &theme, &s.t("editor-configs-incomplete"));
                ui.add_space(hs_ui::form::ROW_GAP / 2.0);
            }
            hs_ui::dialog::button_row(ui, |ui| {
                if ui
                    .add_enabled(complete, |ui: &mut egui::Ui| {
                        hs_ui::form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                        )
                    })
                    .clicked()
                {
                    save = true;
                }
                ui.add_space(hs_ui::form::BUTTON_GAP - ui.spacing().item_spacing.x);
                if hs_ui::form::button(ui, &theme, ph::X, &s.t("cancel")).clicked() {
                    cancel = true;
                }
            });
        });
        if let Some(i) = d.deleting {
            let name = d.configs.get(i).map(|c| c.name.clone()).unwrap_or_default();
            match hs_ui::dialog::confirm(
                ui.ctx(),
                &theme,
                "editor-configs-delete",
                &s.t("editor-configs-delete-title"),
                &s.i18n
                    .t_args("editor-configs-delete-body", &[("name", &name)]),
                &s.t("delete"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    if i < d.configs.len() {
                        d.configs.remove(i);
                    }
                    d.at = d.at.min(d.configs.len());
                    d.deleting = None;
                }
                hs_ui::dialog::DialogResult::Cancel => d.deleting = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        } else if modal.should_close() {
            cancel = true;
        }
        if save {
            let entry = s.projects.read().by_root(&d.root).cloned();
            if let Some(mut e) = entry {
                // The row in front is the one the toolbar runs next.
                let front = match row_at(d.at, d.configs.len()) {
                    Row::Defaults => None,
                    Row::Saved(i) => d.configs.get(i).map(|c| c.id.clone()),
                    Row::Generated(i) => d.generated.get(i).map(|c| c.id.clone()),
                };
                if let Some(id) = front {
                    e.config = id.clone();
                    self.rb.config = id;
                }
                e.run = d.run;
                e.configs = d.configs;
                if d.reordered {
                    e.config_order = d.generated.iter().map(|c| c.id.clone()).collect();
                }
                match s.projects.write().upsert(e) {
                    Ok(()) => cx.toast(ToastLevel::Success, s.t("editor-configs-saved")),
                    Err(err) => cx.toast(ToastLevel::Error, err.to_string()),
                }
            }
            return;
        }
        if !cancel {
            self.rb.dialog = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// CR-0118: the dialog lists the project's defaults, then the saved
    /// configurations, then the ones the build files imply.
    #[test]
    fn a_java_build_has_a_sub_menu_for_runs_and_one_for_builds() {
        let c = |id: &str, kind, saved| Config {
            id: id.into(),
            name: id.into(),
            kind,
            cwd: Default::default(),
            command: String::new(),
            env: Vec::new(),
            web: false,
            saved,
        };
        let list = [
            c(CURRENT_FILE, ConfigKind::Run, false),
            c("mine", ConfigKind::Build, true),
            c("gen:run:web", ConfigKind::Run, false),
            c("gen:build:", ConfigKind::Build, false),
            c("gen:build:web", ConfigKind::Build, false),
            c("gen:debug:web", ConfigKind::Debug, false),
        ];
        let ids = |rows: &[&Config]| rows.iter().map(|c| c.id.clone()).collect::<Vec<_>>();
        let (top, groups) = menu_rows(&list, true);
        assert_eq!(ids(&top), [CURRENT_FILE, "mine"]);
        assert_eq!(groups.len(), 3);
        assert_eq!(groups[2].0, ConfigKind::Debug);
        assert_eq!(ids(&groups[2].1), ["gen:debug:web"]);
        assert_eq!(groups[0].0, ConfigKind::Run);
        assert_eq!(ids(&groups[0].1), ["gen:run:web"]);
        assert_eq!(groups[1].0, ConfigKind::Build);
        assert_eq!(ids(&groups[1].1), ["gen:build:", "gen:build:web"]);
        // Another project's list is as it was: every row in the list.
        let (top, groups) = menu_rows(&list, false);
        assert_eq!(top.len(), 6);
        assert!(groups.is_empty());
    }

    /// FEAT-0196: a generated row is dragged among the rows of its own
    /// kind; the other kinds' rows stay where they are.
    #[test]
    fn a_generated_row_moves_within_its_kind_only() {
        let mut list = vec!["r1", "r2", "b1", "b2", "b3", "d1"];
        // The Build group starts at 2 and is 3 long: its last row first.
        move_in_group(&mut list, 2, 3, 2, 0);
        assert_eq!(list, ["r1", "r2", "b3", "b1", "b2", "d1"]);
        // A group that is not there changes nothing.
        move_in_group(&mut list, 5, 3, 0, 1);
        assert_eq!(list, ["r1", "r2", "b3", "b1", "b2", "d1"]);
        assert_eq!(kind_index(ConfigKind::Debug), 2);
    }

    #[test]
    fn the_dialog_lists_defaults_then_saved_then_generated() {
        assert_eq!(row_at(0, 0), Row::Defaults);
        assert_eq!(row_at(0, 2), Row::Defaults);
        assert_eq!(row_at(1, 2), Row::Saved(0));
        assert_eq!(row_at(2, 2), Row::Saved(1));
        assert_eq!(row_at(3, 2), Row::Generated(0));
        assert_eq!(row_at(5, 2), Row::Generated(2));
        // With nothing saved the generated ones follow the defaults.
        assert_eq!(row_at(1, 0), Row::Generated(0));
    }
}
