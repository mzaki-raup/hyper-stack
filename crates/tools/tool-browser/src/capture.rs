//! The requests a page makes (docs/tools/browser.md, FEAT-0257): listened
//! to while the Requests panel is open, kept in memory only, and handed to
//! the API client one at a time.
//!
//! The host passes on what the web view says of them, which is the Chrome
//! DevTools Protocol's own JSON.

use std::collections::VecDeque;

use hs_core::tool::{Action, HTTP_REQUEST_MIME, HttpRequest, OpenRequest, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use serde_json::Value;

/// The most requests kept, and the most characters of them together: the
/// oldest go first.
const MAX_KEPT: usize = 500;
const MAX_CHARS: usize = 32 * 1024 * 1024;
/// The longest body the web view is asked to pass on, in bytes.
pub const MAX_BODY: usize = 1024 * 1024;
/// The panel's width beside the page.
pub const WIDTH: f32 = 460.0;
/// The longest part of a body that is shown.
const SHOWN: usize = 4_000;

/// One request, as the page sent it. No `Debug`: its headers can hold a
/// token.
#[derive(Clone, PartialEq)]
pub struct Captured {
    /// The web view's own id, which its answer names too.
    pub id: String,
    /// `Fetch`, `XHR`, `Document`, `Image`, …
    pub kind: String,
    pub request: HttpRequest,
    /// It had a body the web view did not pass on (a file, or too long).
    pub body_missing: bool,
    pub status: Option<u16>,
}

impl std::fmt::Debug for Captured {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Captured({} {})", self.kind, self.id)
    }
}

impl Captured {
    /// Read from a `Network.requestWillBeSent`. `None` for what is not a
    /// request to a server (`data:`, `blob:`, an extension's).
    pub fn from_event(json: &str) -> Option<Captured> {
        let v: Value = serde_json::from_str(json).ok()?;
        let r = &v["request"];
        let url = r["url"].as_str()?;
        if !(url.starts_with("http://") || url.starts_with("https://")) {
            return None;
        }
        // What follows a `#` belongs to the page and is not sent.
        let url = url.split('#').next().unwrap_or(url).to_string();
        let headers = r["headers"].as_object()?;
        let body = r["postData"].as_str().map(String::from);
        Some(Captured {
            id: v["requestId"].as_str()?.to_string(),
            kind: v["type"].as_str().unwrap_or_default().to_string(),
            body_missing: body.is_none() && r["hasPostData"].as_bool() == Some(true),
            request: HttpRequest {
                method: r["method"].as_str()?.to_string(),
                url,
                headers: (headers.iter())
                    .filter_map(|(k, v)| Some((k.clone(), v.as_str()?.to_string())))
                    .collect(),
                body,
            },
            status: None,
        })
    }

    /// What a page's script asks a server for, or a form it sends: not the
    /// page's pictures, styles and scripts.
    fn is_call(&self) -> bool {
        matches!(self.kind.as_str(), "Fetch" | "XHR" | "EventSource")
            || (self.kind == "Document" && self.request.method != "GET")
    }

    fn chars(&self) -> usize {
        let r = &self.request;
        let headers: usize = r.headers.iter().map(|(k, v)| k.len() + v.len()).sum();
        r.url.len() + headers + r.body.as_ref().map_or(0, String::len)
    }
}

/// The request and the status of a `Network.responseReceived`.
pub fn answered(json: &str) -> Option<(String, u16)> {
    let v: Value = serde_json::from_str(json).ok()?;
    let status = v["response"]["status"].as_u64()?;
    Some((
        v["requestId"].as_str()?.to_string(),
        u16::try_from(status).ok()?,
    ))
}

/// The Requests panel. Closed, it holds nothing.
#[derive(Default)]
pub struct Requests {
    kept: VecDeque<Captured>,
    chars: usize,
    /// Every kind, not only what a script asked for.
    all: bool,
    table: TableState,
    /// The selected request, by the web view's id.
    selected: Option<String>,
    /// The rows shown, made again when `dirty`.
    rows: Vec<Vec<String>>,
    shown: Vec<usize>,
    dirty: bool,
}

impl Requests {
    pub fn add(&mut self, c: Captured) {
        self.chars += c.chars();
        self.kept.push_back(c);
        while self.kept.len() > MAX_KEPT || self.chars > MAX_CHARS {
            let Some(old) = self.kept.pop_front() else {
                break;
            };
            self.chars -= old.chars();
        }
        self.dirty = true;
    }

    /// The last request of that id: a redirect keeps its id.
    pub fn answered(&mut self, id: &str, status: u16) {
        if let Some(c) = self.kept.iter_mut().rev().find(|c| c.id == id) {
            c.status = Some(status);
            self.dirty = true;
        }
    }

