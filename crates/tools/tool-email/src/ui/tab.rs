//! One server's tab (§3.3): the header band is the shell's; this is the
//! toolbar, the list column and the message column beside it.

use hs_core::tool::{Action, CommandDescriptor, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use super::EmailTool;
use super::list::{ListAsk, addresses_text, received_text, size_text};
use crate::runner::{Cmd, Status};

/// The tab's body.
pub fn body(tool: &mut EmailTool, ui: &mut egui::Ui, cx: &mut ToolContext) {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    if tool.state.conn_id.is_none() {
        form::pane(ui, |ui| {
            form::note(ui, &theme, ph::PLUGS_CONNECTED, &s.t("email-pick-hint"))
        });
        return;
    }
    if let Some(e) = tool.conn_error.clone() {
        form::pane(ui, |ui| {
            form::note(ui, &theme, ph::WARNING, &hs_core::fmt::sentence(&e));
            ui.add_space(form::ROW_GAP);
            if form::button(ui, &theme, ph::ARROWS_CLOCKWISE, &s.t("email-retry")).clicked() {
                tool.connect(s);
            }
        });
        return;
    }
    let Some(status) = tool.session.as_ref().map(|x| x.status()) else {
        return;
    };
    match status {
        Status::Connecting => {
            form::pane(ui, |ui| {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(
                        s.i18n
                            .t_args("email-connecting", &[("server", &tool.address)]),
                    );
                });
            });
            return;
        }
        Status::Failed(e) => {
            let said = e.sentence(&s.i18n, &tool.list.product, &tool.list.server);
            form::pane(ui, |ui| {
                form::note(ui, &theme, ph::WARNING, &said);
                ui.add_space(form::ROW_GAP);
                form::centred_row(ui, |ui| {
                    if form::button(ui, &theme, ph::ARROWS_CLOCKWISE, &s.t("email-retry")).clicked()
                    {
                        tool.connect(s);
                    }
                    if form::button(ui, &theme, ph::PENCIL_SIMPLE, &s.t("email-edit-connection"))
                        .clicked()
                        && let Some(id) = &tool.state.conn_id
                    {
                        cx.actions.push(Action::RunCommand {
                            id: format!("settings:connection:{id}"),
                        });
                    }
                });
            });
            return;
        }
        Status::Ready => {}
    }
    if let Some(session) = &tool.session {
        tool.list.caps = session.caps();
    }
    // The list (§4.2), left, resizable and hideable; the message beside
    // it, where long content has room (owner, 2026-11-07).
    let mut ask = None;
    if tool.state.list {
        let width = ui.available_width();
        egui::Panel::left(ui.id().with("email-list"))
            .resizable(true)
            .default_size((width * 0.6).max(420.0))
            .size_range(360.0..=(width - 280.0).max(360.0))
            .show(ui, |ui| {
                form::pane(ui, |ui| {
                    ask = tool.list.show(ui, &theme, &s.i18n);
                });
            });
    }
    form::pane(ui, |ui| message(tool, ui, cx, &theme));
    if let (Some(ListAsk::Read(mut q)), Some(session)) = (ask, &tool.session) {
        // A list read from its first page takes Messages per Page as
        // Settings has it now; paging keeps the page size it started with.
        if q.start == 0 {
            q.limit = u64::from(s.settings.read().email.page_size.clamp(10, 500));
        }
        tool.list.ask(session, q);
    }
}

/// The message column (§3.3). This item draws the picked message's facts
/// from its row; the message itself is read by FEAT-0149.
fn message(tool: &EmailTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    form::subsection(ui, theme, &s.t("email-message"));
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    let Some(m) = tool.list.selected() else {
        form::note(ui, theme, ph::ENVELOPE_OPEN, &s.t("email-pick-message"));
        return;
    };
    let colour = hs_ui::icons::conn_icon(&tool.kind, "")
        .brand()
        .unwrap_or(theme.accent);
    form::centred_row(ui, |ui| {
        ui.label(egui::RichText::new(ph::ENVELOPE).color(colour).size(18.0));
        ui.add(egui::Label::new(egui::RichText::new(&m.subject).strong().size(16.0)).wrap());
    });
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    let mut facts = vec![
        (s.t("email-fact-from"), m.from.shown().to_string()),
        (s.t("email-fact-to"), addresses_text(&m.to)),
    ];
    for (key, list) in [("email-fact-cc", &m.cc), ("email-fact-bcc", &m.bcc)] {
        if !list.is_empty() {
            facts.push((s.t(key), addresses_text(list)));
        }
    }
    facts.push((s.t("email-fact-date"), received_text(m)));
    facts.push((s.t("email-fact-size"), size_text(m.size)));
    if !m.tags.is_empty() {
        facts.push((s.t("email-fact-tags"), m.tags.join(", ")));
    }
    form::detail_table(
        ui,
        theme,
        "email-message-facts",
        facts.iter().map(|(k, v)| (k.as_str(), v.as_str())),
    );
}

