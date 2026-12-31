//! The write verbs (`docs/tools/email.md` §6, §7): Delete behind a
//! confirmation that names the message or the count, Delete All behind a
//! typed confirmation (the server's name), Mark Read and Mark Unread; each
//! refused by the guard until Allow Writes on a protected server, each run
//! as a Job with cancel, the list read again when it is done. And Live
//! (§4.5): the page on screen re-listed on Settings → Email's timer while
//! the tab is shown.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::tool::{ToastLevel, ToolContext};
use hs_ui::dialog::{self, DialogResult};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use super::EmailTool;
use crate::guard::{Verb, Why};
use crate::runner::{Cmd, Status};

/// A confirmation on screen.
pub enum Dialog {
    /// Delete these, naming the one message or the count.
    Delete { ids: Vec<String> },
    /// Delete All: the server's name typed back.
    DeleteAll { typed: String },
    /// Allow Writes for this tab, naming the environment.
    AllowWrites,
}

/// A finished write: the verb, how many it was for, and its outcome.
pub type Done = Arc<Mutex<Vec<(Verb, usize, Result<(), String>)>>>;

/// Ask for `verb` on the picked messages: refused with the reason, or a
/// confirmation, or straight to its Job (the mark verbs, undone by each
/// other, are not confirmed - §6).
pub fn request(tool: &mut EmailTool, verb: Verb, cx: &mut ToolContext) {
    let s = cx.services;
    let Some(caps) = tool.session.as_ref().map(|x| x.caps()) else {
        return;
    };
    let ids = tool.list.picked();
    if let Some(why) = tool.guard.why_not(verb, caps, ids.len()) {
        let text = why.sentence(&s.i18n);
        if matches!(why, Why::ReadOnlyProfile | Why::Protected(_)) {
            let (target, detail) = noted(verb, tool.list.mailbox.trim(), ids.len());
            audit(tool, s).refused(words(verb), &target, &detail, &text);
        }
        cx.toast(ToastLevel::Warning, text);
        return;
    }
    match verb {
        Verb::Delete => tool.dialog = Some(Dialog::Delete { ids }),
        Verb::DeleteAll => {
            tool.dialog = Some(Dialog::DeleteAll {
                typed: String::new(),
            })
        }
        Verb::MarkRead => start(tool, s, verb, ids, true),
        Verb::MarkUnread => start(tool, s, verb, ids, false),
    }
}

/// What this tab's writes are recorded with (docs/06, the audit log).
fn audit(tool: &EmailTool, s: &Services) -> hs_core::audit::Scope {
    s.audit_scope("email", tool.state.conn_id.as_deref().unwrap_or_default())
}

fn words(verb: Verb) -> &'static str {
    match verb {
        Verb::Delete => "delete",
        Verb::DeleteAll => "delete all",
        Verb::MarkRead => "mark read",
        Verb::MarkUnread => "mark unread",
    }
}

/// The target and detail of a record: the mailbox and the count. A
/// message is not named: its subject is content.
fn noted(verb: Verb, mailbox: &str, count: usize) -> (String, String) {
    let detail = if verb == Verb::DeleteAll {
        String::new()
    } else {
        format!("{count} messages")
    };
    (mailbox.to_string(), detail)
}

