//! Two messages beside each other (docs/tools/email.md §4.3, FEAT-0241):
//! the open one and another of the list, by their headers, the addresses
//! they link to and their text. Nothing of either is fetched but the
//! message itself, from the mail server.

use std::sync::Arc;

use hs_core::Services;
use hs_core::fielddiff::Side;
use hs_ui::diffview::DiffView;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use super::list::received_text;
use crate::provider::{MailProvider, Result, Summary};
use crate::runner::Read;

const WIDTH: f32 = 1040.0;
const HEIGHT: f32 = 420.0;

/// The message asked for, by its place in the list.
type Coming = Option<(usize, Result<Read>)>;

pub struct CompareDialog {
    /// The open message: its id, its subject and what it is compared by.
    this: (String, String, Arc<Side>),
    /// The others of the page, as they were when this was opened.
    others: Vec<(String, String)>,
    with: Option<usize>,
    asked: Option<usize>,
    coming: Arc<Mutex<Coming>>,
    error: Option<String>,
    view: DiffView,
}

/// A name given twice (`Received`, two links to one page) is numbered, so
/// each is compared with its own.
fn numbered(facts: Vec<(String, String)>) -> Vec<(String, String)> {
    let mut seen: std::collections::HashMap<String, usize> = Default::default();
    facts
        .into_iter()
        .map(|(name, value)| {
            let n = seen.entry(name.clone()).or_default();
            *n += 1;
            match *n {
                1 => (name, value),
                n => (format!("{name} ({n})"), value),
            }
        })
        .collect()
}

/// What a message is compared by. A link is named by its address without
/// its query, so a token that differs is a link that changed.
pub fn side((m, headers): &Read, link: &str) -> Side {
    let mut facts = headers.clone();
    facts.extend(hs_core::html::links(&m.html).into_iter().map(|l| {
        let page = l.split(['?', '#']).next().unwrap_or(&l);
        (format!("{link} {page}"), l.clone())
    }));
    let text = if m.text.trim().is_empty() {
        hs_core::html::to_text(&m.html)
    } else {
        m.text.clone()
    };
    Side {
        facts: numbered(facts),
        text: Some(text),
    }
}

impl CompareDialog {
    pub fn new(open: &Read, list: &[Summary], s: &Services) -> Self {
        let id = open.0.id.clone();
        let others = list
            .iter()
            .filter(|m| m.id != id)
            .map(|m| {
                let title = format!("{} \u{b7} {}", m.subject, received_text(m));
                (m.id.clone(), title)
            })
            .collect();
        Self {
            this: (
                id,
                open.0.subject.clone(),
                Arc::new(side(open, &s.t("email-compare-link"))),
            ),
            others,
            with: None,
            asked: None,
            coming: Default::default(),
            error: None,
            view: DiffView::default(),
        }
    }

