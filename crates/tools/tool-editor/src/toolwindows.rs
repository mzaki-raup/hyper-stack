//! The editor's tool windows (docs/tools/editor.md §18): the stripe of
//! icons beside the side column, the views the column shows (Project,
//! Commit, Structure, the build tool), the module model behind the last
//! one, the two lists that open over the editor (Recent Files, File
//! Structure) and the Back / Forward history.

use std::collections::{HashMap, HashSet};

use hs_core::runtime::Offload;
use hs_ui::palette::{self, PaletteItem, PaletteLabels, PaletteMode, PaletteState};
use hs_ui::stripe;

use super::*;
use crate::lsp::OutlineRow;
use crate::modules::{self, GoalOptions, Mark, Module, RootKind};

/// The view the side column shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Side {
    #[default]
    Project,
    Commit,
    Structure,
    Build,
}

impl Side {
    /// The name the tab's saved layout keeps. Commit is not saved here:
    /// it is the layout's older `source_control` flag.
    pub(crate) fn id(self) -> &'static str {
        match self {
            Side::Project | Side::Commit => "",
            Side::Structure => "structure",
            Side::Build => "build",
        }
    }

    pub(crate) fn from_id(id: &str) -> Self {
        match id {
            "structure" => Side::Structure,
            "build" => Side::Build,
            _ => Side::Project,
        }
    }
}

/// A place in a file: where a jump left from, or goes back to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct NavPoint {
    pub path: PathBuf,
    /// The cursor, in chars.
    pub pos: usize,
}

/// The most places Back remembers.
const NAV_CAP: usize = 50;
/// The most files Recent Files lists.
const RECENT_CAP: usize = 30;

/// Where the jumps of this tab left from, for Back and Forward.
#[derive(Debug, Default)]
pub(crate) struct NavHistory {
    back: Vec<NavPoint>,
    forward: Vec<NavPoint>,
}

impl NavHistory {
    /// A jump is about to leave `here`: Back returns to it, and whatever
    /// Forward held belongs to a path no longer taken.
    pub(crate) fn jumped_from(&mut self, here: NavPoint) {
        if self.back.last() != Some(&here) {
            self.back.push(here);
            if self.back.len() > NAV_CAP {
                self.back.remove(0);
            }
        }
        self.forward.clear();
    }

    /// The place to go back to, remembering `here` for Forward.
    pub(crate) fn back(&mut self, here: Option<NavPoint>) -> Option<NavPoint> {
        let to = self.back.pop()?;
        self.forward.extend(here);
        Some(to)
    }

    /// The place Back last left, remembering `here` for Back.
    pub(crate) fn forward(&mut self, here: Option<NavPoint>) -> Option<NavPoint> {
        let to = self.forward.pop()?;
        self.back.extend(here);
        Some(to)
    }
}

/// The list open over the editor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum PopupKind {
    RecentFiles,
    FileStructure,
}

struct Popup {
    kind: PopupKind,
    state: PaletteState,
    items: Vec<PaletteItem>,
    /// The outline the items were built from, to see when a newer one
    /// has arrived.
    rows: Option<Arc<Vec<OutlineRow>>>,
    enc: hs_lsp::text::Encoding,
}

/// A build read off the UI thread: its modules, the tree's marks and
/// what each module says about running it.
type ModelRead = (
    Option<modules::Model>,
    Vec<(PathBuf, Mark)>,
    Vec<(PathBuf, crate::runconfigs::Facts)>,
    crate::runconfigs::Found,
    // The debug configurations the folder's own files imply.
    Vec<hs_dap::adapters::LaunchConfig>,
    // The projects in the folders below, and the Java builds among them.
    Vec<hs_core::projects::SubProject>,
    Vec<crate::runconfigs::SubBuild>,
);

/// The state of the tool windows of one editor tab.
#[derive(Default)]
pub(crate) struct ToolWindows {
    /// The view the column shows when it is not Commit.
    pub side: Side,
    /// The column is collapsed: the stripe stays, its window does not.
    pub closed: bool,
    pub nav: NavHistory,
    /// The files of this tab, the one in front first.
    recent: Vec<PathBuf>,
    popup: Option<Popup>,
    /// The Maven or Gradle build of the project folder, when it is one.
    model: Option<Arc<modules::Model>>,
    /// What the project tree says about a folder, by the node's id.
    marks: HashMap<String, Mark>,
    model_root: Option<PathBuf>,
    model_job: Option<Offload<ModelRead>>,
    /// A build file changed: the model is read again.
    pub model_dirty: bool,
    /// The modules whose goals are showing in the build window.
    build_open: HashSet<PathBuf>,
    goal_options: GoalOptions,
    /// The goals picked to run as one command, and their module.
    goal_picks: Option<(PathBuf, Vec<&'static str>)>,
}

impl ToolWindows {
    pub(crate) fn new(side: Side, closed: bool) -> Self {
        Self {
            side,
            closed,
            ..Default::default()
        }
    }

