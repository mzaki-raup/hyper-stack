//! A project's tab (§3.3): the toolbar, the browse column (`tree`) and the
//! page beside it (`page`), with the picked file's canvas (`canvas`).

use hs_core::tool::{Action, CommandDescriptor, OpenRequest, ToastLevel, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use super::{EtlTool, Loaded, page};
use crate::hopfile::Kind;
use crate::project::Walk;
use crate::tree::Pick;

/// The browse column's width: its default, and how far it can be dragged.
/// The default shows the longest name the tree has of its own ("Workflow
/// Run Configurations", with its count) whole; the floor keeps the longest
/// section name ("Pipelines", with its count) whole.
const BROWSE_DEFAULT: f32 = 330.0;
const BROWSE_RANGE: std::ops::RangeInclusive<f32> = 220.0..=520.0;

/// The main toolbar (§3.3): the Browse toggle first (CR-0073), then
/// Refresh, Search, Export SVG, Open in Editor and Copy Path (§4.7).
pub fn toolbar(tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext) {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    hs_ui::toolbar::toggle(
        ui,
        &theme,
        &mut tool.state.browse,
        ph::SIDEBAR_SIMPLE,
        &s.t("etl-browse"),
    )
    .tip(s.t("etl-browse-tip"));
    if hs_ui::toolbar::btn_enabled(
        ui,
        &theme,
        !tool.missing,
        ph::ARROWS_CLOCKWISE,
        &s.t("etl-refresh"),
    )
    .tip(s.t("etl-refresh-tip"))
    .clicked()
    {
        run_command(tool, "etl.refresh", cx);
    }
    let was_searching = tool.browse.searching;
    hs_ui::toolbar::toggle(
        ui,
        &theme,
        &mut tool.browse.searching,
        ph::MAGNIFYING_GLASS,
        &s.t("etl-search"),
    )
    .tip(s.t("etl-search-tip"));
    if !was_searching && tool.browse.searching {
        // Search lives in the browse column: show it, and give the field
        // the keyboard.
        tool.state.browse = true;
        tool.browse.open_search();
    }
    if hs_ui::toolbar::btn_enabled(
        ui,
        &theme,
        tool.canvas.drawn(),
        ph::EXPORT,
        &s.t("etl-export"),
    )
    .tip(s.t("etl-export-tip"))
    .clicked()
    {
        run_command(tool, "etl.export", cx);
    }
    if hs_ui::toolbar::btn_enabled(
        ui,
        &theme,
        !tool.missing && !tool.root.as_os_str().is_empty(),
        ph::PENCIL_SIMPLE_LINE,
        &s.t("etl-open-editor"),
    )
    .tip(s.t("etl-open-editor-tip"))
    .clicked()
    {
        run_command(tool, "etl.editor", cx);
    }
    if hs_ui::toolbar::btn_enabled(
        ui,
        &theme,
        !tool.missing && !tool.root.as_os_str().is_empty(),
        hs_ui::icons::COPY,
        &s.t("etl-copy-path"),
    )
    .tip(s.t("etl-copy-path-tip"))
    .clicked()
    {
        run_command(tool, "etl.copy-path", cx);
    }
    // Run on Server… (§4.9.4): for a picked pipeline or workflow, once a
    // Hop Server is saved.
    let runnable = matches!(&tool.state.picked, Some(Pick::File(p)) if Kind::of(p).is_some())
        && s.connections.read().of_etl_kinds().next().is_some();
    if hs_ui::toolbar::btn_enabled(ui, &theme, runnable, ph::PLAY, &s.t("etl-run-on-server"))
        .on_hover_text(s.t("etl-run-on-server-tip"))
        .on_disabled_hover_text(s.t("etl-run-on-server-off"))
        .clicked()
    {
        run_command(tool, "etl.run-on-server", cx);
    }
}

/// Open Run on Server… for the picked file: its path inside the project,
/// the kind its extension says, and the project's own run configurations.
fn open_run_on(tool: &mut EtlTool, s: &hs_core::Services) {
    let Some(Pick::File(path)) = &tool.state.picked else {
        return;
    };
    let Some(kind) = Kind::of(path) else {
        return;
    };
    let Some(server) = s
        .connections
        .read()
        .of_etl_kinds()
        .next()
        .map(|c| c.id.clone())
    else {
        return;
    };
    let names = |folder: &str| -> Vec<String> {
        match &tool.loaded {
            Loaded::Ready(p) => p
                .metadata
                .entries(folder)
                .iter()
                .map(|e| e.name.clone())
                .collect(),
            _ => Vec::new(),
        }
    };
    let configs = (
        names(crate::metadata::PIPELINE_RUN),
        names(crate::metadata::WORKFLOW_RUN),
    );
    let own = match kind {
        Kind::Pipeline => &configs.0,
        Kind::Workflow => &configs.1,
    };
    let run_config = if own.is_empty() || own.iter().any(|c| c == "local") {
        "local".to_string()
    } else {
        own[0].clone()
    };
    tool.run_on = Some((
        super::server::RunDialog {
            kind,
            file: path.replace('\\', "/"),
            run_config,
            configs: Some(configs),
            ..Default::default()
        },
        server,
    ));
}

/// Run on Server…'s dialog. The run is handed to the server's tab, whose
/// guard judges it; a project in a protected environment hands nothing
/// over (§4.9.5).
fn run_on_dialog(tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let Some((mut d, mut server)) = tool.run_on.take() else {
        return;
    };
    let s = cx.services;
    let servers: Vec<(String, String)> = s
        .connections
        .read()
        .of_etl_kinds()
        .map(|c| (c.id.clone(), c.name.clone()))
        .collect();
    let why = protected_env(tool, s).map(|env| {
        s.i18n
            .t_args("etl-run-on-server-protected", &[("env", &env)])
    });
    match super::server::run_dialog(
        ui.ctx(),
        theme,
        s,
        &mut d,
        (&[], &[]),
        Some((&servers, &mut server)),
        why.as_deref(),
    ) {
        super::server::DialogEnd::Open => tool.run_on = Some((d, server)),
        super::server::DialogEnd::Run if why.is_none() => {
            super::server::HANDED.lock().insert(server.clone(), d);
            cx.open("etl", Some(OpenRequest::Connection { id: server }));
        }
        super::server::DialogEnd::Run | super::server::DialogEnd::Cancel => {}
    }
}

pub fn commands() -> Vec<CommandDescriptor> {
    let c = |id: &str, title: &str, key: Option<&str>| CommandDescriptor {
        id: id.into(),
        title: title.into(),
        shortcut_action: key.map(String::from),
    };
    vec![
        c("etl.refresh", "ETL: Refresh", Some("run.alt")),
        c("etl.search", "ETL: Search…", Some("etl.search")),
        c("etl.browse", "ETL: Show or Hide Browse", Some("etl.browse")),
        c("etl.tables", "ETL: Tables", Some("etl.tables")),
        c("etl.editor", "ETL: Open in Editor", None),
        c("etl.copy-path", "ETL: Copy Path", None),
        c("etl.database", "ETL: Open in Database", None),
        c("etl.export", "ETL: Export Canvas as SVG…", None),
        c("etl.run-on-server", "ETL: Run on Server…", None),
        c("etl.fit", "ETL: Fit Canvas", None),
        c("etl.add", "ETL: Add Hop Project…", None),
        c("etl.ai", "ETL: AI Assistant", None),
    ]
}

pub fn run_command(tool: &mut EtlTool, id: &str, cx: &mut ToolContext) -> bool {
    match id {
        "etl.refresh" | "run.alt" => {
            tool.load(cx.services);
            true
        }
        "etl.run-on-server" => {
            open_run_on(tool, cx.services);
            true
        }
        "etl.search" => {
            tool.state.browse = true;
            tool.browse.open_search();
            true
        }
        "etl.browse" => {
            tool.state.browse = !tool.state.browse;
            true
        }
        "etl.tables" => {
            if matches!(tool.loaded, Loaded::Ready(_)) {
                tool.pick(cx.services, Pick::Tables, None);
            }
            true
        }
        "etl.editor" => {
            // What is picked: the file, the metadata entry's file, or the
            // project's folder, as the Editor opens any folder.
            if let Some(path) = picked_path(tool) {
                cx.open(
                    "editor",
                    Some(OpenRequest::File {
                        uri: path.to_string_lossy().to_string(),
                        line: None,
                    }),
                );
            }
            true
        }
        "etl.copy-path" => {
            // Copied on the next frame, where the clipboard is at hand.
            tool.copy_path = true;
            true
        }
        "etl.database" => {
            open_database(tool, cx);
            true
        }
        "etl.export" => {
            export_svg(tool, cx);
            true
        }
        "etl.fit" => {
            tool.canvas.fit();
            true
        }
        "etl.add" => {
            cx.actions.push(Action::RunCommand {
                id: "settings:etl:new".into(),
            });
            true
        }
        "etl.ai" => {
            tool.assistant.toggle("ETL");
            true
        }
        _ => false,
    }
}

/// The path of what the page shows (§4.7): the picked file, the selected
/// metadata entry's file (else its kind's folder), `project-config.json`
/// for the variables, and the project's folder with nothing picked.
fn picked_path(tool: &EtlTool) -> Option<std::path::PathBuf> {
    if tool.missing || tool.root.as_os_str().is_empty() {
        return None;
    }
    let project = match &tool.loaded {
        Loaded::Ready(project) => Some(project),
        _ => None,
    };
    Some(match (&tool.state.picked, project) {
        (Some(Pick::File(path)), _) => crate::project::absolute(&tool.root, path),
        (Some(Pick::Metadata(folder)), Some(project)) => {
            let dir = project.walk.config.metadata_folder.join(folder);
            match tool.page.meta.selected(project.metadata.entries(folder)) {
                Some(entry) => dir.join(&entry.file),
                None => dir,
            }
        }
        (Some(Pick::Variables), Some(project)) if project.walk.config.found => {
            tool.root.join("project-config.json")
        }
        _ => tool.root.clone(),
    })
}

/// Open in Database (§4.5): the selected connection matched against the
/// saved Database connections by its identity. One match opens a Database
/// tab on it; none or several opens the tab with its picker and says why.
/// The request carries the saved connection's id, never a credential.
fn open_database(tool: &EtlTool, cx: &mut ToolContext) {
    let s = cx.services;
    let selected = match (&tool.loaded, &tool.state.picked) {
        (Loaded::Ready(project), Some(Pick::Metadata(folder))) => tool
            .page
            .meta
            .selected(project.metadata.entries(folder))
            .and_then(|entry| Some((entry, entry.connection.as_ref()?, project))),
        _ => None,
    };
    // From the palette, with no connection selected: say so, not nothing.
    let Some((entry, connection, project)) = selected else {
        cx.toast(ToastLevel::Info, s.t("etl-open-database-nothing"));
        return;
    };
    let ids = crate::open_db::candidates(
        connection,
        &project.walk.config.variables,
        s.connections.read().all(),
    );
    match ids.len() {
        1 => {}
        0 => cx.toast(
            ToastLevel::Info,
            s.i18n
                .t_args("etl-open-database-none", &[("name", &entry.name)]),
        ),
        _ => cx.toast(
            ToastLevel::Info,
            s.i18n
                .t_args("etl-open-database-several", &[("name", &entry.name)]),
        ),
    }
    cx.open_new_tab(
        "db",
        Some(OpenRequest::Sql {
            connection: (ids.len() == 1).then(|| ids[0].clone()),
            sql: String::new(),
        }),
    );
}

/// Export SVG (§4.3.3): the canvas as it is drawn, for a white page,
/// saved where the shared download dialog says.
fn export_svg(tool: &EtlTool, cx: &mut ToolContext) {
    let s = cx.services;
    let drawn = match (&tool.state.picked, tool.canvas.built()) {
        (Some(Pick::File(path)), Some(built)) if tool.canvas.drawn() => {
            Kind::of(path).map(|kind| (path, kind, built))
        }
        _ => None,
    };
    // From the palette, with no canvas on screen: say so, not nothing.
    let Some((path, kind, built)) = drawn else {
        cx.toast(ToastLevel::Info, s.t("etl-export-nothing"));
        return;
    };
    let material = s.settings.read().appearance.material_icons("etl");
    // A node with no picture of its own wears its file kind's colour, as
    // the light theme has it: the file is a white page.
    let kind_colour = super::file_art(kind, material, &Theme::light()).colour;
    let svg = super::export::svg(built, kind_colour);
    let name = crate::search::file_name(path);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    // `exported` says where it went, on the frame the file is written.
    hs_core::download::save_bytes("etl-export-svg", &format!("{stem}.svg"), svg.into_bytes());
}

/// Where Export SVG wrote its file, or why not, once it is known.
fn exported(cx: &mut ToolContext) {
    match hs_core::download::saved("etl-export-svg") {
        Some(Ok(saved)) => cx.toast(
            ToastLevel::Info,
            cx.services
                .i18n
                .t_args("etl-exported", &[("path", &saved.display().to_string())]),
        ),
        Some(Err(e)) => cx.toast(ToastLevel::Error, e),
        None => {}
    }
}

/// `1 pipeline`, `14 pipelines`: a count with its noun from Fluent.
fn counted(s: &hs_core::Services, key: &str, n: usize) -> String {
    s.i18n.t_args(key, &[("n", &n.to_string())])
}

/// The tab's body: the browse column when shown, and the page.
pub fn body(tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext) {
    exported(cx);
    if std::mem::take(&mut tool.copy_path)
        && let Some(path) = picked_path(tool)
    {
        let text = path.display().to_string();
        ui.ctx().copy_text(text.clone());
        cx.toast(
            ToastLevel::Info,
            cx.services
                .i18n
                .t_args("etl-path-copied", &[("path", &text)]),
        );
    }
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    tool.drain(s);
    run_on_dialog(tool, ui, cx, &theme);
    let s = cx.services;
    // A protected environment is said (§3.3); phase 1 writes nothing, so
    // the banner informs and no guard is needed yet.
    if let Some(env) = protected_env(tool, s) {
        form::pane(ui, |ui| {
            form::note(
                ui,
                &theme,
                ph::SHIELD_CHECK,
                &s.i18n.t_args("etl-protected", &[("env", &env)]),
            );
        });
    }
    match &tool.loaded {
        Loaded::Idle => {
            form::pane(ui, |ui| {
                form::note(ui, &theme, ph::LIGHTBULB, &s.t("etl-pick-project"));
            });
            return;
        }
        Loaded::Walking(id) => {
            let id = *id;
            form::pane(ui, |ui| {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.i18n.t_args("etl-reading", &[("name", &tool.name)]));
                    if form::button(ui, &theme, ph::X, &s.t("etl-cancel")).clicked() {
                        s.jobs.cancel(id);
                        tool.walk_no += 1;
                        tool.loaded = Loaded::Failed(s.t("etl-cancelled"));
                    }
                });
            });
            return;
        }
        Loaded::Failed(e) => {
            let e = e.clone();
            form::pane(ui, |ui| {
                form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(&e));
                ui.add_space(form::ROW_GAP);
                form::centred_row_wrapped(ui, |ui| {
                    if !tool.missing
                        && form::button(ui, &theme, ph::ARROWS_CLOCKWISE, &s.t("etl-retry"))
                            .clicked()
                    {
                        tool.load(s);
                    }
                    if form::button(ui, &theme, ph::GEAR, &s.t("etl-manage")).clicked() {
                        cx.actions.push(Action::RunCommand {
                            id: "settings:etl".into(),
                        });
                    }
                });
            });
            return;
        }
        Loaded::Ready(_) => {}
    }
    let mut chosen = None;
    let mut asked = None;
    {
        let Loaded::Ready(project) = &tool.loaded else {
            return;
        };
        if tool.state.browse {
            egui::Panel::left(ui.id().with("etl-browse"))
                .resizable(true)
                .default_size(BROWSE_DEFAULT)
                .size_range(BROWSE_RANGE)
                .show(ui, |ui| {
                    form::pane(ui, |ui| {
                        chosen = tool.browse.show(
                            ui,
                            s,
                            &theme,
                            project,
                            tool.state.picked.as_ref(),
                            tool.picked_node.as_deref(),
                        );
                    });
                });
        }
        form::pane(ui, |ui| match &tool.state.picked {
            Some(pick) => {
                asked = page::show(
                    ui,
                    s,
                    &theme,
                    &mut tool.page,
                    &mut tool.canvas,
                    project,
                    &tool.root,
                    pick,
                    tool.picked_node.as_deref(),
                );
            }
            None => project_page(ui, s, &theme, &tool.name, &tool.root, &project.walk),
        });
    }
    match asked {
        // A transform or an action selected on the canvas or in its list.
        Some(page::Ask::Node(node)) => tool.picked_node = Some(node),
        Some(page::Ask::OpenDatabase) => open_database(tool, cx),
        Some(page::Ask::File(path, node)) => tool.pick(s, Pick::File(path), node),
        None => {}
    }
    if let Some(chosen) = chosen {
        tool.pick(s, chosen.pick, chosen.node);
    }
}

