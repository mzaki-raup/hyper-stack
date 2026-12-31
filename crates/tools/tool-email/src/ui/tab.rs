//! One server's tab (§3.3): the header band is the shell's; this is the
//! toolbar, the list column and the message column beside it.

use hs_core::tool::{Action, CommandDescriptor, OpenRequest, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

use super::list::ListAsk;
use super::message::{Ask, Lazy, MessageView};
use super::{EmailTool, Saves};
use crate::guard::Verb;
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
        if tool.list.mailboxes.is_empty() {
            tool.list.mailboxes = session.mailboxes();
        }
    }
    // The list (§4.2), left, resizable and hideable; the message beside
    // it, where long content has room (owner, 2026-11-07).
    let mut ask = None;
    if tool.state.list {
        let width = ui.available_width();
        let message_min = super::message::min_width(ui, &s.i18n);
        let (default, widest) = list_widths(width, message_min);
        // The width a pane too narrow for both columns gives the list is
        // kept apart from the one it has otherwise: the app's first frame
        // is drawn in a narrower window, and a restored tab would keep the
        // list's minimum from it for good.
        let roomy = fits_both(width, message_min);
        egui::Panel::left(ui.id().with(("email-list", roomy)))
            .resizable(true)
            .default_size(default)
            .size_range(LIST_MIN..=widest)
            .show(ui, |ui| {
                form::pane(ui, |ui| {
                    ask = tool.list.show(ui, &theme, &s.i18n);
                });
            });
    }
    form::pane(ui, |ui| message(tool, ui, cx, &theme));
    if ask == Some(ListAsk::Delete) {
        super::writes::request(tool, Verb::Delete, cx);
        return;
    }
    if let (Some(ListAsk::Read(mut q)), Some(session)) = (ask, &tool.session) {
        // A list read from its first page takes Messages per Page as
        // Settings has it now; paging keeps the page size it started with.
        if q.start == 0 {
            q.limit = u64::from(s.settings.read().email.page_size.clamp(10, 500));
        }
        tool.list.ask(session, q);
    }
}

/// The narrowest the list column goes.
const LIST_MIN: f32 = 360.0;

/// The list column's width when first shown and the widest it may be
/// dragged, in a pane `width` wide: six tenths of the pane, but never so
/// wide that the message column beside it falls under `message_min`, the
/// width that shows its five sub-tabs whole (BUG-0124). The list's own
/// minimum wins in a pane too narrow for both.
fn list_widths(width: f32, message_min: f32) -> (f32, f32) {
    let widest = (width - message_min).max(LIST_MIN);
    ((width * 0.6).max(420.0).min(widest), widest)
}

/// Whether a pane `width` wide holds the list at its minimum beside a
/// message column of `message_min`.
fn fits_both(width: f32, message_min: f32) -> bool {
    width >= LIST_MIN + message_min
}