    /// The build of the project folder, once it has been read.
    pub(crate) fn model(&self) -> Option<&Arc<modules::Model>> {
        self.model.as_ref()
    }

    /// The folder the build and the projects below it were read for.
    pub(crate) fn model_root(&self) -> Option<&Path> {
        self.model_root.as_deref()
    }

    /// The project folder is a Maven or Gradle build.
    pub(crate) fn has_build(&self) -> bool {
        self.model.is_some()
    }
}

/// Whether a change to `path` can change the module model.
pub(crate) fn is_build_file(path: &Path) -> bool {
    path.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
        matches!(
            n,
            "pom.xml"
                | "settings.gradle"
                | "settings.gradle.kts"
                | "build.gradle"
                | "build.gradle.kts"
        )
    })
}

/// Mark the module and source folders of the project tree: a module
/// wears a package badge (with its name when that is not the folder's),
/// a source folder its kind's colour. Git's own badge and colour, set
/// just before, win.
pub(crate) fn decorate_modules(
    nodes: &mut [TreeNode],
    marks: &HashMap<String, Mark>,
    theme: &Theme,
) {
    for n in nodes {
        if n.leaf {
            continue;
        }
        match marks.get(&n.id) {
            Some(Mark::Module(name)) if n.badge.is_none() => {
                n.badge = Some(match name {
                    Some(name) => format!("{} {name}", ph::PACKAGE),
                    None => ph::PACKAGE.to_string(),
                });
            }
            Some(Mark::Project(language)) if n.badge.is_none() => {
                n.badge = Some(format!(
                    "{} {}",
                    hs_ui::icons::language_icon(language),
                    hs_core::projects::language_name(language)
                ));
            }
            Some(Mark::Root(kind)) if n.tint.is_none() => {
                n.tint = Some(match kind {
                    RootKind::Source => theme.accent,
                    RootKind::Test => theme.success,
                    RootKind::Resources | RootKind::TestResources => theme.warning,
                    RootKind::Excluded => theme.text_muted,
                });
            }
            _ => {}
        }
        if let Some(children) = &mut n.children {
            decorate_modules(children, marks, theme);
        }
    }
}

/// A side column's heading, with its buttons at the right.
fn column_title(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    trailing: impl FnOnce(&mut egui::Ui),
) {
    hs_ui::form::header_bar(ui, theme, |ui| {
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            // As tall as the Project view's title row, which has buttons:
            // the rule under the title does not move between views.
            ui.set_min_height(hs_ui::form::field_height(ui));
            trailing(ui);
            ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(title).strong().size(15.0)).truncate());
            });
        });
    });
}

/// What a click in the build window asked for.
#[derive(Default)]
struct BuildClick {
    toggle: Option<PathBuf>,
    run: Option<(PathBuf, &'static str)>,
    /// A goal's row was clicked: it joins or leaves the picked ones.
    pick: Option<(PathBuf, &'static str)>,
}

const TREE_ROW: f32 = 26.0;

/// What every row of the build window is drawn with.
struct BuildLook<'a> {
    theme: &'a Theme,
    open: &'a HashSet<PathBuf>,
    goals: &'static [&'static str],
    goal_tip: &'a str,
    /// The goals picked to run together, and the module they are of.
    picked: Option<&'a (PathBuf, Vec<&'static str>)>,
}