/// Run a write as a Job with cancel. The guard is asked once more here, so
/// nothing reaches the server that the toolbar would have refused.
fn start(tool: &mut EmailTool, s: &Services, verb: Verb, ids: Vec<String>, read: bool) {
    let Some(session) = &tool.session else {
        return;
    };
    if tool
        .guard
        .why_not(verb, session.caps(), ids.len())
        .is_some()
    {
        return;
    }
    let Some(provider) = session.provider() else {
        return;
    };
    let (i18n, product, server) = (
        s.i18n.clone(),
        tool.list.product.clone(),
        tool.list.server.clone(),
    );
    let done = tool.done.clone();
    let waker = s.runtime.waker();
    let count = ids.len();
    let mailbox = tool.list.mailbox.trim().to_string();
    // The Job's title names no message (§6).
    let title = match verb {
        Verb::Delete => s.t("email-job-delete"),
        Verb::DeleteAll => s.t("email-job-delete-all"),
        Verb::MarkRead | Verb::MarkUnread => s.t("email-job-mark"),
    };
    tracing::info!("email: {verb:?} on {count} message(s)");
    let audit = audit(tool, s);
    s.jobs.spawn(title, "email", move |h| async move {
        let token = h.cancel_token();
        let work = async {
            match verb {
                Verb::Delete => provider.delete(&ids).await,
                Verb::DeleteAll => provider.delete_all(&mailbox).await,
                Verb::MarkRead | Verb::MarkUnread => provider.mark(&ids, read).await,
            }
        };
        let r = tokio::select! {
            r = work => r.map_err(|e| e.sentence(&i18n, &product, &server)),
            () = token.cancelled() => Err(i18n.t("email-job-cancelled")),
        };
        let (target, detail) = noted(verb, &mailbox, count);
        audit.done(words(verb), &target, &detail, &r);
        done.lock().push((verb, count, r.clone()));
        waker.request_repaint();
        r
    });
}

/// Mark a message read because it was opened (smtp4dev, Inbucket, §4.3):
/// quietly, no toast and no re-list; a failure leaves the server's flag as
/// it was, which the next list shows.
pub fn mark_read_on_open(tool: &EmailTool, s: &Services, id: &str) {
    let Some(provider) = tool.session.as_ref().and_then(|x| x.provider()) else {
        return;
    };
    let ids = vec![id.to_string()];
    s.runtime.spawn(async move {
        let _ = provider.mark(&ids, true).await;
    });
}

/// Finished writes: a toast each, and the list (and the counts) read again.
pub fn drain(tool: &mut EmailTool, cx: &mut ToolContext) {
    let finished: Vec<_> = std::mem::take(&mut *tool.done.lock());
    if finished.is_empty() {
        return;
    }
    let s = cx.services;
    for (verb, count, r) in finished {
        match r {
            Ok(()) => {
                let n = count.to_string();
                let text = match verb {
                    Verb::Delete => s.i18n.t_args("email-deleted", &[("count", &n)]),
                    Verb::DeleteAll => s.t("email-deleted-all"),
                    Verb::MarkRead => s.i18n.t_args("email-marked-read", &[("count", &n)]),
                    Verb::MarkUnread => s.i18n.t_args("email-marked-unread", &[("count", &n)]),
                };
                cx.toast(ToastLevel::Success, text);
                if matches!(verb, Verb::Delete | Verb::DeleteAll) {
                    tool.list.marked.clear();
                    tool.list.selected_id = None;
                }
            }
            Err(e) => cx.toast(ToastLevel::Error, e),
        }
    }
    if let Some(session) = &tool.session {
        session.send(Cmd::Refresh);
    }
}

/// Live: while it is on, the session is up and the tab is shown (this runs
/// from the tab's own frame, which a hidden tab does not get), the page on
/// screen is read again every Live Refresh Every seconds.
pub fn live(tool: &mut EmailTool, ctx: &egui::Context, s: &Services) {
    if !tool.live {
        tool.last_live = None;
        return;
    }
    let Some(session) = &tool.session else {
        return;
    };
    if session.status() != Status::Ready {
        return;
    }
    let every = Duration::from_secs(u64::from(s.settings.read().email.live_secs.max(1)));
    let due = tool.last_live.is_none_or(|t| t.elapsed() >= every);
    if due && !session.busy() && session.send(Cmd::Refresh) {
        tool.last_live = Some(Instant::now());
    }
    let wait = tool
        .last_live
        .map_or(every, |t| every.saturating_sub(t.elapsed()));
    ctx.request_repaint_after(wait.max(Duration::from_millis(200)));
}

