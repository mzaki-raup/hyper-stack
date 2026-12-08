//! The dashboard on the activity's home tab (§3.1): the band, the figures,
//! Start Here, Saved Projects, Recent (the files opened here, with Clear
//! History and Remove behind a confirmation, CR-0067) and Open Here.

use std::collections::HashMap;
use std::sync::LazyLock;

use hs_core::tool::{Action, OpenRequest, ToolContext};
use hs_ui::dashboard as dash;
use hs_ui::dialog::{self, DialogResult};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tree::TreeIcon;
use parking_lot::Mutex;

use super::EtlTool;
use crate::project;
use crate::recent::{self, Recent};
use crate::search;

/// What each open tab last counted, by project: pipelines and workflows.
/// The figures come from open tabs only; a saved project is never walked
/// just to fill a number (§3.1).
pub static FIGURES: LazyLock<Mutex<HashMap<String, (usize, usize)>>> =
    LazyLock::new(Default::default);

/// One Recent card: the file's picture (the one its tree row wears), its
/// name, and its project with the folder it is in.
fn recent_card(
    ui: &mut egui::Ui,
    theme: &Theme,
    material: bool,
    recent: &Recent,
    project: &str,
    width: f32,
) -> egui::Response {
    let name = search::file_name(&recent.path);
    let detail = match search::folder(&recent.path) {
        "" => project.to_string(),
        folder => format!("{project} · {folder}"),
    };
    let art = super::file_art(recent.kind, material, theme);
    match &art.icon {
        TreeIcon::Image(egui::ImageSource::Bytes { uri, bytes }) => {
            // The card draws by URI, so the picture's bytes are handed
            // over first; the loader keeps the first copy.
            ui.ctx().include_bytes(uri.clone(), bytes.clone());
            dash::item_button_image(ui, theme, Some(uri), "", name, &detail, width)
        }
        _ => dash::item_button_icon(ui, theme, art.tinted(), name, &detail, width),
    }
}