/// The page beside the column, with nothing picked: the project's facts,
/// and what to do next.
fn project_page(
    ui: &mut egui::Ui,
    s: &hs_core::Services,
    theme: &Theme,
    name: &str,
    root: &std::path::Path,
    walk: &Walk,
) {
    form::page_title_marked(
        ui,
        theme,
        form::Mark::conn(super::mark(), theme),
        name,
        Some(&s.t("etl-project-sub")),
    );
    if let Some(e) = &walk.config_error {
        form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(e));
        ui.add_space(form::ROW_GAP);
    } else if !walk.config.found {
        form::note(ui, theme, ph::LIGHTBULB, &s.t("etl-no-config"));
        ui.add_space(form::ROW_GAP);
    }
    if walk.truncated {
        form::note(
            ui,
            theme,
            ph::WARNING,
            &s.i18n.t_args(
                "etl-truncated",
                &[("n", &crate::project::MAX_FILES.to_string())],
            ),
        );
        ui.add_space(form::ROW_GAP);
    }
    let metadata = if walk.metadata.is_empty() {
        s.t("etl-fact-none")
    } else {
        walk.metadata
            .iter()
            .map(|(kind, n)| format!("{kind} ({n})"))
            .collect::<Vec<_>>()
            .join(", ")
    };
    let facts = [
        (s.t("etl-fact-folder"), root.display().to_string()),
        (
            s.t("etl-fact-config"),
            s.t(if walk.config.found {
                "etl-fact-config-found"
            } else {
                "etl-fact-config-assumed"
            }),
        ),
        (
            s.t("etl-fact-metadata-folder"),
            walk.config.metadata_folder.display().to_string(),
        ),
        (
            s.t("etl-section-pipelines"),
            counted(s, "etl-count-pipelines", walk.pipelines.len()),
        ),
        (
            s.t("etl-section-workflows"),
            counted(s, "etl-count-workflows", walk.workflows.len()),
        ),
        (s.t("etl-section-metadata"), metadata),
        (
            s.t("etl-section-variables"),
            counted(s, "etl-count-variables", walk.config.variables.len()),
        ),
    ];
    form::detail_table(
        ui,
        theme,
        "etl-project-facts",
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    form::hint(ui, theme, &s.t("etl-pick-item"));
}