/// The message column (§3.3, §4.3): the picked message, read when it is
/// picked; its asks go to the session, to a Job or to the Browser.
fn message(tool: &mut EmailTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    form::subsection(ui, theme, &s.t("email-message"));
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    // The view follows the list's pick, by id.
    let picked = tool.list.selected_id.clone();
    if picked.as_deref() != tool.message.as_ref().map(|m| m.id.as_str()) {
        if let Some(old) = &tool.message {
            old.forget(ui.ctx());
        }
        tool.message = picked.as_deref().map(|id| {
            let st = s.settings.read();
            MessageView::new(
                id,
                Theme::from_settings(&st.appearance).dark,
                st.editor.font_size,
            )
        });
    }
    let Some(view) = &mut tool.message else {
        form::note(ui, theme, ph::ENVELOPE_OPEN, &s.t("email-pick-message"));
        return;
    };
    let Some(session) = &tool.session else {
        return;
    };
    if !view.asked {
        view.asked = session.send(Cmd::Message(view.id.clone()));
        // Mailpit marks a message read when it is read; on a protected
        // server the tab says so once rather than pretend the read is free
        // of effect (§6).
        if view.asked
            && tool.guard.protected.is_some()
            && session.caps().read_flag == crate::provider::ReadFlag::ReadAndUnread
            && !tool.read_note_given
        {
            tool.read_note_given = true;
            cx.toast(
                hs_core::tool::ToastLevel::Info,
                s.i18n
                    .t_args("email-read-note", &[("product", &tool.list.product)]),
            );
        }
    }
    let caps = session.caps();
    // The web view is above everything egui draws, this tab's own dialogs
    // too.
    view.covered = tool.dialog.is_some() || tool.comparing.is_some();
    let colour = hs_ui::icons::conn_icon(&tool.kind, "")
        .brand()
        .unwrap_or(theme.accent);
    let limit = u64::from(s.settings.read().email.preview_mb.max(1)) * 1024 * 1024;
    let ask = view
        .show(
            ui,
            theme,
            &s.i18n,
            caps,
            [&tool.list.product, &tool.list.server],
            colour,
            limit,
        )
        .or_else(|| view.queued.take());
    let id = view.id.clone();
    match ask {
        Some(Ask::Retry) => {
            view.load = Lazy::Loading;
            view.asked = session.send(Cmd::Message(id));
        }
        Some(Ask::Raw) => {
            if session.send(Cmd::Raw(id)) {
                view.raw = Lazy::Loading;
            }
        }
        Some(Ask::Part(part)) => {
            if !session.send(Cmd::Part(id, part)) {
                // Asked again next frame.
                view.image = None;
            }
        }
        Some(Ask::InlinePart(part)) => {
            if !session.send(Cmd::Part(id, part.clone())) {
                // Asked again next frame.
                view.inline_unsent(&part);
            }
        }
        Some(Ask::RemoteImages(urls)) => {
            fetch_remote_images(s, urls, limit, view.remote_done.clone());
        }
        Some(Ask::Browser) => {
            // The server's own address; a credential is never in it, so a
            // server with basic auth is answered by the Browser's sign-in.
            if let Some(url) = session.provider().and_then(|p| p.rendered_url(&id)) {
                cx.open("browser", Some(OpenRequest::Url { url }));
            }
        }
        Some(Ask::Compare) => {
            tool.comparing = view
                .read()
                .map(|read| super::compare::CompareDialog::new(&read, &tool.list.summaries, s));
        }
        Some(Ask::OpenLink(url)) => cx.open("browser", Some(OpenRequest::Url { url })),
        Some(Ask::SaveRaw) => {
            let name = format!("{}.eml", short_name(view));
            save(tool.saves.clone(), s, &tool.list, session, name, move |p| {
                Box::pin(async move { p.raw(&id).await })
            });
        }
        Some(Ask::SavePart(i)) => {
            let Some(a) = view
                .message
                .as_ref()
                .and_then(|m| m.attachments.get(i).cloned())
            else {
                return;
            };
            let name = if a.file_name.is_empty() {
                "attachment".to_string()
            } else {
                a.file_name.clone()
            };
            save(tool.saves.clone(), s, &tool.list, session, name, move |p| {
                Box::pin(async move { p.part(&id, &a.part_id).await })
            });
        }
        None => {}
    }
}