pub fn show(tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext) {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    let material = s.settings.read().appearance.material_icons("etl");
    let tabs = s.open_tabs.of("etl");
    let saved: Vec<(String, String, String)> = project::list(s)
        .read()
        .all()
        .iter()
        .map(|p| (p.id.clone(), p.label(), p.root.display().to_string()))
        .collect();
    let servers: Vec<(String, String, String)> = s
        .connections
        .read()
        .of_etl_kinds()
        .map(|c| {
            let f = crate::server::profile::HopFields::from_table(&c.fields);
            (
                c.id.clone(),
                c.name.clone(),
                crate::server::profile::short(&f.url),
            )
        })
        .collect();
    let mut open_server: Option<String> = None;
    let (pipelines, workflows) = {
        let figures = FIGURES.lock();
        if figures.is_empty() {
            (None, None)
        } else {
            (
                Some(figures.values().map(|f| f.0).sum::<usize>()),
                Some(figures.values().map(|f| f.1).sum::<usize>()),
            )
        }
    };
    let shown = |n: Option<usize>| n.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
    // Recent: the files opened here, newest first. Only the files of a
    // project the list still has are shown; nothing is taken out of the
    // stored list here (deleting a project does that), so a project list
    // that failed to load cannot empty it.
    let recents = recent::shared(s);
    let recent: Vec<Recent> = recents
        .read()
        .items()
        .iter()
        .filter(|r| saved.iter().any(|(sid, ..)| *sid == r.project))
        .cloned()
        .collect();
    let project_name = |id: &str| {
        saved
            .iter()
            .find(|(sid, ..)| sid == id)
            .map(|(_, name, _)| name.as_str())
            .unwrap_or_default()
    };
    let mut open_recent: Option<usize> = None;
    let mut pick = None;
    egui::ScrollArea::vertical()
        .id_salt("etl-dashboard")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            dash::head(
                ui,
                &theme,
                super::DESCRIPTOR.icon,
                &s.t("tool-etl"),
                &s.t("etl-dashboard-sub"),
            );
            dash::rule(ui, &theme);
            dash::stats(
                ui,
                &theme,
                &[
                    dash::Stat {
                        icon: ph::FOLDERS,
                        value: &saved.len().to_string(),
                        label: &s.t("etl-stat-projects"),
                        picture: dash::picture(material, "project"),
                    },
                    dash::Stat {
                        icon: ph::HARD_DRIVES,
                        value: &servers.len().to_string(),
                        label: &s.t("etl-stat-servers"),
                        picture: dash::picture(material, "node"),
                    },
                    dash::Stat {
                        icon: ph::SHUFFLE,
                        value: &shown(pipelines),
                        label: &s.t("etl-section-pipelines"),
                        picture: dash::picture(material, "network"),
                    },
                    dash::Stat {
                        icon: ph::GEAR_SIX,
                        value: &shown(workflows),
                        label: &s.t("etl-section-workflows"),
                        picture: dash::picture(material, "github-actions-workflow"),
                    },
                    dash::Stat {
                        icon: ph::COLUMNS,
                        value: &tabs.iter().filter(|t| !t.home).count().to_string(),
                        label: &s.t("dash-open-tabs"),
                        picture: dash::picture(material, "tabs"),
                    },
                ],
            );
            dash::rule(ui, &theme);
            dash::section(ui, &theme, &s.t("dash-start-here"));
            if let Some(i) = dash::actions(
                ui,
                &theme,
                &[
                    format!("{} {}", ph::PLUS, s.t("etl-add")),
                    format!("{} {}", ph::PLUS, s.t("etl-server-add")),
                ],
            ) {
                pick = Some(dash::Pick::Action(i));
            }
            dash::rule(ui, &theme);
            dash::section(ui, &theme, &s.t("etl-saved"));
            dash::grid(
                ui,
                &theme,
                "etl-saved",
                saved.len(),
                &s.t("etl-none"),
                |ui, i, w| {
                    let (id, name, root) = &saved[i];
                    if dash::item_button_icon(ui, &theme, super::mark(), name, root, w).clicked() {
                        pick = Some(dash::Pick::Open(id.clone()));
                    }
                },
            );
            dash::rule(ui, &theme);
            dash::section(ui, &theme, &s.t("settings-etl-servers"));
            dash::grid(
                ui,
                &theme,
                "etl-servers",
                servers.len(),
                &s.t("etl-server-none"),
                |ui, i, w| {
                    let (id, name, address) = &servers[i];
                    if dash::item_button_icon(ui, &theme, super::server::mark(), name, address, w)
                        .clicked()
                    {
                        open_server = Some(id.clone());
                    }
                },
            );
            dash::rule(ui, &theme);
            let heading = ui
                .scope(|ui| dash::section(ui, &theme, &s.t("etl-recent")))
                .response;
            ui.interact(
                heading.rect,
                ui.id().with("etl-recent-head"),
                egui::Sense::click(),
            )
            .context_menu(|ui| {
                // Disabled, not hidden, when there is nothing to clear.
                ui.add_enabled_ui(!recent.is_empty(), |ui| {
                    if form::menu_item(ui, ph::BROOM, &s.t("etl-recent-clear")).clicked() {
                        tool.confirm_recent = Some(None);
                        ui.close();
                    }
                });
            });
            dash::grid(
                ui,
                &theme,
                "etl-recent",
                recent.len(),
                &s.t("etl-recent-none"),
                |ui, i, w| {
                    let r = &recent[i];
                    let card = recent_card(ui, &theme, material, r, project_name(&r.project), w);
                    if card.clicked() {
                        open_recent = Some(i);
                    }
                    card.context_menu(|ui| {
                        if form::menu_item(ui, ph::ARROW_RIGHT, &s.t("etl-menu-open")).clicked() {
                            open_recent = Some(i);
                            ui.close();
                        }
                        if form::menu_item(ui, ph::TRASH, &s.t("remove")).clicked() {
                            tool.confirm_recent = Some(Some((r.project.clone(), r.path.clone())));
                            ui.close();
                        }
                        if form::menu_item(ui, ph::BROOM, &s.t("etl-recent-clear")).clicked() {
                            tool.confirm_recent = Some(None);
                            ui.close();
                        }
                    });
                },
            );
            dash::rule(ui, &theme);
            let labels = dash::DashboardLabels {
                open_heading: &s.t("dash-open"),
                nothing_open: &s.t("dash-nothing-open"),
                no_preview: &s.t("dash-no-preview"),
            };
            if let Some(id) = dash::open_tabs_section(ui, &theme, &tabs, &labels) {
                pick = Some(dash::Pick::Focus(id));
            }
            ui.add_space(8.0);
        });
    // Remove and Clear History ask first; they forget what is stored and
    // touch no file of the project.
    if let Some(which) = tool.confirm_recent.clone() {
        let (title, body) = match &which {
            Some((_, path)) => (
                s.t("etl-recent-remove-title"),
                s.i18n.t_args(
                    "etl-recent-remove-body",
                    &[("name", search::file_name(path))],
                ),
            ),
            None => (s.t("etl-recent-clear"), s.t("etl-recent-clear-body")),
        };
        let ok = match &which {
            Some(_) => s.t("remove"),
            None => s.t("etl-recent-clear"),
        };
        match dialog::confirm(
            ui.ctx(),
            &theme,
            "etl-recent-confirm",
            &title,
            &body,
            &ok,
            &s.t("cancel"),
            true,
        ) {
            DialogResult::Ok => {
                tool.confirm_recent = None;
                let changed = match which {
                    Some((project, path)) => recents.write().remove(&project, &path),
                    None => recents.write().clear(),
                };
                if changed {
                    recent::save(s, &recents);
                }
            }
            DialogResult::Cancel => tool.confirm_recent = None,
            DialogResult::Open => {}
        }
    }
    if let Some(r) = open_recent.and_then(|i| recent.get(i)) {
        // The project's tab if it is open, else a new one, on this file.
        cx.open(
            "etl",
            Some(OpenRequest::File {
                uri: super::file_uri(&r.project, &r.path),
                line: None,
            }),
        );
    }
    if let Some(id) = open_server {
        cx.open("etl", Some(OpenRequest::Connection { id }));
    }
    match pick {
        Some(dash::Pick::Action(i)) => cx.actions.push(Action::RunCommand {
            id: if i == 0 {
                "settings:etl:new".into()
            } else {
                "settings:etl-server:new".into()
            },
        }),
        Some(dash::Pick::Open(id)) => cx.open(
            "etl",
            Some(OpenRequest::File {
                uri: super::project_uri(&id),
                line: None,
            }),
        ),
        Some(dash::Pick::Focus(tab_id)) => cx.actions.push(Action::FocusTab { tab_id }),
        _ => {}
    }
}