/// One module of the build window, its goals when it is open, then its
/// modules.
fn module_rows(
    ui: &mut egui::Ui,
    look: &BuildLook,
    module: &Module,
    depth: usize,
    click: &mut BuildClick,
) {
    let BuildLook {
        theme,
        open,
        goals,
        goal_tip,
        picked,
    } = *look;
    let picked = picked
        .filter(|(dir, _)| *dir == module.dir)
        .map(|(_, goals)| goals.as_slice())
        .unwrap_or_default();
    let is_open = open.contains(&module.dir);
    let font = egui::FontId::proportional(14.0);
    let indent = 6.0 + depth as f32 * 14.0;
    let (rect, resp) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), TREE_ROW),
        egui::Sense::click(),
    );
    if resp.hovered() {
        ui.painter().rect_filled(rect, 4.0, theme.surface_hover);
    }
    let mid = rect.center().y;
    let mut x = rect.left() + indent;
    ui.painter().text(
        egui::pos2(x, mid),
        egui::Align2::LEFT_CENTER,
        if is_open {
            ph::CARET_DOWN
        } else {
            ph::CARET_RIGHT
        },
        egui::FontId::proportional(12.0),
        theme.text_muted,
    );
    x += 18.0;
    ui.painter().text(
        egui::pos2(x, mid),
        egui::Align2::LEFT_CENTER,
        ph::PACKAGE,
        font.clone(),
        hs_ui::palette8::by_index(depth),
    );
    x += 22.0;
    let name = ui.painter().text(
        egui::pos2(x, mid),
        egui::Align2::LEFT_CENTER,
        &module.name,
        font.clone(),
        theme.text,
    );
    if !module.packaging.is_empty() {
        ui.painter().text(
            egui::pos2(name.right() + 8.0, mid),
            egui::Align2::LEFT_CENTER,
            &module.packaging,
            egui::FontId::proportional(12.0),
            theme.text_muted,
        );
    }
    let label = module.name.clone();
    resp.widget_info(move || egui::WidgetInfo::labeled(egui::WidgetType::Button, true, &label));
    if resp
        .on_hover_cursor(egui::CursorIcon::PointingHand)
        .clicked()
    {
        click.toggle = Some(module.dir.clone());
    }
    if !is_open {
        return;
    }
    for goal in goals {
        let (rect, resp) = ui.allocate_exact_size(
            egui::vec2(ui.available_width(), TREE_ROW),
            egui::Sense::click(),
        );
        if picked.contains(goal) {
            ui.painter()
                .rect_filled(rect, 4.0, ui.visuals().selection.bg_fill);
        } else if resp.hovered() {
            ui.painter().rect_filled(rect, 4.0, theme.surface_hover);
        }
        let mid = rect.center().y;
        let x = rect.left() + indent + 18.0;
        // The arrow runs the goal on one click, the row on two: a goal
        // such as `deploy` is not something to start by brushing past it.
        let play =
            egui::Rect::from_min_size(egui::pos2(x - 4.0, rect.top()), egui::vec2(24.0, TREE_ROW));
        ui.painter().text(
            egui::pos2(x, mid),
            egui::Align2::LEFT_CENTER,
            ph::PLAY,
            font.clone(),
            theme.success,
        );
        ui.painter().text(
            egui::pos2(x + 24.0, mid),
            egui::Align2::LEFT_CENTER,
            *goal,
            font.clone(),
            theme.text,
        );
        let on_play = resp
            .interact_pointer_pos()
            .is_some_and(|p| play.contains(p));
        resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, *goal));
        if resp.double_clicked() || (resp.clicked() && on_play) {
            click.run = Some((module.dir.clone(), goal));
        } else if resp.clicked() {
            click.pick = Some((module.dir.clone(), goal));
        }
        resp.tip(goal_tip);
    }
    for child in &module.children {
        module_rows(ui, look, child, depth + 1, click);
    }
}

impl EditorTool {
    /// The view the side column shows.
    pub(crate) fn side(&self) -> Side {
        if self.git.sidebar {
            Side::Commit
        } else if self.tw.side == Side::Build && self.tw.model.is_none() {
            // The folder stopped being a build (or has not been read yet).
            Side::Project
        } else {
            self.tw.side
        }
    }

    /// A stripe button or its key: show that view, or collapse the column
    /// when it is the one showing.
    pub(crate) fn toggle_side(&mut self, view: Side) {
        if !self.tw.closed && self.show_column && self.side() == view {
            self.tw.closed = true;
            return;
        }
        self.git.sidebar = view == Side::Commit;
        if view != Side::Commit {
            self.tw.side = view;
        }
        self.tw.closed = false;
        self.show_column = true;
    }