/// Fetch a message's remote pictures, once the user pressed Load Remote
/// Images (FEAT-0178): a Job, cancellable, each picture capped at the
/// largest attachment previewed. The addresses are never logged (§6).
fn fetch_remote_images(
    s: &hs_core::Services,
    mut urls: Vec<String>,
    limit: u64,
    done: super::message::RemoteDone,
) {
    urls.sort();
    urls.dedup();
    let waker = s.runtime.waker();
    let cancelled = s.t("email-job-cancelled");
    let too_large = s.t("email-html-image-too-large");
    tracing::info!("email: loading {} remote picture(s)", urls.len());
    s.jobs.spawn(
        s.t("email-job-remote-images"),
        "email",
        move |h| async move {
            let token = h.cancel_token();
            let client = hs_core::ai::http_client();
            let total = urls.len().max(1) as f32;
            let mut left = urls.into_iter().enumerate();
            while let Some((i, url)) = left.next() {
                let r = tokio::select! {
                    r = fetch_picture(&client, &url, limit, &too_large) => r,
                    () = token.cancelled() => {
                        // What was not fetched says so rather than spin.
                        let mut d = done.lock();
                        d.push((url, Err(cancelled.clone())));
                        d.extend(left.map(|(_, u)| (u, Err(cancelled.clone()))));
                        drop(d);
                        waker.request_repaint();
                        return Err(cancelled);
                    }
                };
                done.lock().push((url, r));
                h.set_progress(hs_core::jobs::Progress::Fraction((i + 1) as f32 / total));
                waker.request_repaint();
            }
            Ok(())
        },
    );
}

/// One remote picture's bytes, refused past `limit`.
async fn fetch_picture(
    client: &reqwest::Client,
    url: &str,
    limit: u64,
    too_large: &str,
) -> Result<Vec<u8>, String> {
    let mut resp = client
        .get(url)
        .timeout(std::time::Duration::from_secs(30))
        .send()
        .await
        .and_then(reqwest::Response::error_for_status)
        .map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    while let Some(chunk) = resp.chunk().await.map_err(|e| e.to_string())? {
        if (out.len() + chunk.len()) as u64 > limit {
            return Err(too_large.to_string());
        }
        out.extend_from_slice(&chunk);
    }
    Ok(out)
}

/// The `.eml`'s suggested name: the subject, made safe by the save
/// dialog's own rule; "message" when there is none.
fn short_name(view: &MessageView) -> String {
    let subject = view
        .message
        .as_ref()
        .map(|m| m.subject.trim().to_string())
        .unwrap_or_default();
    if subject.is_empty() {
        "message".into()
    } else {
        subject.chars().take(80).collect()
    }
}

type Fetch = std::pin::Pin<
    Box<dyn std::future::Future<Output = Result<Vec<u8>, crate::provider::MailError>> + Send>,
>;

/// A download as a Job with cancel (§7): the bytes are read on the runtime,
/// then the tab's next frame asks where to save them. The Job's title names
/// no message, no file and no recipient.
fn save(
    slot: Saves,
    s: &hs_core::Services,
    list: &super::list::ListView,
    session: &crate::runner::Session,
    name: String,
    fetch: impl FnOnce(std::sync::Arc<dyn crate::provider::MailProvider>) -> Fetch + Send + 'static,
) {
    let Some(provider) = session.provider() else {
        return;
    };
    let i18n = s.i18n.clone();
    let (product, server) = (list.product.clone(), list.server.clone());
    let waker = s.runtime.waker();
    s.jobs
        .spawn(s.t("email-job-save"), "email", move |h| async move {
            let token = h.cancel_token();
            let r = tokio::select! {
                r = fetch(provider) => r,
                () = token.cancelled() => return Err(i18n.t("email-job-cancelled")),
            };
            let r = r.map_err(|e| e.sentence(&i18n, &product, &server));
            let out = r.as_ref().map(|_| ()).map_err(Clone::clone);
            slot.lock().push((name, r));
            waker.request_repaint();
            out
        });
}

/// The review-only assistant (ADR-019). Its context is the server's
/// product and counts and the picked message's header facts; its body
/// only while Share Body with AI is on (§4.6, §6).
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
    // Settings → Prompt Buttons → Email (FEAT-0179).
    if tool.assistant.quick_actions.is_empty() {
        tool.assistant.quick_actions = hs_ui::ai_assistant::QuickAction::for_activity(s, "email");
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
            // Review-only: nothing it writes is inserted anywhere.
            tool.assistant.can_insert = false;
            tool.assistant.ui(ui, s, &theme, "Email");
        });
}

