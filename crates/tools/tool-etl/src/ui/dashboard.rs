//! The dashboard on the activity's home tab (§3.1): the band, the figures,
//! Start Here, Saved Projects and Open Here. Recent (the files opened here)
//! comes with the tree that opens them (FEAT-0139).

use std::collections::HashMap;
use std::sync::LazyLock;

use hs_core::tool::{Action, OpenRequest, ToolContext};
use hs_ui::dashboard as dash;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use super::EtlTool;
use crate::project;

/// What each open tab last counted, by project: pipelines and workflows.
/// The figures come from open tabs only; a saved project is never walked
/// just to fill a number (§3.1).
pub static FIGURES: LazyLock<Mutex<HashMap<String, (usize, usize)>>> =
    LazyLock::new(Default::default);

pub fn show(_tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext) {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    let tabs = s.open_tabs.of("etl");
    let saved: Vec<(String, String, String)> = project::list(s)
        .read()
        .all()
        .iter()
        .map(|p| (p.id.clone(), p.label(), p.root.display().to_string()))
        .collect();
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
                    },
                    dash::Stat {
                        icon: ph::SHUFFLE,
                        value: &shown(pipelines),
                        label: &s.t("etl-section-pipelines"),
                    },
                    dash::Stat {
                        icon: ph::GEAR_SIX,
                        value: &shown(workflows),
                        label: &s.t("etl-section-workflows"),
                    },
                    dash::Stat {
                        icon: ph::COLUMNS,
                        value: &tabs.iter().filter(|t| !t.home).count().to_string(),
                        label: &s.t("dash-open-tabs"),
                    },
                ],
            );
            dash::rule(ui, &theme);
            dash::section(ui, &theme, &s.t("dash-start-here"));
            if dash::actions(ui, &theme, &[format!("{} {}", ph::PLUS, s.t("etl-add"))]).is_some() {
                pick = Some(dash::Pick::Action(0));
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
    match pick {
        Some(dash::Pick::Action(_)) => cx.actions.push(Action::RunCommand {
            id: "settings:etl:new".into(),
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
