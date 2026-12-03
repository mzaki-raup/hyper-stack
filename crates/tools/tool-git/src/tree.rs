//! The left tree: Workspace (File Status, History), Branches, Remotes,
//! Tags, Stashes (docs/tools/git-activity.md §5.3). Read-only in phase
//! 2; the verbs on its rows arrive with phase 3. A repository that has a
//! forge has a Forge section under them (the Forge addendum, FEAT-0163).

use std::path::PathBuf;
use std::sync::Arc;

use hs_core::i18n::I18n;
use hs_core::services::Services;
use hs_core::tool::{Action, ToastLevel, ToolContext};
use hs_git::{Branch, Remote, Stash};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use hs_ui::tree::TreeIcon;
use parking_lot::Mutex;

use crate::forge::Host;
use crate::forge_view::{self, Count, Dot, Section, SectionState};

type Slot<T> = Arc<Mutex<Option<T>>>;

/// Which centre view the Workspace section points at.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum View {
    #[default]
    Status,
    History,
    /// The working tree's files, to read, edit and add (FEAT-0101).
    Files,
    /// The forge's pull requests - GitLab's merge requests (FEAT-0163).
    PullRequests,
    /// The forge's issues.
    Issues,
    /// The checks of the head commit.
    Checks,
}

impl View {
    /// A view of the forge behind the repository rather than of the
    /// repository itself.
    pub fn is_forge(self) -> bool {
        matches!(self, View::PullRequests | View::Issues | View::Checks)
    }
}

/// Everything the tree lists, read in one go on the blocking pool.
#[derive(Debug, Default, Clone)]
pub struct Refs {
    pub branches: Vec<Branch>,
    pub remotes: Vec<Remote>,
    pub tags: Vec<String>,
    pub stashes: Vec<Stash>,
}

/// What the reader clicked.
pub enum Pick {
    View(View),
    Checkout(String),
    MergeInto(String),
    RebaseOnto(String),
    Rename(String),
    Delete(String),
    SetUpstream(String),
    PushBranch(String),
    /// `remote/branch`, checked out as a local tracking branch.
    CheckoutRemote(String),
    DeleteRemoteBranch {
        remote: String,
        branch: String,
    },
    FetchRemote(String),
    EditRemote(String),
    RemoveRemote(String),
    AddRemote,
    PushTag(String),
    DeleteTag(String),
    StashApply(String),
    StashPop(String),
    StashDrop(String),
    /// Read the forge again.
    ForgeRefresh,
}

#[derive(Default)]
pub struct Tree {
    root: Option<PathBuf>,
    pub refs: Refs,
    /// Moves when `refs` is read again, so what is built from the refs
    /// is built once per read (FEAT-0164).
    pub refs_rev: u64,
    slot: Slot<Result<Refs, String>>,
    pub view: View,
    open_branches: bool,
    open_remotes: bool,
    open_tags: bool,
    open_stashes: bool,
    open_forge: bool,
    /// The narrowest the Forge rows are whole, and what it was measured
    /// for: measured again only when one of those changes.
    forge_width: Option<(ForgeWidthKey, f32)>,
    /// Remotes whose branch list is unfolded.
    open_remote: Vec<String>,
}

impl Tree {
    pub fn set_root(&mut self, root: PathBuf) {
        *self = Self {
            root: Some(root),
            open_branches: true,
            open_remotes: true,
            open_tags: false,
            open_stashes: true,
            open_forge: true,
            ..Self::default()
        };
    }

    /// Read branches, remotes, tags and stashes again.
    pub fn refresh(&mut self, s: &Services) {
        let Some(root) = self.root.clone() else {
            return;
        };
        let slot = self.slot.clone();
        s.runtime.spawn_blocking(move || {
            let r = (|| -> Result<Refs, String> {
                Ok(Refs {
                    branches: hs_git::branches(&root).map_err(|e| e.to_string())?,
                    remotes: hs_git::write::remotes(&root).map_err(|e| e.to_string())?,
                    tags: hs_git::write::tags(&root).map_err(|e| e.to_string())?,
                    stashes: hs_git::write::stash_list(&root).map_err(|e| e.to_string())?,
                })
            })();
            *slot.lock() = Some(r);
        });
    }

    /// The narrowest the tree's rows can be with every Forge row whole:
    /// its label, and the count or the dot at its right edge (a label is
    /// never cut while the column could be wider). Measured when the
    /// language, the forge, a count or the font changes, not per frame;
    /// zero while the section has no rows.
    pub fn forge_min_width(&mut self, ui: &egui::Ui, i18n: &I18n, forge: &Section<'_>) -> f32 {
        let SectionState::Ready { pulls, issues, .. } = forge.state else {
            return 0.0;
        };
        let body = egui::TextStyle::Body.resolve(ui.style());
        let same = |key: &ForgeWidthKey| {
            key.locale == i18n.locale
                && key.host == forge.host
                && key.counts == [pulls, issues]
                && key.font == body.size.to_bits()
        };
        if let Some((key, width)) = &self.forge_width
            && same(key)
        {
            return *width;
        }
        let wide = |text: String, font: egui::FontId| {
            ui.painter()
                .layout_no_wrap(text, font, egui::Color32::WHITE)
                .size()
                .x
        };
        let count = |count: Option<Count>| {
            count.map_or(0.0, |c| wide(forge_view::count_label(c), TRAILING_FONT))
        };
        let [pulls_kind, issues_kind, checks_kind] = forge_view::kinds(forge.host);
        let width = [
            (pulls_kind.label, count(pulls)),
            (issues_kind.label, count(issues)),
            (checks_kind.label, TRAILING_MARK),
        ]
        .into_iter()
        .map(|(label, trailing)| kind_row_width(wide(i18n.t(label), body.clone()), trailing))
        .fold(0.0, f32::max)
        .ceil();
        let key = ForgeWidthKey {
            locale: i18n.locale.clone(),
            host: forge.host,
            counts: [pulls, issues],
            font: body.size.to_bits(),
        };
        self.forge_width = Some((key, width));
        width
    }