/// The assistant's context: the server and its counts, nothing of a
/// message.
fn context(tool: &EmailTool) -> String {
    let info = tool.session.as_ref().map(|x| x.info()).unwrap_or_default();
    let server = format!(
        "{} ({})",
        tool.conn_name,
        if info.product.is_empty() {
            hs_core::connections::kind_label(&tool.kind).to_string()
        } else {
            info.label()
        }
    );
    let (message, share) = tool
        .message
        .as_ref()
        .map(|m| (m.message.as_ref(), m.share_body))
        .unwrap_or((None, false));
    crate::context::ai_context(&server, tool.list.counts(), message, share)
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
    hs_ui::toolbar::toggle(
        ui,
        &theme,
        &mut tool.live,
        ph::BROADCAST,
        &s.t("email-live"),
    )
    .tip(s.i18n.t_args(
        "email-live-tip",
        &[("secs", &s.settings.read().email.live_secs.to_string())],
    ));
    // The write verbs (§6): each drawn, disabled with its reason where it
    // cannot be done now - never left out.
    let caps = tool
        .session
        .as_ref()
        .map(|x| x.caps())
        .unwrap_or(crate::provider::Product::Mailpit.caps());
    let picked = tool.list.picked().len();
    for (verb, icon, label, tip, command) in [
        (
            Verb::Delete,
            ph::TRASH,
            "email-delete",
            "email-delete-tip",
            "email.delete",
        ),
        (
            Verb::DeleteAll,
            ph::BROOM,
            "email-delete-all",
            "email-delete-all-tip",
            "email.delete-all",
        ),
        (
            Verb::MarkRead,
            ph::ENVELOPE_OPEN,
            "email-mark-read",
            "email-mark-read-tip",
            "email.mark-read",
        ),
        (
            Verb::MarkUnread,
            ph::ENVELOPE,
            "email-mark-unread",
            "email-mark-unread-tip",
            "email.mark-unread",
        ),
    ] {
        let why = tool
            .guard
            .why_not(verb, caps, picked)
            .map(|w| w.sentence(&s.i18n));
        let mut text = s.t(label);
        if verb == Verb::DeleteAll {
            text.push('…');
        }
        if verb_button(ui, &theme, icon, &text, s.t(tip), why).clicked() {
            run_command(tool, command, cx);
        }
    }
    if tool.guard.can_unlock()
        && hs_ui::toolbar::btn(ui, &theme, ph::LOCK_OPEN, &s.t("email-allow-writes"))
            .tip(s.i18n.t_args(
                "email-allow-writes-tip",
                &[("env", tool.guard.protected.as_deref().unwrap_or(""))],
            ))
            .clicked()
    {
        tool.dialog = Some(super::writes::Dialog::AllowWrites);
    }
}

