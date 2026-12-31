//! The list (`docs/tools/email.md` §4.2): the search field, the messages
//! as a `DataTable` newest first, the status line and the paging row, with
//! the empty, loading and error states. The rows are built when a page
//! arrives, never per frame (§7); the selection follows a message's id,
//! so a new page, a search or a refresh never moves it onto another
//! message.

use hs_core::i18n::I18n;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, PageMove, TableState};
use hs_ui::theme::Theme;

use crate::provider::{Caps, ListQuery, Listing, MailError, Product, Search, Summary};
use crate::runner::Session;

/// Where the list stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Load {
    #[default]
    Idle,
    Loading,
    Ready,
    Failed(MailError),
}

/// What the list asks of its tab.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ListAsk {
    /// The query that is to be read.
    Read(ListQuery),
    /// The list's own Delete key: delete what is selected.
    Delete,
}

pub struct ListView {
    /// The search field's text, as typed.
    pub search: String,
    /// The mailbox on screen, on a server with several (§4.2): typed or
    /// picked from `mailboxes`.
    pub mailbox: String,
    pub mailboxes: Vec<String>,
    /// The query the page on screen (or on its way) answers.
    pub query: ListQuery,
    pub load: Load,
    pub caps: Caps,
    /// The product and the server's address, for a failure's sentence.
    pub product: String,
    pub server: String,
    pub summaries: Vec<Summary>,
    rows: Vec<Vec<String>>,
    matched: u64,
    /// The server listed more than the 5,000 kept (§4.2).
    capped: bool,
    unread: Option<u64>,
    total: u64,
    total_unread: Option<u64>,
    table: TableState,
    /// The picked message, by the server's id.
    pub selected_id: Option<String>,
    /// The messages selected for Delete and the mark verbs, by id: a click
    /// selects one, Ctrl+click adds or removes one, Shift+click a range
    /// from the anchor; the arrow keys likewise, Ctrl+A every row.
    pub marked: std::collections::BTreeSet<String>,
    /// Where a Shift range starts, as a row of `summaries`.
    anchor: Option<usize>,
    /// The list was clicked last, so the arrow keys walk it.
    has_keys: bool,
    /// Put the keyboard in the search field next frame (`email.search`).
    pub focus_search: bool,
}

impl Default for ListView {
    fn default() -> Self {
        ListView {
            search: String::new(),
            mailbox: String::new(),
            mailboxes: Vec::new(),
            query: ListQuery::default(),
            load: Load::Idle,
            caps: Product::Mailpit.caps(),
            product: Product::Mailpit.name().to_string(),
            server: String::new(),
            summaries: Vec::new(),
            rows: Vec::new(),
            matched: 0,
            capped: false,
            unread: None,
            total: 0,
            total_unread: None,
            table: TableState::default(),
            selected_id: None,
            marked: std::collections::BTreeSet::new(),
            anchor: None,
            has_keys: false,
            focus_search: false,
        }
    }
}

/// A size as the list shows it: kilobytes, one place, so the column sorts
/// as the numbers it shows.
pub fn size_text(bytes: u64) -> String {
    // Display only: an f64 holds any mail size exactly enough.
    #[allow(clippy::cast_precision_loss)]
    let kb = bytes as f64 / 1024.0;
    format!("{kb:.1} KB")
}

/// A received time, local, written so that text order is time order.
pub fn received_text(s: &Summary) -> String {
    s.received
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_default()
}

/// A list of addresses, as one cell.
pub fn addresses_text(a: &[crate::provider::Address]) -> String {
    a.iter()
        .map(|x| x.shown())
        .filter(|x| !x.is_empty())
        .collect::<Vec<_>>()
        .join(", ")
}

impl ListView {
    /// Queue `q` and show the list as loading. A full queue leaves the
    /// view as it was.
    pub fn ask(&mut self, session: &Session, q: ListQuery) {
        if super::send_list(session, q.clone()) {
            self.query = q;
            self.load = Load::Loading;
        }
    }