    fn clear(&mut self) {
        *self = Requests {
            all: self.all,
            ..Default::default()
        };
    }

    fn refresh(&mut self) {
        if !std::mem::take(&mut self.dirty) {
            return;
        }
        self.rows.clear();
        self.shown.clear();
        // The newest first.
        for (i, c) in self.kept.iter().enumerate().rev() {
            if !self.all && !c.is_call() {
                continue;
            }
            self.shown.push(i);
            self.rows.push(vec![
                c.request.method.clone(),
                c.status.map(|s| s.to_string()).unwrap_or_default(),
                place(&c.request.url).to_string(),
            ]);
        }
        let selected = self.selected.as_ref();
        self.table.selected = (self.shown.iter())
            .position(|&i| Some(&self.kept[i].id) == selected)
            .filter(|_| selected.is_some());
    }

    /// The panel. Returns true when it was closed.
    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) -> bool {
        let s = cx.services;
        let mut close = false;
        let mut hand_over = false;
        egui::Frame::new()
            .fill(theme.panel_bg)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .inner_margin(10.0)
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.set_height(ui.available_height());
                form::centred_row(ui, |ui| {
                    ui.strong(s.t("browser-requests"));
                    hs_ui::toolbar::hard_right(ui, |ui| {
                        if form::icon_button(ui, theme, ph::X, 14.0, false)
                            .tip(s.t("browser-requests-close"))
                            .clicked()
                        {
                            close = true;
                        }
                    });
                });
                form::hint(ui, theme, &s.t("browser-requests-about"));
                ui.add_space(form::ROW_GAP);
                form::centred_row_wrapped(ui, |ui| {
                    if ui
                        .checkbox(&mut self.all, s.t("browser-requests-all"))
                        .tip(s.t("browser-requests-all-tip"))
                        .changed()
                    {
                        self.dirty = true;
                    }
                    ui.add_space(form::OPTION_GAP);
                    let label = s.t("browser-requests-clear");
                    if ui
                        .add_enabled(!self.kept.is_empty(), |ui: &mut egui::Ui| {
                            form::button(ui, theme, ph::BROOM, &label)
                        })
                        .clicked()
                    {
                        self.clear();
                    }
                });
                ui.add_space(form::PANE_GAP);
                self.refresh();
                let columns = [
                    ColumnSpec::new(s.t("browser-requests-method"), 70.0),
                    ColumnSpec::new(s.t("browser-requests-status"), 60.0).numeric(),
                    ColumnSpec::new(s.t("browser-requests-address"), 260.0),
                ];
                let empty = s.t("browser-requests-empty");
                let table = DataTable {
                    theme,
                    columns: &columns,
                    rows: &self.rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: true,
                    copy_row_label: &s.t("table-copy-row"),
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: Some(&empty),
                };
                let height = ui.available_height();
                let r = ui
                    .push_id("browser-requests", |ui| {
                        // The one that is picked shows under the list.
                        let share = if self.selected.is_some() { 0.5 } else { 1.0 };
                        ui.set_max_height(height * share);
                        table.show(ui, &mut self.table)
                    })
                    .inner;
                if let Some(i) = r.clicked.or(r.double_clicked)
                    && let Some(&at) = self.shown.get(i)
                {
                    self.selected = Some(self.kept[at].id.clone());
                    hand_over = r.double_clicked.is_some();
                }
                if let Some(c) = self.picked() {
                    ui.add_space(form::PANE_GAP);
                    ui.separator();
                    ui.add_space(form::PANE_GAP);
                    let label = s.t("browser-requests-open");
                    hand_over |= form::button(ui, theme, ph::ARROW_SQUARE_OUT, &label)
                        .tip(s.t("browser-requests-open-tip"))
                        .clicked();
                    ui.add_space(form::ROW_GAP);
                    egui::ScrollArea::vertical()
                        .id_salt("browser-request")
                        .auto_shrink([false, false])
                        .show(ui, |ui| detail(ui, theme, s, c));
                }
            });
        if hand_over && let Some(c) = self.picked() {
            let c = c.clone();
            open_in_api(&c, cx);
        }
        close
    }

    fn picked(&self) -> Option<&Captured> {
        let id = self.selected.as_ref()?;
        self.kept.iter().rev().find(|c| &c.id == id)
    }
}

/// The address without its scheme, which every row would begin with.
fn place(url: &str) -> &str {
    url.split_once("://").map_or(url, |(_, rest)| rest)
}

