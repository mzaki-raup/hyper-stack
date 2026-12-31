//! The forge's list views (docs/tools/git-activity.md, the Forge
//! addendum): pull requests (FEAT-0164) and issues (FEAT-0165). What the
//! two share is written once here - a list read a page at a time by
//! state, the filter over the rows read, the table and a row's menu - and
//! each kind adds its columns, its menu's items and its create panel.
//!
//! Nothing here talks to the server or to git on the UI thread: a view
//! says what it wants (another state, the next page, a create, a
//! checkout) and `ForgeView::tick` or the pane does it.

use std::future::Future;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

use hs_core::i18n::I18n;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::forge::{Host, Issue, IssueState, Label, ListState, NewPull, PrState, PullRequest};
use crate::forge_view::{
    Count, Create, Kind, MenuItem, ViewPick, failed, loading, menu_items, view_head, web_url,
};

type Slot<T> = Arc<Mutex<Option<T>>>;

/// How wide the State dropdown is: its longest word and the caret.
const STATE_WIDTH: f32 = 110.0;

/// One read of a list: a page of the rows in `state`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ask {
    pub state: ListState,
    /// From 1.
    pub page: u32,
    /// Read the first open page too: the tree's count is of the open
    /// rows, whatever the view lists.
    pub open_too: bool,
}

/// What a read brought back.
pub struct Answer<T> {
    ask: Ask,
    open: Option<Result<Count, String>>,
    rows: Result<(Vec<T>, bool), String>,
}

impl Ask {
    /// Make the read with `page`, the host's own call for one page.
    pub async fn run<T, F, Fut>(self, page: F) -> Answer<T>
    where
        F: Fn(ListState, u32) -> Fut,
        Fut: Future<Output = Result<(Vec<T>, bool), String>>,
    {
        let open = if self.open_too {
            let first = page(ListState::Open, 1).await;
            Some(first.map(|(rows, more)| Count {
                n: rows.len(),
                more,
            }))
        } else {
            None
        };
        Answer {
            ask: self,
            open,
            rows: page(self.state, self.page).await,
        }
    }

    /// The read could not be made at all: no client, or no token.
    pub fn refused<T>(self, error: String) -> Answer<T> {
        Answer {
            ask: self,
            open: self.open_too.then(|| Err(error.clone())),
            rows: Err(error),
        }
    }
}

/// One of the forge's lists as its view shows it: the rows of one state,
/// read a page at a time, and the count of open rows the tree shows.
pub struct List<T> {
    state: ListState,
    rows: Vec<T>,
    /// The server may have another page.
    more: bool,
    /// How many pages `rows` holds.
    pages: u32,
    /// An answer for `state` was applied: an empty list is then empty,
    /// not unread.
    answered: bool,
    error: Option<String>,
    open: Option<Result<Count, String>>,
    stale: bool,
    want_more: bool,
    loading: bool,
    slot: Slot<Answer<T>>,
    /// Moves with every answer applied and every change of state, so
    /// what is built from the rows is built once per change.
    rev: u64,
}

/// The next revision of any list: one counter for them all, so a list
/// made new again never repeats a number a table was built from.
fn next_rev() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

impl<T> Default for List<T> {
    fn default() -> Self {
        Self {
            state: ListState::Open,
            rows: Vec::new(),
            more: false,
            pages: 0,
            answered: false,
            error: None,
            open: None,
            stale: false,
            want_more: false,
            loading: false,
            slot: Slot::default(),
            rev: 0,
        }
    }
}

impl<T: Row> List<T> {
    /// The count of open rows, or why it could not be read; `None`
    /// before the first answer.
    pub fn open(&self) -> Option<&Result<Count, String>> {
        self.open.as_ref()
    }

    pub fn loading(&self) -> bool {
        self.loading
    }

    /// Read the first page again on the next frame.
    pub fn refresh(&mut self) {
        self.stale = true;
    }

    /// Read the next page on the next frame, when there may be one.
    pub fn load_more(&mut self) {
        self.want_more = self.more;
    }

    /// List the rows of another state: what was read is of the old one.
    pub fn set_state(&mut self, state: ListState) {
        if state == self.state {
            return;
        }
        self.state = state;
        self.rows.clear();
        self.more = false;
        self.pages = 0;
        self.answered = false;
        self.error = None;
        self.want_more = false;
        self.stale = true;
        self.rev = next_rev();
    }

    /// Whether a read is due: one at a time.
    pub fn wants(&self) -> bool {
        !self.loading && (self.stale || (self.want_more && self.more))
    }

    /// Start the read that is due: what to ask, and where the answer
    /// goes.
    pub fn begin(&mut self) -> Option<(Ask, Slot<Answer<T>>)> {
        if !self.wants() {
            return None;
        }
        let ask = if self.stale {
            Ask {
                state: self.state,
                page: 1,
                open_too: self.state != ListState::Open,
            }
        } else {
            Ask {
                state: self.state,
                page: self.pages + 1,
                open_too: false,
            }
        };
        self.stale = false;
        self.want_more = false;
        self.loading = true;
        Some((ask, self.slot.clone()))
    }

    /// The read that is due cannot be made: its answer is `error`.
    pub fn refuse(&mut self, error: &str) {
        if let Some((ask, _)) = self.begin() {
            self.apply(ask.refused(error.to_string()));
        }
    }

    /// Take the answer the runtime left, if one arrived.
    pub fn take(&mut self) {
        let answer = self.slot.lock().take();
        if let Some(answer) = answer {
            self.apply(answer);
        }
    }

    fn apply(&mut self, answer: Answer<T>) {
        let Answer { ask, open, rows } = answer;
        self.loading = false;
        // The count is of the open rows, whichever read brought it.
        if let Some(open) = open {
            self.open = Some(open);
        }
        // The view moved to another state while this was on its way.
        if ask.state != self.state {
            return;
        }
        match rows {
            Ok((rows, more)) => {
                if ask.page <= 1 {
                    self.rows = rows;
                } else {
                    self.rows.extend(rows);
                    T::after_more(&mut self.rows);
                }
                self.more = more;
                self.pages = ask.page;
                self.error = None;
                if self.state == ListState::Open {
                    self.open = Some(Ok(Count {
                        n: self.rows.len(),
                        more,
                    }));
                }
            }
            Err(e) => {
                // A first page refused is the list refused; a later one
                // leaves the rows that were read.
                if ask.page <= 1 {
                    self.rows.clear();
                    self.more = false;
                    self.pages = 0;
                    if self.state == ListState::Open {
                        self.open = Some(Err(e.clone()));
                    }
                }
                self.error = Some(e);
            }
        }
        self.answered = true;
        self.rev = next_rev();
    }
}

/// A list in a given state, for this crate's tests.
#[cfg(test)]
impl<T: Row> List<T> {
    /// One page of open rows, read.
    pub fn read(rows: Vec<T>, more: bool) -> Self {
        let mut list = Self::default();
        list.refresh();
        list.take_as(rows);
        list.more = more;
        if let Some(Ok(count)) = &mut list.open {
            count.more = more;
        }
        list
    }

    /// The first read, refused.
    pub fn refused(error: &str) -> Self {
        let mut list = Self::default();
        list.refresh();
        list.refuse(error);
        list
    }

    /// The read on its way - or the one that is due - answered with
    /// `rows` and no more.
    pub fn take_as(&mut self, rows: Vec<T>) {
        let ask = self.begin().map(|(ask, _)| ask).unwrap_or(Ask {
            state: self.state,
            page: 1,
            open_too: false,
        });
        self.apply(Answer {
            ask,
            open: None,
            rows: Ok((rows, false)),
        });
    }
}

/// What a kind of row gives the shared table.
pub trait Row {
    /// Which column holds the state's word, drawn in its colour.
    const STATE_COLUMN: usize;
    fn columns(i18n: &I18n) -> Vec<ColumnSpec>;
    /// One cell a column, in the columns' order.
    fn cells(&self, i18n: &I18n) -> Vec<String>;
    fn state_colour(&self, theme: &Theme) -> egui::Color32;
    /// Its page on the forge, as the server gave it.
    fn url(&self) -> &str;
    /// Put the rows in order again after a later page was added to them.
    /// Most lists are one list on the server, and a later page follows
    /// the pages before it; one read as two lists does not.
    fn after_more(_rows: &mut [Self])
    where
        Self: Sized,
    {
    }
}

/// Whether a row's cells hold `needle`, which is already lower case.
pub fn matches(cells: &[String], needle: &str) -> bool {
    needle.is_empty() || cells.iter().any(|c| c.to_lowercase().contains(needle))
}

/// When a row last changed, as the table shows it: the host's RFC 3339
/// time in local time, to the minute - and the host's own text when it
/// is not one.
pub fn local_stamp(rfc3339: &str) -> String {
    chrono::DateTime::parse_from_rfc3339(rfc3339)
        .map(|t| {
            t.with_timezone(&chrono::Local)
                .format("%Y-%m-%d %H:%M")
                .to_string()
        })
        .unwrap_or_else(|_| rfc3339.to_string())
}

fn list_state_key(state: ListState) -> &'static str {
    match state {
        ListState::Open => "git-forge-open",
        ListState::Closed => "git-forge-closed",
        ListState::All => "git-forge-all",
    }
}

/// A list's table as it is drawn: built when the rows, the language or
/// the filter change, never per frame.
#[derive(Default)]
pub struct ListTable {
    /// The list's revision, the language and the filter the rows were
    /// built from.
    built: Option<(u64, String, String)>,
    columns: Vec<ColumnSpec>,
    /// The rows the filter lets through.
    rows: Vec<Vec<String>>,
    /// Which row of the list each of them is.
    index: Vec<usize>,
    filter: String,
    state: TableState,
}

impl ListTable {
    fn sync<T: Row>(&mut self, rev: u64, i18n: &I18n, rows: &[T]) {
        let same = |(built, locale, filter): &(u64, String, String)| {
            *built == rev && *locale == i18n.locale && *filter == self.filter
        };
        if self.built.as_ref().is_some_and(same) {
            return;
        }
        let needle = self.filter.trim().to_lowercase();
        self.columns = T::columns(i18n);
        self.rows.clear();
        self.index.clear();
        for (i, row) in rows.iter().enumerate() {
            let cells = row.cells(i18n);
            if matches(&cells, &needle) {
                self.rows.push(cells);
                self.index.push(i);
            }
        }
        // The rows under the selection are other rows now.
        self.state.selected = None;
        self.built = Some((rev, i18n.locale.clone(), self.filter.clone()));
    }

    /// The web address of the row selected in the table, when it has one
    /// a browser is sent to: what the palette's Open and Copy Link act on.
    pub fn selected_link<'a, T: Row>(&self, list: &'a List<T>) -> Option<&'a str> {
        let row = *self.index.get(self.state.selected?)?;
        web_url(list.rows.get(row)?.url())
    }
}