    /// A page arrived. One for a query since replaced is dropped.
    pub fn accept(&mut self, q: ListQuery, r: Result<Listing, MailError>) {
        if q != self.query {
            return;
        }
        match r {
            Ok(l) => {
                self.matched = l.matched;
                if self.mailbox.is_empty() {
                    self.mailbox = l.mailbox.clone();
                }
                self.capped = l.capped;
                self.unread = l.unread;
                self.total = l.total;
                self.total_unread = l.total_unread;
                self.summaries = l.messages;
                self.rows = self.summaries.iter().map(|s| self.row(s)).collect();
                // The selection follows the messages, by id: new mail at the
                // top (Live) moves no one's pick; a message gone is dropped.
                self.table.selected = self
                    .selected_id
                    .as_ref()
                    .and_then(|id| self.summaries.iter().position(|s| &s.id == id));
                let here: std::collections::BTreeSet<&str> =
                    self.summaries.iter().map(|s| s.id.as_str()).collect();
                self.marked.retain(|id| here.contains(id.as_str()));
                self.anchor = self.table.selected;
                self.load = Load::Ready;
            }
            Err(e) => self.load = Load::Failed(e),
        }
    }

    /// What Delete and the mark verbs act on: the marked messages in the
    /// list's order, or the one picked.
    pub fn picked(&self) -> Vec<String> {
        let mut ids: Vec<String> = self
            .summaries
            .iter()
            .filter(|s| self.marked.contains(&s.id))
            .map(|s| s.id.clone())
            .collect();
        if ids.is_empty()
            && let Some(id) = self
                .selected_id
                .as_ref()
                .filter(|id| self.summaries.iter().any(|s| &s.id == *id))
        {
            ids.push(id.clone());
        }
        ids
    }

    /// The picked message's subject, for a confirmation that names it.
    pub fn subject_of(&self, id: &str) -> Option<&str> {
        self.summaries
            .iter()
            .find(|s| s.id == id)
            .map(|s| s.subject.as_str())
    }

    /// Select row `i` (of `summaries`) as a click with `mods` does.
    /// `order` is the rows in display order, for a Shift range.
    pub fn select(&mut self, i: usize, mods: egui::Modifiers, order: &[usize]) {
        let Some(id) = self.summaries.get(i).map(|s| s.id.clone()) else {
            return;
        };
        if mods.shift
            && let Some(a) = self.anchor
        {
            let pos = |r: usize| order.iter().position(|&o| o == r);
            if let (Some(from), Some(to)) = (pos(a), pos(i)) {
                let (lo, hi) = (from.min(to), from.max(to));
                if !mods.command {
                    self.marked.clear();
                }
                for &r in &order[lo..=hi] {
                    if let Some(s) = self.summaries.get(r) {
                        self.marked.insert(s.id.clone());
                    }
                }
            }
        } else if mods.command {
            if !self.marked.insert(id.clone()) {
                self.marked.remove(&id);
            }
            self.anchor = Some(i);
        } else {
            self.marked.clear();
            self.marked.insert(id.clone());
            self.anchor = Some(i);
        }
        self.table.selected = Some(i);
        self.selected_id = Some(id);
    }

    /// The server's count and its unread count, once a page has come:
    /// the mailbox's, whatever the search.
    pub fn counts(&self) -> Option<(u64, Option<u64>)> {
        (self.load == Load::Ready || !self.rows.is_empty())
            .then_some((self.total, self.total_unread))
    }

    /// Whether the message is listed as unread.
    pub fn is_unread(&self, id: &str) -> bool {
        self.summaries
            .iter()
            .any(|s| s.id == id && s.read == Some(false))
    }