/// What was sent. A header that names a secret is masked: the panel can be
/// on a shared screen.
fn detail(ui: &mut egui::Ui, theme: &Theme, s: &hs_core::Services, c: &Captured) {
    let r = &c.request;
    let address = format!("{} {}", r.method, r.url);
    ui.add(egui::Label::new(egui::RichText::new(address).strong()).wrap());
    ui.add_space(form::ROW_GAP);
    let shown: Vec<(&str, &str)> = (r.headers.iter())
        .map(|(k, v)| {
            let hidden = hs_core::secrets::looks_secret(k);
            (
                k.as_str(),
                if hidden {
                    "••••••••"
                } else {
                    v.as_str()
                },
            )
        })
        .collect();
    form::detail_table(ui, theme, "browser-request-headers", shown);
    if c.body_missing {
        ui.add_space(form::ROW_GAP);
        form::note(ui, theme, ph::INFO, &s.t("browser-requests-no-body"));
    }
    if let Some(body) = &r.body {
        ui.add_space(form::ROW_GAP);
        let end = body
            .char_indices()
            .nth(SHOWN)
            .map_or(body.len(), |(i, _)| i);
        ui.add(egui::Label::new(egui::RichText::new(&body[..end]).monospace()).wrap());
        if end < body.len() {
            form::hint(ui, theme, &s.t("browser-requests-cut"));
        }
    }
}

fn open_in_api(c: &Captured, cx: &mut ToolContext) {
    let Ok(body) = serde_json::to_string(&c.request) else {
        return;
    };
    cx.actions.push(Action::OpenToolNewTab {
        factory_id: "api".into(),
        request: Some(OpenRequest::Text {
            mime: HTTP_REQUEST_MIME.into(),
            body,
        }),
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(id: &str, kind: &str, request: Value) -> String {
        serde_json::json!({ "requestId": id, "type": kind, "request": request }).to_string()
    }

    fn call(id: &str) -> Captured {
        let request = serde_json::json!({
            "url": "https://api.example.com/orders?page=2#top", "method": "POST",
            "headers": { "Content-Type": "application/json", "Authorization": "Bearer abc" },
            "hasPostData": true, "postData": "{\"n\":1}",
        });
        Captured::from_event(&event(id, "Fetch", request)).unwrap()
    }

    #[test]
    fn a_request_is_read_from_the_web_views_words() {
        let c = call("7");
        assert_eq!(c.request.method, "POST");
        assert_eq!(c.request.url, "https://api.example.com/orders?page=2");
        assert_eq!(c.request.body.as_deref(), Some("{\"n\":1}"));
        let auth = ("Authorization".to_string(), "Bearer abc".to_string());
        assert!(c.request.headers.contains(&auth));
        assert!(!c.body_missing && c.is_call());
        assert!(
            !format!("{c:?}").contains("abc"),
            "a log line holds no token"
        );
        // An upload's body is not passed on; a picture in the page is no
        // request to a server; and neither is nonsense.
        let upload = serde_json::json!({ "url": "http://h/up", "method": "POST",
            "headers": {}, "hasPostData": true });
        assert!(
            Captured::from_event(&event("1", "XHR", upload))
                .unwrap()
                .body_missing
        );
        let data = serde_json::json!({ "url": "data:image/png;base64,AA", "method": "GET",
            "headers": {} });
        assert!(Captured::from_event(&event("1", "Image", data)).is_none());
        assert!(Captured::from_event("{").is_none());
    }

    #[test]
    fn what_is_kept_has_an_end_and_closing_forgets() {
        let mut r = Requests::default();
        for i in 0..MAX_KEPT + 20 {
            r.add(call(&i.to_string()));
        }
        assert_eq!(r.kept.len(), MAX_KEPT);
        assert_eq!(r.kept[0].id, "20");
        let answer = r#"{"requestId":"30","response":{"status":404}}"#;
        let (id, status) = answered(answer).unwrap();
        r.answered(&id, status);
        assert_eq!(r.kept[10].status, Some(404));
        let mut big = call("big");
        big.request.body = Some("x".repeat(MAX_CHARS - 10));
        r.add(big);
        assert!(r.kept.len() < 3 && r.chars <= MAX_CHARS, "{}", r.kept.len());
        r.clear();
        assert_eq!((r.kept.len(), r.chars), (0, 0));
    }

    #[test]
    fn the_list_shows_calls_first_and_everything_when_asked() {
        let mut r = Requests::default();
        r.add(call("1"));
        let picture =
            serde_json::json!({ "url": "http://h/a.png", "method": "GET", "headers": {} });
        r.add(Captured::from_event(&event("2", "Image", picture)).unwrap());
        r.refresh();
        assert_eq!(r.rows.len(), 1);
        r.all = true;
        r.dirty = true;
        r.refresh();
        assert_eq!(r.rows[0][2], "h/a.png");
        assert_eq!(r.rows.len(), 2);
    }
}
