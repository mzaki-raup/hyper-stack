//! The sidebar (§3.2): Add Hop Project, then the saved projects, each with
//! the Hop mark, its name and its path, a grip to reorder, and a right-click
//! menu of Open, Edit and Delete (confirmed, CR-0067); under them the saved
//! Hop Servers (§4.9.3), with the shared connection row and its menu.

use hs_core::tool::{Action, OpenRequest, ToastLevel, ToolContext};
use hs_ui::dialog::{self, DialogResult};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use super::EtlTool;
use crate::project;

pub fn show(tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    if form::sidebar_head(
        ui,
        &theme,
        &s.t("etl-projects"),
        &[form::SideAction {
            icon: ph::PLUS,
            label: &s.t("etl-add"),
            tip: "",
        }],
    )
    .is_some()
    {
        cx.actions.push(Action::RunCommand {
            id: "settings:etl:new".into(),
        });
    }
    let list = project::list(s);
    let rows: Vec<(String, String, String)> = list
        .read()
        .all()
        .iter()
        .map(|p| (p.id.clone(), p.label(), p.root.display().to_string()))
        .collect();
    let mut open: Option<String> = None;
    let mut edit: Option<String> = None;
    egui::ScrollArea::vertical()
        .id_salt("etl-projects")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if rows.is_empty() {
                form::note(ui, &theme, ph::LIGHTBULB, &s.t("etl-none"));
            }
            let mut reorder = hs_ui::reorder::Reorder::new("etl-projects");
            for (i, (id, name, root)) in rows.iter().enumerate() {
                let selected = tool.state.project_id.as_deref() == Some(id.as_str());
                reorder.row(ui, i, |ui| {
                    let row =
                        form::conn_list_row(ui, &theme, selected, super::mark(), name, Some(root))
                            .tip(s.t("etl-open"));
                    if row.clicked() {
                        open = Some(id.clone());
                    }
                    row.context_menu(|ui| {
                        if form::menu_item(ui, ph::ARROW_RIGHT, &s.t("etl-menu-open")).clicked() {
                            open = Some(id.clone());
                            ui.close();
                        }
                        if form::menu_item(ui, ph::PENCIL_SIMPLE, &s.t("etl-menu-edit")).clicked() {
                            edit = Some(id.clone());
                            ui.close();
                        }
                        if form::menu_item(ui, ph::TRASH, &s.t("etl-menu-delete")).clicked() {
                            tool.confirm_delete = Some(id.clone());
                            ui.close();
                        }
                    });
                });
                ui.add_space(2.0);
            }
            if let Some((from, to)) = reorder.finish(ui, theme.accent) {
                if let Err(e) = list.write().reorder(from, to) {
                    cx.toast(ToastLevel::Error, e.to_string());
                }
                ui.ctx().request_repaint();
            }
            servers(tool, ui, cx, &theme);
        });
    // Delete asks first: it removes the entry from this list and nothing
    // from the disk.
    if let Some(id) = tool.confirm_delete.clone() {
        let name = rows
            .iter()
            .find(|(rid, ..)| *rid == id)
            .map(|(_, n, _)| n.clone())
            .unwrap_or_default();
        match dialog::confirm(
            ui.ctx(),
            &theme,
            "etl-delete-project",
            &s.t("etl-delete-title"),
            &s.i18n.t_args("etl-delete-body", &[("name", &name)]),
            &s.t("etl-menu-delete"),
            &s.t("cancel"),
            true,
        ) {
            DialogResult::Ok => {
                tool.confirm_delete = None;
                match list.write().remove(&id) {
                    Ok(()) => {
                        super::dashboard::FIGURES.lock().remove(&id);
                        crate::recent::forget_project(s, &id);
                        project::notify_changed(s);
                        // Its tabs go with it (BUG-0139).
                        cx.actions.push(Action::CloseTabsShowing {
                            item: super::project_uri(&id),
                        });
                    }
                    Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
                }
            }
            DialogResult::Cancel => tool.confirm_delete = None,
            DialogResult::Open => {}
        }
    }
    if let Some(id) = edit {
        cx.actions.push(Action::RunCommand {
            id: format!("settings:etl:{id}"),
        });
    }
    // A project has one tab: the shell focuses it if it is open.
    if let Some(id) = open
        && (tool.server.is_some() || tool.state.project_id.as_deref() != Some(id.as_str()))
    {
        cx.open(
            "etl",
            Some(OpenRequest::File {
                uri: super::project_uri(&id),
                line: None,
            }),
        );
    }
    true
}