/// What happened in a list this frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ListEvent {
    None,
    /// Item `item` of the menu of the list's row `row`; a double-click
    /// on a row is its first item.
    Item {
        row: usize,
        item: usize,
    },
    /// Open Settings, from the error state.
    Settings,
}

/// A list view under its head: the State dropdown, the filter and Load
/// More on one row, then the table - or the loading or the error state.
/// `menu` gives the items of a row's right-click menu.
#[allow(clippy::too_many_arguments)] // one call a view; a struct would only rename them
pub fn list_ui<T: Row>(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    list: &mut List<T>,
    table: &mut ListTable,
    salt: &'static str,
    empty_key: &str,
    menu: &dyn Fn(&T) -> Vec<MenuItem>,
) -> ListEvent {
    let mut event = ListEvent::None;
    form::centred_row_wrapped(ui, |ui| {
        // Each label whole: the row wraps, a label does not.
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        hs_ui::toolbar::label(ui, i18n.t("git-forge-col-state"));
        let mut state = list.state;
        egui::ComboBox::from_id_salt((salt, "state"))
            .selected_text(i18n.t(list_state_key(state)))
            .width(STATE_WIDTH)
            .show_ui(ui, |ui| {
                for option in [ListState::Open, ListState::Closed, ListState::All] {
                    form::selectable_value(ui, &mut state, option, i18n.t(list_state_key(option)));
                }
            });
        list.set_state(state);
        ui.label(egui::RichText::new(ph::MAGNIFYING_GLASS).color(theme.text_muted));
        ui.add(
            form::line_edit(&mut table.filter)
                .hint_text(i18n.t("git-forge-filter-hint"))
                .desired_width(form::FIELD_MIN_WIDTH),
        );
        let can = list.more && !list.loading;
        let more = ui.add_enabled(can, |ui: &mut egui::Ui| {
            form::button(ui, theme, ph::CARET_DOUBLE_DOWN, &i18n.t("git-load-more"))
        });
        if more.clicked() {
            list.load_more();
        }
    });
    ui.add_space(form::PANE_GAP);
    if !list.answered {
        loading(ui, theme, &i18n.t("git-forge-loading"));
        return event;
    }
    if let Some(error) = &list.error {
        if list.rows.is_empty() {
            if failed(ui, theme, i18n, error) {
                event = ListEvent::Settings;
            }
            return event;
        }
        // A later page was refused: the rows read stay, under the reason.
        form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(error));
        ui.add_space(form::PANE_GAP);
    }
    table.sync(list.rev, i18n, &list.rows);
    let empty = table.rows.is_empty().then(|| {
        i18n.t(if list.rows.is_empty() {
            empty_key
        } else {
            "git-forge-no-match"
        })
    });
    let (rows, index) = (&list.rows, &table.index);
    let resp = DataTable {
        theme,
        columns: &table.columns,
        rows: &table.rows,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: "",
        // The row's menu is the view's own items, not Copy Row.
        built_in_menu: false,
        row_icons: None,
        empty_hint: empty.as_deref(),
    }
    .show_with_menu(
        ui,
        &mut table.state,
        &|row, column| {
            if column != T::STATE_COLUMN {
                return None;
            }
            Some(rows.get(*index.get(row)?)?.state_colour(theme))
        },
        // The row's own context menu, as every other menu in the crate.
        &mut |ui, shown| {
            let Some(row) = index.get(shown).copied() else {
                return;
            };
            let Some(listed) = rows.get(row) else {
                return;
            };
            if let Some(item) = menu_items(ui, &menu(listed)) {
                event = ListEvent::Item { row, item };
            }
        },
    );
    if let Some(row) = resp
        .double_clicked
        .and_then(|shown| index.get(shown).copied())
    {
        event = ListEvent::Item { row, item: 0 };
    }
    // A right-click selects the row its menu is of.
    if let Some(shown) = resp.secondary {
        table.state.selected = Some(shown);
    }
    event
}

/// The least height a list is worth drawing in: its filter row, the
/// table's header and three rows with the spacing under them.
fn list_floor(ui: &egui::Ui) -> f32 {
    form::field_height(ui)
        + form::PANE_GAP
        + hs_ui::table::header_height()
        + 4.0 * hs_ui::table::row_height()
}

/// A view's create panel with its list under it. The list takes the
/// height the panel leaves, and never less than `list_floor`: where the
/// pane is too short for both - the smallest window - the two scroll
/// together, so a row is never cut off at the pane's edge (BUG-0156).
fn under_panel<P, L>(
    ui: &mut egui::Ui,
    salt: &'static str,
    panel: impl FnOnce(&mut egui::Ui) -> P,
    list: impl FnOnce(&mut egui::Ui) -> L,
) -> (P, L) {
    // Measured before the area opens: inside it the height is unbounded.
    let whole = ui.available_height();
    let floor = list_floor(ui);
    egui::ScrollArea::vertical()
        .id_salt((salt, "under-panel"))
        .auto_shrink([false; 2])
        .show(ui, |ui| {
            let top = ui.cursor().top();
            let made = panel(ui);
            ui.add_space(form::PANE_GAP);
            let left = (whole - (ui.cursor().top() - top)).max(floor);
            let size = egui::vec2(ui.available_width(), left);
            (made, ui.allocate_ui(size, list).inner)
        })
        .inner
}

/// What a list view knows of the repository on its forge.
pub struct Target<'a> {
    pub host: Host,
    /// `owner/repo`, as the forge names it.
    pub repo: &'a str,
    /// The forge's address, as the credential has it.
    pub host_name: &'a str,
    /// The repository's default branch, once the forge has said.
    pub default_branch: Option<&'a str>,
    /// A create is on its way: one at a time.
    pub creating: bool,
}

/// What a view takes from the repository itself, borrowed from the pane
/// for one frame.
pub struct Repo<'a> {
    pub branches: &'a [hs_git::Branch],
    /// Moves when `branches` is read again.
    pub rev: u64,
    /// The remote the forge is behind.
    pub remote: &'a str,
    /// A git operation is running: Check Out waits for it.
    pub busy: bool,
}

/// What the Create panel takes from the repository's branches: built
/// when they are read again, never per frame.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct BranchFacts {
    key: Option<(u64, String)>,
    /// The branch checked out; `None` on a detached HEAD.
    pub current: Option<String>,
    /// Its last commit's subject: the title a pull request starts with.
    pub subject: String,
    /// The branches the remote has: the bases to pick from.
    pub bases: Vec<String>,
    /// The remote has the current branch: it was pushed.
    pub pushed: bool,
}

impl BranchFacts {
    fn sync(&mut self, repo: &Repo<'_>) {
        let same = |(rev, remote): &(u64, String)| *rev == repo.rev && remote == repo.remote;
        if self.key.as_ref().is_some_and(same) {
            return;
        }
        *self = branch_facts(repo.branches, repo.remote);
        self.key = Some((repo.rev, repo.remote.to_string()));
    }
}

/// [`BranchFacts`] of `branches`, for the remote named `remote`.
pub fn branch_facts(branches: &[hs_git::Branch], remote: &str) -> BranchFacts {
    let current = branches.iter().find(|b| !b.remote && b.current);
    let prefix = format!("{remote}/");
    let bases: Vec<String> = branches
        .iter()
        .filter(|b| b.remote)
        .filter_map(|b| b.name.strip_prefix(&prefix))
        .map(str::to_string)
        .collect();
    let pushed = current.is_some_and(|c| bases.contains(&c.name));
    BranchFacts {
        key: None,
        current: current.map(|c| c.name.clone()),
        subject: current.map(|c| c.subject.clone()).unwrap_or_default(),
        bases,
        pushed,
    }
}

/// Why a pull request cannot be created yet, as the locale key of the
/// reason shown under Create; `None` when it can.
pub fn pull_blocked(
    title: &str,
    head: Option<&str>,
    base: &str,
    pushed: bool,
) -> Option<&'static str> {
    let base = base.trim();
    let Some(head) = head else {
        return Some("git-forge-need-branch");
    };
    if base.is_empty() {
        Some("git-forge-need-base")
    } else if base == head {
        Some("git-forge-same-branch")
    } else if !pushed {
        Some("git-forge-not-pushed")
    } else if title.trim().is_empty() {
        Some("git-forge-need-title")
    } else {
        None
    }
}

/// A branch name git takes as a branch and nothing else: the head of a
/// pull request is the server's text, and it reaches a git command line.
pub fn plain_branch(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with(['-', '/', '.'])
        && !name.ends_with(['/', '.'])
        && !name.ends_with(".lock")
        && !name.contains("..")
        && !name.contains("//")
        && !name.contains("@{")
        && !name
            .chars()
            .any(|c| c.is_control() || " ~^:?*[\\".contains(c))
}

/// How a pull request's head is fetched and switched to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Checkout {
    pub remote: String,
    /// What is fetched: `source:destination`.
    pub refspec: String,
    /// The local branch switched to.
    pub local: String,
    /// The remote-tracking branch a new local branch starts from and
    /// tracks; `None` for a fork's head, which the fetch itself puts in
    /// `local`.
    pub track: Option<String>,
}

/// The checkout of pull request `number`, whose head is the branch
/// `head`. A branch of the same repository is fetched into its
/// remote-tracking branch and checked out tracking it; a fork's head is
/// fetched through the host's own ref - `pull/<n>/head` into `pr-<n>`,
/// GitLab's `merge-requests/<n>/head` into `mr-<n>`. `None` when `head`
/// is not a name git takes.
pub fn checkout_plan(
    host: Host,
    remote: &str,
    number: u64,
    head: &str,
    fork: bool,
) -> Option<Checkout> {
    if fork {
        let (source, local) = match host {
            Host::GitHub | Host::Forgejo => {
                (format!("refs/pull/{number}/head"), format!("pr-{number}"))
            }
            Host::GitLab => (
                format!("refs/merge-requests/{number}/head"),
                format!("mr-{number}"),
            ),
        };
        return Some(Checkout {
            remote: remote.to_string(),
            // No `+`: a local branch with commits of its own is not
            // overwritten, git refuses instead.
            refspec: format!("{source}:refs/heads/{local}"),
            local,
            track: None,
        });
    }
    plain_branch(head).then(|| Checkout {
        remote: remote.to_string(),
        // As the remote's own fetch does it: the remote-tracking branch
        // follows the remote, forced or not.
        refspec: format!("+refs/heads/{head}:refs/remotes/{remote}/{head}"),
        local: head.to_string(),
        track: Some(format!("{remote}/{head}")),
    })
}