/// Draw the confirmation on screen, and act on its answer.
pub fn dialogs(tool: &mut EmailTool, ctx: &egui::Context, cx: &mut ToolContext) {
    let Some(d) = tool.dialog.take() else {
        return;
    };
    let s = cx.services;
    let theme = Theme::from_settings(&s.settings.read().appearance);
    match d {
        Dialog::Delete { ids } => {
            let body = match ids.as_slice() {
                [one] => s.i18n.t_args(
                    "email-delete-one-body",
                    &[("subject", tool.list.subject_of(one).unwrap_or(""))],
                ),
                many => s.i18n.t_args(
                    "email-delete-many-body",
                    &[("count", &many.len().to_string())],
                ),
            };
            match dialog::confirm(
                ctx,
                &theme,
                "email-delete",
                &s.t("email-delete-title"),
                &body,
                &format!("{} {}", ph::TRASH, s.t("email-delete")),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => start(tool, s, Verb::Delete, ids, false),
                DialogResult::Cancel => {}
                DialogResult::Open => tool.dialog = Some(Dialog::Delete { ids }),
            }
        }
        Dialog::DeleteAll { mut typed } => {
            // A server with mailboxes purges the one on screen.
            let mailbox = tool.list.mailbox.trim().to_string();
            let body = if tool.list.caps.mailboxes == crate::provider::Mailboxes::None
                || mailbox.is_empty()
            {
                s.i18n
                    .t_args("email-delete-all-body", &[("server", &tool.conn_name)])
            } else {
                s.i18n.t_args(
                    "email-delete-all-mailbox-body",
                    &[("server", &tool.conn_name), ("mailbox", &mailbox)],
                )
            };
            let title = s.t("email-delete-all-title");
            let ok = format!("{} {}", ph::BROOM, s.t("email-delete-all"));
            let cancel = s.t("cancel");
            let text = dialog::TypedConfirm {
                title: &title,
                body: &body,
                name: &tool.conn_name,
                ok_label: &ok,
                cancel_label: &cancel,
            };
            match dialog::typed_confirm(ctx, &theme, "email-delete-all", &text, &mut typed) {
                // `typed_confirm` enables OK only on the exact name; the
                // check is made again here before anything is sent.
                DialogResult::Ok if delete_all_confirmed(&typed, &tool.conn_name) => {
                    start(tool, s, Verb::DeleteAll, Vec::new(), false)
                }
                DialogResult::Ok | DialogResult::Cancel => {}
                DialogResult::Open => tool.dialog = Some(Dialog::DeleteAll { typed }),
            }
        }
        Dialog::AllowWrites => {
            let env = tool.guard.protected.clone().unwrap_or_default();
            match dialog::confirm(
                ctx,
                &theme,
                "email-allow-writes",
                &s.t("email-allow-writes-title"),
                &s.i18n.t_args("email-allow-writes-body", &[("env", &env)]),
                &format!("{} {}", ph::LOCK_OPEN, s.t("email-allow-writes")),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => tool.guard.unlocked = true,
                DialogResult::Cancel => {}
                DialogResult::Open => tool.dialog = Some(Dialog::AllowWrites),
            }
        }
    }
}

/// Delete All goes only once the server's name is typed back exactly.
pub fn delete_all_confirmed(typed: &str, server: &str) -> bool {
    dialog::typed_matches(typed, server)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// §6: Delete All is refused without its typed confirmation.
    #[test]
    fn delete_all_needs_the_servers_name_typed_back() {
        assert!(delete_all_confirmed("Local Mail", "Local Mail"));
        assert!(!delete_all_confirmed("", "Local Mail"));
        assert!(!delete_all_confirmed("local mail", "Local Mail"));
        assert!(!delete_all_confirmed("Local Mai", "Local Mail"));
        assert!(
            !delete_all_confirmed("", ""),
            "a server with no name never allows it"
        );
    }
}