/// The saved Hop Servers under the projects (§4.9.3): Add Hop Server, then
/// each server with the Hop mark, its name and its address.
fn servers(tool: &mut EtlTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    ui.add_space(form::ROW_GAP);
    if form::sidebar_head(
        ui,
        theme,
        &s.t("settings-etl-servers"),
        &[form::SideAction {
            icon: ph::PLUS,
            label: &s.t("etl-server-add"),
            tip: "",
        }],
    )
    .is_some()
    {
        cx.actions.push(Action::RunCommand {
            id: "settings:etl-server:new".into(),
        });
    }
    let profiles: Vec<(String, String, String, bool)> = s
        .connections
        .read()
        .of_etl_kinds()
        .map(|c| {
            let f = crate::server::profile::HopFields::from_table(&c.fields);
            (
                c.id.clone(),
                c.name.clone(),
                crate::server::profile::short(&f.url),
                c.pinned,
            )
        })
        .collect();
    if profiles.is_empty() {
        form::note(ui, theme, ph::LIGHTBULB, &s.t("etl-server-none"));
        return;
    }
    let mut reorder = hs_ui::reorder::Reorder::new("etl-servers");
    let mut open: Option<String> = None;
    let mut pin: Option<(String, bool)> = None;
    let mut edit: Option<String> = None;
    let mut remove: Option<String> = None;
    for (i, (id, name, address, pinned)) in profiles.iter().enumerate() {
        let selected = tool.server.as_ref().map(|v| v.conn_id.as_str()) == Some(id.as_str());
        reorder.row(ui, i, |ui| {
            let row = form::connection_row(
                ui,
                theme,
                selected,
                super::server::mark(),
                name,
                Some(address),
                *pinned,
                form::RowMenuLabels {
                    pin: &s.t("conn-pin-home"),
                    unpin: &s.t("conn-unpin-home"),
                    edit: &s.t("conn-edit"),
                    remove: &s.t("conn-remove"),
                },
            );
            if row.response.tip(s.t("etl-server-open")).clicked() && !selected {
                open = Some(id.clone());
            }
            if let Some(p) = row.pin {
                pin = Some((id.clone(), p));
            }
            if row.edit {
                edit = Some(id.clone());
            }
            if row.remove {
                remove = Some(id.clone());
            }
        });
        ui.add_space(2.0);
    }
    if let Some((id, p)) = pin
        && let Err(e) = s.connections.write().set_pinned(&id, p)
    {
        cx.toast(ToastLevel::Error, e.to_string());
    }
    if let Some(id) = edit {
        cx.actions.push(Action::RunCommand {
            id: format!("settings:connection:{id}"),
        });
    }
    // Remove From List: the shell asks first (FEAT-0094).
    if let Some(id) = remove {
        cx.actions.push(Action::RunCommand {
            id: format!("connection:remove:{id}"),
        });
    }
    if let Some((from, to)) = reorder.finish(ui, theme.accent) {
        if let Err(e) = s
            .connections
            .write()
            .reorder(hs_core::connections::ETL_KINDS, from, to)
        {
            cx.toast(ToastLevel::Error, e.to_string());
        }
        ui.ctx().request_repaint();
    }
    // A server has one tab: the shell focuses it if it is open.
    if let Some(id) = open {
        cx.open("etl", Some(OpenRequest::Connection { id }));
    }
}