/// Fetch a pull request's head and switch to it, with git's credential
/// environment `env`. Runs on the blocking pool. Nothing is stashed or
/// discarded: when the work tree has changes the switch would overwrite,
/// git's own refusal is the error and the work tree is as it was.
pub fn check_out(root: &Path, plan: &Checkout, env: &[(String, String)]) -> Result<String, String> {
    let fetched = hs_git::write::fetch_ref_env(root, &plan.remote, &plan.refspec, env)
        .map_err(|e| e.to_string())?;
    let exists = hs_git::branches(root)
        .map_err(|e| e.to_string())?
        .iter()
        .any(|b| !b.remote && b.name == plan.local);
    match (&plan.track, exists) {
        // A new local branch, starting at the remote's and tracking it.
        (Some(from), false) => hs_git::write::create_branch(root, &plan.local, Some(from)),
        _ => hs_git::write::checkout(root, &plan.local),
    }
    .map_err(|e| e.to_string())?;
    Ok(fetched)
}

fn pr_state_key(state: PrState) -> &'static str {
    match state {
        PrState::Open => "git-forge-open",
        PrState::Draft => "git-forge-draft",
        PrState::Merged => "git-forge-merged",
        PrState::Closed => "git-forge-closed",
    }
}

impl Row for PullRequest {
    const STATE_COLUMN: usize = 4;

    fn columns(i18n: &I18n) -> Vec<ColumnSpec> {
        vec![
            ColumnSpec::new(i18n.t("git-forge-col-number"), 70.0).numeric(),
            ColumnSpec::new(i18n.t("git-forge-col-title"), 340.0),
            ColumnSpec::new(i18n.t("git-forge-col-author"), 130.0),
            ColumnSpec::new(i18n.t("git-forge-col-branches"), 220.0),
            ColumnSpec::new(i18n.t("git-forge-col-state"), 100.0),
            ColumnSpec::new(i18n.t("git-forge-col-updated"), 140.0),
        ]
    }

    fn cells(&self, i18n: &I18n) -> Vec<String> {
        vec![
            self.number.to_string(),
            self.title.clone(),
            self.author.clone(),
            format!("{} \u{2192} {}", self.head, self.base),
            i18n.t(pr_state_key(self.state)),
            local_stamp(&self.updated),
        ]
    }

    /// Open green, a draft muted, merged in the accent, closed red: a
    /// draft and a merged one are told apart from the open and the
    /// closed.
    fn state_colour(&self, theme: &Theme) -> egui::Color32 {
        match self.state {
            PrState::Open => theme.success,
            PrState::Draft => theme.text_muted,
            PrState::Merged => theme.accent,
            PrState::Closed => theme.error,
        }
    }

    fn url(&self) -> &str {
        &self.url
    }

    /// Every host is asked for pull requests newest change first, so
    /// that order is kept across pages. It matters on GitLab, whose
    /// Closed list is two lists - merged and closed - read page by page:
    /// a second page of one can hold a row newer than the first page of
    /// the other. RFC 3339 in one zone sorts as text.
    fn after_more(rows: &mut [Self]) {
        rows.sort_by(|a, b| b.updated.cmp(&a.updated));
    }
}

/// The items of a pull request's menu, in order.
const PULL_OPEN: usize = 0;
const PULL_CHECK_OUT: usize = 1;

/// What the pull request's menu item `item` asks the pane for.
fn pull_pick(
    i18n: &I18n,
    host: Host,
    remote: &str,
    pull: &PullRequest,
    item: usize,
) -> Option<ViewPick> {
    let link = web_url(&pull.url).map(str::to_string);
    match item {
        PULL_OPEN => link.map(ViewPick::OpenUrl),
        PULL_CHECK_OUT => Some(
            match checkout_plan(host, remote, pull.number, &pull.head, pull.head_is_fork) {
                Some(plan) => ViewPick::CheckOut(plan),
                None => ViewPick::Refused(
                    i18n.t_args("git-forge-bad-branch", &[("branch", &pull.head)]),
                ),
            },
        ),
        _ => link.map(ViewPick::CopyUrl),
    }
}

/// What a new pull request is made of, while it is being written.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct PullDraft {
    pub open: bool,
    title: String,
    body: String,
    base: String,
    draft: bool,
    /// The default branch was offered as the base once; a base the user
    /// then empties stays empty.
    base_offered: bool,
}

impl PullDraft {
    /// Open the panel: the title starts as the branch's last commit
    /// subject. What was already typed stays.
    fn start(&mut self, subject: &str) {
        self.open = true;
        if self.title.trim().is_empty() {
            self.title = subject.to_string();
        }
    }

    /// Offer the repository's default branch as the base, once it is
    /// known and once only.
    fn offer_base(&mut self, default_branch: Option<&str>) {
        if self.base_offered {
            return;
        }
        if let Some(branch) = default_branch {
            self.base_offered = true;
            if self.base.trim().is_empty() {
                self.base = branch.to_string();
            }
        }
    }
}

/// Everything the Pull Requests view keeps besides its list.
#[derive(Default)]
pub struct PullsView {
    pub table: ListTable,
    pub draft: PullDraft,
    /// Create was asked for: the panel opens on the next frame drawn,
    /// when the branch's subject is at hand.
    pub opening: bool,
    facts: BranchFacts,
}

pub fn create_pull_key(host: Host) -> &'static str {
    match host {
        Host::GitLab => "git-forge-create-merge",
        Host::GitHub | Host::Forgejo => "git-forge-create-pull",
    }
}

/// The Pull Requests view (Merge Requests on GitLab): its head with
/// Refresh and Create, the create panel while it is open, and the list.
/// `reading` is a read on its way.
#[allow(clippy::too_many_arguments)] // one call; a struct would only rename them
pub fn pulls_view(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    kind: &Kind,
    on: &Target<'_>,
    list: &mut List<PullRequest>,
    view: &mut PullsView,
    repo: &Repo<'_>,
    reading: bool,
) -> Option<ViewPick> {
    view.facts.sync(repo);
    if view.opening {
        view.opening = false;
        view.draft.start(&view.facts.subject);
    }
    if view.draft.open {
        view.draft.offer_base(on.default_branch);
    }
    form::pane(ui, |ui| {
        let mut pick = None;
        let create = i18n.t(create_pull_key(on.host));
        let refresh = view_head(
            ui,
            theme,
            i18n,
            kind,
            "git-forge-pulls-sub",
            reading,
            |ui| {
                if hs_ui::toolbar::tab(ui, theme, view.draft.open, ph::PLUS, &create).clicked() {
                    if view.draft.open {
                        view.draft.open = false;
                    } else {
                        view.opening = true;
                    }
                }
            },
        );
        if refresh {
            pick = Some(ViewPick::Refresh);
        }
        let menu = |pull: &PullRequest| {
            let link = web_url(&pull.url).is_some();
            vec![
                MenuItem {
                    icon: ph::ARROW_SQUARE_OUT,
                    label: i18n.t("git-forge-open-browser"),
                    enabled: link,
                },
                MenuItem {
                    icon: ph::SIGN_IN,
                    label: i18n.t("git-menu-checkout"),
                    enabled: !repo.busy,
                },
                MenuItem {
                    icon: ph::COPY,
                    label: i18n.t("git-forge-copy-link"),
                    enabled: link,
                },
            ]
        };
        let empty = match on.host {
            Host::GitLab => "git-forge-merges-none",
            Host::GitHub | Host::Forgejo => "git-forge-pulls-none",
        };
        let (draft, facts, table) = (&mut view.draft, &view.facts, &mut view.table);
        let mut rows =
            |ui: &mut egui::Ui| list_ui(ui, theme, i18n, list, table, "forge-pulls", empty, &menu);
        let event = if draft.open {
            let (new, event) = under_panel(
                ui,
                "forge-pulls",
                |ui| pull_panel(ui, theme, i18n, on, draft, facts, &create),
                &mut rows,
            );
            if let Some(new) = new {
                pick = Some(ViewPick::Create(Create::Pull(new)));
            }
            event
        } else {
            rows(ui)
        };
        match event {
            ListEvent::Settings => pick = Some(ViewPick::Settings),
            ListEvent::Item { row, item } => {
                let asked = list
                    .rows
                    .get(row)
                    .and_then(|pull| pull_pick(i18n, on.host, repo.remote, pull, item));
                pick = asked.or(pick);
            }
            ListEvent::None => {}
        }
        pick
    })
}

/// A create panel's frame, as the toolbar's verb panels have it: the
/// surface fill, the panel's name, then its form.
pub fn create_frame<R>(
    ui: &mut egui::Ui,
    theme: &Theme,
    title: &str,
    add: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    egui::Frame::new()
        .fill(theme.surface)
        .inner_margin(egui::Margin::symmetric(
            form::PANE_MARGIN as i8,
            form::PANE_GAP as i8,
        ))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            form::subsection(ui, theme, title);
            ui.add_space(form::ROW_GAP);
            add(ui)
        })
        .inner
}

/// A create panel's last rows: Create and Cancel, and under them the
/// reason Create cannot be pressed yet. Returns (create, cancel).
pub fn create_buttons(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    title: &str,
    blocked: Option<&str>,
    creating: bool,
) -> (bool, bool) {
    let mut asked = (false, false);
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        ui.spacing_mut().item_spacing.x = form::BUTTON_GAP;
        let create = ui.add_enabled(blocked.is_none() && !creating, |ui: &mut egui::Ui| {
            form::primary_button(ui, theme, &format!("{} {title}", ph::PLUS))
        });
        asked.0 = create.clicked();
        asked.1 = form::button(ui, theme, ph::X, &i18n.t("cancel")).clicked();
    });
    if let Some(reason) = blocked {
        ui.add_space(form::ROW_GAP);
        form::hint(ui, theme, reason);
    }
    asked
}

/// The Create Pull Request panel: Title, Base, Draft and Description,
/// where it will be created, and Create - disabled, with the reason
/// under it, while the branch is the base or was not pushed.
fn pull_panel(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    on: &Target<'_>,
    draft: &mut PullDraft,
    facts: &BranchFacts,
    title: &str,
) -> Option<NewPull> {
    create_frame(ui, theme, title, |ui| {
        form::field_grid(ui, "forge-create-pull", |ui| {
            form::label(ui, &i18n.t("git-forge-f-title"));
            form::text_field(ui, &mut draft.title, "");
            ui.end_row();
            form::label(ui, &i18n.t("git-forge-f-base"));
            form::pick_field(
                ui,
                theme,
                &mut draft.base,
                &facts.bases,
                &i18n.t("git-forge-base-hint"),
            );
            ui.end_row();
            form::checkbox_row(ui, &mut draft.draft, &i18n.t("git-forge-f-draft"));
        });
        ui.add_space(form::ROW_GAP);
        ui.label(i18n.t("git-forge-f-description"));
        form::code_field(ui, &mut draft.body, 5);
        ui.add_space(form::ROW_GAP);
        let head = facts.current.as_deref();
        form::hint(
            ui,
            theme,
            &i18n.t_args(
                "git-forge-create-pull-where",
                &[
                    ("repo", on.repo),
                    ("host", on.host_name),
                    ("branch", head.unwrap_or("HEAD")),
                ],
            ),
        );
        ui.add_space(form::ROW_GAP);
        let blocked = pull_blocked(&draft.title, head, &draft.base, facts.pushed);
        let reason = blocked.map(|key| i18n.t(key));
        let (create, cancel) =
            create_buttons(ui, theme, i18n, title, reason.as_deref(), on.creating);
        if cancel {
            draft.open = false;
        }
        match head {
            Some(head) if create && blocked.is_none() => Some(NewPull {
                title: draft.title.trim().to_string(),
                body: draft.body.clone(),
                head: head.to_string(),
                base: draft.base.trim().to_string(),
                draft: draft.draft,
            }),
            _ => None,
        }
    })
}

