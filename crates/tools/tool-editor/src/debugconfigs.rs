//! Edit Debug Configurations (FEAT-0197): the Debug button's own dialog.
//!
//! The user's configurations are the project's `.hyperstack/debug.json`,
//! changed here through a form and dragged into order; the ones made
//! from the build files are listed under them, read and dragged into the
//! order the Debug button lists them in, and copied to be changed.

use std::path::PathBuf;

use hs_core::tool::{ToastLevel, ToolContext};
use hs_dap::adapters::{self, LaunchConfig, OwnConfig};
use hs_ui::egui;
use hs_ui::form::Mark;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt as _;

use crate::EditorTool;

/// The dialog's width and the height its two columns share: the run
/// configurations' dialog's, so the two read as one family.
const DIALOG_WIDTH: f32 = 960.0;
const FORM_HEIGHT: f32 = 420.0;
const LIST_WIDTH: f32 = 250.0;
/// Room the form leaves its scroll bar.
const SCROLL_ROOM: f32 = 14.0;

/// The dialog's state: both lists as they are being changed.
pub(crate) struct Dialog {
    /// The folder whose `debug.json` this is.
    root: PathBuf,
    /// Whether the folder is a saved project: the generated ones' order
    /// is kept with the project.
    saved_project: bool,
    own: Vec<OwnConfig>,
    generated: Vec<LaunchConfig>,
    /// The row in front: the user's own in order, then the generated.
    at: usize,
    /// The row Delete was clicked on, until it is confirmed.
    deleting: Option<usize>,
    /// A generated row was dragged: Save keeps the new order.
    reordered: bool,
}

/// Put the configurations made from the build files in the order the
/// user dragged them into: the ones `order` names first, as it names
/// them; the rest after, as the build has them.
pub(crate) fn in_order(generated: &mut [LaunchConfig], order: &[String]) {
    generated.sort_by_key(|c| {
        order
            .iter()
            .position(|label| *label == c.label)
            .unwrap_or(usize::MAX)
    });
}

/// What a generated configuration starts, for its row of facts: a main
/// class or a program, whichever its adapter is given.
fn program_of(launch: &LaunchConfig) -> String {
    ["mainClass", "program", "module"]
        .iter()
        .find_map(|k| launch.arguments.get(*k).and_then(|v| v.as_str()))
        .unwrap_or_default()
        .to_string()
}

impl EditorTool {
    /// Open Edit Debug Configurations for the project in front.
    pub(crate) fn edit_debug_configs(&mut self, cx: &mut ToolContext) {
        let s = cx.services;
        let Some(root) = self.projects[self.active].root.clone() else {
            cx.toast(ToastLevel::Info, s.t("debug-configs-need-folder"));
            return;
        };
        // The list the Debug button shows, made again for this folder.
        self.configs(s);
        let saved_project = s.projects.read().by_root(&root).is_some();
        self.rb.debug_dialog = Some(Dialog {
            own: adapters::own_configs(&root),
            generated: self.rb.launches.clone(),
            root,
            saved_project,
            at: 0,
            deleting: None,
            reordered: false,
        });
    }