/// The name of the protected environment this project is in, if it is in
/// one: its own, else the active one, as the other activities read it.
fn protected_env(tool: &EtlTool, s: &hs_core::Services) -> Option<String> {
    let envs = s.environments.read();
    let env = tool
        .env_id
        .as_deref()
        .or(envs.active.as_deref())
        .and_then(|e| envs.by_id(e));
    env.filter(|e| e.protected).map(|e| e.name.clone())
}

/// The review-only assistant (ADR-019): told the project, the file on
/// screen with its nodes and the selected node's fields - never a masked
/// value and never an encoded password (§4.7) - and never able to write.
pub fn assistant_column(
    tool: &mut EtlTool,
    outer: &mut egui::Ui,
    panel: Option<egui::Rect>,
    cx: &mut ToolContext,
) {
    if !tool.assistant.open {
        return;
    }
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    // Built again only when what it describes changes, not per frame.
    let key = (
        tool.name.clone(),
        tool.state.picked.clone(),
        tool.picked_node.clone(),
        tool.canvas.built().map(|b| b.print),
        matches!(tool.loaded, Loaded::Ready(_)),
    );
    if tool.context_for.as_ref() != Some(&key) {
        let counts = match &tool.loaded {
            Loaded::Ready(p) => Some((p.walk.pipelines.len(), p.walk.workflows.len())),
            _ => None,
        };
        let file = match (&tool.state.picked, tool.canvas.built()) {
            (Some(Pick::File(path)), Some(built)) => {
                Kind::of(path).map(|kind| (path.as_str(), kind, &built.graph))
            }
            _ => None,
        };
        let selected = file.and_then(|(_, _, graph)| {
            let name = tool.picked_node.as_deref()?;
            graph.nodes.iter().find(|n| n.name == name)
        });
        let context = crate::context::assistant(&tool.name, counts, file, selected);
        tool.assistant.set_context("ETL", context);
        tool.context_for = Some(key);
    }
    // Settings → Prompt Buttons → ETL (FEAT-0179).
    if tool.assistant.quick_actions.is_empty() {
        tool.assistant.quick_actions = hs_ui::ai_assistant::QuickAction::for_activity(s, "etl");
    }
    let Some(panel) = panel else {
        return;
    };
    let mut child = outer.new_child(
        egui::UiBuilder::new()
            .max_rect(panel)
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    child.set_clip_rect(panel.intersect(outer.clip_rect()));
    egui::Frame::new()
        .fill(theme.panel_bg)
        .stroke(egui::Stroke::new(1.0, theme.border))
        .show(&mut child, |ui| {
            ui.set_min_width(370.0);
            tool.assistant.can_insert = false;
            tool.assistant.ui(ui, s, &theme, "ETL");
        });
}