fn issue_state_key(state: IssueState) -> &'static str {
    match state {
        IssueState::Open => "git-forge-open",
        IssueState::Closed => "git-forge-closed",
    }
}

impl Row for Issue {
    const STATE_COLUMN: usize = 5;

    fn columns(i18n: &I18n) -> Vec<ColumnSpec> {
        vec![
            ColumnSpec::new(i18n.t("git-forge-col-number"), 70.0).numeric(),
            ColumnSpec::new(i18n.t("git-forge-col-title"), 320.0),
            ColumnSpec::new(i18n.t("git-forge-col-author"), 120.0),
            ColumnSpec::new(i18n.t("git-forge-col-labels"), 180.0),
            ColumnSpec::new(i18n.t("git-forge-col-comments"), 100.0).numeric(),
            ColumnSpec::new(i18n.t("git-forge-col-state"), 90.0),
            ColumnSpec::new(i18n.t("git-forge-col-updated"), 140.0),
        ]
    }

    fn cells(&self, i18n: &I18n) -> Vec<String> {
        vec![
            self.number.to_string(),
            self.title.clone(),
            self.author.clone(),
            self.labels.join(", "),
            self.comments.to_string(),
            i18n.t(issue_state_key(self.state)),
            local_stamp(&self.updated),
        ]
    }

    fn state_colour(&self, theme: &Theme) -> egui::Color32 {
        match self.state {
            IssueState::Open => theme.success,
            IssueState::Closed => theme.text_muted,
        }
    }

    fn url(&self) -> &str {
        &self.url
    }
}

/// The names picked in the Labels field, in the order picked, each once.
fn picked_names(picked: &str) -> Vec<&str> {
    let mut names: Vec<&str> = Vec::new();
    for name in picked.split(',').map(str::trim).filter(|n| !n.is_empty()) {
        if !names.contains(&name) {
            names.push(name);
        }
    }
    names
}

/// The labels a new issue is given: each name picked, as the
/// repository's label of that name. A name the repository does not have
/// goes by name where the host takes names; Forgejo takes ids, and there
/// it is the error - the name, which is why Create is disabled.
pub fn picked_labels(host: Host, picked: &str, known: &[Label]) -> Result<Vec<Label>, String> {
    picked_names(picked)
        .into_iter()
        .map(|name| match known.iter().find(|l| l.name == name) {
            Some(label) => Ok(label.clone()),
            None if host == Host::Forgejo => Err(name.to_string()),
            None => Ok(Label {
                id: 0,
                name: name.to_string(),
            }),
        })
        .collect()
}

/// What a new issue is made of, while it is being written.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct IssueDraft {
    pub open: bool,
    title: String,
    body: String,
    /// The names picked, separated by commas.
    labels: String,
}

/// Everything the Issues view keeps besides its list.
#[derive(Default)]
pub struct IssuesView {
    pub table: ListTable,
    pub draft: IssueDraft,
}

/// The repository's labels, as the forge listed them: what the Labels
/// field picks from. `names` is `known`'s names, kept beside it so the
/// field is not handed a new list every frame.
pub struct Labels<'a> {
    pub known: &'a [Label],
    pub names: &'a [String],
}

/// The items of an issue's menu, in order.
const ISSUE_OPEN: usize = 0;

/// The Issues view: its head with Refresh and Create Issue, the create
/// panel while it is open, and the list. `reading` is a read on its way.
#[allow(clippy::too_many_arguments)] // one call; a struct would only rename them
pub fn issues_view(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    kind: &Kind,
    on: &Target<'_>,
    list: &mut List<Issue>,
    view: &mut IssuesView,
    labels: &Labels<'_>,
    reading: bool,
) -> Option<ViewPick> {
    form::pane(ui, |ui| {
        let mut pick = None;
        let create = i18n.t("git-forge-create-issue");
        let refresh = view_head(
            ui,
            theme,
            i18n,
            kind,
            "git-forge-issues-sub",
            reading,
            |ui| {
                hs_ui::toolbar::toggle(ui, theme, &mut view.draft.open, ph::PLUS, &create);
            },
        );
        if refresh {
            pick = Some(ViewPick::Refresh);
        }
        let menu = |issue: &Issue| {
            let link = web_url(&issue.url).is_some();
            vec![
                MenuItem {
                    icon: ph::ARROW_SQUARE_OUT,
                    label: i18n.t("git-forge-open-browser"),
                    enabled: link,
                },
                MenuItem {
                    icon: ph::COPY,
                    label: i18n.t("git-forge-copy-link"),
                    enabled: link,
                },
            ]
        };
        let (draft, table) = (&mut view.draft, &mut view.table);
        let mut rows = |ui: &mut egui::Ui| {
            let none = "git-forge-issues-none";
            list_ui(ui, theme, i18n, list, table, "forge-issues", none, &menu)
        };
        let event = if draft.open {
            let (new, event) = under_panel(
                ui,
                "forge-issues",
                |ui| issue_panel(ui, theme, i18n, on, draft, labels, &create),
                &mut rows,
            );
            if let Some(new) = new {
                pick = Some(ViewPick::Create(new));
            }
            event
        } else {
            rows(ui)
        };
        match event {
            ListEvent::Settings => pick = Some(ViewPick::Settings),
            ListEvent::Item { row, item } => {
                let link = list
                    .rows
                    .get(row)
                    .and_then(|issue| web_url(&issue.url))
                    .map(str::to_string);
                let asked = match item {
                    ISSUE_OPEN => link.map(ViewPick::OpenUrl),
                    _ => link.map(ViewPick::CopyUrl),
                };
                pick = asked.or(pick);
            }
            ListEvent::None => {}
        }
        pick
    })
}