    /// Draw the dialog while it is open, and save on Save.
    pub(crate) fn debug_configs_dialog(&mut self, ui: &egui::Ui, cx: &mut ToolContext) {
        let Some(mut d) = self.rb.debug_dialog.take() else {
            return;
        };
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let bug = || Mark::glyph(ph::BUG, Some(theme.error));
        let mut save = false;
        let mut cancel = false;
        let mut open_file = false;
        let id = self.id.with("debug-configurations");
        let modal = egui::Modal::new(id).show(ui.ctx(), |ui| {
            ui.set_width(DIALOG_WIDTH);
            ui.heading(s.t("debug-picker-title"));
            ui.add_space(hs_ui::form::ROW_GAP / 2.0);
            hs_ui::form::hint(ui, &theme, &s.t("debug-configs-about"));
            ui.add_space(hs_ui::form::ROW_GAP);
            ui.horizontal_wrapped(|ui| {
                if hs_ui::form::button(ui, &theme, ph::PLUS, &s.t("editor-configs-add")).clicked() {
                    d.own.push(OwnConfig {
                        label: s.t("debug-configs-new-name"),
                        request: "launch".into(),
                        ..OwnConfig::default()
                    });
                    d.at = d.own.len() - 1;
                }
                ui.add_space(hs_ui::form::BUTTON_GAP - ui.spacing().item_spacing.x);
                if hs_ui::form::button(ui, &theme, ph::PENCIL_SIMPLE, &s.t("debug-edit-config"))
                    .tip(s.t("debug-edit-config-tip"))
                    .clicked()
                {
                    open_file = true;
                }
            });
            ui.add_space(hs_ui::form::PANE_GAP);
            ui.separator();
            ui.add_space(hs_ui::form::PANE_GAP);
            let rows = d.own.len() + d.generated.len();
            d.at = d.at.min(rows.saturating_sub(1));
            let size = egui::vec2(ui.available_width(), FORM_HEIGHT);
            let across = egui::Layout::left_to_right(egui::Align::Min);
            ui.allocate_ui_with_layout(size, across, |ui| {
                ui.vertical(|ui| {
                    ui.set_width(LIST_WIDTH);
                    egui::ScrollArea::vertical()
                        .id_salt("debug-configs-list")
                        .max_height(FORM_HEIGHT)
                        .auto_shrink([false, true])
                        .show(ui, |ui| {
                            ui.spacing_mut().item_spacing.y = hs_ui::form::MENU_ROW_GAP;
                            if rows == 0 {
                                hs_ui::form::hint(ui, &theme, &s.t("debug-configs-empty"));
                            }
                            // The row in front, by where it is: a dragged
                            // row stays the one in front.
                            let mut pick = None;
                            let mut moved: Option<(bool, usize, usize)> = None;
                            let mut own = hs_ui::reorder::Reorder::new("debug-configs-own");
                            for (i, c) in d.own.iter().enumerate() {
                                let name = if c.label.trim().is_empty() {
                                    s.t("editor-configs-unnamed")
                                } else {
                                    c.label.clone()
                                };
                                let clicked = own.row(ui, i, |ui| {
                                    hs_ui::form::mark_selectable(ui, i == d.at, bug(), name)
                                        .clicked()
                                });
                                if clicked {
                                    pick = Some(i);
                                }
                            }
                            if let Some((from, to)) = own.finish(ui, theme.accent) {
                                moved = Some((true, from, to));
                            }
                            if !d.generated.is_empty() {
                                ui.add_space(hs_ui::form::ROW_GAP);
                                hs_ui::form::subsection(
                                    ui,
                                    &theme,
                                    &s.t("editor-configs-generated"),
                                );
                                ui.separator();
                            }
                            let mut made = hs_ui::reorder::Reorder::new("debug-configs-generated");
                            for (i, c) in d.generated.iter().enumerate() {
                                let at = d.own.len() + i;
                                let clicked = made.row(ui, i, |ui| {
                                    hs_ui::form::mark_selectable(
                                        ui,
                                        at == d.at,
                                        bug(),
                                        c.label.clone(),
                                    )
                                    .tip(c.adapter.clone())
                                    .clicked()
                                });
                                if clicked {
                                    pick = Some(at);
                                }
                            }
                            if let Some((from, to)) = made.finish(ui, theme.accent) {
                                moved = Some((false, from, to));
                            }
                            if let Some((mine, from, to)) = moved {
                                // Where the row lands once it is taken out.
                                let landed = if to > from { to - 1 } else { to };
                                let base = if mine { 0 } else { d.own.len() };
                                let front = d.at.checked_sub(base);
                                if mine {
                                    hs_ui::reorder::move_item(&mut d.own, from, to);
                                } else {
                                    hs_ui::reorder::move_item(&mut d.generated, from, to);
                                    d.reordered = true;
                                }
                                if front == Some(from) {
                                    d.at = base + landed;
                                }
                            }
                            if let Some(at) = pick {
                                d.at = at;
                            }
                        });
                });
                ui.separator();
                ui.vertical(|ui| {
                    let form = egui::ScrollArea::vertical()
                        .id_salt(("debug-config-form", d.at < d.own.len()))
                        .max_height(FORM_HEIGHT)
                        .auto_shrink([false, true]);
                    if rows == 0 {
                        return;
                    }
                    if d.at >= d.own.len() {
                        // Read, not edited: it follows the build files.
                        let mut copy = false;
                        form.show(ui, |ui| {
                            ui.set_width(ui.available_width() - SCROLL_ROOM);
                            let c = &d.generated[d.at - d.own.len()];
                            hs_ui::form::hint(ui, &theme, &s.t("debug-configs-generated-about"));
                            ui.add_space(hs_ui::form::ROW_GAP);
                            let request = s.t(if c.request == "attach" {
                                "debug-configs-attach"
                            } else {
                                "debug-configs-launch"
                            });
                            let program = program_of(c);
                            let folder = c.cwd.to_string_lossy();
                            let (name_l, adapter_l, request_l, program_l, folder_l) = (
                                s.t("editor-configs-name"),
                                s.t("debug-configs-adapter"),
                                s.t("debug-configs-request"),
                                s.t(if c.adapter == crate::debug::JAVA_ADAPTER {
                                    "debug-configs-main-class"
                                } else {
                                    "debug-configs-program"
                                }),
                                s.t("editor-configs-folder"),
                            );
                            let mut facts = vec![
                                (name_l.as_str(), c.label.as_str()),
                                (adapter_l.as_str(), c.adapter.as_str()),
                                (request_l.as_str(), request.as_str()),
                            ];
                            if !program.is_empty() {
                                facts.push((program_l.as_str(), program.as_str()));
                            }
                            facts.push((folder_l.as_str(), folder.as_ref()));
                            hs_ui::form::detail_table(ui, &theme, "debug-config-generated", facts);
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
                            let c = &d.generated[d.at - d.own.len()];
                            let name = s
                                .i18n
                                .t_args("editor-configs-copy-name", &[("name", &c.label)]);
                            d.own.push(adapters::own_of(c, name));
                            d.at = d.own.len() - 1;
                        }
                        return;
                    }
                    form.show(ui, |ui| {
                        ui.set_width(ui.available_width() - SCROLL_ROOM);
                        let at = d.at;
                        let c = &mut d.own[at];
                        hs_ui::form::field_grid(ui, "debug-config-form", |ui| {
                            hs_ui::form::label(ui, &s.t("editor-configs-name"));
                            hs_ui::form::text_field(ui, &mut c.label, "");
                            ui.end_row();
                            hs_ui::form::label(ui, &s.t("debug-configs-adapter"));
                            hs_ui::form::mark_combo(
                                ui,
                                hs_ui::form::growing_combo(
                                    ui,
                                    egui::Id::new("debug-config-adapter"),
                                )
                                .width(260.0),
                                bug(),
                                c.adapter.clone(),
                                |ui| {
                                    for a in adapters::ADAPTERS {
                                        hs_ui::form::mark_selectable_value(
                                            ui,
                                            &mut c.adapter,
                                            a.id.to_string(),
                                            bug(),
                                            format!("{}  ({})", a.id, a.languages.join(", ")),
                                        );
                                    }
                                },
                            );
                            ui.end_row();
                            hs_ui::form::label(ui, &s.t("debug-configs-request"));
                            hs_ui::form::centred_row(ui, |ui| {
                                for (value, key) in [
                                    ("launch", "debug-configs-launch"),
                                    ("attach", "debug-configs-attach"),
                                ] {
                                    if ui.radio(c.request == value, s.t(key)).clicked() {
                                        c.request = value.to_string();
                                    }
                                    ui.add_space(
                                        hs_ui::form::OPTION_GAP - ui.spacing().item_spacing.x,
                                    );
                                }
                            });
                            ui.end_row();
                            let java = c.adapter == crate::debug::JAVA_ADAPTER;
                            hs_ui::form::label(
                                ui,
                                &s.t(if java {
                                    "debug-configs-main-class"
                                } else {
                                    "debug-configs-program"
                                }),
                            );
                            hs_ui::form::text_field(
                                ui,
                                &mut c.program,
                                &s.t(if java {
                                    "debug-configs-main-class-hint"
                                } else {
                                    "debug-configs-program-hint"
                                }),
                            );
                            ui.end_row();
                            hs_ui::form::label(ui, &s.t("debug-configs-args"));
                            hs_ui::form::text_field(
                                ui,
                                &mut c.args,
                                &s.t("debug-configs-args-hint"),
                            );
                            ui.end_row();
                            hs_ui::form::label(ui, &s.t("editor-configs-folder"));
                            hs_ui::form::text_field(
                                ui,
                                &mut c.cwd,
                                &s.t("editor-configs-folder-hint"),
                            );
                            ui.end_row();
                        });
                        ui.add_space(hs_ui::form::ROW_GAP);
                        hs_ui::form::hint(ui, &theme, &s.t("debug-configs-more"));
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
            ui.add_space(hs_ui::form::ROW_GAP);
            let complete = d
                .own
                .iter()
                .all(|c| !c.label.trim().is_empty() && !c.adapter.trim().is_empty());
            if !complete {
                hs_ui::form::hint(ui, &theme, &s.t("debug-configs-incomplete"));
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
            let name = d.own.get(i).map(|c| c.label.clone()).unwrap_or_default();
            match hs_ui::dialog::confirm(
                ui.ctx(),
                &theme,
                "debug-configs-delete",
                &s.t("editor-configs-delete-title"),
                &s.i18n
                    .t_args("editor-configs-delete-body", &[("name", &name)]),
                &s.t("delete"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    if i < d.own.len() {
                        d.own.remove(i);
                    }
                    d.at = d.at.saturating_sub(usize::from(d.at > 0 && d.at >= i));
                    d.deleting = None;
                }
                hs_ui::dialog::DialogResult::Cancel => d.deleting = None,
                hs_ui::dialog::DialogResult::Open => {}
            }
        } else if modal.should_close() {
            cancel = true;
        }
        if open_file {
            // The file itself, for what the form does not show; made
            // with the usual template when the project has none.
            let path = d.root.join(".hyperstack").join("debug.json");
            if !path.exists() {
                let file = self.doc().path.clone();
                let _ = std::fs::create_dir_all(d.root.join(".hyperstack"));
                let _ = std::fs::write(&path, adapters::template(&d.root, file.as_deref()));
            }
            self.open_path(path, None, cx);
            return;
        }
        if save {
            // The file is written only when it has, or had, something.
            let had = d.root.join(".hyperstack").join("debug.json").exists();
            if (had || !d.own.is_empty())
                && let Err(e) = adapters::write_own(&d.root, &d.own)
            {
                cx.toast(
                    ToastLevel::Error,
                    s.i18n
                        .t_args("debug-configs-save-failed", &[("error", &e.to_string())]),
                );
                self.rb.debug_dialog = Some(d);
                return;
            }
            if d.reordered && d.saved_project {
                let entry = s.projects.read().by_root(&d.root).cloned();
                if let Some(mut e) = entry {
                    e.debug_order = d.generated.iter().map(|c| c.label.clone()).collect();
                    if let Err(err) = s.projects.write().upsert(e) {
                        cx.toast(ToastLevel::Error, err.to_string());
                    }
                }
            }
            cx.toast(ToastLevel::Success, s.t("debug-configs-saved"));
            return;
        }
        if !cancel {
            self.rb.debug_dialog = Some(d);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FEAT-0197: the generated debug configurations keep the order the
    /// user dragged them into; one it does not name follows.
    #[test]
    fn generated_debug_configurations_keep_the_users_order() {
        let c = |label: &str| LaunchConfig {
            label: label.into(),
            adapter: "java-debug".into(),
            request: "launch".into(),
            arguments: Default::default(),
            build: None,
            cwd: PathBuf::new(),
            origin: adapters::Origin::Generated,
        };
        let mut list = vec![c("Debug a"), c("Debug b"), c("Debug c")];
        in_order(
            &mut list,
            &["Debug c".into(), "gone".into(), "Debug a".into()],
        );
        let labels: Vec<&str> = list.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Debug c", "Debug a", "Debug b"]);

        let mut java = c("Debug a");
        java.arguments
            .insert("mainClass".into(), "shop.batch.Nightly".into());
        assert_eq!(program_of(&java), "shop.batch.Nightly");
        assert_eq!(program_of(&c("x")), "");
    }
}