    /// A message the server marked read when it was read (Mailpit, §4.3):
    /// its mark goes, and the unread counts lose one, until the next list
    /// says what the server holds.
    pub fn mark_read(&mut self, id: &str) {
        let Some(i) = self.summaries.iter().position(|s| s.id == id) else {
            return;
        };
        if self.summaries[i].read != Some(false) {
            return;
        }
        self.summaries[i].read = Some(true);
        self.rows[i] = self.row(&self.summaries[i]);
        for n in [&mut self.unread, &mut self.total_unread]
            .into_iter()
            .flatten()
        {
            *n = n.saturating_sub(1);
        }
    }

    fn row(&self, s: &Summary) -> Vec<String> {
        let mut r = Vec::with_capacity(7);
        if self.caps.read_flag.shown() {
            r.push(if s.read == Some(false) { "●" } else { "" }.to_string());
        }
        r.push(if s.attachments > 0 { ph::PAPERCLIP } else { "" }.to_string());
        r.push(s.subject.clone());
        r.push(s.from.shown().to_string());
        r.push(received_text(s));
        r.push(size_text(s.size));
        r.push(addresses_text(&s.to));
        r
    }

    /// The columns of §3.3: the two marks first, where a narrow column
    /// still shows them - the unread mark only where the server keeps the
    /// flag (§4.1: the column is left out, not drawn empty) - then Subject,
    /// the widest, which a reader scans by, From and Received; Size and To
    /// last (To is in the message's facts too).
    pub fn columns(&self, i18n: &I18n) -> Vec<ColumnSpec> {
        let mut c = Vec::with_capacity(7);
        if self.caps.read_flag.shown() {
            c.push(ColumnSpec::new("●", 34.0));
        }
        c.extend([
            ColumnSpec::new(ph::PAPERCLIP, 34.0),
            ColumnSpec::new(i18n.t("email-col-subject"), 260.0),
            ColumnSpec::new(i18n.t("email-col-from"), 180.0),
            ColumnSpec::new(i18n.t("email-col-received"), 132.0),
            ColumnSpec::new(i18n.t("email-col-size"), 76.0).numeric(),
            ColumnSpec::new(i18n.t("email-col-to"), 170.0),
        ]);
        c
    }

    /// "42 messages · 1 unread", or "3 of 42 messages match".
    pub fn status(&self, i18n: &I18n) -> String {
        let text = if self.query.search.trim().is_empty() {
            i18n.t_args("email-status", &[("count", &self.matched.to_string())])
        } else {
            i18n.t_args(
                "email-status-matched",
                &[
                    ("matched", &self.matched.to_string()),
                    ("total", &self.total.to_string()),
                ],
            )
        };
        let mut text = match self.unread {
            Some(n) if self.caps.read_flag.shown() => i18n.t_args(
                "email-status-unread",
                &[("text", &text), ("unread", &n.to_string())],
            ),
            _ => text,
        };
        // A server that cannot search is searched here, and says so (§4.1).
        if self.caps.search == Search::Local && !self.query.search.trim().is_empty() {
            text = i18n.t_args("email-status-local", &[("text", &text)]);
        }
        if self.capped {
            text = i18n.t_args("email-status-capped", &[("text", &text)]);
        }
        text
    }

    /// The query a search field's text asks for, from its first page.
    fn search_query(&self) -> ListQuery {
        ListQuery {
            start: 0,
            limit: self.query.limit,
            search: self.search.trim().to_string(),
            mailbox: self.mailbox.trim().to_string(),
        }
    }