    /// Whether it stays open.
    pub fn show(
        &mut self,
        ctx: &egui::Context,
        s: &Services,
        theme: &Theme,
        provider: Option<Arc<dyn MailProvider>>,
        [product, server]: [&str; 2],
    ) -> bool {
        self.follow(s, provider, [product, server]);
        let mut open = true;
        self.view.take(s);
        // A modal of its own for each height it has (BUG-0236).
        let tall = self.view.has_table();
        let modal = egui::Modal::new(egui::Id::new(("email-compare", tall))).show(ctx, |ui| {
            ui.set_width(WIDTH.min(ctx.content_rect().width() - 80.0));
            ui.heading(s.t("email-compare-title"));
            ui.add_space(form::ROW_GAP);
            let mark =
                |i: usize| form::Mark::glyph(ph::ENVELOPE, Some(hs_ui::palette8::by_index(i)));
            form::centred_row_wrapped(ui, |ui| {
                ui.label(
                    s.i18n
                        .t_args("email-compare-with", &[("subject", &self.this.1)]),
                );
                let (icon, text) = match self.with {
                    Some(i) => (mark(i), self.others[i].1.clone()),
                    None => (
                        form::Mark::glyph(ph::ENVELOPE, Some(theme.text_muted)),
                        s.t("email-compare-pick"),
                    ),
                };
                let combo =
                    form::growing_combo(ui, egui::Id::new("email-compare-with")).width(460.0);
                form::mark_combo(ui, combo, icon, text, |ui| {
                    ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                    for (i, (_, title)) in self.others.iter().enumerate() {
                        form::mark_selectable_value(ui, &mut self.with, Some(i), mark(i), title);
                    }
                });
            });
            ui.add_space(form::PANE_GAP);
            if let Some(e) = &self.error {
                form::note(ui, theme, ph::WARNING, e);
            } else if self.others.is_empty() {
                form::hint(ui, theme, &s.t("email-compare-alone"));
            } else if self.with.is_none() {
                form::hint(ui, theme, &s.t("email-compare-hint"));
            } else if self.view.is_empty() {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.t("email-reading"));
                });
            }
            if tall {
                ui.allocate_ui(egui::vec2(ui.available_width(), HEIGHT), |ui| {
                    ui.set_min_height(HEIGHT);
                    self.view.show(ui, s, theme);
                });
            } else {
                self.view.show(ui, s, theme);
            }
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                if form::button(ui, theme, ph::X, &s.t("close")).clicked() {
                    open = false;
                }
            });
        });
        open && !modal.should_close()
    }

    /// Read the message picked, and compare it when it is here.
    fn follow(
        &mut self,
        s: &Services,
        provider: Option<Arc<dyn MailProvider>>,
        [product, server]: [&str; 2],
    ) {
        if let Some((i, r)) = self.coming.lock().take()
            && self.asked == Some(i)
        {
            match r {
                Ok(read) => self.view.start(
                    s,
                    (self.this.1.clone(), self.others[i].1.clone()),
                    self.this.2.clone(),
                    Arc::new(side(&read, &s.t("email-compare-link"))),
                ),
                Err(e) => self.error = Some(e.sentence(&s.i18n, product, server)),
            }
        }
        let (Some(i), Some(p)) = (self.with, provider) else {
            return;
        };
        if self.asked == Some(i) {
            return;
        }
        self.asked = Some(i);
        self.error = None;
        self.view.clear();
        let (id, out, waker) = (
            self.others[i].0.clone(),
            self.coming.clone(),
            s.runtime.waker(),
        );
        s.runtime.spawn(async move {
            let r = match p.message(&id).await {
                Ok(m) => p.headers(&id).await.map(|h| (m, h)),
                Err(e) => Err(e),
            };
            *out.lock() = Some((i, r));
            waker.request_repaint();
        });
    }
}

#[cfg(test)]
mod tests {
    use hs_core::fielddiff::{Kind, compare};

    use super::*;
    use crate::provider::Message;

    fn read(subject: &str, token: &str, extra: &str) -> Read {
        let html = format!(
            "<p>Hello</p><p>{extra}</p><a href=\"https://shop.test/reset?t={token}\">Reset</a>\
             <img src=\"https://tracker.test/p.png\">"
        );
        let m = Message {
            subject: subject.into(),
            html,
            ..Default::default()
        };
        let h = |k: &str, v: &str| (k.to_string(), v.to_string());
        let headers = vec![
            h("Subject", subject),
            h("Received", "from a"),
            h("Received", "from b"),
        ];
        (m, headers)
    }

    /// Headers and links by name, the text by line; the second `Received`
    /// is compared with the second.
    #[test]
    fn two_messages_differ_by_header_link_and_text() {
        let a = side(&read("Reset", "1", "Bye"), "Link");
        assert!(compare(&a, &a.clone()).is_same());
        let mut other = read("Reset it", "2", "See you");
        other.1.push(("X-Tag".into(), "new".into()));
        let r = compare(&a, &side(&other, "Link"));
        let kind = |at: &str| r.rows.iter().find(|x| x.at == at).map(|x| x.kind);
        assert_eq!(kind("Subject"), Some(Kind::Changed));
        assert_eq!(kind("X-Tag"), Some(Kind::Added));
        assert_eq!(kind("Received (2)"), None);
        let link = r
            .rows
            .iter()
            .find(|x| x.at == "Link https://shop.test/reset")
            .unwrap();
        assert_eq!(link.after, "https://shop.test/reset?t=2");
        assert!(
            r.rows
                .iter()
                .any(|x| x.before.contains("Bye") && x.after.contains("See you")),
            "{:?}",
            r.rows
        );
        // A picture's address is no link and is not looked at.
        assert!(!r.rows.iter().any(|x| x.at.contains("tracker")));
    }
}