/// A write verb (§6): enabled with its own tip, or disabled with the reason
/// it cannot be done now. The reason goes through `tip_disabled`, because
/// `tip` is drawn only on an enabled button (BUG-0138).
fn verb_button(
    ui: &mut egui::Ui,
    theme: &Theme,
    icon: &str,
    text: &str,
    tip: String,
    why: Option<String>,
) -> egui::Response {
    let r = hs_ui::toolbar::btn_enabled(ui, theme, why.is_none(), icon, text);
    match why {
        Some(why) => r.tip_disabled(why),
        None => r.tip(tip),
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
        c("email.live", "Email: Live Refresh", None),
        c("email.delete", "Email: Delete Message", None),
        c("email.delete-all", "Email: Delete All Messages…", None),
        c("email.mark-read", "Email: Mark Read", None),
        c("email.mark-unread", "Email: Mark Unread", None),
        c("email.browser", "Email: Open in Browser", None),
        c("email.save", "Email: Save Message as .eml…", None),
        c(
            "email.compare",
            "Email: Compare Message…",
            Some("email.compare"),
        ),
        c("email.width", "Email: Width View", Some("email.width")),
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
        "email.live" => {
            tool.live = !tool.live;
            true
        }
        "email.delete" => {
            super::writes::request(tool, Verb::Delete, cx);
            true
        }
        "email.delete-all" => {
            super::writes::request(tool, Verb::DeleteAll, cx);
            true
        }
        "email.mark-read" => {
            super::writes::request(tool, Verb::MarkRead, cx);
            true
        }
        "email.mark-unread" => {
            super::writes::request(tool, Verb::MarkUnread, cx);
            true
        }
        // The message column's own verbs, from the palette: done on its
        // next frame, as its buttons do.
        "email.browser" | "email.save" | "email.compare" => {
            if let Some(m) = &mut tool.message {
                m.queued = Some(match id {
                    "email.browser" => Ask::Browser,
                    "email.compare" => Ask::Compare,
                    _ => Ask::SaveRaw,
                });
            }
            true
        }
        "email.width" => {
            if let Some(m) = &mut tool.message {
                m.toggle_width();
            }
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

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0124: at the smallest window the work pane is about 1378 px
    /// wide; six tenths for the list left the message column 551 px, and
    /// its Attachments sub-tab drew its glyph alone. The message column
    /// keeps the width its five sub-tabs need, at first and when the edge
    /// is dragged, and the list keeps its own minimum in a narrower pane.
    #[test]
    fn the_message_column_keeps_room_for_its_sub_tabs() {
        let i18n = hs_core::i18n::I18n::load("en");
        let ctx = egui::Context::default();
        let mut message_min = 0.0;
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            message_min = super::super::message::min_width(ui, &i18n);
        });
        assert!(
            message_min > 551.0,
            "five sub-tabs whole need more than the old column: {message_min}"
        );
        for width in [1378.0_f32, 1600.0, 2400.0] {
            let (default, widest) = list_widths(width, message_min);
            assert!(width - default >= message_min, "{width}: first shown");
            assert!(width - widest >= message_min, "{width}: dragged");
            assert!(default >= LIST_MIN && default <= widest);
        }
        // A wide pane still gives the list its six tenths.
        assert_eq!(list_widths(2400.0, message_min).0, 1440.0);
        // Too narrow for both: the list's minimum wins.
        assert_eq!(list_widths(700.0, message_min), (LIST_MIN, LIST_MIN));
        // The app's first frame draws the pane about 938 px wide, before
        // the window has its size: that width is not the one the list
        // keeps, the smallest window's 1378 px is.
        assert!(!fits_both(938.0, message_min));
        assert!(fits_both(1378.0, message_min));
    }

    /// BUG-0138: a refused verb's reason was passed to `tip`, which egui
    /// draws only on an enabled button, so hovering it showed nothing.
    /// The reason shows on the disabled verb, and an enabled verb keeps
    /// its own tip.
    #[test]
    fn a_disabled_verb_shows_its_reason_on_hover() {
        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        let why = "This server keeps no read flag";
        let theme = Theme::dark();
        let mut h = Harness::new_ui(move |ui| {
            ui.ctx()
                .global_style_mut(|s| s.interaction.tooltip_delay = 0.0);
            ui.horizontal(|ui| {
                verb_button(
                    ui,
                    &theme,
                    "x",
                    "Mark Read",
                    "Mark it read".into(),
                    Some(why.into()),
                );
                verb_button(ui, &theme, "x", "Delete", "Delete the picked".into(), None);
            });
        });
        h.run();
        h.get_by_label_contains("Mark Read").hover();
        h.run_steps(3);
        assert!(h.query_by_label_contains(why).is_some(), "the reason shows");
        assert!(h.query_by_label_contains("Mark it read").is_none());
        h.get_by_label_contains("Delete").hover();
        h.run_steps(3);
        assert!(h.query_by_label_contains("Delete the picked").is_some());
        assert!(h.query_by_label_contains(why).is_none());
    }
}
