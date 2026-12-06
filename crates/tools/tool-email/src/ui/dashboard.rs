//! The dashboard on the activity's home tab (§3.1): the band; Servers,
//! Messages, Unread and Open Tabs; Start Here; Saved Servers; Open Here.

use std::collections::HashMap;
use std::sync::LazyLock;

use hs_core::tool::{Action, OpenRequest, ToolContext};
use hs_ui::dashboard as dash;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::profile::EmailFields;

/// What each open tab last counted, by connection: its messages, and its
/// unread ones where the server keeps the flag. The figures come from open
/// tabs only; a saved server is never connected to just to fill a number.
pub type Figure = (Option<u64>, Option<u64>);

pub static FIGURES: LazyLock<Mutex<HashMap<String, Figure>>> = LazyLock::new(Default::default);

/// Messages and Unread over the servers open in `open` (tab URIs), `None`
/// where no open server has said.
pub fn sums(figures: &HashMap<String, Figure>, open: &[String]) -> (Option<u64>, Option<u64>) {
    let shown: Vec<&Figure> = figures
        .iter()
        .filter(|(id, _)| open.iter().any(|u| u == &format!("email:{id}")))
        .map(|(_, f)| f)
        .collect();
    let sum = |pick: fn(&Figure) -> Option<u64>| {
        shown.iter().filter_map(|f| pick(f)).reduce(|a, b| a + b)
    };
    (sum(|f| f.0), sum(|f| f.1))
}

pub fn show(ui: &mut egui::Ui, cx: &mut ToolContext) {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    let tabs = s.open_tabs.of("email");
    let saved: Vec<(String, String, String, hs_ui::icons::ConnIcon)> = {
        let conns = s.connections.read();
        conns
            .of_email_kinds()
            .map(|c| {
                (
                    c.id.clone(),
                    c.name.clone(),
                    EmailFields::from_table(&c.kind, &c.fields).label_for(&c.kind),
                    hs_ui::icons::conn_icon(&c.kind, ""),
                )
            })
            .collect()
    };
    let open: Vec<String> = tabs.iter().filter_map(|t| t.uri.clone()).collect();
    let (messages, unread) = sums(&FIGURES.lock(), &open);
    let shown = |n: Option<u64>| n.map(|n| n.to_string()).unwrap_or_else(|| "—".into());
    let mut pick = None;
    egui::ScrollArea::vertical()
        .id_salt("email-dashboard")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            dash::head(
                ui,
                &theme,
                super::DESCRIPTOR.icon,
                &s.t("tool-email"),
                &s.t("email-dashboard-sub"),
            );
            dash::rule(ui, &theme);
            dash::stats(
                ui,
                &theme,
                &[
                    dash::Stat {
                        icon: ph::PLUGS_CONNECTED,
                        value: &saved.len().to_string(),
                        label: &s.t("email-stat-servers"),
                        picture: None,
                    },
                    dash::Stat {
                        icon: ph::ENVELOPE,
                        value: &shown(messages),
                        label: &s.t("email-stat-messages"),
                        picture: None,
                    },
                    dash::Stat {
                        icon: ph::ENVELOPE_SIMPLE,
                        value: &shown(unread),
                        label: &s.t("email-stat-unread"),
                        picture: None,
                    },
                    dash::Stat {
                        icon: ph::COLUMNS,
                        value: &tabs.iter().filter(|t| !t.home).count().to_string(),
                        label: &s.t("dash-open-tabs"),
                        picture: None,
                    },
                ],
            );
            dash::rule(ui, &theme);
            dash::section(ui, &theme, &s.t("dash-start-here"));
            if dash::actions(ui, &theme, &[format!("{} {}", ph::PLUS, s.t("email-add"))]).is_some()
            {
                pick = Some(dash::Pick::Action(0));
            }
            dash::rule(ui, &theme);
            dash::section(ui, &theme, &s.t("email-saved"));
            dash::grid(
                ui,
                &theme,
                "email-saved",
                saved.len(),
                &s.t("email-none"),
                |ui, i, w| {
                    let (id, name, detail, icon) = &saved[i];
                    if dash::item_button_icon(ui, &theme, *icon, name, detail, w).clicked() {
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
            id: "settings:email:new".into(),
        }),
        Some(dash::Pick::Open(id)) => cx.open("email", Some(OpenRequest::Connection { id })),
        Some(dash::Pick::Focus(tab_id)) => cx.actions.push(Action::FocusTab { tab_id }),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_figures_come_from_open_tabs_only() {
        let mut f = HashMap::new();
        f.insert("a".to_string(), (Some(42), Some(1)));
        f.insert("b".to_string(), (Some(8), None));
        f.insert("closed".to_string(), (Some(1000), Some(1000)));
        let open = vec!["email:a".to_string(), "email:b".to_string()];
        assert_eq!(sums(&f, &open), (Some(50), Some(1)));
        assert_eq!(sums(&f, &[]), (None, None));
    }
}