/// The Create Issue panel: Title and Labels - picked from the
/// repository's, several of them - then Description, where it will be
/// created, and Create with the reason under it while it cannot be
/// pressed.
fn issue_panel(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    on: &Target<'_>,
    draft: &mut IssueDraft,
    labels: &Labels<'_>,
    title: &str,
) -> Option<Create> {
    create_frame(ui, theme, title, |ui| {
        form::field_grid(ui, "forge-create-issue", |ui| {
            form::label(ui, &i18n.t("git-forge-f-title"));
            form::text_field(ui, &mut draft.title, "");
            ui.end_row();
            form::label(ui, &i18n.t("git-forge-f-labels"));
            let width = ui
                .available_width()
                .clamp(form::FIELD_MIN_WIDTH, form::FIELD_MAX_WIDTH);
            form::multi_pick_field_width(
                ui,
                theme,
                &mut draft.labels,
                labels.names,
                &i18n.t("git-forge-labels-hint"),
                width,
            );
            ui.end_row();
        });
        ui.add_space(form::ROW_GAP);
        ui.label(i18n.t("git-forge-f-description"));
        form::code_field(ui, &mut draft.body, 5);
        ui.add_space(form::ROW_GAP);
        form::hint(
            ui,
            theme,
            &i18n.t_args(
                "git-forge-create-where",
                &[("repo", on.repo), ("host", on.host_name)],
            ),
        );
        ui.add_space(form::ROW_GAP);
        let picked = picked_labels(on.host, &draft.labels, labels.known);
        let reason = if draft.title.trim().is_empty() {
            Some(i18n.t("git-forge-need-title"))
        } else {
            picked
                .as_ref()
                .err()
                .map(|name| i18n.t_args("git-forge-unknown-label", &[("label", name)]))
        };
        let (create, cancel) =
            create_buttons(ui, theme, i18n, title, reason.as_deref(), on.creating);
        if cancel {
            draft.open = false;
        }
        match picked {
            Ok(labels) if create && reason.is_none() => Some(Create::Issue {
                title: draft.title.trim().to_string(),
                body: draft.body.clone(),
                labels,
            }),
            _ => None,
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::forge_view::testing::Screen;

    fn pull(number: u64, title: &str, state: PrState) -> PullRequest {
        PullRequest {
            number,
            title: title.into(),
            author: "ada".into(),
            head: "topic".into(),
            head_is_fork: false,
            base: "main".into(),
            state,
            updated: "not a time".into(),
            url: format!("https://git.example.org/ada/demo/pulls/{number}"),
        }
    }

    fn ask(state: ListState, page: u32) -> Ask {
        Ask {
            state,
            page,
            open_too: false,
        }
    }

    fn answer<T>(ask: Ask, rows: Vec<T>, more: bool) -> Answer<T> {
        Answer {
            ask,
            open: None,
            rows: Ok((rows, more)),
        }
    }

    /// A list with one answered page of open rows.
    fn listed(rows: Vec<PullRequest>, more: bool) -> List<PullRequest> {
        let mut list = List::default();
        list.apply(answer(ask(ListState::Open, 1), rows, more));
        list
    }

    fn branch(name: &str, remote: bool, current: bool, subject: &str) -> hs_git::Branch {
        hs_git::Branch {
            name: name.into(),
            remote,
            current,
            upstream: None,
            ahead: 0,
            behind: 0,
            time: 0,
            subject: subject.into(),
        }
    }

    #[test]
    fn a_list_is_read_a_page_at_a_time_and_its_count_is_of_the_open_rows() {
        let mut list: List<PullRequest> = List::default();
        assert!(!list.wants() && list.open().is_none());
        list.refresh();
        let (first, _) = list.begin().expect("a stale list is read");
        assert_eq!(first, ask(ListState::Open, 1));
        assert!(list.loading() && !list.wants(), "one read at a time");
        list.apply(answer(
            first,
            vec![pull(2, "b", PrState::Open), pull(1, "a", PrState::Draft)],
            true,
        ));
        assert_eq!(list.open(), Some(&Ok(Count { n: 2, more: true })));
        assert!(list.answered && !list.wants());
        // Load More: the next page, added to the rows read.
        list.load_more();
        let (next, _) = list.begin().expect("there may be more");
        assert_eq!(next, ask(ListState::Open, 2));
        list.apply(answer(next, vec![pull(3, "c", PrState::Open)], false));
        assert_eq!(list.rows.len(), 3);
        assert_eq!(list.open(), Some(&Ok(Count { n: 3, more: false })));
        // Nothing more: Load More asks for nothing.
        list.load_more();
        assert!(!list.wants());
        // A later page refused leaves the rows read, under the reason.
        list.more = true;
        list.load_more();
        let (third, _) = list.begin().unwrap();
        list.apply(third.refused("the server answered 502".into()));
        assert_eq!(list.rows.len(), 3);
        assert_eq!(list.error.as_deref(), Some("the server answered 502"));
        // Refresh starts again from the first page.
        list.refresh();
        let (again, _) = list.begin().unwrap();
        assert_eq!(again.page, 1);
        list.apply(answer(again, vec![pull(9, "z", PrState::Open)], false));
        assert_eq!((list.rows.len(), list.error.as_deref()), (1, None));
    }

    #[test]
    fn another_state_is_another_list_and_the_count_stays_of_the_open_rows() {
        let mut list = listed(vec![pull(1, "a", PrState::Open)], false);
        let rev = list.rev;
        list.set_state(ListState::Open);
        assert_eq!(list.rev, rev, "the same state is no change");
        list.set_state(ListState::Closed);
        assert!(list.rows.is_empty() && !list.answered, "not read yet");
        assert_eq!(list.open(), Some(&Ok(Count { n: 1, more: false })));
        // The closed rows are read with the open count beside them.
        let (closed, _) = list.begin().expect("the new state is read");
        assert_eq!(
            closed,
            Ask {
                state: ListState::Closed,
                page: 1,
                open_too: true
            }
        );
        list.apply(Answer {
            ask: closed,
            open: Some(Ok(Count { n: 4, more: false })),
            rows: Ok((vec![pull(7, "merged", PrState::Merged)], false)),
        });
        assert_eq!(list.rows.len(), 1);
        assert_eq!(list.open(), Some(&Ok(Count { n: 4, more: false })));
        // An answer for a state the view has left is not its rows.
        list.set_state(ListState::All);
        list.apply(answer(
            ask(ListState::Closed, 1),
            vec![pull(8, "late", PrState::Closed)],
            false,
        ));
        assert!(list.rows.is_empty() && !list.answered && list.wants());
        // A first page refused is the list refused, and the count with
        // it when the list is the open one.
        let mut open: List<PullRequest> = List::default();
        open.refresh();
        open.refuse("the server refused the credentials (401)");
        assert!(open.answered && !open.loading());
        assert_eq!(
            open.open(),
            Some(&Err("the server refused the credentials (401)".to_string()))
        );
    }

    #[test]
    fn the_filter_is_over_every_cell_of_the_rows_read() {
        let cells = |p: &PullRequest| p.cells(&I18n::load("en"));
        let one = pull(12, "Add the Parser", PrState::Draft);
        assert_eq!(
            cells(&one),
            vec![
                "12",
                "Add the Parser",
                "ada",
                "topic \u{2192} main",
                "Draft",
                "not a time"
            ]
        );
        for needle in ["", "parser", "ada", "12", "draft", "topic", "main"] {
            assert!(matches(&cells(&one), needle), "{needle}");
        }
        assert!(!matches(&cells(&one), "merged"));

        let i18n = I18n::load("en");
        let rows = vec![
            pull(1, "Add the parser", PrState::Open),
            pull(2, "Fix the lexer", PrState::Merged),
            pull(3, "Parser tests", PrState::Closed),
        ];
        let mut table = ListTable::default();
        table.sync(1, &i18n, &rows);
        assert_eq!(table.index, vec![0, 1, 2]);
        table.filter = " PARSER ".into();
        table.sync(1, &i18n, &rows);
        assert_eq!(table.index, vec![0, 2], "the table's rows name the list's");
        // Nothing changed: nothing is built again.
        table.rows.clear();
        table.sync(1, &i18n, &rows);
        assert!(table.rows.is_empty());
        table.sync(2, &i18n, &rows);
        assert_eq!(table.rows.len(), 2);
    }

    /// Every `git-forge-` key the forge's code names is a message in
    /// `en.ftl`: a key that is not shows raw on screen.
    #[test]
    fn every_forge_string_is_in_the_locale() {
        let i18n = I18n::load("en");
        let mut seen = 0;
        for source in [
            include_str!("forge_lists.rs"),
            include_str!("forge_view.rs"),
            include_str!("tree.rs"),
            include_str!("pane.rs"),
        ] {
            let prefix = concat!("\"git-", "forge");
            for (at, _) in source.match_indices(prefix) {
                let key: String = source[at + 1..]
                    .chars()
                    .take_while(|c| c.is_ascii_lowercase() || *c == '-')
                    .collect();
                // The section's own name, and whole keys only.
                if key.ends_with('-') {
                    continue;
                }
                assert_ne!(i18n.t(&key), key, "{key} is missing from en.ftl");
                seen += 1;
            }
        }
        assert!(seen > 40, "the scan found the keys: {seen}");
    }

    /// GitLab's Closed list is two lists read page by page: the second
    /// page of one can hold a row newer than the first page of the other,
    /// and the rows read stay newest change first all the same.
    #[test]
    fn a_later_page_is_put_in_order_with_the_rows_already_read() {
        let at = |number, updated: &str| PullRequest {
            updated: updated.into(),
            ..pull(number, "x", PrState::Merged)
        };
        let mut list: List<PullRequest> = List::default();
        list.set_state(ListState::Closed);
        let (first, _) = list.begin().unwrap();
        // Page 1: the newest merged ones and the newest closed ones.
        list.apply(answer(
            first,
            vec![
                at(9, "2026-12-03T10:00:00Z"),
                at(4, "2026-11-20T10:00:00Z"),
                at(2, "2026-11-01T10:00:00Z"),
            ],
            true,
        ));
        list.load_more();
        let (second, _) = list.begin().unwrap();
        assert_eq!(second.page, 2);
        // Page 2 of the merged ones is newer than page 1's closed ones.
        list.apply(answer(
            second,
            vec![at(7, "2026-11-25T10:00:00Z"), at(1, "2026-10-01T10:00:00Z")],
            false,
        ));
        let order: Vec<u64> = list.rows.iter().map(|p| p.number).collect();
        assert_eq!(order, vec![9, 7, 4, 2, 1]);
        // An issue list is one list on the server: its pages are left
        // as they came.
        let mut issues: List<Issue> = List::read(vec![issue(5, "a", IssueState::Open, &[])], true);
        issues.load_more();
        let (next, _) = issues.begin().unwrap();
        let mut later = issue(9, "b", IssueState::Open, &[]);
        later.updated = "2099-01-01T00:00:00Z".into();
        issues.apply(answer(next, vec![later], false));
        let order: Vec<u64> = issues.rows.iter().map(|i| i.number).collect();
        assert_eq!(order, vec![5, 9]);
    }

    #[test]
    fn a_time_is_shown_to_the_minute_and_anything_else_as_the_host_wrote_it() {
        let shown = local_stamp("2026-12-01T10:00:00Z");
        assert_eq!(shown.len(), "2026-12-01 10:00".len(), "{shown}");
        assert!(shown.starts_with("2026-1"), "{shown}");
        assert_eq!(local_stamp(""), "");
        assert_eq!(local_stamp("yesterday"), "yesterday");
    }

    #[test]
    fn the_fetch_ref_is_the_hosts_own_for_a_fork_and_the_branch_for_the_same_repository() {
        // The same repository: its branch, into the remote-tracking one,
        // and a local branch that tracks it.
        for host in [Host::GitHub, Host::GitLab, Host::Forgejo] {
            assert_eq!(
                checkout_plan(host, "origin", 7, "feature/parser", false),
                Some(Checkout {
                    remote: "origin".into(),
                    refspec: "+refs/heads/feature/parser:refs/remotes/origin/feature/parser".into(),
                    local: "feature/parser".into(),
                    track: Some("origin/feature/parser".into()),
                }),
                "{host:?}"
            );
        }
        // A fork: the host's own ref, into a branch named for the number.
        for (host, refspec, local) in [
            (Host::GitHub, "refs/pull/7/head:refs/heads/pr-7", "pr-7"),
            (Host::Forgejo, "refs/pull/7/head:refs/heads/pr-7", "pr-7"),
            (
                Host::GitLab,
                "refs/merge-requests/7/head:refs/heads/mr-7",
                "mr-7",
            ),
        ] {
            assert_eq!(
                checkout_plan(host, "upstream", 7, "fix", true),
                Some(Checkout {
                    remote: "upstream".into(),
                    refspec: refspec.into(),
                    local: local.into(),
                    track: None,
                }),
                "{host:?}"
            );
        }
    }

    /// A pull request's head branch is the server's text, and for a
    /// branch of the same repository it reaches a git command line: a
    /// name that could be read as an option, a range, a refspec or
    /// anything but a branch is refused before git is run.
    #[test]
    fn a_head_name_that_is_not_a_plain_branch_name_is_refused_before_git_runs() {
        // A fork's branch name never reaches git, whatever it is.
        assert!(checkout_plan(Host::GitHub, "origin", 7, "--upload-pack=x", true).is_some());
        // The same repository's does, so it has to be a branch's name.
        for bad in [
            "",
            "-x",
            "--upload-pack=evil",
            "a b",
            "a..b",
            "a:b",
            "a~1",
            "a^",
            "a?",
            "a*",
            "a[b",
            "a\\b",
            "/a",
            "a/",
            "a//b",
            ".a",
            "a.",
            "a.lock",
            "a@{1}",
            "a\nb",
            "a\tb",
            "a\u{7f}b",
            "-",
            "..",
            "main..topic",
            "main:refs/heads/x",
            "HEAD~1",
            "HEAD^",
        ] {
            assert!(!plain_branch(bad), "{bad:?}");
            assert_eq!(
                checkout_plan(Host::GitHub, "origin", 7, bad, false),
                None,
                "{bad:?}"
            );
        }
        for good in ["main", "feature/parser", "fix-12", "v1.2", "ada@work"] {
            assert!(plain_branch(good), "{good}");
        }
    }

    #[test]
    fn create_is_disabled_for_the_base_branch_and_for_an_unpushed_one() {
        assert_eq!(pull_blocked("A title", Some("topic"), "main", true), None);
        assert_eq!(
            pull_blocked("A title", Some("main"), "main", true),
            Some("git-forge-same-branch")
        );
        assert_eq!(
            pull_blocked("A title", Some("main"), " main ", true),
            Some("git-forge-same-branch")
        );
        assert_eq!(
            pull_blocked("A title", Some("topic"), "main", false),
            Some("git-forge-not-pushed")
        );
        assert_eq!(
            pull_blocked("A title", None, "main", true),
            Some("git-forge-need-branch")
        );
        assert_eq!(
            pull_blocked("A title", Some("topic"), "  ", true),
            Some("git-forge-need-base")
        );
        assert_eq!(
            pull_blocked("  ", Some("topic"), "main", true),
            Some("git-forge-need-title")
        );
        // Every reason is a sentence in the locale.
        let i18n = I18n::load("en");
        for key in [
            "git-forge-same-branch",
            "git-forge-not-pushed",
            "git-forge-need-branch",
            "git-forge-need-base",
            "git-forge-need-title",
        ] {
            assert_ne!(i18n.t(key), key);
        }
    }

    #[test]
    fn the_branches_say_what_is_checked_out_what_to_merge_into_and_whether_it_was_pushed() {
        let branches = vec![
            branch("main", false, false, "The base"),
            branch("topic", false, true, "Add the parser"),
            branch("origin/main", true, false, "The base"),
            branch("origin/release/1.0", true, false, "Cut"),
            branch("fork/topic", true, false, "Add the parser"),
        ];
        let facts = branch_facts(&branches, "origin");
        assert_eq!(facts.current.as_deref(), Some("topic"));
        assert_eq!(facts.subject, "Add the parser");
        assert_eq!(facts.bases, vec!["main", "release/1.0"]);
        assert!(!facts.pushed, "another remote's branch is not origin's");
        // Pushed: origin has it.
        let mut pushed = branches.clone();
        pushed.push(branch("origin/topic", true, false, "Add the parser"));
        assert!(branch_facts(&pushed, "origin").pushed);
        // A detached HEAD has no branch to merge.
        let detached = vec![branch("main", false, false, "The base")];
        let facts = branch_facts(&detached, "origin");
        assert_eq!((facts.current, facts.pushed), (None, false));

        // Built again only when the branches are read again.
        let mut kept = BranchFacts::default();
        let repo = |rev| Repo {
            branches: &pushed,
            rev,
            remote: "origin",
            busy: false,
        };
        kept.sync(&repo(1));
        assert!(kept.pushed);
        kept.subject = "kept".into();
        kept.sync(&repo(1));
        assert_eq!(kept.subject, "kept");
        kept.sync(&repo(2));
        assert_eq!(kept.subject, "Add the parser");
    }

    #[test]
    fn the_title_starts_as_the_last_commit_subject_and_the_base_as_the_default_branch() {
        let mut draft = PullDraft::default();
        draft.offer_base(None);
        draft.start("Add the parser");
        assert!(draft.open);
        assert_eq!(draft.title, "Add the parser");
        assert_eq!(draft.base, "", "the forge has not said yet");
        // The default branch arrives while the panel is open.
        draft.offer_base(Some("main"));
        assert_eq!(draft.base, "main");
        // Emptied by hand, it is not filled in again.
        draft.base.clear();
        draft.offer_base(Some("main"));
        assert_eq!(draft.base, "");
        // What was typed is kept when the panel is opened again.
        draft.title = "My own title".into();
        draft.open = false;
        draft.start("Another subject");
        assert_eq!(draft.title, "My own title");
        // A base typed before the forge answered is not replaced.
        let mut typed = PullDraft {
            base: "release".into(),
            ..Default::default()
        };
        typed.offer_base(Some("main"));
        assert_eq!(typed.base, "release");
    }

    fn target(host: Host) -> Target<'static> {
        Target {
            host,
            repo: "ada/demo",
            host_name: "https://git.example.org",
            default_branch: Some("main"),
            creating: false,
        }
    }

    /// One frame of the Pull Requests view for `host`, on branch `topic`
    /// whose last commit is "Add the parser"; `pushed` puts it on origin.
    fn frame(
        ui: &mut egui::Ui,
        host: Host,
        list: &mut List<PullRequest>,
        view: &mut PullsView,
        pushed: bool,
    ) -> Option<ViewPick> {
        let mut branches = vec![
            branch("topic", false, true, "Add the parser"),
            branch("origin/main", true, false, "The base"),
        ];
        if pushed {
            branches.push(branch("origin/topic", true, false, "Add the parser"));
        }
        let repo = Repo {
            branches: &branches,
            rev: u64::from(pushed),
            remote: "origin",
            busy: false,
        };
        let [kind, _, _] = crate::forge_view::kinds(host);
        pulls_view(
            ui,
            &Theme::dark(),
            &I18n::load("en"),
            &kind,
            &target(host),
            list,
            view,
            &repo,
            false,
        )
    }

    fn lines(
        screen: &mut Screen,
        host: Host,
        list: &mut List<PullRequest>,
        view: &mut PullsView,
    ) -> Vec<String> {
        screen
            .text(|ui| {
                frame(ui, host, list, view, true);
            })
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_pull_requests_view_lists_the_rows_read_with_each_state_in_its_colour() {
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let mut view = PullsView::default();
        // Nothing answered yet: the filter row and the loading line.
        let mut list: List<PullRequest> = List::default();
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        assert!(got.iter().any(|l| l == "Pull Requests"), "{got:?}");
        assert!(got.iter().any(|l| l == "Asking the forge…"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Title"), "no table yet: {got:?}");

        let mut list = listed(
            vec![
                pull(4, "Add the parser", PrState::Open),
                pull(3, "The exporter", PrState::Draft),
                pull(2, "Fix the lexer", PrState::Merged),
                pull(1, "An old idea", PrState::Closed),
            ],
            true,
        );
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        for want in [
            "#",
            "Title",
            "Author",
            "Branches",
            "State",
            "Updated",
            "Add the parser",
            "topic \u{2192} main",
            "Draft",
            "Merged",
            "Closed",
        ] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        // The toolbar and the filter row, every button with a glyph.
        for button in ["Refresh", "Create Pull Request", "Load More"] {
            let line = got.iter().find(|l| l.ends_with(button));
            let glyph = line.and_then(|l| l.chars().next()).unwrap_or(' ');
            assert!(
                ('\u{E000}'..='\u{F8FF}').contains(&glyph),
                "{button}: {got:?}"
            );
        }
        for (word, colour) in [
            ("Draft", theme.text_muted),
            ("Merged", theme.accent),
            ("Closed", theme.error),
        ] {
            let got = screen.colour_of(word, |ui| {
                frame(ui, Host::Forgejo, &mut list, &mut view, true);
            });
            assert_eq!(got, Some(colour), "{word}");
        }
        assert_eq!(
            pull(1, "x", PrState::Open).state_colour(&theme),
            theme.success
        );
        // GitLab's are merge requests, by name and on the button.
        let got = lines(&mut screen, Host::GitLab, &mut list, &mut view);
        assert!(got.iter().any(|l| l == "Merge Requests"), "{got:?}");
        assert!(
            got.iter().any(|l| l.ends_with("Create Merge Request")),
            "{got:?}"
        );

        // The filter narrows the rows read, and says when none is left.
        view.table.filter = "lexer".into();
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        assert!(got.iter().any(|l| l == "Fix the lexer"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Add the parser"), "{got:?}");
        view.table.filter = "no such thing".into();
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        assert!(
            got.iter().any(|l| l == "Nothing matches the filter."),
            "{got:?}"
        );
        view.table.filter.clear();

        // Load More asks for the next page.
        screen.click("Load More", |ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        assert_eq!(list.begin().map(|(ask, _)| ask.page), Some(2));
    }

    #[test]
    fn the_empty_and_the_refused_list_each_say_so() {
        let mut screen = Screen::new();
        let mut view = PullsView::default();
        let mut list = listed(Vec::new(), false);
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        assert!(
            got.iter().any(|l| l == "Title"),
            "the header stays: {got:?}"
        );
        assert!(
            got.iter().any(|l| l == "No pull requests to show."),
            "{got:?}"
        );
        let got = lines(&mut screen, Host::GitLab, &mut list, &mut view);
        assert!(
            got.iter().any(|l| l == "No merge requests to show."),
            "{got:?}"
        );
        // Refused: the sentence and Open Settings, no table.
        let mut list: List<PullRequest> = List::default();
        list.refresh();
        list.refuse("the server refused the credentials (401)");
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        assert!(
            got.iter()
                .any(|l| l == "The server refused the credentials (401)"),
            "{got:?}"
        );
        assert!(!got.iter().any(|l| l == "Title"), "{got:?}");
        let mut pick = None;
        screen.click("Open Settings", |ui| {
            pick = frame(ui, Host::Forgejo, &mut list, &mut view, true).or(pick.take());
        });
        assert_eq!(pick, Some(ViewPick::Settings));
    }

    /// Right-click `row` and choose `item` from its menu.
    fn choose(
        screen: &mut Screen,
        list: &mut List<PullRequest>,
        view: &mut PullsView,
        row: &str,
        item: &str,
    ) -> Option<ViewPick> {
        screen.right_click(row, |ui| {
            frame(ui, Host::Forgejo, list, view, true);
        });
        let mut asked = None;
        screen.click(item, |ui| {
            if let Some(pick) = frame(ui, Host::Forgejo, list, view, true) {
                asked = Some(pick);
            }
        });
        asked
    }

    #[test]
    fn a_rows_menu_opens_it_in_the_browser_checks_it_out_and_copies_its_link() {
        let mut screen = Screen::new();
        let mut view = PullsView::default();
        let mut fork = pull(8, "From a fork", PrState::Open);
        fork.head_is_fork = true;
        let mut list = listed(vec![pull(7, "Add the parser", PrState::Open), fork], false);
        // The menu: three items, each with its glyph. Opening it asks
        // for nothing.
        let mut asked = None;
        screen.right_click("Add the parser", |ui| {
            if let Some(pick) = frame(ui, Host::Forgejo, &mut list, &mut view, true) {
                asked = Some(pick);
            }
        });
        assert_eq!(asked, None);
        assert_eq!(view.table.state.selected, Some(0), "its row is selected");
        let text = screen.text(|ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        let items: Vec<&str> = text
            .lines()
            .filter(|l| {
                l.ends_with("Open in Browser")
                    || l.ends_with("Check Out")
                    || l.ends_with("Copy Link")
            })
            .collect();
        assert_eq!(items.len(), 3, "{items:?}");
        for item in &items {
            let glyph = item.chars().next().unwrap();
            assert!(('\u{E000}'..='\u{F8FF}').contains(&glyph), "{item:?}");
        }
        // A click anywhere else puts the menu away.
        screen.click("The changes proposed", |ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        let text = screen.text(|ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        assert!(!text.contains("Copy Link"), "{text}");
        let link = "https://git.example.org/ada/demo/pulls/7";
        assert_eq!(
            choose(
                &mut screen,
                &mut list,
                &mut view,
                "Add the parser",
                "Open in Browser"
            ),
            Some(ViewPick::OpenUrl(link.into()))
        );
        let text = screen.text(|ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        assert!(
            !text.contains("Copy Link"),
            "a choice closes the menu: {text}"
        );
        // The row the menu was of stays selected: the palette's Open in
        // Browser and Copy Link act on it.
        assert_eq!(view.table.selected_link(&list), Some(link));
        assert_eq!(
            choose(
                &mut screen,
                &mut list,
                &mut view,
                "Add the parser",
                "Copy Link"
            ),
            Some(ViewPick::CopyUrl(link.into()))
        );
        // Check Out: the same repository's branch, and a fork's own ref.
        assert_eq!(
            choose(
                &mut screen,
                &mut list,
                &mut view,
                "Add the parser",
                "Check Out"
            ),
            Some(ViewPick::CheckOut(
                checkout_plan(Host::Forgejo, "origin", 7, "topic", false).unwrap()
            ))
        );
        let Some(ViewPick::CheckOut(plan)) = choose(
            &mut screen,
            &mut list,
            &mut view,
            "From a fork",
            "Check Out",
        ) else {
            panic!("a fork's head is checked out too");
        };
        assert_eq!(plan.refspec, "refs/pull/8/head:refs/heads/pr-8");
    }

    #[test]
    fn a_branch_name_git_would_not_take_is_refused_in_words() {
        let i18n = I18n::load("en");
        let mut bad = pull(9, "Odd", PrState::Open);
        bad.head = "--upload-pack=x".into();
        let Some(ViewPick::Refused(why)) =
            pull_pick(&i18n, Host::GitHub, "origin", &bad, PULL_CHECK_OUT)
        else {
            panic!("refused");
        };
        assert!(why.contains("--upload-pack=x"), "{why}");
        // A link that is not a web address is neither opened nor copied.
        bad.url = "javascript:alert(1)".into();
        assert_eq!(
            pull_pick(&i18n, Host::GitHub, "origin", &bad, PULL_OPEN),
            None
        );
        assert_eq!(pull_pick(&i18n, Host::GitHub, "origin", &bad, 2), None);
    }

    #[test]
    fn the_create_panel_says_why_it_cannot_create_and_hands_over_what_was_written() {
        let mut screen = Screen::new();
        let mut list = listed(Vec::new(), false);
        let mut view = PullsView::default();
        // Create in the toolbar opens the panel, prefilled.
        screen.click("Create Pull Request", |ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, false);
        });
        let got = lines(&mut screen, Host::Forgejo, &mut list, &mut view);
        assert!(view.draft.open);
        assert_eq!(view.draft.title, "Add the parser");
        assert_eq!(view.draft.base, "main");
        for want in ["Title", "Base", "Draft", "Description"] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        assert!(
            got.iter().any(|l| l
                == "It will be created in ada/demo on https://git.example.org, from the branch topic."),
            "{got:?}"
        );

        // Not pushed: the reason under Create.
        let text = screen.text(|ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, false);
        });
        assert!(
            text.contains("Push this branch first: the remote has no branch of this name yet."),
            "{text}"
        );
        // The base is the branch itself.
        view.draft.base = "topic".into();
        let text = screen.text(|ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        assert!(
            text.contains("This branch is the base: there is nothing to merge into itself."),
            "{text}"
        );
        view.draft.base = "main".into();

        // Pushed, with a base and a title: Create hands over the draft.
        view.draft.body = "Why and how.".into();
        view.draft.draft = true;
        let text = screen.text(|ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        assert!(!text.contains("Push this branch first"), "{text}");
        let created = click_create(&mut screen, &mut list, &mut view, true);
        assert_eq!(
            created,
            Some(ViewPick::Create(Create::Pull(NewPull {
                title: "Add the parser".into(),
                body: "Why and how.".into(),
                head: "topic".into(),
                base: "main".into(),
                draft: true,
            })))
        );
        // Without Draft the flag is off; each host then writes its own body.
        view.draft.draft = false;
        let Some(ViewPick::Create(Create::Pull(new))) =
            click_create(&mut screen, &mut list, &mut view, true)
        else {
            panic!("created");
        };
        assert!(!new.draft);
        assert_eq!(
            crate::forge::pull_body(Host::Forgejo, &new)["title"],
            "Add the parser"
        );
        // The unpushed branch: the same click asks for nothing.
        assert_eq!(click_create(&mut screen, &mut list, &mut view, false), None);
        // Cancel closes the panel and keeps what was written.
        screen.click("Cancel", |ui| {
            frame(ui, Host::Forgejo, &mut list, &mut view, true);
        });
        assert!(!view.draft.open);
        assert_eq!(view.draft.body, "Why and how.");
    }

    /// BUG-0156: the list took what height the panel left, which in the
    /// smallest window is its header alone, and nothing scrolled.
    #[test]
    fn a_create_panel_leaves_the_rows_within_reach_in_a_short_pane() {
        let mut screen = Screen::new();
        let mut list = listed(vec![pull(7, "Fix the lexer", PrState::Open)], false);
        let mut view = PullsView::default();
        // The work pane of the smallest window (1736 x 900) is about this
        // tall, and clips what runs past it.
        let pane = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1200.0, 590.0));
        let mut draw = |ui: &mut egui::Ui| {
            ui.scope_builder(egui::UiBuilder::new().max_rect(pane), |ui| {
                ui.set_clip_rect(pane);
                frame(ui, Host::Forgejo, &mut list, &mut view, true);
            });
        };
        screen.click("Create Pull Request", &mut draw);
        let got = screen.wheeled(egui::pos2(1100.0, 300.0), 600.0, &mut draw);
        assert!(
            got.iter().any(|(text, _)| text == "Description"),
            "the panel is open: {got:?}"
        );
        let row = got.iter().find(|(text, _)| text == "Fix the lexer");
        let Some((_, at)) = row else {
            panic!("the row cannot be scrolled to: {got:?}");
        };
        assert!(
            at.top() >= pane.top() && at.bottom() <= pane.bottom(),
            "the row is drawn at {at:?} in a pane that is {pane:?}"
        );
    }

    /// Click the panel's own Create.
    fn click_create(
        screen: &mut Screen,
        list: &mut List<PullRequest>,
        view: &mut PullsView,
        pushed: bool,
    ) -> Option<ViewPick> {
        let mut asked = None;
        // The panel's button has a space after its glyph; the toolbar's,
        // which toggles the panel, is laid out without one.
        screen.click(" Create Pull Request", |ui| {
            if let Some(p) = frame(ui, Host::Forgejo, list, view, pushed) {
                asked = Some(p);
            }
        });
        asked
    }

    fn issue(number: u64, title: &str, state: IssueState, labels: &[&str]) -> Issue {
        Issue {
            number,
            title: title.into(),
            author: "ada".into(),
            labels: labels.iter().map(|l| l.to_string()).collect(),
            comments: 3,
            state,
            updated: "not a time".into(),
            url: format!("https://git.example.org/ada/demo/issues/{number}"),
        }
    }

    fn label(id: u64, name: &str) -> Label {
        Label {
            id,
            name: name.into(),
        }
    }

    /// One frame of the Issues view for `host`, the repository having
    /// the labels `bug` and `ui`.
    fn issues_frame(
        ui: &mut egui::Ui,
        host: Host,
        list: &mut List<Issue>,
        view: &mut IssuesView,
    ) -> Option<ViewPick> {
        let known = [label(4, "bug"), label(9, "ui")];
        let names = ["bug".to_string(), "ui".to_string()];
        let [_, kind, _] = crate::forge_view::kinds(host);
        issues_view(
            ui,
            &Theme::dark(),
            &I18n::load("en"),
            &kind,
            &target(host),
            list,
            view,
            &Labels {
                known: &known,
                names: &names,
            },
            false,
        )
    }

    fn issue_lines(
        screen: &mut Screen,
        list: &mut List<Issue>,
        view: &mut IssuesView,
    ) -> Vec<String> {
        screen
            .text(|ui| {
                issues_frame(ui, Host::Forgejo, list, view);
            })
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn the_issues_view_lists_the_rows_read_and_says_when_there_are_none() {
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let mut view = IssuesView::default();
        // Nothing answered yet.
        let mut list: List<Issue> = List::default();
        let got = issue_lines(&mut screen, &mut list, &mut view);
        assert!(got.iter().any(|l| l == "Issues"), "{got:?}");
        assert!(got.iter().any(|l| l == "Asking the forge…"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Title"), "no table yet: {got:?}");
        // The empty state, under the table's header.
        let mut list = List::read(Vec::new(), false);
        let got = issue_lines(&mut screen, &mut list, &mut view);
        assert!(
            got.iter().any(|l| l == "Title"),
            "the header stays: {got:?}"
        );
        assert!(got.iter().any(|l| l == "No issues to show."), "{got:?}");
        // Rows: every column, the labels as one cell.
        let mut list = List::read(
            vec![
                issue(21, "It crashes", IssueState::Open, &["bug", "ui"]),
                issue(20, "A typo", IssueState::Closed, &[]),
            ],
            false,
        );
        let got = issue_lines(&mut screen, &mut list, &mut view);
        for want in [
            "#",
            "Title",
            "Author",
            "Labels",
            "Comments",
            "State",
            "Updated",
            "21",
            "It crashes",
            "bug, ui",
            "3",
            "Closed",
            "A typo",
        ] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        for button in ["Refresh", "Create Issue", "Load More"] {
            let line = got.iter().find(|l| l.ends_with(button));
            let glyph = line.and_then(|l| l.chars().next()).unwrap_or(' ');
            assert!(
                ('\u{E000}'..='\u{F8FF}').contains(&glyph),
                "{button}: {got:?}"
            );
        }
        let closed = screen.colour_of("Closed", |ui| {
            issues_frame(ui, Host::Forgejo, &mut list, &mut view);
        });
        assert_eq!(closed, Some(theme.text_muted));
        assert_eq!(
            issue(1, "x", IssueState::Open, &[]).state_colour(&theme),
            theme.success
        );
        // The filter is over the labels too.
        view.table.filter = "bug".into();
        let got = issue_lines(&mut screen, &mut list, &mut view);
        assert!(got.iter().any(|l| l == "It crashes"), "{got:?}");
        assert!(!got.iter().any(|l| l == "A typo"), "{got:?}");
        // A refusal: the sentence and Open Settings.
        let mut list: List<Issue> = List::refused("not found (404)");
        view.table.filter.clear();
        let mut pick = None;
        screen.click("Open Settings", |ui| {
            pick = issues_frame(ui, Host::Forgejo, &mut list, &mut view).or(pick.take());
        });
        assert_eq!(pick, Some(ViewPick::Settings));
    }

    #[test]
    fn an_issues_menu_opens_it_in_the_browser_and_copies_its_link() {
        let mut screen = Screen::new();
        let mut view = IssuesView::default();
        let mut list = List::read(vec![issue(21, "It crashes", IssueState::Open, &[])], false);
        let mut choose = |item: &str| {
            screen.right_click("It crashes", |ui| {
                issues_frame(ui, Host::Forgejo, &mut list, &mut view);
            });
            let text = screen.text(|ui| {
                issues_frame(ui, Host::Forgejo, &mut list, &mut view);
            });
            let mut asked = None;
            screen.click(item, |ui| {
                if let Some(pick) = issues_frame(ui, Host::Forgejo, &mut list, &mut view) {
                    asked = Some(pick);
                }
            });
            (text, asked)
        };
        let link = "https://git.example.org/ada/demo/issues/21";
        let (text, asked) = choose("Open in Browser");
        assert_eq!(asked, Some(ViewPick::OpenUrl(link.into())));
        // Two items, each with its glyph; an issue is not checked out.
        let items: Vec<&str> = text
            .lines()
            .filter(|l| l.ends_with("Open in Browser") || l.ends_with("Copy Link"))
            .collect();
        assert_eq!(items.len(), 2, "{items:?}");
        for item in &items {
            let glyph = item.chars().next().unwrap();
            assert!(('\u{E000}'..='\u{F8FF}').contains(&glyph), "{item:?}");
        }
        assert!(!text.contains("Check Out"), "{text}");
        let (_, asked) = choose("Copy Link");
        assert_eq!(asked, Some(ViewPick::CopyUrl(link.into())));
    }

    #[test]
    fn a_new_issues_labels_are_the_repositorys_by_name_or_by_id_as_the_host_wants() {
        let known = [label(4, "bug"), label(9, "ui")];
        // Picked in an order, once each, whatever the spacing.
        assert_eq!(picked_names(" ui ,bug,, ui"), vec!["ui", "bug"]);
        let picked = picked_labels(Host::Forgejo, "ui, bug", &known).unwrap();
        assert_eq!(picked, vec![label(9, "ui"), label(4, "bug")]);
        assert_eq!(picked_labels(Host::GitHub, "", &known), Ok(Vec::new()));
        // The body each host is sent: names, one string of names, ids.
        let body = |host| crate::forge::issue_body(host, "It crashes", "Steps.", &picked);
        assert_eq!(
            body(Host::GitHub)["labels"],
            serde_json::json!(["ui", "bug"])
        );
        assert_eq!(body(Host::GitLab)["labels"], serde_json::json!("ui,bug"));
        assert_eq!(body(Host::Forgejo)["labels"], serde_json::json!([9, 4]));
        // A name the repository does not have: by name where names are
        // taken, refused where the host wants an id.
        assert_eq!(
            picked_labels(Host::GitHub, "bug, new", &known),
            Ok(vec![label(4, "bug"), label(0, "new")])
        );
        assert_eq!(
            picked_labels(Host::GitLab, "new", &[]),
            Ok(vec![label(0, "new")])
        );
        assert_eq!(
            picked_labels(Host::Forgejo, "bug, new", &known),
            Err("new".to_string())
        );
    }

    /// Click the Create Issue panel's own Create: its button has a space
    /// after its glyph; the toolbar's, which toggles the panel, is laid
    /// out without one.
    fn create_issue(
        screen: &mut Screen,
        list: &mut List<Issue>,
        view: &mut IssuesView,
        host: Host,
    ) -> Option<ViewPick> {
        let mut asked = None;
        screen.click(" Create Issue", |ui| {
            if let Some(pick) = issues_frame(ui, host, list, view) {
                asked = Some(pick);
            }
        });
        asked
    }

    #[test]
    fn the_create_issue_panel_hands_over_the_title_the_text_and_the_labels_picked() {
        let mut screen = Screen::new();
        let mut list: List<Issue> = List::read(Vec::new(), false);
        let mut view = IssuesView::default();
        screen.click("Create Issue", |ui| {
            issues_frame(ui, Host::Forgejo, &mut list, &mut view);
        });
        assert!(view.draft.open);
        let got = issue_lines(&mut screen, &mut list, &mut view);
        for want in ["Title", "Labels", "Description", "Give it a title."] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        assert!(
            got.iter()
                .any(|l| l == "It will be created in ada/demo on https://git.example.org."),
            "{got:?}"
        );
        // No title: nothing is created.
        assert_eq!(
            create_issue(&mut screen, &mut list, &mut view, Host::Forgejo),
            None
        );
        view.draft.title = " It crashes ".into();
        view.draft.body = "Steps.".into();
        view.draft.labels = "bug, ui".into();
        assert_eq!(
            create_issue(&mut screen, &mut list, &mut view, Host::Forgejo),
            Some(ViewPick::Create(Create::Issue {
                title: "It crashes".into(),
                body: "Steps.".into(),
                labels: vec![label(4, "bug"), label(9, "ui")],
            }))
        );
        // A label Forgejo has no id for: the reason, and no create.
        view.draft.labels = "bug, nope".into();
        assert_eq!(
            create_issue(&mut screen, &mut list, &mut view, Host::Forgejo),
            None
        );
        let text = screen.text(|ui| {
            issues_frame(ui, Host::Forgejo, &mut list, &mut view);
        });
        assert!(
            text.contains("\"nope\" is not a label of this repository."),
            "{text}"
        );
        // GitHub takes the name as it is.
        let Some(ViewPick::Create(Create::Issue { labels, .. })) =
            create_issue(&mut screen, &mut list, &mut view, Host::GitHub)
        else {
            panic!("created by name");
        };
        assert_eq!(labels, vec![label(4, "bug"), label(0, "nope")]);
        // Cancel closes the panel and keeps what was written.
        screen.click("Cancel", |ui| {
            issues_frame(ui, Host::Forgejo, &mut list, &mut view);
        });
        assert!(!view.draft.open);
        assert_eq!(view.draft.body, "Steps.");
    }

    fn git(root: &Path, args: &[&str]) -> String {
        let out =
            hs_git::git_with_env(root, args, &[]).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
        String::from_utf8_lossy(&out).trim().to_string()
    }

    fn init(root: &Path) {
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["config", "user.name", "Ada"]);
        git(root, &["config", "user.email", "ada@example.org"]);
        git(root, &["config", "commit.gpgsign", "false"]);
    }

    /// An origin with `main`, a branch `topic` that changes `a.txt`, and
    /// pull request 7 from a fork under the host's own ref; and a clone
    /// of it on `main` that knows only `main`.
    fn origin_and_clone() -> (tempfile::TempDir, tempfile::TempDir) {
        let origin = tempfile::tempdir().unwrap();
        let o = origin.path();
        init(o);
        std::fs::write(o.join("a.txt"), "base\n").unwrap();
        git(o, &["add", "a.txt"]);
        git(o, &["commit", "-q", "-m", "base"]);
        git(o, &["switch", "-q", "-c", "topic"]);
        std::fs::write(o.join("a.txt"), "topic\n").unwrap();
        git(o, &["commit", "-q", "-am", "the topic"]);
        git(o, &["switch", "-q", "main"]);
        git(o, &["switch", "-q", "-c", "fork-work"]);
        std::fs::write(o.join("b.txt"), "fork\n").unwrap();
        git(o, &["add", "b.txt"]);
        git(o, &["commit", "-q", "-m", "from a fork"]);
        git(o, &["update-ref", "refs/pull/7/head", "HEAD"]);
        git(o, &["switch", "-q", "main"]);
        git(o, &["branch", "-q", "-D", "fork-work"]);

        let clone = tempfile::tempdir().unwrap();
        let c = clone.path();
        init(c);
        git(c, &["remote", "add", "origin", &o.to_string_lossy()]);
        git(c, &["fetch", "-q", "origin", "main"]);
        git(c, &["switch", "-q", "-c", "main", "origin/main"]);
        (origin, clone)
    }

    #[test]
    fn a_branch_of_the_same_repository_is_checked_out_tracking_it() {
        let (_origin, clone) = origin_and_clone();
        let c = clone.path();
        let plan = checkout_plan(Host::Forgejo, "origin", 3, "topic", false).unwrap();
        check_out(c, &plan, &[]).unwrap();
        assert_eq!(git(c, &["branch", "--show-current"]), "topic");
        assert_eq!(
            git(c, &["rev-parse", "--abbrev-ref", "topic@{upstream}"]),
            "origin/topic"
        );
        assert_eq!(
            std::fs::read_to_string(c.join("a.txt")).unwrap().trim(),
            "topic"
        );
        // Again, from another branch: the local branch is there already.
        git(c, &["switch", "-q", "main"]);
        check_out(c, &plan, &[]).unwrap();
        assert_eq!(git(c, &["branch", "--show-current"]), "topic");
    }

    #[test]
    fn a_forks_head_is_fetched_through_the_hosts_ref_and_switched_to() {
        let (origin, clone) = origin_and_clone();
        let c = clone.path();
        let plan = checkout_plan(Host::Forgejo, "origin", 7, "fork-work", true).unwrap();
        check_out(c, &plan, &[]).unwrap();
        assert_eq!(git(c, &["branch", "--show-current"]), "pr-7");
        assert_eq!(
            git(c, &["rev-parse", "HEAD"]),
            git(origin.path(), &["rev-parse", "refs/pull/7/head"])
        );
        assert!(c.join("b.txt").exists());
        // GitLab's ref is not there on this origin: git's refusal, in words.
        git(c, &["switch", "-q", "main"]);
        let gitlab = checkout_plan(Host::GitLab, "origin", 7, "fork-work", true).unwrap();
        let refused = check_out(c, &gitlab, &[]).unwrap_err();
        assert!(refused.contains("merge-requests/7/head"), "{refused}");
        assert_eq!(git(c, &["branch", "--show-current"]), "main");
    }

    #[test]
    fn a_checkout_over_local_changes_is_refused_and_leaves_the_work_tree_as_it_was() {
        let (_origin, clone) = origin_and_clone();
        let c = clone.path();
        // A change of the user's own to the file the branch changes too.
        std::fs::write(c.join("a.txt"), "mine, not committed\n").unwrap();
        std::fs::write(c.join("untracked.txt"), "also mine\n").unwrap();
        let plan = checkout_plan(Host::Forgejo, "origin", 3, "topic", false).unwrap();
        let refused = check_out(c, &plan, &[]).unwrap_err();
        assert!(
            refused.contains("would be overwritten"),
            "git's own sentence: {refused}"
        );
        assert_eq!(git(c, &["branch", "--show-current"]), "main");
        assert_eq!(
            std::fs::read_to_string(c.join("a.txt")).unwrap(),
            "mine, not committed\n"
        );
        assert_eq!(
            std::fs::read_to_string(c.join("untracked.txt")).unwrap(),
            "also mine\n"
        );
        assert_eq!(git(c, &["stash", "list"]), "", "nothing was stashed");
        // Once the change is out of the way, the same checkout goes through.
        git(c, &["checkout", "-q", "--", "a.txt"]);
        check_out(c, &plan, &[]).unwrap();
        assert_eq!(git(c, &["branch", "--show-current"]), "topic");
    }
}