/// The review-only assistant (ADR-019). Its context is the server's
/// product and counts; no subject, recipient or body (§4.6, §6).
pub fn assistant_column(
    tool: &mut EmailTool,
    outer: &mut egui::Ui,
    panel: Option<egui::Rect>,
    cx: &mut ToolContext,
) {
    if !tool.assistant.open {
        return;
    }
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    tool.assistant.set_context("Email", context(tool));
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
            // Review-only: nothing it writes is inserted anywhere.
            tool.assistant.can_insert = false;
            tool.assistant.ui(ui, s, &theme, "Email");
        });
}

/// The assistant's context: the server and its counts, nothing of a
/// message.
fn context(tool: &EmailTool) -> String {
    let info = tool.session.as_ref().map(|x| x.info()).unwrap_or_default();
    let mut text = format!(
        "Mail catcher: {} ({})",
        tool.conn_name,
        if info.product.is_empty() {
            hs_core::connections::kind_label(&tool.kind).to_string()
        } else {
            info.label()
        }
    );
    if let Some((total, unread)) = tool.list.counts() {
        text.push_str(&format!(", {total} messages"));
        if let Some(u) = unread {
            text.push_str(&format!(", {u} unread"));
        }
    }
    text
}

/// The main toolbar (§3.3): the List toggle first, then Refresh. Live and
/// the write verbs arrive with FEAT-0150.
pub fn toolbar(tool: &mut EmailTool, ui: &mut egui::Ui, cx: &mut ToolContext) {
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    hs_ui::toolbar::toggle(
        ui,
        &theme,
        &mut tool.state.list,
        ph::SIDEBAR_SIMPLE,
        &s.t("email-list"),
    )
    .tip(s.t("email-list-tip"));
    let can_refresh = tool.conn_error.is_some()
        || tool
            .session
            .as_ref()
            .is_some_and(|x| !matches!(x.status(), Status::Connecting));
    if hs_ui::toolbar::btn_enabled(
        ui,
        &theme,
        can_refresh,
        ph::ARROWS_CLOCKWISE,
        &s.t("email-refresh"),
    )
    .tip(s.t("email-refresh-tip"))
    .clicked()
    {
        run_command(tool, "email.refresh", cx);
    }
}

/// The palette commands of §9 this item has.
pub fn commands() -> Vec<CommandDescriptor> {
    let c = |id: &str, title: &str, key: Option<&str>| CommandDescriptor {
        id: id.into(),
        title: title.into(),
        shortcut_action: key.map(String::from),
    };
    vec![
        c("email.refresh", "Email: Refresh", Some("run.alt")),
        c("email.search", "Email: Search…", Some("email.search")),
        c("email.list", "Email: Show or Hide the List", None),
        c("email.add", "Email: Add Mail Server…", None),
        c("email.ai", "Email: AI Assistant", None),
    ]
}

pub fn run_command(tool: &mut EmailTool, id: &str, cx: &mut ToolContext) -> bool {
    match id {
        "email.refresh" | "run.alt" => {
            match tool.session.as_ref().map(|x| x.status()) {
                // A session that is up re-reads its facts and the page.
                Some(Status::Ready) => {
                    if let Some(session) = &tool.session
                        && session.send(Cmd::Refresh)
                    {
                        tool.list.load = super::list::Load::Loading;
                    }
                }
                Some(Status::Connecting) => {}
                // A failed one, or none, starts again.
                _ => tool.connect(cx.services),
            }
            true
        }
        "email.search" => {
            tool.state.list = true;
            tool.list.focus_search = true;
            true
        }
        "email.list" => {
            tool.state.list = !tool.state.list;
            true
        }
        "email.add" => {
            cx.actions.push(Action::RunCommand {
                id: "settings:email:new".into(),
            });
            true
        }
        "email.ai" => {
            tool.assistant.toggle("Email");
            true
        }
        _ => false,
    }
}