    /// The stripe: the side column's views above, the bottom panels below.
    pub(crate) fn stripe(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let showing = (!self.tw.closed).then(|| self.side());
        let build = self.tw.model.as_ref().map(|m| m.build);
        let material = self.material;
        let mut side_click: Option<Side> = None;
        // 0 terminal, 1 problems, 2 debug, 3 tests.
        let mut panel_click: Option<u8> = None;
        {
            let km = s.shortcuts.read();
            let tip = |label: String, action: &str| match km.get_in("editor", action) {
                Some(c) => format!("{label} ({})", c.display()),
                None => label,
            };
            let picture = |kind: &str| material.then(|| fileicons::for_kind(kind)).flatten();
            let mut views = vec![
                (
                    Side::Project,
                    ph::FOLDERS,
                    picture("project"),
                    tip(s.t("editor-project"), "editor.tool.project"),
                ),
                (
                    Side::Commit,
                    ph::GIT_BRANCH,
                    picture("source-control"),
                    // With the number of changes waiting, as its tab had.
                    tip(
                        match self.git.change_count() {
                            0 => s.t("git-source-control"),
                            n => format!("{} · {n}", s.t("git-source-control")),
                        },
                        "editor.tool.commit",
                    ),
                ),
                (
                    Side::Structure,
                    ph::TREE_STRUCTURE,
                    None,
                    tip(s.t("editor-structure"), "editor.tool.structure"),
                ),
            ];
            if let Some(build) = build {
                // The build tool's own name and file picture.
                let (name, file) = match build {
                    modules::Build::Maven => ("Maven", "pom.xml"),
                    modules::Build::Gradle => ("Gradle", "build.gradle"),
                };
                views.push((
                    Side::Build,
                    ph::PACKAGE,
                    material.then(|| fileicons::for_file(file)),
                    tip(name.to_string(), "editor.tool.build"),
                ));
            }
            ui.add_space(6.0);
            let count = views.len();
            for (i, (view, glyph, image, tip)) in views.into_iter().enumerate() {
                let item = stripe::Item {
                    glyph,
                    image,
                    colour: hs_ui::palette8::by_index(i),
                    tip,
                    selected: showing == Some(view),
                };
                if stripe::button(ui, theme, item).clicked() {
                    side_click = Some(view);
                }
                ui.add_space(2.0);
            }
            // Bottom up, so the last drawn is the highest of the group.
            let panels = [
                (
                    3u8,
                    ph::TEST_TUBE,
                    tip(s.t("editor-tests"), "editor.tests"),
                    self.tests.open,
                ),
                (
                    2,
                    ph::BUG,
                    tip(s.t("editor-debug-panel"), "debug.panel"),
                    self.debug.panel_open,
                ),
                (
                    1,
                    ph::WARNING,
                    tip(s.t("editor-problems"), "editor.problems"),
                    self.lsp.panel_open,
                ),
                (
                    0,
                    ph::TERMINAL_WINDOW,
                    tip(s.t("editor-terminal"), "editor.terminal"),
                    self.terminal.open,
                ),
            ];
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(6.0);
                for (i, (id, glyph, tip, selected)) in panels.into_iter().enumerate() {
                    let item = stripe::Item {
                        glyph,
                        image: None,
                        colour: hs_ui::palette8::by_index(count + 3 - i),
                        tip,
                        selected,
                    };
                    if stripe::button(ui, theme, item).clicked() {
                        panel_click = Some(id);
                    }
                    ui.add_space(2.0);
                }
                stripe::rule(ui, theme);
            });
        }
        if let Some(view) = side_click {
            self.toggle_side(view);
        }
        match panel_click {
            Some(0) => {
                let cwd = self.terminal_cwd();
                self.terminal.toggle(s, cwd.as_deref());
            }
            Some(1) => self.lsp.toggle_problems(),
            Some(3) => self.tests.open = !self.tests.open,
            Some(_) => self.debug.panel_open = !self.debug.panel_open,
            None => {}
        }
    }

    /// The Structure view: the outline of the file in front.
    pub(crate) fn structure_column(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        column_title(ui, theme, &s.t("editor-structure"), |_| {});
        let p = &self.projects[self.active];
        let d = &p.docs[p.active];
        self.lsp
            .structure_ui(ui, s, theme, d.path.as_deref(), &d.buf);
    }

    /// The build tool's window: the modules of the build, and under each
    /// the goals to run for it.
    pub(crate) fn build_column(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        let Some(model) = self.tw.model.clone() else {
            hs_ui::form::note(ui, &theme, ph::LIGHTBULB, &s.t("editor-build-none"));
            return;
        };
        let title = match model.build {
            modules::Build::Maven => "Maven",
            modules::Build::Gradle => "Gradle",
        };
        let mut reload = false;
        column_title(ui, &theme, title, |ui| {
            if ui
                .add(|ui: &mut egui::Ui| {
                    hs_ui::form::icon_button(ui, &theme, ph::ARROW_CLOCKWISE, 16.0, false)
                })
                .tip(s.t("editor-build-reload"))
                .clicked()
            {
                reload = true;
            }
        });
        hs_ui::form::centred_row_wrapped(ui, |ui| {
            ui.add_space(6.0);
            ui.checkbox(
                &mut self.tw.goal_options.skip_tests,
                s.t("editor-build-skip-tests"),
            );
            ui.add_space(hs_ui::form::OPTION_GAP);
            ui.checkbox(
                &mut self.tw.goal_options.offline,
                s.t("editor-build-offline"),
            );
        });
        // The picked goals as one command, for their module.
        let picks = self.tw.goal_picks.clone();
        let picked_run = picks.as_ref().and_then(|(dir, goals)| {
            let project = self.project()?;
            let module = model.modules().into_iter().find(|m| m.dir == *dir)?;
            let tool = project::tool(&project, &s.settings.read().editor);
            Some(modules::goal_command(
                &model,
                module,
                goals,
                &tool,
                self.tw.goal_options,
            ))
        });
        ui.add_space(hs_ui::form::ROW_GAP);
        let mut run_picked = false;
        let mut clear_picked = false;
        ui.horizontal_wrapped(|ui| {
            ui.add_space(6.0);
            let on = picked_run.is_some();
            let tip = picked_run
                .clone()
                .unwrap_or_else(|| s.t("editor-build-run-selected-none"));
            run_picked = ui
                .add_enabled(on, |ui: &mut egui::Ui| {
                    hs_ui::form::button(ui, &theme, ph::PLAY, &s.t("editor-build-run-selected"))
                })
                .tip(tip)
                .clicked();
            ui.add_space(hs_ui::form::BUTTON_GAP);
            clear_picked = ui
                .add_enabled(on, |ui: &mut egui::Ui| {
                    hs_ui::form::button(ui, &theme, ph::BROOM, &s.t("editor-build-clear-selected"))
                })
                .tip(s.t("editor-build-clear-selected-tip"))
                .clicked();
        });
        ui.add_space(hs_ui::form::PANE_GAP);
        ui.separator();
        ui.add_space(hs_ui::form::PANE_GAP);
        let mut click = BuildClick::default();
        let goal_tip = s.t("editor-build-goal-tip");
        egui::ScrollArea::both()
            .id_salt(self.id.with("build-modules"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let look = BuildLook {
                    theme: &theme,
                    open: &self.tw.build_open,
                    goals: modules::goals(model.build),
                    goal_tip: &goal_tip,
                    picked: self.tw.goal_picks.as_ref(),
                };
                module_rows(ui, &look, &model.root, 0, &mut click);
            });
        if reload {
            self.tw.model_dirty = true;
        }
        if let Some(dir) = click.toggle
            && !self.tw.build_open.remove(&dir)
        {
            self.tw.build_open.insert(dir);
        }
        if let Some((dir, goal)) = click.pick {
            modules::toggle_goal(
                &mut self.tw.goal_picks,
                &dir,
                goal,
                modules::goals(model.build),
            );
        }
        if clear_picked {
            self.tw.goal_picks = None;
        }
        if run_picked && let Some(command) = picked_run {
            self.terminal.run(s, Some(&model.root.dir), &command, false);
        }
        if let Some((dir, goal)) = click.run
            && let Some(project) = self.project()
            && let Some(module) = model.modules().into_iter().find(|m| m.dir == dir)
        {
            let tool = project::tool(&project, &s.settings.read().editor);
            let command =
                modules::goal_command(&model, module, &[goal], &tool, self.tw.goal_options);
            self.terminal.run(s, Some(&model.root.dir), &command, false);
        }
    }

    /// Read the project folder's build off the UI thread: when the tab
    /// gets a folder, and again when a build file changes.
    pub(crate) fn poll_modules(&mut self, s: &Services) {
        let root = self.root().map(Path::to_path_buf);
        if root != self.tw.model_root {
            self.tw.model_root = root.clone();
            self.tw.model = None;
            self.tw.marks.clear();
            self.tw.build_open.clear();
            self.tw.goal_picks = None;
            self.tw.model_job = None;
            self.tw.model_dirty = root.is_some();
            self.rb.facts.clear();
            self.rb.root_launches.clear();
            self.rb.found = Default::default();
            self.rb.subs.clear();
            self.sub_langs.clear();
            self.rb.model_gen += 1;
        }
        if let Some((model, marks, facts, found, launches, projects, subs)) =
            self.tw.model_job.as_ref().and_then(Offload::take)
        {
            self.tw.model_job = None;
            self.rb.subs = subs;
            self.sub_langs.clear();
            for p in &projects {
                if !self.sub_langs.contains(&p.language) {
                    self.sub_langs.push(p.language);
                }
            }
            if let Some(root) = &root {
                self.name_language(s, root);
            }
            self.rb.root_launches = launches;
            self.rb.facts = facts;
            self.rb.found = found;
            self.rb.model_gen += 1;
            self.tw.marks = marks
                .into_iter()
                .map(|(dir, mark)| (dir.to_string_lossy().to_string(), mark))
                .collect();
            if self.tw.model.is_none()
                && let Some(m) = &model
            {
                // The root's goals are showing when the window first opens.
                self.tw.build_open.insert(m.root.dir.clone());
            }
            self.tw.model = model.map(Arc::new);
        }
        if self.tw.model_dirty
            && self.tw.model_job.is_none()
            && let Some(root) = root
        {
            self.tw.model_dirty = false;
            self.tw.model_job = Some(s.runtime.offload(move || {
                let model = modules::read(&root);
                let projects = hs_core::projects::sub_projects(&root);
                let subs = crate::runconfigs::sub_builds(&projects, model.as_ref());
                let mut marks = model
                    .as_ref()
                    .map(modules::Model::marks)
                    .unwrap_or_default();
                // Of two marks for one folder the later one is kept: a
                // project's language over its build's module mark.
                marks.extend(subs.iter().flat_map(|b| b.model.marks()));
                marks.extend(
                    projects
                        .iter()
                        .map(|p| (p.dir.clone(), Mark::Project(p.language))),
                );
                let facts = model
                    .as_ref()
                    .map(crate::runconfigs::facts)
                    .unwrap_or_default();
                let mut found = model
                    .as_ref()
                    .map(crate::runconfigs::found)
                    .unwrap_or_default();
                for b in &subs {
                    found.add(crate::runconfigs::found(&b.model));
                }
                let launches = hs_dap::adapters::generated(&root, None);
                (model, marks, facts, found, launches, projects, subs)
            }));
        }
    }

    /// A saved project whose own folder names no language takes the first
    /// one found in the folders below, for its icon in the lists. The one
    /// the user picked in Settings is never changed.
    fn name_language(&self, s: &Services, root: &Path) {
        let Some(first) = self.sub_langs.first() else {
            return;
        };
        let entry = s
            .projects
            .read()
            .by_root(root)
            .filter(|e| e.language.is_empty())
            .cloned();
        if let Some(mut e) = entry {
            e.language = (*first).to_string();
            if let Err(err) = s.projects.write().upsert(e) {
                tracing::warn!("the project's language was not saved: {err}");
            }
        }
    }

    /// The module and source-folder marks of the project tree.
    pub(crate) fn decorate_tree(&mut self, theme: &Theme) {
        if !self.tw.marks.is_empty() {
            decorate_modules(&mut self.nodes, &self.tw.marks, theme);
        }
    }

    /// Keep Recent Files in step with the file in front.
    pub(crate) fn track_recent(&mut self) {
        let Some(path) = self.doc().path.clone() else {
            return;
        };
        if self.tw.recent.first() == Some(&path) {
            return;
        }
        self.tw.recent.retain(|p| p != &path);
        self.tw.recent.insert(0, path);
        self.tw.recent.truncate(RECENT_CAP);
    }

    /// Where the cursor is, for the Back history.
    pub(crate) fn here(&self) -> Option<NavPoint> {
        let d = self.doc();
        d.path.clone().map(|path| NavPoint {
            path,
            pos: d.cursors.primary().head,
        })
    }

    /// Remember this place before a jump leaves it.
    pub(crate) fn record_jump(&mut self) {
        if let Some(here) = self.here() {
            self.tw.nav.jumped_from(here);
        }
    }

    /// Back or Forward through the places jumps left from.
    pub(crate) fn navigate(&mut self, back: bool, cx: &mut ToolContext) {
        let here = self.here();
        let to = if back {
            self.tw.nav.back(here)
        } else {
            self.tw.nav.forward(here)
        };
        let Some(to) = to else {
            let key = if back {
                "editor-back-none"
            } else {
                "editor-forward-none"
            };
            cx.toast(ToastLevel::Info, cx.services.t(key));
            return;
        };
        self.open_path(to.path.clone(), None, cx);
        if let Some((pi, di)) = self.find_doc(&to.path) {
            let d = &mut self.projects[pi].docs[di];
            d.cursors
                .set_single(Cursor::at(to.pos.min(d.buf.len_chars())));
            d.view.scroll_to_cursor();
        }
    }

    /// Open Recent Files or File Structure over the editor.
    pub(crate) fn open_popup(&mut self, kind: PopupKind, cx: &mut ToolContext) {
        let s = cx.services;
        let mut popup = Popup {
            kind,
            state: PaletteState::default(),
            items: Vec::new(),
            rows: None,
            enc: hs_lsp::text::Encoding::default(),
        };
        popup.state.area = "hs-editor-popup";
        match kind {
            PopupKind::RecentFiles => {
                let current = self.doc().path.clone();
                let project = &self.projects[self.active];
                popup.items = self
                    .tw
                    .recent
                    .iter()
                    .filter(|p| Some(*p) != current.as_ref())
                    .map(|p| {
                        let name = p
                            .file_name()
                            .map(|n| n.to_string_lossy().to_string())
                            .unwrap_or_default();
                        PaletteItem {
                            id: p.to_string_lossy().to_string(),
                            subtitle: p.parent().map(|d| project.relative(d)),
                            icon: Some(ph::FILE.into()),
                            shortcut: None,
                            image: self.material.then(|| fileicons::for_file(&name)),
                            colour: None,
                            title: name,
                        }
                    })
                    .collect();
                if popup.items.is_empty() {
                    cx.toast(ToastLevel::Info, s.t("editor-recent-none"));
                    return;
                }
            }
            PopupKind::FileStructure => {
                let able = self
                    .doc()
                    .path
                    .as_deref()
                    .is_some_and(|p| self.lsp.can_outline(p));
                if !able {
                    cx.toast(ToastLevel::Info, s.t("editor-structure-none"));
                    return;
                }
            }
        }
        popup.state.open(PaletteMode::QuickOpen);
        self.tw.popup = Some(popup);
    }

    /// Draw the list that is open over the editor, and act on a choice.
    pub(crate) fn popups(&mut self, ui: &egui::Ui, cx: &mut ToolContext) {
        let Some(mut popup) = self.tw.popup.take() else {
            return;
        };
        let s = cx.services;
        let (theme, _) = Self::theme(s);
        let path = self.doc().path.clone();
        if popup.kind == PopupKind::FileStructure {
            // The outline may arrive, or change, while the list is open.
            let outline = path.as_deref().and_then(|p| {
                let project = &self.projects[self.active];
                self.lsp.outline(p, &project.docs[project.active].buf)
            });
            if let Some((rows, enc, _)) = outline
                && !popup.rows.as_ref().is_some_and(|r| Arc::ptr_eq(r, &rows))
            {
                popup.items = rows
                    .iter()
                    .enumerate()
                    .map(|(i, row)| PaletteItem {
                        id: i.to_string(),
                        title: row.name.clone(),
                        subtitle: Some(if row.detail.is_empty() {
                            row.kind.to_string()
                        } else {
                            format!("{}  {}", row.kind, row.detail)
                        }),
                        icon: Some(lsp::kind_icon(row.kind).into()),
                        shortcut: None,
                        image: None,
                        colour: Some(lsp::kind_colour(row.kind, &theme)),
                    })
                    .collect();
                popup.rows = Some(rows);
                popup.enc = enc;
            }
        }
        let placeholder = s.t(match popup.kind {
            PopupKind::RecentFiles => "editor-recent-placeholder",
            PopupKind::FileStructure => "editor-file-structure-placeholder",
        });
        let labels = PaletteLabels {
            placeholder_commands: placeholder.clone(),
            placeholder_quick_open: placeholder,
            placeholder_everywhere: String::new(),
            everywhere_tabs: Vec::new(),
            no_results: s.t("palette-no-results"),
        };
        let chosen = palette::show(ui.ctx(), &theme, &mut popup.state, &popup.items, &labels);
        if let Some(id) = chosen {
            match popup.kind {
                PopupKind::RecentFiles => {
                    self.record_jump();
                    self.open_path(PathBuf::from(id), None, cx);
                }
                PopupKind::FileStructure => {
                    let row = id
                        .parse::<usize>()
                        .ok()
                        .and_then(|i| popup.rows.as_ref()?.get(i).cloned());
                    if let (Some(row), Some(path)) = (row, path) {
                        self.lsp.go_to(path, row.line, row.col, popup.enc);
                    }
                }
            }
        }
        if popup.state.open {
            self.tw.popup = Some(popup);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(name: &str, pos: usize) -> NavPoint {
        NavPoint {
            path: PathBuf::from(name),
            pos,
        }
    }

    /// FEAT-0183: Back returns to where a jump left from, Forward undoes
    /// it, and a new jump forgets the way forward.
    #[test]
    fn back_and_forward_walk_the_jumps() {
        let mut nav = NavHistory::default();
        assert_eq!(nav.back(Some(at("a", 1))), None);
        nav.jumped_from(at("a", 10));
        nav.jumped_from(at("b", 20));
        // Now at c:30.
        assert_eq!(nav.back(Some(at("c", 30))), Some(at("b", 20)));
        assert_eq!(nav.back(Some(at("b", 20))), Some(at("a", 10)));
        assert_eq!(nav.back(Some(at("a", 10))), None);
        assert_eq!(nav.forward(Some(at("a", 10))), Some(at("b", 20)));
        assert_eq!(nav.forward(Some(at("b", 20))), Some(at("c", 30)));
        assert_eq!(nav.forward(Some(at("c", 30))), None);
        // Back once, then jump somewhere else: nothing to go forward to.
        assert_eq!(nav.back(Some(at("c", 30))), Some(at("b", 20)));
        nav.jumped_from(at("b", 25));
        assert_eq!(nav.forward(Some(at("d", 1))), None);
        assert_eq!(nav.back(Some(at("d", 1))), Some(at("b", 25)));
    }

    #[test]
    fn the_back_history_is_capped_and_does_not_repeat_a_place() {
        let mut nav = NavHistory::default();
        nav.jumped_from(at("a", 1));
        nav.jumped_from(at("a", 1));
        assert_eq!(nav.back.len(), 1);
        for i in 0..NAV_CAP * 2 {
            nav.jumped_from(at("f", i));
        }
        assert_eq!(nav.back.len(), NAV_CAP);
        assert_eq!(nav.back.last(), Some(&at("f", NAV_CAP * 2 - 1)));
    }

    /// FEAT-0184: the tree marks a module and its source folders, and
    /// leaves what Git already said alone.
    #[test]
    fn module_and_source_folders_are_marked_in_the_tree() {
        let theme = Theme::dark();
        let mut src = TreeNode::branch("p/api/src/main/java", "java", ph::FOLDER, Vec::new());
        src.tint = None;
        let mut api = TreeNode::branch("p/api", "api", ph::FOLDER, vec![src]);
        api.badge = None;
        let mut web = TreeNode::branch("p/web", "web", ph::FOLDER, Vec::new());
        web.badge = Some("M".into());
        let file = TreeNode::leaf("p/pom.xml", "pom.xml", ph::FILE);
        let mut nodes = vec![TreeNode::branch("p", "p", ph::FOLDER, vec![api, web, file])];
        let marks: HashMap<String, Mark> = [
            ("p".to_string(), Mark::Module(None)),
            ("p/api".to_string(), Mark::Module(Some("shop-api".into()))),
            ("p/web".to_string(), Mark::Module(None)),
            (
                "p/api/src/main/java".to_string(),
                Mark::Root(RootKind::Source),
            ),
        ]
        .into();
        decorate_modules(&mut nodes, &marks, &theme);
        let kids = nodes[0].children.as_ref().unwrap();
        assert_eq!(nodes[0].badge.as_deref(), Some(ph::PACKAGE));
        assert_eq!(
            kids[0].badge.as_deref(),
            Some(format!("{} shop-api", ph::PACKAGE).as_str())
        );
        assert_eq!(kids[1].badge.as_deref(), Some("M"));
        assert_eq!(
            kids[0].children.as_ref().unwrap()[0].tint,
            Some(theme.accent)
        );
        assert_eq!(kids[2].badge, None);
    }

    #[test]
    fn only_build_files_reload_the_modules() {
        assert!(is_build_file(Path::new("shop/api/pom.xml")));
        assert!(is_build_file(Path::new("settings.gradle.kts")));
        assert!(!is_build_file(Path::new("shop/api/src/App.java")));
        assert!(!is_build_file(Path::new("shop/target")));
    }

    #[test]
    fn a_saved_side_view_comes_back() {
        for side in [Side::Project, Side::Structure, Side::Build] {
            assert_eq!(Side::from_id(side.id()), side);
        }
        assert_eq!(Side::from_id("something-newer"), Side::Project);
    }
}