    fn poll(&mut self, cx: &mut ToolContext) {
        let got = self.slot.lock().take();
        match got {
            Some(Ok(r)) => {
                self.refs = r;
                self.refs_rev += 1;
            }
            Some(Err(e)) => cx.toast(ToastLevel::Error, e),
            None => {}
        }
    }

    /// `forge` is the repository's Forge section, when it has a forge.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        cx: &mut ToolContext,
        forge: Option<&Section<'_>>,
    ) -> Option<Pick> {
        // Read once for the whole tree rather than per row (FEAT-0084).
        let material = cx.services.settings.read().appearance.material_icons("git");
        let art = |kind: &str, glyph: &str| hs_ui::fileicons::item_icon(material, kind, glyph);
        self.poll(cx);
        let s = cx.services;
        let mut pick = None;
        let mut open_settings = false;
        // The current branch wears the dot the Checks row does, and says
        // it in the same words.
        let head_checks = match forge.map(|f| f.state) {
            Some(SectionState::Ready { checks, .. }) => Some(checks),
            _ => None,
        };
        egui::ScrollArea::vertical()
            .id_salt(ui.id().with("git-tree"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                section(ui, theme, &s.t("git-tree-workspace"), None);
                // The Workspace views are an item-kind column: larger
                // pictures, body text, each kind in its own colour (CR-0074).
                for (view, kind, icon, rgb, key) in [
                    (
                        View::Status,
                        "source-control",
                        ph::FILES,
                        [0xf0, 0x50, 0x33],
                        "git-tree-file-status",
                    ),
                    (
                        View::History,
                        "history",
                        ph::CLOCK_COUNTER_CLOCKWISE,
                        [0x5c, 0x6b, 0xc0],
                        "git-tree-history",
                    ),
                    (
                        View::Files,
                        "workspace",
                        ph::FOLDERS,
                        [0xf9, 0xa8, 0x25],
                        "git-tree-files",
                    ),
                ] {
                    let colour = egui::Color32::from_rgb(rgb[0], rgb[1], rgb[2]);
                    let picture = art(kind, icon);
                    if kind_row(ui, theme, self.view == view, &picture, colour, &s.t(key)).clicked()
                    {
                        self.view = view;
                        pick = Some(Pick::View(view));
                    }
                }
                let n = self.refs.branches.iter().filter(|b| !b.remote).count();
                if section(
                    ui,
                    theme,
                    &s.t("git-tree-branches"),
                    Some((n, &mut self.open_branches)),
                ) {
                    for b in self.refs.branches.iter().filter(|b| !b.remote) {
                        let mut label = b.name.clone();
                        if b.ahead > 0 {
                            label.push_str(&format!(" \u{2191}{}", b.ahead));
                        }
                        if b.behind > 0 {
                            label.push_str(&format!(" \u{2193}{}", b.behind));
                        }
                        let icon = if b.current {
                            art("", ph::CHECK)
                        } else {
                            art("branch", ph::GIT_BRANCH)
                        };
                        let checks = head_checks.filter(|_| b.current);
                        let r = row_art_trailing(
                            ui,
                            theme,
                            b.current,
                            &icon,
                            &label,
                            b.upstream.as_deref(),
                            checks.map_or(Trailing::None, |dot| dot_trailing(theme, dot)),
                        )
                        .on_hover_text(&b.subject);
                        // The dot's colour in words, under the subject;
                        // worked out only when asked.
                        let r = match checks {
                            Some(dot) if r.hovered() => {
                                r.on_hover_text(forge_view::dot_tip(&s.i18n, dot))
                            }
                            _ => r,
                        };
                        if r.double_clicked() && !b.current {
                            pick = Some(Pick::Checkout(b.name.clone()));
                        }
                        r.context_menu(|ui| {
                            let name = b.name.clone();
                            if !b.current
                                && ui
                                    .button(format!("{} {}", ph::SIGN_IN, s.t("git-menu-checkout")))
                                    .clicked()
                            {
                                pick = Some(Pick::Checkout(name.clone()));
                                ui.close();
                            }
                            if !b.current
                                && ui
                                    .button(format!(
                                        "{} {}",
                                        ph::GIT_MERGE,
                                        s.t("git-menu-merge-into")
                                    ))
                                    .clicked()
                            {
                                pick = Some(Pick::MergeInto(name.clone()));
                                ui.close();
                            }
                            if !b.current
                                && ui
                                    .button(format!(
                                        "{} {}",
                                        ph::GIT_FORK,
                                        s.t("git-menu-rebase-onto")
                                    ))
                                    .clicked()
                            {
                                pick = Some(Pick::RebaseOnto(name.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(format!(
                                    "{} {}",
                                    ph::UPLOAD_SIMPLE,
                                    s.t("git-menu-push-branch")
                                ))
                                .clicked()
                            {
                                pick = Some(Pick::PushBranch(name.clone()));
                                ui.close();
                            }
                            if ui
                                .button(format!("{} {}", ph::LINK, s.t("git-menu-set-upstream")))
                                .clicked()
                            {
                                pick = Some(Pick::SetUpstream(name.clone()));
                                ui.close();
                            }
                            if ui
                                .button(format!("{} {}", ph::PENCIL_SIMPLE, s.t("git-menu-rename")))
                                .clicked()
                            {
                                pick = Some(Pick::Rename(name.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if !b.current
                                && ui
                                    .button(format!("{} {}", ph::TRASH, s.t("git-menu-delete")))
                                    .clicked()
                            {
                                pick = Some(Pick::Delete(name));
                                ui.close();
                            }
                        });
                    }
                }
                let n = self.refs.remotes.len();
                if section(
                    ui,
                    theme,
                    &s.t("git-tree-remotes"),
                    Some((n, &mut self.open_remotes)),
                ) {
                    for r in &self.refs.remotes {
                        let open = self.open_remote.contains(&r.name);
                        let icon = if open {
                            ph::CARET_DOWN
                        } else {
                            ph::CARET_RIGHT
                        };
                        let resp = row(ui, theme, false, icon, &r.name, Some(&r.url));
                        if resp.clicked() {
                            if open {
                                self.open_remote.retain(|n| n != &r.name);
                            } else {
                                self.open_remote.push(r.name.clone());
                            }
                        }
                        resp.context_menu(|ui| {
                            if ui
                                .button(format!(
                                    "{} {}",
                                    ph::CLOUD_ARROW_DOWN,
                                    s.t("git-menu-fetch-remote")
                                ))
                                .clicked()
                            {
                                pick = Some(Pick::FetchRemote(r.name.clone()));
                                ui.close();
                            }
                            if ui
                                .button(format!(
                                    "{} {}",
                                    ph::PENCIL_SIMPLE,
                                    s.t("git-menu-edit-remote")
                                ))
                                .clicked()
                            {
                                pick = Some(Pick::EditRemote(r.name.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(format!("{} {}", ph::TRASH, s.t("git-menu-remove-remote")))
                                .clicked()
                            {
                                pick = Some(Pick::RemoveRemote(r.name.clone()));
                                ui.close();
                            }
                        });
                        if open {
                            let prefix = format!("{}/", r.name);
                            for b in self
                                .refs
                                .branches
                                .iter()
                                .filter(|b| b.remote && b.name.starts_with(&prefix))
                            {
                                ui.horizontal(|ui| {
                                    ui.add_space(16.0);
                                    let resp = row_art(
                                        ui,
                                        theme,
                                        false,
                                        &art("remote", ph::CLOUD),
                                        &b.name[prefix.len()..],
                                        None,
                                    )
                                    .on_hover_text(&b.subject);
                                    resp.context_menu(|ui| {
                                        if ui
                                            .button(format!(
                                                "{} {}",
                                                ph::SIGN_IN,
                                                s.t("git-menu-checkout")
                                            ))
                                            .clicked()
                                        {
                                            pick = Some(Pick::CheckoutRemote(b.name.clone()));
                                            ui.close();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(format!(
                                                "{} {}",
                                                ph::TRASH,
                                                s.t("git-menu-delete-remote-branch")
                                            ))
                                            .clicked()
                                        {
                                            pick = Some(Pick::DeleteRemoteBranch {
                                                remote: r.name.clone(),
                                                branch: b.name[prefix.len()..].to_string(),
                                            });
                                            ui.close();
                                        }
                                    });
                                });
                            }
                        }
                    }
                    if row(
                        ui,
                        theme,
                        false,
                        ph::PLUS,
                        &s.t("git-menu-add-remote"),
                        None,
                    )
                    .clicked()
                    {
                        pick = Some(Pick::AddRemote);
                    }
                }
                let n = self.refs.tags.len();
                if section(
                    ui,
                    theme,
                    &s.t("git-tree-tags"),
                    Some((n, &mut self.open_tags)),
                ) {
                    for t in &self.refs.tags {
                        row_art(ui, theme, false, &art("tag", ph::TAG), t, None).context_menu(
                            |ui| {
                                if ui
                                    .button(format!(
                                        "{} {}",
                                        ph::UPLOAD_SIMPLE,
                                        s.t("git-menu-push-tag")
                                    ))
                                    .clicked()
                                {
                                    pick = Some(Pick::PushTag(t.clone()));
                                    ui.close();
                                }
                                ui.separator();
                                if ui
                                    .button(format!("{} {}", ph::TRASH, s.t("git-menu-delete-tag")))
                                    .clicked()
                                {
                                    pick = Some(Pick::DeleteTag(t.clone()));
                                    ui.close();
                                }
                            },
                        );
                    }
                }
                let n = self.refs.stashes.len();
                if section(
                    ui,
                    theme,
                    &s.t("git-tree-stashes"),
                    Some((n, &mut self.open_stashes)),
                ) {
                    for st in &self.refs.stashes {
                        row_art(
                            ui,
                            theme,
                            false,
                            &art("stash", ph::ARCHIVE),
                            &st.message,
                            Some(&st.id),
                        )
                        .context_menu(|ui| {
                            if ui
                                .button(format!("{} {}", ph::STACK, s.t("git-menu-stash-apply")))
                                .clicked()
                            {
                                pick = Some(Pick::StashApply(st.id.clone()));
                                ui.close();
                            }
                            if ui
                                .button(format!(
                                    "{} {}",
                                    ph::TRAY_ARROW_UP,
                                    s.t("git-menu-stash-pop")
                                ))
                                .clicked()
                            {
                                pick = Some(Pick::StashPop(st.id.clone()));
                                ui.close();
                            }
                            ui.separator();
                            if ui
                                .button(format!("{} {}", ph::TRASH, s.t("git-menu-stash-drop")))
                                .clicked()
                            {
                                pick = Some(Pick::StashDrop(st.id.clone()));
                                ui.close();
                            }
                        });
                    }
                }
                if let Some(forge) = forge {
                    let asked = forge_section(
                        ui,
                        theme,
                        &s.i18n,
                        material,
                        forge,
                        self.view,
                        &mut self.open_forge,
                    );
                    match asked {
                        Some(ForgePick::View(view)) => {
                            self.view = view;
                            pick = Some(Pick::View(view));
                        }
                        Some(ForgePick::Refresh) => pick = Some(Pick::ForgeRefresh),
                        Some(ForgePick::Settings) => open_settings = true,
                        None => {}
                    }
                }
            });
        if open_settings {
            cx.actions.push(Action::RunCommand {
                id: forge_view::SETTINGS_COMMAND.into(),
            });
        }
        pick
    }
}

/// What a click in the Forge section asks for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ForgePick {
    View(View),
    Refresh,
    /// Open Settings → Git, where the credential is.
    Settings,
}

/// The Forge section (docs/tools/git-activity.md, the Forge addendum):
/// its head with Refresh, then Pull Requests and Issues with their open
/// counts and Checks with the head's dot - or the one line that says the
/// forge is being asked, or its refusal with Open Settings.
fn forge_section(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    material: bool,
    forge: &Section<'_>,
    view: View,
    open: &mut bool,
) -> Option<ForgePick> {
    let mut pick = None;
    let (band, shown) = section_head(ui, theme, &i18n.t("git-forge"), Some(open));
    if head_action(
        ui,
        theme,
        band,
        ph::ARROWS_CLOCKWISE,
        &i18n.t("git-forge-refresh-tip"),
        !forge.busy,
    ) {
        pick = Some(ForgePick::Refresh);
    }
    if !shown {
        return pick;
    }
    match forge.state {
        SectionState::Loading => {
            note_row(
                ui,
                theme,
                ph::HOURGLASS,
                theme.text_muted,
                &i18n.t("git-forge-loading"),
            );
        }
        SectionState::Failed(error) => {
            let sentence = hs_core::fmt::sentence(error);
            note_wrapped(ui, theme, ph::WARNING, theme.warning, &sentence);
            ui.add_space(hs_ui::form::PANE_GAP);
            hs_ui::form::centred_row(ui, |ui| {
                ui.add_space(hs_ui::form::PANE_MARGIN);
                if hs_ui::form::button(ui, theme, ph::GEAR, &i18n.t("git-forge-open-settings"))
                    .clicked()
                {
                    pick = Some(ForgePick::Settings);
                }
            });
            ui.add_space(hs_ui::form::PANE_GAP);
        }
        SectionState::Ready {
            pulls,
            issues,
            checks,
        } => {
            let [pulls_kind, issues_kind, checks_kind] = forge_view::kinds(forge.host);
            for (kind, count) in [(pulls_kind, pulls), (issues_kind, issues)] {
                let count = count.map(forge_view::count_label);
                let trailing = match &count {
                    Some(text) => Trailing::Text(text),
                    None => Trailing::None,
                };
                let picture = hs_ui::fileicons::item_icon(material, kind.kind, kind.glyph);
                if kind_row_trailing(
                    ui,
                    theme,
                    view == kind.view,
                    &picture,
                    kind.colour,
                    &i18n.t(kind.label),
                    trailing,
                )
                .clicked()
                {
                    pick = Some(ForgePick::View(kind.view));
                }
            }
            let picture =
                hs_ui::fileicons::item_icon(material, checks_kind.kind, checks_kind.glyph);
            let row = kind_row_trailing(
                ui,
                theme,
                view == checks_kind.view,
                &picture,
                checks_kind.colour,
                &i18n.t(checks_kind.label),
                dot_trailing(theme, checks),
            );
            if row.clicked() {
                pick = Some(ForgePick::View(checks_kind.view));
            }
            // The dot's colour, or why the checks could not be read, said
            // in words; worked out only when asked.
            if row.hovered() {
                row.tip(forge_view::dot_tip(i18n, checks));
            }
        }
    }
    pick
}

/// A section heading; with a count and an open flag it folds. Returns
/// whether its rows are to be drawn.
fn section(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    fold: Option<(usize, &mut bool)>,
) -> bool {
    match fold {
        Some((count, open)) => {
            let (rect, shown) = section_head(ui, theme, title, Some(open));
            ui.painter().text(
                egui::pos2(rect.right() - 8.0, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                count.to_string(),
                egui::FontId::proportional(12.0),
                theme.text_muted,
            );
            shown
        }
        None => section_head(ui, theme, title, None).1,
    }
}

/// A section heading's band, caret and title; what goes at its right
/// edge - a count, an action - is the caller's. Returns the band and
/// whether the section's rows are to be drawn.
fn section_head(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    fold: Option<&mut bool>,
) -> (egui::Rect, bool) {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 26.0), egui::Sense::click());
    ui.painter().rect_filled(rect, 0.0, theme.surface);
    let mut x = rect.left() + 8.0;
    let open = match fold {
        Some(open) => {
            if resp.clicked() {
                *open = !*open;
            }
            let caret = if *open {
                ph::CARET_DOWN
            } else {
                ph::CARET_RIGHT
            };
            ui.painter().text(
                egui::pos2(x, rect.center().y),
                egui::Align2::LEFT_CENTER,
                caret,
                egui::FontId::proportional(12.0),
                theme.text_muted,
            );
            x += 16.0;
            *open
        }
        None => true,
    };
    ui.painter().text(
        egui::pos2(x, rect.center().y),
        egui::Align2::LEFT_CENTER,
        title,
        egui::FontId::proportional(13.0),
        theme.text,
    );
    (rect, open)
}

/// A section heading's own action at its right edge: an icon with a
/// tooltip, drawn muted and not clickable while it cannot act. Returns
/// whether it was clicked.
fn head_action(
    ui: &mut egui::Ui,
    theme: &Theme,
    band: egui::Rect,
    icon: &str,
    tip: &str,
    enabled: bool,
) -> bool {
    let side = band.height() - 4.0;
    let at = egui::Rect::from_center_size(
        egui::pos2(band.right() - 6.0 - side / 2.0, band.center().y),
        egui::Vec2::splat(side),
    );
    let sense = if enabled {
        egui::Sense::click()
    } else {
        egui::Sense::hover()
    };
    let resp = ui.interact(at, ui.id().with(("head-action", icon)), sense);
    let hot = enabled && resp.hovered();
    if hot {
        ui.painter().rect_filled(at, 4.0, theme.surface_hover);
    }
    let colour = if hot {
        theme.accent
    } else if enabled {
        theme.text_muted
    } else {
        theme.text_muted.linear_multiply(0.5)
    };
    ui.painter().text(
        at.center(),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(13.0),
        colour,
    );
    resp.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, tip));
    let clicked = enabled && resp.clicked();
    resp.tip(tip);
    clicked
}

/// What a row carries at its right edge. The row's label ends before it.
#[derive(Clone, Copy)]
enum Trailing<'a> {
    None,
    /// A count, muted.
    Text(&'a str),
    /// A state, as a dot in its colour.
    Dot(egui::Color32),
    /// Something to say that is not a state: a glyph in its colour.
    Mark(&'static str, egui::Color32),
}

/// What is known of the head's checks, at a row's right edge: a dot in
/// the state's colour - muted while nothing is known or nothing ran - or
/// the warning mark when the read was refused, which is not "nothing
/// ran".
fn dot_trailing(theme: &Theme, dot: Dot<'_>) -> Trailing<'static> {
    match dot {
        Dot::Unread => Trailing::Dot(theme.text_muted),
        Dot::Read(state) => Trailing::Dot(forge_view::tone_colour(theme, forge_view::tone(state))),
        Dot::Refused(_) => Trailing::Mark(ph::WARNING, theme.warning),
    }
}

/// What the Forge rows' narrowest whole width was measured for.
struct ForgeWidthKey {
    locale: String,
    host: Host,
    counts: [Option<Count>; 2],
    font: u32,
}

/// The font of a row's count.
const TRAILING_FONT: egui::FontId = egui::FontId::proportional(12.0);
/// The gap between a row's edge, what is at its right edge, and its label.
const TRAILING_EDGE: f32 = 8.0;
/// The room a [`Trailing::Mark`] takes; a dot takes less.
const TRAILING_MARK: f32 = 14.0;
/// The picture of an item-kind row, and where its label starts.
const KIND_PICTURE: f32 = 20.0;
const KIND_LABEL_LEFT: f32 = 18.0 + KIND_PICTURE;

/// How wide an item-kind row is with a label `label` wide and
/// `trailing` at its right edge both whole.
fn kind_row_width(label: f32, trailing: f32) -> f32 {
    KIND_LABEL_LEFT + label + trailing + 2.0 * TRAILING_EDGE
}

/// Paint `trailing` at the right edge of `rect` and return the rectangle
/// that is left for the row's label.
fn paint_trailing(
    ui: &egui::Ui,
    theme: &Theme,
    rect: egui::Rect,
    trailing: Trailing,
) -> egui::Rect {
    const EDGE: f32 = TRAILING_EDGE;
    let taken = match trailing {
        Trailing::None => return rect,
        Trailing::Text(text) => ui
            .painter()
            .text(
                egui::pos2(rect.right() - EDGE, rect.center().y),
                egui::Align2::RIGHT_CENTER,
                text,
                TRAILING_FONT,
                theme.text_muted,
            )
            .width(),
        Trailing::Dot(colour) => {
            let r = forge_view::DOT_RADIUS;
            ui.painter().circle_filled(
                egui::pos2(rect.right() - EDGE - r, rect.center().y),
                r,
                colour,
            );
            r * 2.0
        }
        Trailing::Mark(glyph, colour) => {
            ui.painter().text(
                egui::pos2(rect.right() - EDGE - TRAILING_MARK / 2.0, rect.center().y),
                egui::Align2::CENTER_CENTER,
                glyph,
                egui::FontId::proportional(13.0),
                colour,
            );
            TRAILING_MARK
        }
    };
    egui::Rect::from_min_max(
        rect.min,
        egui::pos2(rect.right() - taken - EDGE * 2.0, rect.bottom()),
    )
}

/// A line of a section that is not a row to click: the forge being
/// asked, or its refusal. One line, cut with an ellipsis where the
/// column is narrower than the sentence.
/// A note whose sentence is shown whole, wrapped at the column's width:
/// a refusal cut to one row with an ellipsis does not say what went wrong
/// (seen on screen, 2026-12-03: "The server refused the cre…").
fn note_wrapped(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: &str,
    icon_colour: egui::Color32,
    text: &str,
) {
    let font = egui::FontId::proportional(13.0);
    let width = (ui.available_width() - 40.0).max(0.0);
    let galley = ui
        .painter()
        .layout(text.to_string(), font.clone(), theme.text_muted, width);
    let height = (galley.size().y + 8.0).max(24.0);
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(ui.available_width(), height),
        egui::Sense::hover(),
    );
    let p = ui.painter().with_clip_rect(rect);
    p.text(
        egui::pos2(rect.left() + 12.0, rect.top() + 12.0),
        egui::Align2::LEFT_CENTER,
        icon,
        font,
        icon_colour,
    );
    p.galley(
        egui::pos2(rect.left() + 32.0, rect.top() + 4.0),
        galley,
        theme.text_muted,
    );
}

fn note_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: &str,
    icon_colour: egui::Color32,
    text: &str,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::hover());
    let p = ui.painter().with_clip_rect(rect);
    p.text(
        egui::pos2(rect.left() + 12.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        icon,
        egui::FontId::proportional(13.0),
        icon_colour,
    );
    let mut job = egui::text::LayoutJob::simple_singleline(
        text.to_string(),
        egui::FontId::proportional(13.0),
        theme.text_muted,
    );
    job.wrap = egui::text::TextWrapping {
        max_width: (rect.width() - 40.0).max(0.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    let galley = p.layout_job(job);
    p.galley(
        egui::pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
        galley,
        theme.text_muted,
    );
    resp
}

fn row(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    icon: &str,
    label: &str,
    detail: Option<&str>,
) -> egui::Response {
    row_art(
        ui,
        theme,
        selected,
        &TreeIcon::Glyph(icon.to_string()),
        label,
        detail,
    )
}

/// A row of an item-kind column (CR-0074): a 20 px picture - the
/// Material one, or the glyph in the kind's `colour` - and the label in
/// body text, in a 30 px row.
fn kind_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    icon: &TreeIcon,
    colour: egui::Color32,
    label: &str,
) -> egui::Response {
    kind_row_trailing(ui, theme, selected, icon, colour, label, Trailing::None)
}

/// [`kind_row`] with a count or a state dot at its right edge.
fn kind_row_trailing(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    icon: &TreeIcon,
    colour: egui::Color32,
    label: &str,
    trailing: Trailing,
) -> egui::Response {
    const PICTURE: f32 = KIND_PICTURE;
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 30.0), egui::Sense::click());
    let fill = if selected {
        theme.accent.linear_multiply(0.30)
    } else if resp.hovered() {
        theme.surface_hover
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 3.0, fill);
    let p = ui.painter().with_clip_rect(rect);
    let label_clip = paint_trailing(ui, theme, rect, trailing);
    let centre = egui::pos2(rect.left() + 10.0 + PICTURE / 2.0, rect.center().y);
    match icon {
        TreeIcon::Glyph(g) => {
            p.text(
                centre,
                egui::Align2::CENTER_CENTER,
                g,
                egui::FontId::proportional(PICTURE),
                colour,
            );
        }
        TreeIcon::Image(src) => {
            egui::Image::new(src.clone())
                .fit_to_exact_size(egui::Vec2::splat(PICTURE))
                .paint_at(
                    ui,
                    egui::Rect::from_center_size(centre, egui::Vec2::splat(PICTURE)),
                );
        }
    }
    let body = egui::TextStyle::Body.resolve(ui.style());
    let galley = p.layout_no_wrap(label.to_string(), body, theme.text);
    p.with_clip_rect(label_clip).galley(
        egui::pos2(
            rect.left() + KIND_LABEL_LEFT,
            rect.center().y - galley.size().y / 2.0,
        ),
        galley,
        theme.text,
    );
    resp
}

/// [`row`] whose icon may be a Material picture rather than a glyph
/// (FEAT-0084). The picture is painted in the same 20 px slot the glyph
/// uses, so a row is the same height and the labels stay aligned whether
/// the activity has Material icons on or off.
fn row_art(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    icon: &TreeIcon,
    label: &str,
    detail: Option<&str>,
) -> egui::Response {
    row_art_trailing(ui, theme, selected, icon, label, detail, Trailing::None)
}

/// [`row_art`] with a count or a state dot at its right edge.
fn row_art_trailing(
    ui: &mut egui::Ui,
    theme: &Theme,
    selected: bool,
    icon: &TreeIcon,
    label: &str,
    detail: Option<&str>,
    trailing: Trailing,
) -> egui::Response {
    let (rect, resp) =
        ui.allocate_exact_size(egui::vec2(ui.available_width(), 24.0), egui::Sense::click());
    let fill = if selected {
        theme.accent.linear_multiply(0.30)
    } else if resp.hovered() {
        theme.surface_hover
    } else {
        egui::Color32::TRANSPARENT
    };
    ui.painter().rect_filled(rect, 3.0, fill);
    let p = ui.painter().with_clip_rect(rect);
    let label_clip = paint_trailing(ui, theme, rect, trailing);
    match icon {
        TreeIcon::Glyph(g) => {
            p.text(
                egui::pos2(rect.left() + 12.0, rect.center().y),
                egui::Align2::LEFT_CENTER,
                g,
                egui::FontId::proportional(13.0),
                theme.text_muted,
            );
        }
        TreeIcon::Image(src) => {
            let size = egui::Vec2::splat(15.0);
            let at = egui::Rect::from_center_size(
                egui::pos2(rect.left() + 12.0 + size.x / 2.0, rect.center().y),
                size,
            );
            egui::Image::new(src.clone())
                .fit_to_exact_size(size)
                .paint_at(ui, at);
        }
    }
    let text = match detail {
        Some(d) => format!("{label}  {d}"),
        None => label.to_string(),
    };
    let galley = p.layout_no_wrap(text, egui::FontId::proportional(13.0), theme.text);
    p.with_clip_rect(label_clip).galley(
        egui::pos2(rect.left() + 32.0, rect.center().y - galley.size().y / 2.0),
        galley,
        theme.text,
    );
    resp
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge::{CheckState, Host};
    use crate::forge_view::Count;
    use crate::forge_view::testing::Screen;

    fn ready(host: Host, checks: Option<CheckState>) -> Section<'static> {
        seen(host, Dot::Read(checks))
    }

    fn seen(host: Host, checks: Dot<'static>) -> Section<'static> {
        Section {
            host,
            state: SectionState::Ready {
                pulls: Some(Count { n: 3, more: false }),
                issues: Some(Count { n: 50, more: true }),
                checks,
            },
            busy: false,
        }
    }

    /// The section drawn once the layout has settled, as its lines.
    fn lines(screen: &mut Screen, section: &Section<'_>, open: &mut bool) -> Vec<String> {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        screen
            .text(|ui| {
                forge_section(ui, &theme, &i18n, false, section, View::Status, open);
            })
            .lines()
            .map(str::to_string)
            .collect()
    }

    /// What a click on the text that contains `needle` asks for.
    fn click(screen: &mut Screen, section: &Section<'_>, needle: &str) -> Option<ForgePick> {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut open = true;
        let mut pick = None;
        screen.click(needle, |ui| {
            let asked = forge_section(ui, &theme, &i18n, false, section, View::Status, &mut open);
            pick = asked.or(pick.take());
        });
        pick
    }

    #[test]
    fn the_forge_section_lists_its_rows_with_their_counts() {
        let mut screen = Screen::new();
        let got = lines(&mut screen, &ready(Host::Forgejo, None), &mut true);
        for want in ["Forge", "Pull Requests", "3", "Issues", "50+", "Checks"] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        // Every row leads with a glyph, the head has its Refresh.
        for glyph in [
            ph::GIT_PULL_REQUEST,
            ph::BUG,
            ph::LIST_CHECKS,
            ph::ARROWS_CLOCKWISE,
        ] {
            assert!(got.iter().any(|l| l == glyph), "{got:?}");
        }
        // GitLab's are merge requests.
        let got = lines(&mut screen, &ready(Host::GitLab, None), &mut true);
        assert!(got.iter().any(|l| l == "Merge Requests"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Pull Requests"), "{got:?}");
        // A list that was refused on its own has its row and no count.
        let partly = Section {
            host: Host::GitHub,
            state: SectionState::Ready {
                pulls: Some(Count { n: 3, more: false }),
                issues: None,
                checks: Dot::Read(None),
            },
            busy: false,
        };
        let got = lines(&mut screen, &partly, &mut true);
        assert!(got.iter().any(|l| l == "Issues"), "{got:?}");
        assert!(!got.iter().any(|l| l == "50+" || l == "0"), "{got:?}");
    }

    #[test]
    fn the_forge_section_says_it_is_asking_and_says_a_refusal_with_open_settings() {
        let mut screen = Screen::new();
        let loading = Section {
            host: Host::Forgejo,
            state: SectionState::Loading,
            busy: true,
        };
        let got = lines(&mut screen, &loading, &mut true);
        assert!(got.iter().any(|l| l == "Asking the forge…"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Checks"), "no rows yet: {got:?}");
        // Refresh waits for the read that is on its way.
        assert_eq!(click(&mut screen, &loading, ph::ARROWS_CLOCKWISE), None);

        let failed = Section {
            host: Host::Forgejo,
            state: SectionState::Failed("the server refused the credentials (401)"),
            busy: false,
        };
        let got = lines(&mut screen, &failed, &mut true);
        assert!(
            got.iter()
                .any(|l| l.starts_with("The server refused the credentials")),
            "one line, sentence case: {got:?}"
        );
        assert!(!got.iter().any(|l| l == "Checks"), "no rows: {got:?}");
        assert_eq!(
            click(&mut screen, &failed, "Open Settings"),
            Some(ForgePick::Settings)
        );
        assert_eq!(
            click(&mut screen, &failed, ph::ARROWS_CLOCKWISE),
            Some(ForgePick::Refresh)
        );
        // Refresh is the head's own action: the click does not fold the
        // section under it.
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut open = true;
        screen.click(ph::ARROWS_CLOCKWISE, |ui| {
            forge_section(ui, &theme, &i18n, false, &failed, View::Status, &mut open);
        });
        assert!(open);
    }

    #[test]
    fn a_forge_row_opens_its_view_and_the_head_folds_the_section() {
        let mut screen = Screen::new();
        let section = ready(Host::Forgejo, Some(CheckState::Success));
        for (label, view) in [
            ("Pull Requests", View::PullRequests),
            ("Issues", View::Issues),
            ("Checks", View::Checks),
        ] {
            assert_eq!(
                click(&mut screen, &section, label),
                Some(ForgePick::View(view))
            );
            assert!(view.is_forge());
        }
        assert!(!View::Status.is_forge() && !View::History.is_forge() && !View::Files.is_forge());
        // Folded: the head alone, Refresh still on it.
        let mut open = false;
        let got = lines(&mut screen, &section, &mut open);
        assert!(got.iter().any(|l| l == "Forge"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Checks"), "{got:?}");
        // A click on the head unfolds it.
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        screen.click("Forge", |ui| {
            forge_section(ui, &theme, &i18n, false, &section, View::Status, &mut open);
        });
        assert!(open);
    }

    #[test]
    fn the_checks_row_and_the_current_branch_wear_the_same_dot() {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut screen = Screen::new();
        for (checks, colour) in [
            (Some(CheckState::Success), theme.success),
            (Some(CheckState::Failed), theme.error),
            (Some(CheckState::Pending), theme.warning),
            (Some(CheckState::Running), theme.warning),
            (Some(CheckState::Warning), theme.warning),
            (Some(CheckState::Cancelled), theme.text_muted),
            (None, theme.text_muted),
        ] {
            let section = ready(Host::Forgejo, checks);
            let dots = screen.dots(|ui| {
                forge_section(ui, &theme, &i18n, false, &section, View::Status, &mut true);
            });
            assert_eq!(dots, vec![colour], "{checks:?}");
            // The branch row's dot is that colour, at its right edge.
            let trailing = dot_trailing(&theme, Dot::Read(checks));
            let icon = TreeIcon::Glyph(ph::CHECK.to_string());
            let dots = screen.dots(|ui| {
                row_art_trailing(
                    ui,
                    &theme,
                    true,
                    &icon,
                    "main",
                    Some("origin/main"),
                    trailing,
                );
            });
            assert_eq!(dots, vec![colour], "{checks:?}");
        }
        // A row without a dot paints none.
        let icon = TreeIcon::Glyph(ph::GIT_BRANCH.to_string());
        let dots = screen.dots(|ui| {
            row_art(ui, &theme, false, &icon, "topic", None);
        });
        assert!(dots.is_empty());
    }

    /// A refused read of the checks is not "nothing ran": the row wears
    /// the warning mark in place of the dot, and the tooltip is the
    /// refusal. Before the first answer the dot is the muted one, and the
    /// tooltip says the checks are being read.
    #[test]
    fn a_refused_checks_read_is_told_apart_from_no_checks() {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let refused = seen(
            Host::GitHub,
            Dot::Refused("not allowed (403): Resource not accessible by integration"),
        );
        let got = lines(&mut screen, &refused, &mut true);
        assert!(got.iter().any(|l| l == ph::WARNING), "the mark: {got:?}");
        let dots = screen.dots(|ui| {
            forge_section(ui, &theme, &i18n, false, &refused, View::Status, &mut true);
        });
        assert!(dots.is_empty(), "and no dot");
        let SectionState::Ready { checks, .. } = refused.state else {
            unreachable!()
        };
        assert_eq!(
            forge_view::dot_tip(&i18n, checks),
            "The checks could not be read: Not allowed (403): Resource not accessible by integration"
        );
        assert_eq!(
            forge_view::dot_tip(&i18n, Dot::Read(None)),
            "No checks have run for this commit."
        );
        assert_eq!(
            forge_view::dot_tip(&i18n, Dot::Read(Some(CheckState::Warning))),
            "The head commit's checks: Warning"
        );
        assert_eq!(
            forge_view::dot_tip(&i18n, Dot::Unread),
            "Reading the checks…"
        );
        // The current branch's row wears the same mark.
        let icon = TreeIcon::Glyph(ph::CHECK.to_string());
        let text = screen.text(|ui| {
            row_art_trailing(
                ui,
                &theme,
                true,
                &icon,
                "main",
                None,
                dot_trailing(&theme, checks),
            );
        });
        assert!(text.lines().any(|l| l == ph::WARNING), "{text}");
        let unread = seen(Host::GitHub, Dot::Unread);
        let dots = screen.dots(|ui| {
            forge_section(ui, &theme, &i18n, false, &unread, View::Status, &mut true);
        });
        assert_eq!(dots, vec![theme.text_muted]);
    }

    /// At the width the tree's column is held to, every Forge row's label
    /// ends before the count or the dot at its right edge: "Merge
    /// Requests" beside "50+" is whole.
    #[test]
    fn at_its_narrowest_the_column_shows_every_forge_label_whole() {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let wide = Section {
            host: Host::GitLab,
            state: SectionState::Ready {
                pulls: Some(Count { n: 50, more: true }),
                issues: Some(Count { n: 150, more: true }),
                checks: Dot::Read(Some(CheckState::Running)),
            },
            busy: false,
        };
        let mut tree = Tree::default();
        let mut width = 0.0;
        let rects = screen.rects(|ui| {
            width = tree.forge_min_width(ui, &i18n, &wide);
            let column = egui::Rect::from_min_size(ui.min_rect().min, egui::vec2(width, 400.0));
            ui.scope_builder(egui::UiBuilder::new().max_rect(column), |ui| {
                forge_section(ui, &theme, &i18n, false, &wide, View::Status, &mut true);
            });
        });
        assert!(width > 0.0);
        let rect = |text: &str| {
            rects
                .iter()
                .find(|(t, _)| t == text)
                .map(|(_, r)| *r)
                .unwrap_or_else(|| panic!("{text} is not drawn: {rects:?}"))
        };
        for (label, trailing) in [("Merge Requests", "50+"), ("Issues", "150+")] {
            assert!(
                rect(label).right() <= rect(trailing).left(),
                "{label} runs under {trailing}"
            );
        }
        assert!(rect("Checks").right() <= width - TRAILING_MARK);
        // The widest row is what the column is held to, to the pixel.
        let widest = rect("Merge Requests").width();
        assert!(width >= kind_row_width(widest, rect("50+").width()));
        assert!(width < kind_row_width(widest, rect("50+").width()) + 1.0);
        // Measured once: the same section again is a comparison.
        tree.forge_width.as_mut().unwrap().1 = -1.0;
        screen.rects(|ui| {
            assert_eq!(tree.forge_min_width(ui, &i18n, &wide), -1.0);
        });
        // No rows, no width to hold.
        let loading = Section {
            host: Host::GitLab,
            state: SectionState::Loading,
            busy: true,
        };
        screen.rects(|ui| {
            assert_eq!(tree.forge_min_width(ui, &i18n, &loading), 0.0);
        });
    }
}