    /// Draw the list. Returns what is to be read, if anything.
    pub fn show(&mut self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) -> Option<ListAsk> {
        let mut ask = None;
        // The mailbox (§4.2), on a server with several: smtp4dev's listed
        // by the server, Inbucket's named on the connection; typed or
        // picked, a new one read from its first page.
        if self.caps.mailboxes != crate::provider::Mailboxes::None {
            form::centred_row(ui, |ui| {
                ui.label(ph::TRAY);
                ui.label(i18n.t("email-mailbox"));
                let before = self.mailbox.clone();
                let r = form::pick_field(
                    ui,
                    theme,
                    &mut self.mailbox,
                    &self.mailboxes,
                    &i18n.t("email-mailbox-hint"),
                )
                .on_hover_text(i18n.t("email-mailbox-tip"));
                let entered = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                if (r.changed() && !r.has_focus() && self.mailbox != before) || entered {
                    self.selected_id = None;
                    self.marked.clear();
                    ask = Some(ListAsk::Read(self.search_query()));
                }
            });
            ui.add_space(form::PANE_GAP);
        }
        // The search field (§4.2): Enter sends it to the server.
        form::centred_row(ui, |ui| {
            ui.label(ph::MAGNIFYING_GLASS);
            let button_w = form::button_width(ui, ph::MAGNIFYING_GLASS, &i18n.t("email-search"));
            let width = (ui.available_width() - button_w - form::BUTTON_GAP).max(120.0);
            let field = ui.add(
                form::line_edit(&mut self.search)
                    .desired_width(width)
                    .hint_text(i18n.t("email-search-hint")),
            );
            let tip = match self.caps.search {
                Search::Syntax => i18n.t("email-search-tip-syntax"),
                Search::FromToContaining => i18n.t("email-search-tip-fields"),
                Search::Local => i18n.t("email-search-tip-local"),
                Search::Terms => i18n.t("email-search-tip"),
            };
            let field = field.on_hover_text(tip);
            if std::mem::take(&mut self.focus_search) {
                field.request_focus();
            }
            if field.has_focus() {
                self.has_keys = false;
            }
            let entered = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if form::button(ui, theme, ph::MAGNIFYING_GLASS, &i18n.t("email-search")).clicked()
                || entered
            {
                ask = Some(ListAsk::Read(self.search_query()));
            }
        });
        ui.add_space(form::PANE_GAP);
        match self.load.clone() {
            Load::Failed(e) => {
                form::note(
                    ui,
                    theme,
                    ph::WARNING,
                    &e.sentence(i18n, &self.product, &self.server),
                );
                ui.add_space(form::ROW_GAP);
                if form::button(ui, theme, ph::ARROWS_CLOCKWISE, &i18n.t("email-retry")).clicked() {
                    ask = Some(ListAsk::Read(self.query.clone()));
                }
                return ask;
            }
            Load::Idle | Load::Loading if self.rows.is_empty() => {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(i18n.t("email-loading"));
                });
                return ask;
            }
            _ => {}
        }
        let columns = self.columns(i18n);
        let empty = if self.query.search.trim().is_empty() {
            i18n.t("email-empty")
        } else {
            i18n.t("email-empty-search")
        };
        let copy = i18n.t("email-copy-row");
        let table = DataTable {
            theme,
            columns: &columns,
            rows: &self.rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &copy,
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        };
        // The status line and the paging row stay under the table.
        let footer = form::field_height(ui) * 2.0 + form::ROW_GAP + form::PANE_GAP * 2.0 + 4.0;
        let height = (ui.available_height() - footer).max(hs_ui::table::row_height() * 5.0);
        let marked: Vec<bool> = self
            .summaries
            .iter()
            .map(|s| self.marked.contains(&s.id))
            .collect();
        let resp = ui
            .allocate_ui(egui::vec2(ui.available_width(), height), |ui| {
                table.show_marked(ui, &mut self.table, &|i| {
                    marked.get(i).copied().unwrap_or(false)
                })
            })
            .inner;
        let order = table.order(&self.table);
        if let Some(i) = resp.clicked {
            let mods = ui.input(|i| i.modifiers);
            self.select(i, mods, &order);
            self.has_keys = true;
        }
        // The arrow keys walk the list once it has been clicked, while no
        // field has the keyboard.
        if self.has_keys && ui.memory(|m| m.focused().is_none()) && !self.rows.is_empty() {
            let at = self
                .table
                .selected
                .and_then(|i| order.iter().position(|&o| o == i));
            let last = order.len() - 1;
            let (next, shift, all, delete) = ui.input_mut(|i| {
                let mut shift = false;
                let mut step = |key, to: usize| {
                    if i.consume_key(egui::Modifiers::NONE, key) {
                        return Some(to);
                    }
                    if i.consume_key(egui::Modifiers::SHIFT, key) {
                        shift = true;
                        return Some(to);
                    }
                    None
                };
                let next = step(egui::Key::ArrowDown, at.map_or(0, |a| (a + 1).min(last)))
                    .or_else(|| step(egui::Key::ArrowUp, at.map_or(0, |a| a.saturating_sub(1))))
                    .or_else(|| step(egui::Key::Home, 0))
                    .or_else(|| step(egui::Key::End, last));
                let all = i.consume_key(egui::Modifiers::COMMAND, egui::Key::A);
                // Delete is the list's own key (§9), only while it has the
                // keyboard.
                let delete = i.consume_key(egui::Modifiers::NONE, egui::Key::Delete);
                (next, shift, all, delete)
            });
            if let Some(n) = next {
                let mods = egui::Modifiers {
                    shift,
                    ..Default::default()
                };
                self.select(order[n], mods, &order);
            }
            if all {
                self.marked = self.summaries.iter().map(|s| s.id.clone()).collect();
            }
            if delete && !self.picked().is_empty() {
                ask = Some(ListAsk::Delete);
            }
        }
        // The status line (a row of its own, ROW_GAP above it).
        ui.add_space(form::ROW_GAP);
        form::centred_row(ui, |ui| {
            if self.load == Load::Loading {
                ui.spinner();
            }
            ui.label(egui::RichText::new(self.status(i18n)).color(theme.text_muted));
        });
        if self.matched > 0 {
            ui.add_space(form::PANE_GAP);
            let shown = self.rows.len() as u64;
            let from = self.query.start + 1;
            let to = self.query.start + shown;
            let text = i18n.t_args(
                "email-paging",
                &[
                    ("from", &from.to_string()),
                    ("to", &to.to_string()),
                    ("total", &self.matched.to_string()),
                ],
            );
            let moved = hs_ui::table::paging(
                ui,
                theme,
                &text,
                [&i18n.t("email-previous"), &i18n.t("email-next")],
                [self.query.start > 0, to < self.matched],
            );
            let limit = self.query.limit.max(1);
            ask = match moved {
                Some(PageMove::Previous) => Some(ListAsk::Read(ListQuery {
                    start: self.query.start.saturating_sub(limit),
                    ..self.query.clone()
                })),
                Some(PageMove::Next) => Some(ListAsk::Read(ListQuery {
                    start: self.query.start + limit,
                    ..self.query.clone()
                })),
                None => ask,
            };
        }
        ask
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::provider::{Address, ReadFlag};
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable;

    fn summary(id: &str, read: bool) -> Summary {
        Summary {
            id: id.into(),
            from: Address {
                name: String::new(),
                address: "app@shop.test".into(),
            },
            to: vec![Address {
                name: "Ana".into(),
                address: "ana@example.test".into(),
            }],
            subject: format!("Message {id}"),
            size: 2048,
            attachments: u32::from(id == "b"),
            read: Some(read),
            ..Default::default()
        }
    }

    fn page(n: usize, matched: u64) -> Listing {
        Listing {
            messages: (0..n).map(|i| summary(&format!("m{i}"), i != 0)).collect(),
            start: 0,
            matched,
            unread: Some(1),
            total: matched,
            total_unread: Some(1),
            capped: false,
            mailbox: String::new(),
        }
    }

    fn harness(view: ListView) -> Harness<'static, (ListView, Option<ListAsk>)> {
        let i18n = I18n::load("en");
        Harness::builder()
            .with_size(egui::vec2(1100.0, 700.0))
            .build_ui_state(
                move |ui, st: &mut (ListView, Option<ListAsk>)| {
                    let theme = Theme::dark();
                    if let Some(a) = st.0.show(ui, &theme, &i18n) {
                        st.1 = Some(a);
                    }
                },
                (view, None),
            )
    }

    fn loaded(listing: Listing) -> ListView {
        let mut v = ListView {
            query: ListQuery {
                start: 0,
                limit: 50,
                search: String::new(),
                mailbox: String::new(),
            },
            ..Default::default()
        };
        v.load = Load::Loading;
        v.accept(v.query.clone(), Ok(listing));
        v
    }

    #[test]
    fn rows_are_built_once_with_the_unread_mark_and_the_attachment() {
        let mut l = page(1, 1);
        l.messages.push(summary("b", true));
        let v = loaded(l);
        assert_eq!(v.rows[0][0], "●");
        assert_eq!(v.rows[1][0], "");
        assert_eq!(v.rows[1][1], ph::PAPERCLIP);
        assert_eq!(v.rows[0][1], "");
        assert_eq!(v.rows[0][2], "Message m0");
        assert_eq!(v.rows[0][3], "app@shop.test");
        assert_eq!(v.rows[0][5], "2.0 KB");
        assert_eq!(v.rows[0][6], "ana@example.test");
    }

    /// E1 of the FEAT-0148 screen check: the invoice's mark was off to the
    /// right of the column, past Received and Size. The mark is in view at
    /// the list's least width, and a recorded item with an attachment
    /// wears it.
    #[test]
    fn the_attachment_mark_is_in_view_at_the_lists_least_width() {
        let i = I18n::load("en");
        let item = crate::provider::mailpit::parse_summary(&serde_json::json!({
            "ID": "inv", "Subject": "Invoice 2026-0042 attached",
            "From": {"Name": "", "Address": "billing@bench.test"},
            "To": [{"Name": "", "Address": "ada@bench.test"}],
            "Read": false, "Size": 992, "Attachments": 1,
            "Created": "2026-12-04T10:00:00Z"
        }));
        let mut l = page(0, 1);
        l.messages.push(item);
        let v = loaded(l);
        let columns = v.columns(&i);
        let at = columns
            .iter()
            .position(|c| c.name == ph::PAPERCLIP)
            .expect("an attachment column");
        assert_eq!(v.rows[0][at], ph::PAPERCLIP);
        let right: f32 = columns[..=at].iter().map(|c| c.width.max(40.0) + 8.0).sum();
        assert!(right <= 360.0 - 24.0, "the mark ends at {right} px");
    }

    /// F1 of the FEAT-0149 screen check: beside the message column the
    /// list is about 530 px, and Subject showed six letters behind From
    /// and To. Subject comes first after the marks, is the widest column,
    /// and ends inside 530 px, with Received in view after From.
    #[test]
    fn the_subject_leads_and_is_in_view_beside_the_message() {
        let i = I18n::load("en");
        let v = loaded(page(1, 1));
        let columns = v.columns(&i);
        let names: Vec<&str> = columns.iter().map(|c| c.name.as_str()).collect();
        let subject = names.iter().position(|n| *n == "Subject").expect("Subject");
        assert_eq!(subject, 2, "{names:?}");
        let widest = columns
            .iter()
            .max_by(|a, b| a.width.total_cmp(&b.width))
            .map(|c| c.name.as_str());
        assert_eq!(widest, Some("Subject"));
        let edge =
            |n: usize| -> f32 { columns[..=n].iter().map(|c| c.width.max(40.0) + 8.0).sum() };
        assert!(
            edge(subject) <= 530.0 - 24.0,
            "Subject ends at {}",
            edge(subject)
        );
        let from = names.iter().position(|n| *n == "From").expect("From");
        assert_eq!(from, 3, "{names:?}");
        assert_eq!(v.rows[0][subject], "Message m0");
        assert_eq!(v.rows[0][from], "app@shop.test");
    }

    /// Click, Ctrl+click and Shift+click, as a file list does; what the
    /// verbs act on follows.
    #[test]
    fn several_messages_are_selected_by_click_ctrl_and_shift() {
        let mut v = loaded(page(5, 5));
        let order: Vec<usize> = (0..5).collect();
        let none = egui::Modifiers::default();
        let ctrl = egui::Modifiers {
            command: true,
            ..Default::default()
        };
        let shift = egui::Modifiers {
            shift: true,
            ..Default::default()
        };
        v.select(1, none, &order);
        assert_eq!(v.picked(), vec!["m1"]);
        v.select(3, ctrl, &order);
        assert_eq!(v.picked(), vec!["m1", "m3"]);
        v.select(1, ctrl, &order);
        assert_eq!(v.picked(), vec!["m3"], "Ctrl+click takes one out");
        // The anchor is the row last clicked (m1, by Ctrl), as in a file
        // list: Shift+click selects the range from it and nothing else.
        v.select(0, shift, &order);
        assert_eq!(v.picked(), vec!["m0", "m1"], "a range from the anchor");
        assert_eq!(v.selected_id.as_deref(), Some("m0"));
        v.select(3, shift, &order);
        assert_eq!(v.picked(), vec!["m1", "m2", "m3"]);
        v.select(4, none, &order);
        assert_eq!(v.picked(), vec!["m4"]);
    }

    /// §4.5: Live merges new mail at the top without moving the selection;
    /// a selected message that is gone leaves the selection.
    #[test]
    fn new_mail_is_merged_without_moving_the_selection() {
        let mut v = loaded(page(3, 3));
        let order: Vec<usize> = (0..3).collect();
        v.select(1, egui::Modifiers::default(), &order);
        v.select(
            2,
            egui::Modifiers {
                command: true,
                ..Default::default()
            },
            &order,
        );
        let mut newer = page(0, 5);
        newer.messages = vec![
            summary("new1", false),
            summary("new2", false),
            summary("m0", true),
            summary("m2", true),
        ];
        v.accept(v.query.clone(), Ok(newer));
        assert_eq!(v.selected_id.as_deref(), Some("m2"));
        assert_eq!(v.table.selected, Some(3), "the pick follows its message");
        assert_eq!(v.picked(), vec!["m2"], "m1 is gone, m2 stays marked");
    }

    #[test]
    fn a_late_page_for_an_old_query_is_dropped() {
        let mut v = loaded(page(2, 2));
        v.query.search = "to:ana".into();
        v.accept(
            ListQuery {
                start: 0,
                limit: 50,
                search: String::new(),
                mailbox: String::new(),
            },
            Ok(page(5, 5)),
        );
        assert_eq!(v.rows.len(), 2);
    }

    #[test]
    fn the_selection_follows_the_message_not_the_row() {
        let mut v = loaded(page(3, 3));
        v.selected_id = Some("m2".into());
        let mut newer = page(0, 4);
        newer.messages = vec![
            summary("new", false),
            summary("m0", false),
            summary("m1", true),
            summary("m2", true),
        ];
        v.accept(v.query.clone(), Ok(newer));
        assert_eq!(v.table.selected, Some(3));
        assert_eq!(v.selected_id.as_deref(), Some("m2"));
    }

    #[test]
    fn the_status_line_counts_and_says_unread() {
        let i = I18n::load("en");
        let v = loaded(page(2, 42));
        assert_eq!(v.status(&i), "42 messages · 1 unread");
        let mut v = loaded(page(1, 1));
        v.unread = Some(0);
        assert_eq!(v.status(&i), "1 message · 0 unread");
        v.query.search = "is:unread".into();
        v.matched = 3;
        v.total = 42;
        v.unread = None;
        assert_eq!(v.status(&i), "3 of 42 messages match");
    }

    /// A server with no read flag (MailHog, MailCatcher): the column is
    /// left out, and the status line says nothing of unread mail.
    #[test]
    fn a_server_without_a_read_flag_has_no_unread_column() {
        let i = I18n::load("en");
        let mut v = ListView {
            caps: Product::MailHog.caps(),
            ..Default::default()
        };
        assert_eq!(v.caps.read_flag, ReadFlag::None);
        v.accept(v.query.clone(), Ok(page(2, 2)));
        assert_eq!(v.columns(&i).len(), 6);
        assert_eq!(v.rows[0].len(), 6);
        assert_eq!(v.rows[0][2], "app@shop.test");
        assert_eq!(v.status(&i), "2 messages");
    }

    /// The dashboard's figures are the mailbox's, whatever the search.
    #[test]
    fn the_counts_are_the_mailboxs_during_a_search() {
        let mut v = loaded(page(1, 1));
        v.query.search = "to:ana".into();
        let mut found = page(1, 1);
        found.unread = Some(0);
        found.total = 40;
        found.total_unread = Some(7);
        v.accept(v.query.clone(), Ok(found));
        assert_eq!(v.counts(), Some((40, Some(7))));
    }

    /// Reading a message on Mailpit marks it read: its mark goes and the
    /// counts lose one; a message already read changes nothing.
    #[test]
    fn a_message_read_loses_its_unread_mark() {
        let mut v = loaded(page(2, 2));
        assert_eq!(v.rows[0][0], "●");
        v.mark_read("m0");
        assert_eq!(v.rows[0][0], "");
        assert_eq!((v.unread, v.total_unread), (Some(0), Some(0)));
        v.mark_read("m1");
        assert_eq!((v.unread, v.total_unread), (Some(0), Some(0)));
    }

    #[test]
    fn sizes_and_times_sort_as_they_read() {
        assert_eq!(size_text(0), "0.0 KB");
        assert_eq!(size_text(1536), "1.5 KB");
        let at = |s: &str| Summary {
            received: chrono::DateTime::parse_from_rfc3339(s)
                .ok()
                .map(|d| d.with_timezone(&chrono::Utc)),
            ..Default::default()
        };
        let a = received_text(&at("2026-12-04T03:00:00Z"));
        let b = received_text(&at("2026-12-04T10:42:00Z"));
        assert!(a < b, "{a} < {b}");
        assert_eq!(received_text(&Summary::default()), "");
    }

    #[test]
    fn the_loading_state_says_so() {
        let mut h = harness(ListView {
            load: Load::Loading,
            ..Default::default()
        });
        // The spinner repaints for ever: step, don't run to rest.
        h.run_steps(3);
        assert!(h.query_by_label("Listing messages…").is_some());
    }

    #[test]
    fn the_error_state_says_why_and_retries() {
        let mut h = harness(ListView {
            load: Load::Failed(MailError::Refused),
            server: "127.0.0.1:8025".into(),
            ..Default::default()
        });
        h.run();
        assert!(
            h.query_by_label(
                "Mailpit at 127.0.0.1:8025 did not answer: the connection was refused."
            )
            .is_some()
        );
        h.get_by_label_contains("Retry").click();
        h.run();
        assert!(matches!(h.state().1, Some(ListAsk::Read(_))));
    }

    #[test]
    fn an_empty_list_shows_its_header_and_says_so() {
        let mut h = harness(loaded(page(0, 0)));
        h.run();
        assert!(h.query_by_label("No mail caught yet.").is_some());
        assert!(h.query_by_label("Subject").is_some(), "the header is drawn");
    }

    #[test]
    fn a_search_with_no_match_says_so() {
        let mut v = loaded(page(0, 0));
        v.query.search = "subject:nothing".into();
        let mut h = harness(v);
        h.run();
        assert!(h.query_by_label("Nothing matches this search.").is_some());
    }

    #[test]
    fn next_asks_for_the_following_page() {
        let mut h = harness(loaded(page(50, 120)));
        h.run();
        assert!(h.query_by_label_contains("1–50 of 120").is_some());
        h.get_by_label_contains("Next").click();
        h.run();
        assert_eq!(
            h.state().1,
            Some(ListAsk::Read(ListQuery {
                start: 50,
                limit: 50,
                search: String::new(),
                mailbox: String::new(),
            }))
        );
    }
}
