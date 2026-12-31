//! The forge state of one repository tab (docs/tools/git-activity.md, the
//! Forge addendum; FEAT-0163): where the repository is on its forge, what
//! was read from it - the open pull requests and issues, the checks of
//! the head commit - and when it is read again.
//!
//! Every request runs on the runtime and lands in a slot the next frame
//! takes. The view has no timer of its own: [`ForgeView::tick`] is called
//! from the pane's `ui`, which the shell runs only for the tab in front,
//! so a tab that is not in front asks the server nothing.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use hs_core::git_hosts::GitCredential;
use hs_core::i18n::I18n;
use hs_core::runtime::AppRuntime;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::forge::{
    Check, CheckState, Forge, Host, Issue, Label, NewPull, Place, PullRequest, combined, place_of,
};
use crate::forge_lists::{
    self, Checkout, IssueDraft, IssuesView, Labels, List, PullDraft, PullsView, Repo, Target,
};
use crate::tree::View;

type Slot<T> = Arc<Mutex<Option<T>>>;

/// How often the head's checks are read again while one of them is
/// pending or running and they are still changing.
pub const POLL_SECONDS: f64 = 15.0;

/// How often once they have stopped changing.
const SLOW_POLL_SECONDS: f64 = 60.0;

/// How long after their last change the checks are still read every
/// [`POLL_SECONDS`].
const FAST_FOR_SECONDS: f64 = 600.0;

/// How long after their last change the watch ends: a check that never
/// finishes - a manual job nobody starts, a CI that died - is not asked
/// about for ever.
const WATCH_SECONDS: f64 = 3600.0;

/// How long after the last answer the checks are read again, when they
/// last changed `unchanged` seconds ago: every 15 seconds for ten
/// minutes, then every minute, and not at all after an hour. Refresh, a
/// push or a new head starts the count again.
pub fn poll_every(unchanged: f64) -> Option<f64> {
    if unchanged < FAST_FOR_SECONDS {
        Some(POLL_SECONDS)
    } else if unchanged < WATCH_SECONDS {
        Some(SLOW_POLL_SECONDS)
    } else {
        None
    }
}

/// The forge's client, built by the first read and kept for the place
/// and the credential it was built for: a read every few seconds must
/// not build a new HTTP client each time. Refresh starts a new one, so a
/// token that was changed is taken up.
type Client = Arc<OnceLock<Forge>>;

/// The kept client, or a new one that is then kept.
fn client(kept: &Client, cred: &GitCredential, token: &str, place: Place) -> Result<Forge, String> {
    if let Some(forge) = kept.get() {
        return Ok(forge.clone());
    }
    let forge = Forge::new(cred, token, place)?;
    Ok(kept.get_or_init(|| forge).clone())
}

/// How long after a push a head with no checks is still asked about: a
/// CI needs a moment to register its first check for a new commit.
const EXPECT_SECONDS: f64 = 120.0;

/// The radius of the dot a combined check state is drawn as.
pub const DOT_RADIUS: f32 = 4.0;

/// The command that opens Settings → Git on its credentials.
pub const SETTINGS_COMMAND: &str = "settings:git:credentials";

/// How many rows a list has open: those read, and whether the server
/// may have more.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub n: usize,
    pub more: bool,
}

/// A count as its row shows it: `3`, or `50+` when the page was full.
pub fn count_label(count: Count) -> String {
    if count.more {
        format!("{}+", count.n)
    } else {
        count.n.to_string()
    }
}

/// The commit the checks are of: the current branch's head.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Head {
    pub id: String,
    pub short: String,
    pub subject: String,
    /// A remote-tracking branch holds it, so the server can know it. A
    /// commit that was never pushed has no checks and is not asked about.
    pub pushed: bool,
}

/// The head commit and its checks.
type HeadChecks = (Option<Head>, Result<Vec<Check>, String>);

/// What the pane sees of the repository in one frame.
pub struct Seen<'a> {
    pub root: Option<&'a Path>,
    /// The credential the repository's entry names.
    pub cred: Option<&'a GitCredential>,
    /// The origin's address.
    pub origin: &'a str,
    /// HEAD's short id, as the pane's status has it.
    pub head: Option<&'a str>,
}

/// What a frame decided to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reads {
    pub pulls: bool,
    pub issues: bool,
    pub checks: bool,
}

/// What a combined check state says, as the one colour it is drawn in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Success: green.
    Good,
    /// Failed: red.
    Bad,
    /// Pending or running: amber.
    Waiting,
    /// Ended with a warning: the warning colour too, told from the
    /// unfinished by its word.
    Warned,
    /// No checks, or none that passed or failed: muted.
    Quiet,
}

pub fn tone(state: Option<CheckState>) -> Tone {
    match state {
        Some(CheckState::Success) => Tone::Good,
        Some(CheckState::Failed) => Tone::Bad,
        Some(CheckState::Pending | CheckState::Running) => Tone::Waiting,
        Some(CheckState::Warning) => Tone::Warned,
        Some(CheckState::Cancelled | CheckState::Skipped) | None => Tone::Quiet,
    }
}

/// The colour of a [`Tone`]: the tree's dot and the Checks view's State
/// column share it.
pub fn tone_colour(theme: &Theme, tone: Tone) -> egui::Color32 {
    match tone {
        Tone::Good => theme.success,
        Tone::Bad => theme.error,
        Tone::Waiting | Tone::Warned => theme.warning,
        Tone::Quiet => theme.text_muted,
    }
}

/// The locale key of a check state's word.
pub fn state_key(state: CheckState) -> &'static str {
    match state {
        CheckState::Pending => "git-forge-state-pending",
        CheckState::Running => "git-forge-state-running",
        CheckState::Success => "git-forge-state-success",
        CheckState::Warning => "git-forge-state-warning",
        CheckState::Failed => "git-forge-state-failed",
        CheckState::Cancelled => "git-forge-state-cancelled",
        CheckState::Skipped => "git-forge-state-skipped",
    }
}

/// One of the three kinds of thing the Forge section lists: the view its
/// row opens, and the glyph, colour and name it wears in the tree and in
/// its view's title.
pub struct Kind {
    pub view: View,
    /// The item kind `hs_ui::fileicons` is asked for a picture of.
    pub kind: &'static str,
    pub glyph: &'static str,
    pub colour: egui::Color32,
    pub label: &'static str,
}

/// The section's rows for `host`, in order: GitLab calls a pull request
/// a merge request.
pub fn kinds(host: Host) -> [Kind; 3] {
    [
        Kind {
            view: View::PullRequests,
            kind: "pull-request",
            glyph: ph::GIT_PULL_REQUEST,
            colour: egui::Color32::from_rgb(0xab, 0x47, 0xbc),
            label: match host {
                Host::GitLab => "git-forge-merge-requests",
                Host::GitHub | Host::Forgejo => "git-forge-pull-requests",
            },
        },
        Kind {
            view: View::Issues,
            kind: "issue",
            glyph: ph::BUG,
            colour: egui::Color32::from_rgb(0x29, 0xb6, 0xf6),
            label: "git-forge-issues",
        },
        Kind {
            view: View::Checks,
            kind: "check",
            glyph: ph::LIST_CHECKS,
            colour: egui::Color32::from_rgb(0x78, 0x90, 0x9c),
            label: "git-forge-checks",
        },
    ]
}

/// What the tree's Forge section shows, borrowed from the view for one
/// frame.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Section<'a> {
    pub host: Host,
    pub state: SectionState<'a>,
    /// A read is on its way: Refresh waits for it.
    pub busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SectionState<'a> {
    /// Nothing has been answered yet.
    Loading,
    /// The server's refusal, or the vault's.
    Failed(&'a str),
    /// A list that was refused on its own has no count; `checks` is what
    /// is known of the head's checks.
    Ready {
        pulls: Option<Count>,
        issues: Option<Count>,
        checks: Dot<'a>,
    },
}

/// What is known of the head commit's checks: what the Checks row and
/// the current branch's row show at their right edge, and say in their
/// tooltip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dot<'a> {
    /// Not read yet for this head.
    Unread,
    /// Read: what the checks add up to, `None` when nothing ran.
    Read(Option<CheckState>),
    /// The read was refused: why. Not "nothing ran".
    Refused(&'a str),
}

/// A [`Dot`] in words: colour alone does not say it.
pub fn dot_tip(i18n: &I18n, dot: Dot<'_>) -> String {
    match dot {
        Dot::Unread => i18n.t("git-forge-checks-loading"),
        Dot::Read(Some(state)) => i18n.t_args(
            "git-forge-checks-tip",
            &[("state", &i18n.t(state_key(state)))],
        ),
        Dot::Read(None) => i18n.t("git-forge-checks-none"),
        Dot::Refused(why) => i18n.t_args(
            "git-forge-checks-refused",
            &[("reason", &hs_core::fmt::sentence(why))],
        ),
    }
}

/// What a forge view asks its pane to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ViewPick {
    Refresh,
    /// Open Settings → Git, where the credential is.
    Settings,
    /// Open a web address in the Browser activity: a check's log.
    OpenUrl(String),
    /// Put a web address on the clipboard.
    CopyUrl(String),
    /// Fetch a pull request's head and switch to it.
    CheckOut(Checkout),
    /// Create on the server; the pane asks first where its guard says so.
    Create(Create),
    /// What was asked cannot be done, in words.
    Refused(String),
}

/// Something to create on the forge.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Create {
    Pull(NewPull),
    Issue {
        title: String,
        body: String,
        labels: Vec<Label>,
    },
}

impl Create {
    /// The branch the create is onto: a pull request's base. An issue is
    /// onto no branch.
    fn branch(&self) -> &str {
        match self {
            Create::Pull(new) => &new.base,
            Create::Issue { .. } => "",
        }
    }

    async fn send(self, forge: &Forge) -> Notice {
        match self {
            Create::Pull(new) => match forge.create_pull(&new).await {
                Ok(made) => Notice::Pull(made.number),
                Err(e) => Notice::Failed(e),
            },
            Create::Issue {
                title,
                body,
                labels,
            } => match forge.create_issue(&title, &body, &labels).await {
                Ok(made) => Notice::Issue(made.number),
                Err(e) => Notice::Failed(e),
            },
        }
    }
}

/// What a create is onto that matches one of the protected patterns
/// (Settings -> Git): the branch when it is the branch that matches,
/// else the remote's address. `None` when nothing does, and the create
/// needs no question first.
pub fn guarded_target<'a>(
    patterns: &[String],
    url: &'a str,
    create: &'a Create,
) -> Option<&'a str> {
    let branch = create.branch();
    if hs_git::write::is_protected(patterns, "", branch) {
        Some(branch)
    } else if hs_git::write::is_protected(patterns, url, "") {
        Some(url)
    } else {
        None
    }
}

/// How a create ended: what the pane's toast says.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Notice {
    /// The new pull request's number.
    Pull(u64),
    /// The new issue's number.
    Issue(u64),
    Failed(String),
}

impl Notice {
    /// The toast's sentence, and whether it is the refusal.
    pub fn text(&self, i18n: &I18n, host: Option<Host>) -> (String, bool) {
        match self {
            Notice::Pull(number) => {
                let key = match host {
                    Some(Host::GitLab) => "git-forge-created-merge",
                    _ => "git-forge-created-pull",
                };
                (i18n.t_args(key, &[("number", &number.to_string())]), false)
            }
            Notice::Issue(number) => (
                i18n.t_args(
                    "git-forge-created-issue",
                    &[("number", &number.to_string())],
                ),
                false,
            ),
            Notice::Failed(e) => (hs_core::fmt::sentence(e), true),
        }
    }
}

/// One item of a row's right-click menu: its glyph, its label, and
/// whether it can act on this row - an item that cannot is disabled,
/// never left out.
pub struct MenuItem {
    pub icon: &'static str,
    pub label: String,
    pub enabled: bool,
}

/// Draw `items` inside a row's context menu. Returns the one that was
/// clicked, and closes the menu on it.
pub fn menu_items(ui: &mut egui::Ui, items: &[MenuItem]) -> Option<usize> {
    let mut pick = None;
    for (i, item) in items.iter().enumerate() {
        ui.add_enabled_ui(item.enabled, |ui| {
            if form::menu_item(ui, item.icon, &item.label).clicked() {
                pick = Some(i);
            }
        });
    }
    if pick.is_some() {
        ui.close();
    }
    pick
}

/// The web address the server gave for a check, when it is one a browser
/// is to be sent to: the server's text is data, and only an `http` or
/// `https` address is opened or copied as a link.
pub fn web_url(url: &str) -> Option<&str> {
    let url = url.trim();
    (url.starts_with("https://") || url.starts_with("http://")).then_some(url)
}

/// Which column of the Checks table is the state's word, in its colour.
const STATE_COLUMN: usize = 1;

/// The Checks table as it is drawn (FEAT-0166): built when the checks or
/// the language change, never per frame.
#[derive(Default)]
struct ChecksTable {
    /// The answer and the language the rows were built from.
    built: Option<(u64, String)>,
    columns: Vec<ColumnSpec>,
    /// Name, state, detail - in the checks' own order.
    rows: Vec<Vec<String>>,
    /// Each row's colour for its state.
    tones: Vec<Tone>,
    state: TableState,
}

impl ChecksTable {
    /// Build the rows again when answer `rev` or the language is another.
    fn sync(&mut self, rev: u64, i18n: &I18n, checks: &[Check]) {
        let same = |(built, locale): &(u64, String)| *built == rev && *locale == i18n.locale;
        if self.built.as_ref().is_some_and(same) {
            return;
        }
        // A poll replaces the rows every few seconds: the selection
        // follows its check by name.
        let selected = self
            .state
            .selected
            .and_then(|i| self.rows.get(i))
            .and_then(|row| row.first().cloned());
        self.columns = vec![
            ColumnSpec::new(i18n.t("git-forge-col-name"), 280.0),
            ColumnSpec::new(i18n.t("git-forge-col-state"), 120.0),
            ColumnSpec::new(i18n.t("git-forge-col-detail"), 420.0),
        ];
        self.rows = checks
            .iter()
            .map(|c| vec![c.name.clone(), i18n.t(state_key(c.state)), c.detail.clone()])
            .collect();
        self.tones = checks.iter().map(|c| tone(Some(c.state))).collect();
        self.state.selected =
            selected.and_then(|name| self.rows.iter().position(|row| row.first() == Some(&name)));
        self.built = Some((rev, i18n.locale.clone()));
    }

    /// The table, its empty state and a row's menu. A double-click on a
    /// row opens its log.
    fn show(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        checks: &[Check],
        pushed: bool,
    ) -> Option<ViewPick> {
        let empty = checks.is_empty().then(|| {
            i18n.t(if pushed {
                "git-forge-checks-none"
            } else {
                "git-forge-checks-unpushed"
            })
        });
        let tones = &self.tones;
        let link = |row: usize| checks.get(row).and_then(|c| web_url(&c.url));
        let mut pick = None;
        let resp = DataTable {
            theme,
            columns: &self.columns,
            rows: &self.rows,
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
            &mut self.state,
            &|row, column| {
                let tone = (column == STATE_COLUMN).then(|| tones.get(row)).flatten()?;
                Some(tone_colour(theme, *tone))
            },
            // The row's own context menu, as every other menu in the crate.
            &mut |ui, row| {
                let url = link(row);
                let items = [
                    MenuItem {
                        icon: ph::ARROW_SQUARE_OUT,
                        label: i18n.t("git-forge-open-log"),
                        enabled: url.is_some(),
                    },
                    MenuItem {
                        icon: ph::COPY,
                        label: i18n.t("git-forge-copy-link"),
                        enabled: url.is_some(),
                    },
                ];
                pick = match (menu_items(ui, &items), url) {
                    (Some(0), Some(url)) => Some(ViewPick::OpenUrl(url.to_string())),
                    (Some(_), Some(url)) => Some(ViewPick::CopyUrl(url.to_string())),
                    _ => pick.take(),
                };
            },
        );
        if let Some(row) = resp.double_clicked
            && let Some(url) = link(row)
        {
            pick = Some(ViewPick::OpenUrl(url.to_string()));
        }
        // A right-click selects the row its menu is of.
        if let Some(row) = resp.secondary {
            self.state.selected = Some(row);
        }
        pick
    }
}

#[derive(Default)]
pub struct ForgeView {
    /// What `place` was worked out from: compared every frame, and the
    /// place worked out again only when one of them changed.
    cred: Option<GitCredential>,
    origin: String,
    place: Option<Place>,
    /// The forge's address as the credential has it: where a create says
    /// it will be made.
    host_name: String,
    /// The pull requests and the issues, as their views list them; each
    /// keeps the count of open rows the tree shows.
    pulls: List<PullRequest>,
    pulls_view: PullsView,
    issues: List<Issue>,
    issues_view: IssuesView,
    /// The repository's labels, asked for when an issue is first being
    /// written: what its Labels field picks from. `label_names` is their
    /// names, kept so the field is not handed a new list every frame.
    labels: Vec<Label>,
    label_names: Vec<String>,
    labels_asked: bool,
    labels_slot: Slot<Result<Vec<Label>, String>>,
    /// The repository's default branch, asked for when a pull request is
    /// first being written: the base it is offered.
    default_branch: Option<String>,
    default_asked: bool,
    default_slot: Slot<Result<String, String>>,
    /// A create to send on the next frame, and whether one is on its way.
    send: Option<Create>,
    /// What a create is recorded with, once there is one.
    audit: Option<hs_core::audit::Scope>,
    creating: bool,
    create_slot: Slot<Notice>,
    /// How the last create ended, until the pane has said it.
    notice: Option<Notice>,
    /// The commit the checks are of.
    head: Option<Head>,
    checks: Option<Result<Vec<Check>, String>>,
    /// What the checks add up to: the dot.
    combined: Option<CheckState>,
    /// A check is pending or running: the reason to poll.
    unfinished: bool,
    /// When the checks last changed, or the watch on them began: what
    /// the poll slows down and ends by.
    changed_at: f64,
    /// HEAD as the pane's status last had it: when it moves, the checks
    /// read are another commit's.
    seen_head: Option<String>,
    /// The token could not be read (a locked vault): asked again when
    /// the vault is unlocked.
    token_refused: bool,
    /// The HTTP client the reads share.
    client: Client,
    /// Something a palette command asked of the view in front, done on
    /// the next frame it is drawn.
    asked: Option<ViewPick>,
    checks_stale: bool,
    checks_loading: bool,
    checks_slot: Slot<HeadChecks>,
    /// When the last checks answer was applied.
    checks_read_at: f64,
    /// After a push: until when a head with no checks is asked again.
    expect_until: f64,
    /// Counts the checks answers, so what is built from them is built
    /// once per answer.
    checks_rev: u64,
    table: ChecksTable,
}

impl ForgeView {
    /// Whether the repository has a forge at all.
    pub fn has_place(&self) -> bool {
        self.place.is_some()
    }

    pub fn host(&self) -> Option<Host> {
        self.place.as_ref().map(|p| p.host)
    }

    fn busy(&self) -> bool {
        self.pulls.loading() || self.issues.loading() || self.checks_loading
    }

    /// Read everything again on the next frame: Refresh. The client is
    /// built again too, so a token changed in Settings is the one used.
    pub fn refresh(&mut self) {
        self.pulls.refresh();
        self.issues.refresh();
        self.checks_stale = true;
        self.default_asked = false;
        self.labels_asked = false;
        self.client = Client::default();
    }

    /// The vault was unlocked: what its being locked refused is read
    /// again, the next time the tab is in front.
    pub fn vault_unlocked(&mut self) {
        if self.token_refused {
            self.token_refused = false;
            self.refresh();
        }
    }

    /// HEAD as the pane's status has it now. When it has moved - a
    /// checkout, a pull, a commit - the checks that were read are another
    /// commit's: they are not shown for this one, and are read again.
    fn see_head(&mut self, head: Option<&str>) {
        if self.seen_head.as_deref() == head {
            return;
        }
        self.seen_head = head.map(str::to_string);
        let Some(seen) = head else {
            return;
        };
        let same = self.head.as_ref().is_some_and(|h| h.id.starts_with(seen));
        if !same && self.checks.is_some() {
            self.head = None;
            self.checks = None;
            self.combined = None;
            self.unfinished = false;
            self.checks_rev += 1;
            self.checks_stale = true;
        }
    }

    /// The web address of the row selected in forge view `view`, when it
    /// has one: what the palette's Open and Copy Link act on.
    pub fn selected_link(&self, view: View) -> Option<&str> {
        match view {
            View::PullRequests => self.pulls_view.table.selected_link(&self.pulls),
            View::Issues => self.issues_view.table.selected_link(&self.issues),
            View::Checks => {
                let Some(Ok(checks)) = &self.checks else {
                    return None;
                };
                web_url(&checks.get(self.table.state.selected?)?.url)
            }
            View::Status | View::History | View::Files => None,
        }
    }

    /// Have the view in front do `pick` on the next frame it is drawn: a
    /// palette command has no frame of its own to copy a link in.
    pub fn ask(&mut self, pick: ViewPick) {
        self.asked = Some(pick);
    }

    /// What a palette command asked for, once.
    pub fn take_asked(&mut self) -> Option<ViewPick> {
        self.asked.take()
    }

    /// Whether a push's checks are still being waited for.
    #[cfg(test)]
    pub fn awaits_push(&self, now: f64) -> bool {
        now < self.expect_until && (self.checks_stale || self.no_checks())
    }

    /// Open the Create Issue panel.
    pub fn open_create_issue(&mut self) {
        self.issues_view.draft.open = true;
    }

    /// What creating a pull request is called on this forge: the name
    /// of the confirmation's button.
    pub fn create_pull_label(&self, i18n: &I18n) -> String {
        i18n.t(forge_lists::create_pull_key(
            self.host().unwrap_or(Host::GitHub),
        ))
    }

    /// Open the Create Pull Request panel on the next frame drawn.
    pub fn open_create_pull(&mut self) {
        self.pulls_view.opening = !self.pulls_view.draft.open;
    }

    /// What the creates are recorded with (docs/06, the audit log).
    pub fn logged(&mut self, audit: hs_core::audit::Scope) {
        self.audit = Some(audit);
    }

    /// Create on the server, on the next frame: one at a time.
    pub fn create(&mut self, create: Create) {
        if !self.creating {
            self.creating = true;
            self.send = Some(create);
        }
    }

    /// How the last create ended, once.
    pub fn take_notice(&mut self) -> Option<Notice> {
        self.notice.take()
    }

    /// A push succeeded: the head moved, so everything is read again, and
    /// a head nothing has run for yet is asked about for a while longer.
    pub fn pushed(&mut self, now: f64) {
        self.refresh();
        self.expect_until = now + EXPECT_SECONDS;
    }

    /// Work the place out again when the credential or the origin
    /// changed; a comparison on every other frame.
    fn place_from(&mut self, cred: Option<&GitCredential>, origin: &str) {
        if self.cred.as_ref() == cred && self.origin == origin {
            return;
        }
        let place = cred.and_then(|c| place_of(c, origin));
        // New slots: an answer on its way for the old place is dropped.
        *self = Self {
            cred: cred.cloned(),
            origin: origin.to_string(),
            host_name: cred.map(GitCredential::host).unwrap_or_default(),
            checks_stale: place.is_some(),
            ..Self::default()
        };
        if place.is_some() {
            self.pulls.refresh();
            self.issues.refresh();
        }
        self.place = place;
    }

    /// Take what the runtime left.
    fn take(&mut self, now: f64) {
        self.pulls.take();
        self.issues.take();
        let checks = self.checks_slot.lock().take();
        if let Some(answer) = checks {
            self.checks_loading = false;
            self.answered(answer, now);
        }
        let default = self.default_slot.lock().take();
        if let Some(Ok(branch)) = default
            && !branch.is_empty()
        {
            self.default_branch = Some(branch);
        }
        let labels = self.labels_slot.lock().take();
        if let Some(Ok(labels)) = labels {
            self.label_names = labels.iter().map(|l| l.name.clone()).collect();
            self.labels = labels;
        }
        let made = self.create_slot.lock().take();
        if let Some(notice) = made {
            self.creating = false;
            // Created: its panel is done with, and its list has a new row.
            match notice {
                Notice::Pull(_) => {
                    self.pulls_view.draft = PullDraft::default();
                    self.pulls.refresh();
                }
                Notice::Issue(_) => {
                    self.issues_view.draft = IssueDraft::default();
                    self.issues.refresh();
                }
                Notice::Failed(_) => {}
            }
            self.notice = Some(notice);
        }
    }

    /// An answer about the head's checks arrived at `now`.
    fn answered(&mut self, answer: HeadChecks, now: f64) {
        self.checks_read_at = now;
        // The poll slows down, and in the end stops, by how long the
        // checks have not changed.
        if self.checks.as_ref() != Some(&answer.1) {
            self.changed_at = now;
        }
        self.set_checks(answer);
    }

    fn set_checks(&mut self, (head, checks): HeadChecks) {
        self.unfinished = checks.as_ref().is_ok_and(|all| {
            all.iter()
                .any(|c| matches!(c.state, CheckState::Pending | CheckState::Running))
        });
        self.combined = checks.as_ref().ok().and_then(|all| combined(all));
        self.head = head;
        self.checks = Some(checks);
        self.checks_rev += 1;
    }

    /// The head has no checks, as far as the last answer said.
    fn no_checks(&self) -> bool {
        matches!(&self.checks, Some(Ok(all)) if all.is_empty())
    }

    /// What is to be read now: everything when it is stale (first shown,
    /// Refresh, a push, a new head), and the checks again while one is
    /// pending or running - every [`POLL_SECONDS`] at first, more slowly
    /// once they have stopped changing, and not at all after an hour
    /// ([`poll_every`]). A refused read ends the poll; so does the last
    /// check ending.
    fn due(&self, now: f64) -> Reads {
        if self.place.is_none() {
            return Reads::default();
        }
        let waiting = self.unfinished || (self.no_checks() && now < self.expect_until);
        let poll = waiting
            && poll_every(now - self.changed_at)
                .is_some_and(|every| now - self.checks_read_at >= every);
        Reads {
            pulls: self.pulls.wants(),
            issues: self.issues.wants(),
            checks: (self.checks_stale || poll) && !self.checks_loading,
        }
    }

    /// One frame of the tab in front: the place, the answers that
    /// arrived, and the reads that are due. `token` reads the
    /// credential's token out of the vault; its refusal (a locked vault)
    /// is the section's error state.
    pub fn tick(
        &mut self,
        runtime: &AppRuntime,
        now: f64,
        seen: &Seen<'_>,
        token: &dyn Fn(&GitCredential) -> Result<String, String>,
    ) {
        self.place_from(seen.cred, seen.origin);
        self.take(now);
        self.see_head(seen.head);
        let reads = self.due(now);
        // The default branch is asked for once, when a pull request is
        // first being written.
        let default =
            self.pulls_view.draft.open && self.default_branch.is_none() && !self.default_asked;
        // And the labels, when an issue is.
        let labels = self.issues_view.draft.open && !self.labels_asked;
        if reads == Reads::default() && !default && !labels && self.send.is_none() {
            return;
        }
        let (Some(cred), Some(place), Some(root)) =
            (self.cred.clone(), self.place.clone(), seen.root)
        else {
            return;
        };
        if reads.checks {
            // A read that was asked for, not a poll's: the watch on the
            // checks begins again.
            if self.checks_stale {
                self.changed_at = now;
            }
            self.checks_stale = false;
        }
        let token = match token(&cred) {
            Ok(token) => token,
            // What was to be read is refused; what was not stays.
            Err(e) => {
                self.token_refused = true;
                self.pulls.refuse(&e);
                self.issues.refuse(&e);
                if reads.checks {
                    let head = self.head.take();
                    self.answered((head, Err(e.clone())), now);
                }
                // Asked for again with the next Refresh, not every frame.
                self.default_asked |= default;
                self.labels_asked |= labels;
                if self.send.take().is_some() {
                    self.creating = false;
                    self.notice = Some(Notice::Failed(e));
                }
                return;
            }
        };
        self.token_refused = false;
        // Every read of this frame shares the client and what it is made of.
        let made = |kept: &Client| (kept.clone(), cred.clone(), token.clone(), place.clone());
        if let Some((ask, slot)) = self.pulls.begin() {
            let (kept, cred, token, place) = made(&self.client);
            runtime.spawn(async move {
                let answer = match client(&kept, &cred, &token, place) {
                    Ok(forge) => ask.run(|state, page| forge.pulls(state, page)).await,
                    Err(e) => ask.refused(e),
                };
                *slot.lock() = Some(answer);
            });
        }
        if let Some((ask, slot)) = self.issues.begin() {
            let (kept, cred, token, place) = made(&self.client);
            runtime.spawn(async move {
                let answer = match client(&kept, &cred, &token, place) {
                    Ok(forge) => ask.run(|state, page| forge.issues(state, page)).await,
                    Err(e) => ask.refused(e),
                };
                *slot.lock() = Some(answer);
            });
        }
        if reads.checks {
            self.checks_loading = true;
            let slot = self.checks_slot.clone();
            let root = root.to_path_buf();
            let (kept, cred, token, place) = made(&self.client);
            runtime.spawn(async move {
                let answer = head_checks(&kept, &cred, &token, place, root).await;
                *slot.lock() = Some(answer);
            });
        }
        if default {
            self.default_asked = true;
            let slot = self.default_slot.clone();
            let (kept, cred, token, place) = made(&self.client);
            runtime.spawn(async move {
                let answer = match client(&kept, &cred, &token, place) {
                    Ok(forge) => forge.default_branch().await,
                    Err(e) => Err(e),
                };
                *slot.lock() = Some(answer);
            });
        }
        if labels {
            self.labels_asked = true;
            let slot = self.labels_slot.clone();
            let (kept, cred, token, place) = made(&self.client);
            runtime.spawn(async move {
                let answer = match client(&kept, &cred, &token, place) {
                    Ok(forge) => forge.labels().await,
                    Err(e) => Err(e),
                };
                *slot.lock() = Some(answer);
            });
        }
        if let Some(create) = self.send.take() {
            let audit = self.audit.clone();
            let slot = self.create_slot.clone();
            let (kept, cred, token, place) = made(&self.client);
            runtime.spawn(async move {
                let (verb, detail) = match &create {
                    Create::Pull(new) => ("create pull request", format!("onto {}", new.base)),
                    Create::Issue { .. } => ("create issue", String::new()),
                };
                let notice = match client(&kept, &cred, &token, place) {
                    Ok(forge) => create.send(&forge).await,
                    Err(e) => Notice::Failed(e),
                };
                if let Some(audit) = audit {
                    let made = match &notice {
                        Notice::Pull(n) | Notice::Issue(n) => Ok(format!("#{n}")),
                        Notice::Failed(e) => Err(e),
                    };
                    let target = made.as_deref().unwrap_or_default();
                    audit.done(verb, target, &detail, &made);
                }
                *slot.lock() = Some(notice);
            });
        }
    }

    /// The tree's Forge section; `None` for a repository with no forge.
    pub fn section(&self) -> Option<Section<'_>> {
        let place = self.place.as_ref()?;
        let state = match (self.pulls.open(), self.issues.open()) {
            (Some(Err(e)), Some(Err(_))) => SectionState::Failed(e),
            (Some(pulls), Some(issues)) => SectionState::Ready {
                pulls: pulls.as_ref().ok().copied(),
                issues: issues.as_ref().ok().copied(),
                checks: match &self.checks {
                    None => Dot::Unread,
                    Some(Ok(_)) => Dot::Read(self.combined),
                    Some(Err(e)) => Dot::Refused(e),
                },
            },
            _ => SectionState::Loading,
        };
        Some(Section {
            host: place.host,
            state,
            busy: self.busy(),
        })
    }

    /// The Pull Requests view (Merge Requests on GitLab; FEAT-0164):
    /// the list, a row's menu and the create panel, drawn by
    /// [`forge_lists::pulls_view`].
    pub fn pulls_ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        i18n: &I18n,
        repo: &Repo<'_>,
    ) -> Option<ViewPick> {
        let reading = self.busy();
        let Some(place) = &self.place else {
            return no_forge(ui, theme, i18n);
        };
        let [kind, _, _] = kinds(place.host);
        let on = Target {
            host: place.host,
            repo: &place.path,
            host_name: &self.host_name,
            default_branch: self.default_branch.as_deref(),
            creating: self.creating,
        };
        forge_lists::pulls_view(
            ui,
            theme,
            i18n,
            &kind,
            &on,
            &mut self.pulls,
            &mut self.pulls_view,
            repo,
            reading,
        )
    }

    /// The Issues view (FEAT-0165): the list, a row's menu and the
    /// create panel, drawn by [`forge_lists::issues_view`].
    pub fn issues_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) -> Option<ViewPick> {
        let reading = self.busy();
        let Some(place) = &self.place else {
            return no_forge(ui, theme, i18n);
        };
        let [_, kind, _] = kinds(place.host);
        let on = Target {
            host: place.host,
            repo: &place.path,
            host_name: &self.host_name,
            default_branch: self.default_branch.as_deref(),
            creating: self.creating,
        };
        let labels = Labels {
            known: &self.labels,
            names: &self.label_names,
        };
        forge_lists::issues_view(
            ui,
            theme,
            i18n,
            &kind,
            &on,
            &mut self.issues,
            &mut self.issues_view,
            &labels,
            reading,
        )
    }

    /// The Checks view (FEAT-0166): the head commit, named by short hash
    /// and subject, and its checks as a table - name, state in its
    /// colour, detail - with each check's log a click away.
    pub fn checks_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) -> Option<ViewPick> {
        let Some(host) = self.host() else {
            return no_forge(ui, theme, i18n);
        };
        let [_, _, kind] = kinds(host);
        let busy = self.busy();
        let checks: &[Check] = match &self.checks {
            Some(Ok(all)) => all,
            _ => &[],
        };
        self.table.sync(self.checks_rev, i18n, checks);
        // The log the toolbar opens: the selected check's.
        let selected = self
            .table
            .state
            .selected
            .and_then(|row| checks.get(row))
            .and_then(|c| web_url(&c.url));
        form::pane(ui, |ui| {
            let mut pick = None;
            let refresh = view_head(ui, theme, i18n, &kind, "git-forge-checks-sub", busy, |ui| {
                let open = hs_ui::toolbar::btn_enabled(
                    ui,
                    theme,
                    selected.is_some(),
                    ph::ARROW_SQUARE_OUT,
                    &i18n.t("git-forge-open-log"),
                );
                match selected {
                    Some(url) if open.clicked() => pick = Some(ViewPick::OpenUrl(url.to_string())),
                    // Disabled, and the tooltip is what says why.
                    None if open.contains_pointer() => {
                        open.tip_disabled(i18n.t("git-forge-open-log-tip"));
                    }
                    _ => {}
                }
            });
            if refresh {
                pick = Some(ViewPick::Refresh);
            }
            match &self.checks {
                None => loading(ui, theme, &i18n.t("git-forge-checks-loading")),
                Some(Err(e)) => {
                    if self.head.is_some() {
                        head_row(ui, theme, i18n, self.head.as_ref(), None);
                        ui.add_space(form::ROW_GAP);
                    }
                    if failed(ui, theme, i18n, e) {
                        pick = Some(ViewPick::Settings);
                    }
                }
                Some(Ok(all)) => {
                    head_row(ui, theme, i18n, self.head.as_ref(), self.combined);
                    // A repository with no commit yet has no table to show.
                    if let Some(head) = &self.head {
                        ui.add_space(form::PANE_GAP);
                        let asked = self.table.show(ui, theme, i18n, all, head.pushed);
                        pick = asked.or(pick);
                    }
                }
            }
            pick
        })
    }
}

/// The head commit, read from the repository on the blocking pool, and
/// its checks from the server. A repository with no commits has neither;
/// a head that was never pushed is not asked about.
async fn head_checks(
    kept: &Client,
    cred: &GitCredential,
    token: &str,
    place: Place,
    root: PathBuf,
) -> HeadChecks {
    let head = match tokio::task::spawn_blocking(move || head_of(&root)).await {
        Ok(Ok(head)) => head,
        Ok(Err(e)) => return (None, Err(e)),
        Err(e) => return (None, Err(e.to_string())),
    };
    let Some(head) = head else {
        return (None, Ok(Vec::new()));
    };
    if !head.pushed {
        return (Some(head), Ok(Vec::new()));
    }
    let checks = match client(kept, cred, token, place) {
        Ok(forge) => forge.checks(&head.id).await,
        Err(e) => Err(e),
    };
    (Some(head), checks)
}

/// The current branch's head commit, and whether a remote-tracking
/// branch holds it. `None` before the first commit.
fn head_of(root: &Path) -> Result<Option<Head>, String> {
    let newest = hs_git::log(root, 0, 1).map_err(|e| e.to_string())?;
    let Some(commit) = newest.into_iter().next() else {
        return Ok(None);
    };
    // When git cannot say, the server is asked and says what it knows.
    let pushed = hs_git::git_with_env(root, &["branch", "-r", "--contains", &commit.id], &[])
        .map(|out| !out.trim_ascii().is_empty())
        .unwrap_or(true);
    Ok(Some(Head {
        id: commit.id,
        short: commit.short,
        subject: commit.subject,
        pushed,
    }))
}

/// A forge view of a repository that has no forge: what one takes.
fn no_forge(ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) -> Option<ViewPick> {
    form::pane(ui, |ui| {
        form::note(ui, theme, ph::INFO, &i18n.t("git-forge-none"));
        ui.add_space(form::ROW_GAP);
        form::button(ui, theme, ph::GEAR, &i18n.t("git-forge-open-settings"))
            .clicked()
            .then_some(ViewPick::Settings)
    })
}

/// A forge view's head: its title led by the mark its row wears in the
/// tree, what the view is for, then the view's toolbar - Refresh, and
/// what `more` adds after it - and a rule. Returns whether Refresh was
/// clicked.
pub fn view_head(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    kind: &Kind,
    about: &str,
    busy: bool,
    more: impl FnOnce(&mut egui::Ui),
) -> bool {
    form::page_title_marked(
        ui,
        theme,
        form::Mark::glyph(kind.glyph, Some(kind.colour)).sized(20.0),
        &i18n.t(kind.label),
        Some(&i18n.t(about)),
    );
    let refresh = hs_ui::toolbar::sub_strip(ui, |ui| {
        let refresh = hs_ui::toolbar::btn_enabled(
            ui,
            theme,
            !busy,
            ph::ARROWS_CLOCKWISE,
            &i18n.t("git-forge-refresh"),
        )
        .clicked();
        more(ui);
        refresh
    });
    ui.add_space(form::PANE_GAP);
    ui.separator();
    ui.add_space(form::PANE_GAP);
    refresh
}

/// A view that waits for its first answer.
pub fn loading(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    form::centred_row(ui, |ui| {
        ui.spinner();
        ui.label(egui::RichText::new(text).color(theme.text_muted));
    });
}

/// A view's error state: the refusal as a sentence, and Open Settings.
/// Returns whether the button was clicked.
pub fn failed(ui: &mut egui::Ui, theme: &Theme, i18n: &I18n, error: &str) -> bool {
    form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(error));
    ui.add_space(form::ROW_GAP);
    form::button(ui, theme, ph::GEAR, &i18n.t("git-forge-open-settings")).clicked()
}

/// What the head's checks add up to - the dot and the word - and the
/// commit they are of, by short hash and subject. The subject is last:
/// it is the part that may be cut where the pane is narrow.
fn head_row(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    head: Option<&Head>,
    state: Option<CheckState>,
) {
    let Some(head) = head else {
        form::centred_row(ui, |ui| {
            ui.label(egui::RichText::new(ph::GIT_COMMIT).color(theme.text_muted));
            ui.label(egui::RichText::new(i18n.t("git-no-commits")).color(theme.text_muted));
        });
        return;
    };
    form::centred_row(ui, |ui| {
        if let Some(state) = state {
            let colour = tone_colour(theme, tone(Some(state)));
            let (rect, _) = ui.allocate_exact_size(
                egui::vec2(DOT_RADIUS * 2.0, ui.spacing().interact_size.y),
                egui::Sense::hover(),
            );
            ui.painter()
                .circle_filled(rect.center(), DOT_RADIUS, colour);
            ui.label(egui::RichText::new(i18n.t(state_key(state))).color(colour));
            ui.add_space(form::OPTION_GAP);
        }
        // The glyph is not in the monospace family: its own label.
        ui.label(egui::RichText::new(ph::GIT_COMMIT).color(theme.text_muted));
        ui.label(egui::RichText::new(&head.short).monospace());
        ui.add(egui::Label::new(&head.subject).truncate());
    });
}

/// Drawing without a window, for this crate's tests: frames run on a bare
/// `egui::Context`, what they painted read back as text, and a click
/// placed on a piece of that text. `egui_kittest` is not a dependency of
/// this crate.
#[cfg(test)]
pub(crate) mod testing {
    /// What one frame painted: every piece of text with where it is and
    /// its colour, and the fill of every circle (a state's dot).
    #[derive(Default)]
    struct Painted {
        texts: Vec<(String, egui::Rect, egui::Color32)>,
        dots: Vec<egui::Color32>,
    }

    pub struct Screen {
        ctx: egui::Context,
        frame: u32,
    }

    impl Screen {
        pub fn new() -> Self {
            Self {
                ctx: egui::Context::default(),
                frame: 0,
            }
        }

        fn run(&mut self, events: Vec<egui::Event>, add: &mut dyn FnMut(&mut egui::Ui)) -> Painted {
            self.frame += 1;
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1280.0, 800.0),
                )),
                time: Some(f64::from(self.frame) / 60.0),
                events,
                ..Default::default()
            };
            let out = self.ctx.run_ui(input, |ui| add(ui));
            let mut painted = Painted::default();
            for clipped in &out.shapes {
                collect(&clipped.shape, &mut painted);
            }
            painted
        }

        /// What is on screen once the layout has settled.
        fn settled(&mut self, add: &mut dyn FnMut(&mut egui::Ui)) -> Painted {
            self.run(Vec::new(), add);
            self.run(Vec::new(), add)
        }

        /// The text on screen, a line a piece.
        pub fn text(&mut self, mut add: impl FnMut(&mut egui::Ui)) -> String {
            let texts = self.settled(&mut add).texts;
            texts
                .into_iter()
                .map(|(text, ..)| text)
                .collect::<Vec<_>>()
                .join("\n")
        }

        /// The colour of the first text that is exactly `needle`.
        pub fn colour_of(
            &mut self,
            needle: &str,
            mut add: impl FnMut(&mut egui::Ui),
        ) -> Option<egui::Color32> {
            let texts = self.settled(&mut add).texts;
            texts
                .into_iter()
                .find(|(text, ..)| text == needle)
                .map(|(.., colour)| colour)
        }

        /// Every piece of text on screen with where it is drawn.
        pub fn rects(&mut self, mut add: impl FnMut(&mut egui::Ui)) -> Vec<(String, egui::Rect)> {
            let texts = self.settled(&mut add).texts;
            texts
                .into_iter()
                .map(|(text, rect, _)| (text, rect))
                .collect()
        }

        /// Every piece of text on screen after the wheel is turned `points`
        /// down with the pointer at `at`.
        pub fn wheeled(
            &mut self,
            at: egui::Pos2,
            points: f32,
            mut add: impl FnMut(&mut egui::Ui),
        ) -> Vec<(String, egui::Rect)> {
            self.settled(&mut add);
            self.run(vec![egui::Event::PointerMoved(at)], &mut add);
            let wheel = egui::Event::MouseWheel {
                unit: egui::MouseWheelUnit::Point,
                delta: egui::vec2(0.0, -points),
                phase: egui::TouchPhase::Move,
                modifiers: egui::Modifiers::NONE,
            };
            self.run(vec![wheel], &mut add);
            // The scroll is eased over the frames that follow.
            for _ in 0..40 {
                self.run(Vec::new(), &mut add);
            }
            self.rects(add)
        }

        /// The colours of the dots on screen, in the order drawn.
        pub fn dots(&mut self, mut add: impl FnMut(&mut egui::Ui)) -> Vec<egui::Color32> {
            self.settled(&mut add).dots
        }

        /// Click the middle of the first text that contains `needle`.
        pub fn click(&mut self, needle: &str, add: impl FnMut(&mut egui::Ui)) {
            self.press(egui::PointerButton::Primary, needle, add);
        }

        /// The same with the secondary button: a row's menu.
        pub fn right_click(&mut self, needle: &str, add: impl FnMut(&mut egui::Ui)) {
            self.press(egui::PointerButton::Secondary, needle, add);
        }

        fn press(
            &mut self,
            button: egui::PointerButton,
            needle: &str,
            mut add: impl FnMut(&mut egui::Ui),
        ) {
            let texts = self.settled(&mut add).texts;
            let at = texts
                .iter()
                .find(|(text, ..)| text.contains(needle))
                .map(|(_, rect, _)| rect.center())
                .unwrap_or_else(|| panic!("{needle:?} is not on screen: {texts:?}"));
            let event = |pressed| egui::Event::PointerButton {
                pos: at,
                button,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            self.run(vec![egui::Event::PointerMoved(at)], &mut add);
            self.run(vec![event(true)], &mut add);
            self.run(vec![event(false)], &mut add);
        }
    }

    fn collect(shape: &egui::Shape, out: &mut Painted) {
        match shape {
            egui::Shape::Text(text) => {
                // A galley laid out without a colour takes the shape's.
                let colour = text
                    .galley
                    .job
                    .sections
                    .first()
                    .map(|s| s.format.color)
                    .filter(|c| *c != egui::Color32::PLACEHOLDER)
                    .unwrap_or(text.fallback_color);
                out.texts.push((
                    text.galley.text().to_string(),
                    egui::Rect::from_min_size(text.pos, text.galley.size()),
                    colour,
                ));
            }
            egui::Shape::Circle(circle) => out.dots.push(circle.fill),
            egui::Shape::Vec(all) => all.iter().for_each(|s| collect(s, out)),
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use std::io::{BufRead, BufReader, Write};
    use std::net::TcpListener;
    use std::sync::Mutex as StdMutex;
    use std::time::{Duration, Instant};

    use hs_core::git_hosts::HostKind;
    use hs_core::runtime::NoopWaker;
    use serde_json::{Value, json};

    use super::testing::Screen;
    use super::*;

    fn cred(kind: HostKind, base: &str) -> GitCredential {
        GitCredential {
            kind,
            base_url: base.into(),
            ..Default::default()
        }
    }

    fn check(state: CheckState) -> Check {
        Check {
            name: "gate".into(),
            state,
            detail: String::new(),
            url: String::new(),
        }
    }

    fn head() -> Head {
        Head {
            id: "a1b2c3d4e5f6".into(),
            short: "a1b2c3d".into(),
            subject: "Fix the parser".into(),
            pushed: true,
        }
    }

    /// A view of `ada/demo` on a Forgejo, with nothing read yet.
    fn placed() -> ForgeView {
        let mut view = ForgeView::default();
        let c = cred(HostKind::Forgejo, "https://git.example.org");
        view.place_from(Some(&c), "https://git.example.org/ada/demo.git");
        view
    }

    #[test]
    fn only_a_repository_on_its_credentials_forge_has_a_section() {
        let origin = "https://git.example.org/ada/demo.git";
        // No credential.
        let mut view = ForgeView::default();
        view.place_from(None, origin);
        assert!(view.section().is_none() && !view.has_place());
        // A credential of a kind with no Forge section.
        for kind in [HostKind::Generic, HostKind::Bitbucket, HostKind::Azure] {
            let mut view = ForgeView::default();
            view.place_from(Some(&cred(kind, "https://git.example.org")), origin);
            assert!(view.section().is_none(), "{kind:?}");
        }
        // An origin on another host, and no origin read yet.
        let forgejo = cred(HostKind::Forgejo, "https://git.example.org");
        for origin in ["https://github.com/ada/demo.git", "", r"D:\repos\demo"] {
            let mut view = ForgeView::default();
            view.place_from(Some(&forgejo), origin);
            assert!(view.section().is_none(), "{origin:?}");
            assert_eq!(view.due(100.0), Reads::default(), "nothing is asked");
        }
        // The one that has it, read as soon as it is shown.
        let mut view = ForgeView::default();
        view.place_from(Some(&forgejo), origin);
        let section = view.section().expect("a forge");
        assert_eq!(section.host, Host::Forgejo);
        assert_eq!(section.state, SectionState::Loading);
        assert_eq!(view.due(0.0), EVERYTHING);
    }

    /// Every read there is.
    const EVERYTHING: Reads = Reads {
        pulls: true,
        issues: true,
        checks: true,
    };

    /// The two lists read and empty, the checks not stale: nothing is due
    /// but what a test then makes so.
    fn quiet(view: &mut ForgeView) {
        view.pulls = List::read(Vec::new(), false);
        view.issues = List::read(Vec::new(), false);
        view.checks_stale = false;
    }

    #[test]
    fn the_place_is_worked_out_again_only_when_its_inputs_change() {
        let c = cred(HostKind::Forgejo, "https://git.example.org");
        let origin = "https://git.example.org/ada/demo.git";
        let mut view = ForgeView::default();
        view.place_from(Some(&c), origin);
        assert_eq!(view.host_name, "https://git.example.org");
        view.pulls = List::read(Vec::new(), false);
        // The same inputs: what was read stays.
        view.place_from(Some(&c), origin);
        assert!(view.pulls.open().is_some());
        // Another origin: another repository, nothing read of it yet.
        view.place_from(Some(&c), "https://git.example.org/ada/other.git");
        assert!(view.pulls.open().is_none() && view.pulls.wants());
        assert_eq!(
            view.place.as_ref().map(|p| p.path.as_str()),
            Some("ada/other")
        );
        // The credential changed kind: no forge any more.
        view.place_from(
            Some(&cred(HostKind::Generic, "https://git.example.org")),
            origin,
        );
        assert!(!view.has_place());
    }

    #[test]
    fn a_count_is_its_lists_length_and_says_when_there_are_more() {
        let pull = |number| PullRequest {
            number,
            title: "t".into(),
            author: "ada".into(),
            head: "topic".into(),
            head_is_fork: false,
            base: "main".into(),
            state: crate::forge::PrState::Open,
            updated: String::new(),
            url: String::new(),
        };
        let mut view = placed();
        view.pulls = List::read((1..=3).map(pull).collect(), false);
        view.issues = List::refused("not found (404)");
        let Some(Section {
            state: SectionState::Ready { pulls, issues, .. },
            ..
        }) = view.section()
        else {
            panic!("one list read is a section with rows");
        };
        assert_eq!(pulls.map(count_label).as_deref(), Some("3"));
        assert_eq!(issues, None, "a list refused on its own has no count");
        assert_eq!(count_label(Count { n: 50, more: true }), "50+");
        assert_eq!(count_label(Count { n: 0, more: false }), "0");
        // Both refused: the section's error state, with the refusal.
        view.pulls = List::refused("the server refused the credentials (401)");
        assert_eq!(
            view.section().map(|s| s.state),
            Some(SectionState::Failed(
                "the server refused the credentials (401)"
            ))
        );
    }

    #[test]
    fn the_poll_runs_while_a_check_is_unfinished_and_stops_when_all_have_ended() {
        let mut view = placed();
        quiet(&mut view);
        view.checks_read_at = 100.0;
        // One still running beside a failure: the dot is red, the poll goes on.
        view.set_checks((
            Some(head()),
            Ok(vec![check(CheckState::Failed), check(CheckState::Running)]),
        ));
        assert_eq!(view.combined, Some(CheckState::Failed));
        assert!(!view.due(100.0 + POLL_SECONDS - 0.1).checks, "not yet");
        assert!(view.due(100.0 + POLL_SECONDS).checks);
        let due = view.due(100.0 + POLL_SECONDS);
        assert!(!due.pulls && !due.issues, "only the checks");
        // A read on its way is not started twice.
        view.checks_loading = true;
        assert!(!view.due(100.0 + POLL_SECONDS).checks);
        view.checks_loading = false;
        view.set_checks((Some(head()), Ok(vec![check(CheckState::Pending)])));
        assert!(view.due(200.0).checks);
        // Every check has ended: nothing is due, however long it is left.
        for ended in [
            CheckState::Success,
            CheckState::Failed,
            CheckState::Cancelled,
            CheckState::Skipped,
        ] {
            view.set_checks((
                Some(head()),
                Ok(vec![check(ended), check(CheckState::Success)]),
            ));
            assert_eq!(view.due(1.0e6), Reads::default(), "{ended:?}");
        }
        // No checks at all, and a refusal, end it too.
        view.set_checks((Some(head()), Ok(Vec::new())));
        assert_eq!(view.due(1.0e6), Reads::default());
        view.set_checks((Some(head()), Ok(vec![check(CheckState::Running)])));
        view.set_checks((Some(head()), Err("the server answered 502".into())));
        assert_eq!(view.due(1.0e6), Reads::default());
    }

    #[test]
    fn after_a_push_a_head_with_no_checks_is_asked_again_for_a_while() {
        let mut view = placed();
        quiet(&mut view);
        view.pushed(1000.0);
        assert_eq!(
            view.due(1000.0),
            EVERYTHING,
            "a push reads everything again"
        );
        // The first answer after the push: the CI has registered nothing
        // yet. The read was asked for, so the watch began with it.
        quiet(&mut view);
        view.changed_at = 1000.0;
        view.checks_read_at = 1001.0;
        view.set_checks((Some(head()), Ok(Vec::new())));
        assert!(!view.due(1010.0).checks);
        assert!(view.due(1001.0 + POLL_SECONDS).checks);
        // Nothing came: the asking ends with the wait.
        view.checks_read_at = 1000.0 + EXPECT_SECONDS;
        assert!(!view.due(1000.0 + EXPECT_SECONDS + POLL_SECONDS).checks);
    }

    #[test]
    fn a_refresh_asked_during_a_read_runs_after_it() {
        let mut view = placed();
        view.checks_stale = false;
        // The first reads are on their way.
        assert!(view.pulls.begin().is_some() && view.issues.begin().is_some());
        view.checks_loading = true;
        view.refresh();
        assert_eq!(view.due(5.0), Reads::default(), "one read at a time");
        view.pulls.take_as(Vec::new());
        view.issues.take_as(Vec::new());
        view.checks_loading = false;
        assert_eq!(view.due(5.0), EVERYTHING);
    }

    #[test]
    fn a_state_has_one_tone_and_the_dot_and_the_word_share_its_colour() {
        assert_eq!(tone(Some(CheckState::Success)), Tone::Good);
        assert_eq!(tone(Some(CheckState::Failed)), Tone::Bad);
        assert_eq!(tone(Some(CheckState::Pending)), Tone::Waiting);
        assert_eq!(tone(Some(CheckState::Running)), Tone::Waiting);
        assert_eq!(tone(Some(CheckState::Cancelled)), Tone::Quiet);
        assert_eq!(tone(Some(CheckState::Skipped)), Tone::Quiet);
        assert_eq!(tone(Some(CheckState::Warning)), Tone::Warned);
        assert_eq!(tone(None), Tone::Quiet);
        let theme = Theme::dark();
        assert_eq!(tone_colour(&theme, Tone::Warned), theme.warning);
        assert_eq!(
            I18n::load("en").t(state_key(CheckState::Warning)),
            "Warning"
        );
        assert_eq!(tone_colour(&theme, Tone::Good), theme.success);
        assert_eq!(tone_colour(&theme, Tone::Bad), theme.error);
        assert_eq!(tone_colour(&theme, Tone::Waiting), theme.warning);
        assert_eq!(tone_colour(&theme, Tone::Quiet), theme.text_muted);
    }

    #[test]
    fn gitlab_calls_a_pull_request_a_merge_request_and_every_name_is_in_the_locale() {
        let i18n = I18n::load("en");
        assert_eq!(i18n.t(kinds(Host::GitLab)[0].label), "Merge Requests");
        assert_eq!(i18n.t(kinds(Host::GitHub)[0].label), "Pull Requests");
        assert_eq!(i18n.t(kinds(Host::Forgejo)[0].label), "Pull Requests");
        let mut keys: Vec<&str> = kinds(Host::GitLab).iter().map(|k| k.label).collect();
        keys.extend(
            [
                CheckState::Pending,
                CheckState::Running,
                CheckState::Success,
                CheckState::Failed,
                CheckState::Cancelled,
                CheckState::Skipped,
            ]
            .map(state_key),
        );
        keys.extend([
            "git-forge",
            "git-forge-refresh",
            "git-forge-refresh-tip",
            "git-forge-loading",
            "git-forge-open-settings",
            "git-forge-none",
            "git-forge-checks-none",
            "git-forge-pulls-sub",
            "git-forge-issues-sub",
            "git-forge-checks-sub",
            "git-forge-checks-unpushed",
            "git-forge-checks-loading",
            "git-forge-col-name",
            "git-forge-col-state",
            "git-forge-col-detail",
            "git-forge-open-log",
            "git-forge-open-log-tip",
            "git-forge-copy-link",
            "git-forge-link-copied",
        ]);
        for key in keys {
            assert_ne!(i18n.t(key), key, "{key} is missing from en.ftl");
        }
        assert_eq!(
            i18n.t_args("git-forge-checks-tip", &[("state", "Running")]),
            "The head commit's checks: Running"
        );
    }

    #[test]
    fn the_views_say_loading_then_what_was_read_or_the_refusal() {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let repo = Repo {
            branches: &[],
            rev: 0,
            remote: "origin",
            busy: false,
        };
        // No forge: the view says what one takes.
        let mut none = ForgeView::default();
        let text = screen.text(|ui| {
            none.pulls_ui(ui, &theme, &i18n, &repo);
        });
        assert!(text.contains("This repository has no forge"), "{text}");
        // Nothing answered yet.
        let mut view = placed();
        let text = screen.text(|ui| {
            view.issues_ui(ui, &theme, &i18n);
        });
        assert!(
            text.contains("Issues") && text.contains("Asking the forge"),
            "{text}"
        );
        // Read, and empty: the table's header and the sentence under it.
        view.issues = List::read(Vec::new(), false);
        let text = screen.text(|ui| {
            view.issues_ui(ui, &theme, &i18n);
        });
        assert!(text.contains("No issues to show."), "{text}");
        // Refused: the sentence and Open Settings, which the pane is told of.
        view.issues = List::refused("the server refused the credentials (401)");
        let text = screen.text(|ui| {
            view.issues_ui(ui, &theme, &i18n);
        });
        assert!(
            text.contains("The server refused the credentials (401)"),
            "{text}"
        );
        let mut pick = None;
        screen.click("Open Settings", |ui| {
            pick = view.issues_ui(ui, &theme, &i18n).or(pick.take());
        });
        assert_eq!(pick, Some(ViewPick::Settings));
        // Refresh asks the pane to read again.
        let mut pick = None;
        screen.click("Refresh", |ui| {
            pick = view.pulls_ui(ui, &theme, &i18n, &repo).or(pick.take());
        });
        assert_eq!(pick, Some(ViewPick::Refresh));
    }

    fn named(name: &str, state: CheckState, detail: &str, url: &str) -> Check {
        Check {
            name: name.into(),
            state,
            detail: detail.into(),
            url: url.into(),
        }
    }

    /// The Checks view's lines once the layout has settled.
    fn checks_lines(screen: &mut Screen, view: &mut ForgeView) -> Vec<String> {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        screen
            .text(|ui| {
                view.checks_ui(ui, &theme, &i18n);
            })
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn a_mixed_set_adds_up_to_its_worst_and_a_failure_wins_over_a_running_one() {
        let mut view = placed();
        let mut combined_of = |states: &[CheckState]| {
            view.set_checks((Some(head()), Ok(states.iter().map(|s| check(*s)).collect())));
            view.combined
        };
        use CheckState::*;
        assert_eq!(combined_of(&[Success, Running, Failed]), Some(Failed));
        assert_eq!(combined_of(&[Success, Running]), Some(Running));
        assert_eq!(combined_of(&[Success, Pending, Skipped]), Some(Pending));
        assert_eq!(combined_of(&[Running, Pending]), Some(Running));
        assert_eq!(combined_of(&[Success, Cancelled]), Some(Cancelled));
        assert_eq!(combined_of(&[Success, Skipped]), Some(Success));
        assert_eq!(combined_of(&[]), None);
        // A refusal adds up to nothing: the dot is the muted one.
        view.set_checks((Some(head()), Err("not found (404)".into())));
        assert_eq!(view.combined, None);
        assert_eq!(tone(view.combined), Tone::Quiet);
    }

    #[test]
    fn the_checks_view_names_the_head_and_lists_each_check_with_its_state_in_its_colour() {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let mut view = placed();
        // Nothing answered yet.
        let got = checks_lines(&mut screen, &mut view);
        assert!(got.iter().any(|l| l == "Reading the checks…"), "{got:?}");
        assert!(!got.iter().any(|l| l == "Name"), "no table yet: {got:?}");

        view.set_checks((
            Some(head()),
            Ok(vec![
                named(
                    "check / gate",
                    CheckState::Failed,
                    "exit 1",
                    "https://ci.example.org/9",
                ),
                named("check / lint", CheckState::Success, "", ""),
                named(
                    "deploy",
                    CheckState::Running,
                    "stage: deploy",
                    "https://ci.example.org/10",
                ),
            ]),
        ));
        let got = checks_lines(&mut screen, &mut view);
        // The head, by short hash and subject, and what the checks add up to.
        for want in ["Checks", "a1b2c3d", "Fix the parser"] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        // The table: its three titles and every check's three cells.
        for want in [
            "Name",
            "State",
            "Detail",
            "check / gate",
            "exit 1",
            "check / lint",
            "Success",
            "deploy",
            "Running",
            "stage: deploy",
        ] {
            assert!(got.iter().any(|l| l == want), "{want}: {got:?}");
        }
        assert_eq!(
            got.iter().filter(|l| *l == "Failed").count(),
            2,
            "the head's combined state and the failed check's cell: {got:?}"
        );
        // The state's word wears the colour its dot would.
        for (word, colour) in [
            ("Failed", theme.error),
            ("Success", theme.success),
            ("Running", theme.warning),
        ] {
            let got = screen.colour_of(word, |ui| {
                view.checks_ui(ui, &theme, &i18n);
            });
            assert_eq!(got, Some(colour), "{word}");
        }
        // The head's dot is the combined state's: red.
        let dots = screen.dots(|ui| {
            view.checks_ui(ui, &theme, &i18n);
        });
        assert_eq!(dots, vec![theme.error]);
    }

    #[test]
    fn a_commit_nothing_ran_for_says_so_under_the_tables_header() {
        let mut screen = Screen::new();
        let mut view = placed();
        view.set_checks((Some(head()), Ok(Vec::new())));
        let got = checks_lines(&mut screen, &mut view);
        assert!(got.iter().any(|l| l == "Name"), "the header stays: {got:?}");
        assert!(
            got.iter()
                .any(|l| l == "No checks have run for this commit."),
            "{got:?}"
        );
        assert!(
            screen
                .dots(|ui| {
                    view.checks_ui(ui, &Theme::dark(), &I18n::load("en"));
                })
                .is_empty()
        );
        // A head that was never pushed says why nothing ran.
        let local = Head {
            pushed: false,
            ..head()
        };
        view.set_checks((Some(local), Ok(Vec::new())));
        let got = checks_lines(&mut screen, &mut view);
        assert!(
            got.iter()
                .any(|l| l == "This commit has not been pushed, so nothing has run for it yet."),
            "{got:?}"
        );
        // No commit at all: no table.
        view.set_checks((None, Ok(Vec::new())));
        let got = checks_lines(&mut screen, &mut view);
        assert!(got.iter().any(|l| l == "No commits yet."), "{got:?}");
        assert!(!got.iter().any(|l| l == "Name"), "{got:?}");
        // A refusal: the head still named, the sentence, Open Settings.
        view.set_checks((Some(head()), Err("the server answered 502".into())));
        let got = checks_lines(&mut screen, &mut view);
        assert!(got.iter().any(|l| l == "a1b2c3d"), "{got:?}");
        assert!(
            got.iter().any(|l| l == "The server answered 502"),
            "{got:?}"
        );
        assert!(got.iter().any(|l| l.contains("Open Settings")), "{got:?}");
        assert!(!got.iter().any(|l| l == "Name"), "{got:?}");
    }

    #[test]
    fn a_checks_log_opens_in_the_browser_from_the_toolbar_and_from_its_rows_menu() {
        let i18n = I18n::load("en");
        let theme = Theme::dark();
        let mut screen = Screen::new();
        let mut view = placed();
        view.set_checks((
            Some(head()),
            Ok(vec![
                named(
                    "gate",
                    CheckState::Failed,
                    "exit 1",
                    "https://ci.example.org/9",
                ),
                named("lint", CheckState::Success, "no log", ""),
            ]),
        ));
        let mut pick = None;
        let frame = |view: &mut ForgeView, pick: &mut Option<ViewPick>, ui: &mut egui::Ui| {
            if let Some(asked) = view.checks_ui(ui, &theme, &i18n) {
                *pick = Some(asked);
            }
        };
        // Nothing selected: the toolbar's button is there and does nothing.
        screen.click("Open Log in Browser", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(pick, None);
        // A check selected: its log.
        screen.click("exit 1", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(view.table.state.selected, Some(0));
        screen.click("Open Log in Browser", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(
            pick.take(),
            Some(ViewPick::OpenUrl("https://ci.example.org/9".into()))
        );
        // The row's menu: Open Log in Browser and Copy Link, each with a glyph.
        screen.right_click("exit 1", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(pick, None, "opening the menu asks for nothing");
        let text = screen.text(|ui| frame(&mut view, &mut pick, ui));
        let items: Vec<&str> = text
            .lines()
            .filter(|l| l.ends_with("Open Log in Browser") || l.ends_with("Copy Link"))
            .collect();
        assert_eq!(
            items.len(),
            3,
            "the toolbar's and the menu's two: {items:?}"
        );
        for item in &items {
            let glyph = item.chars().next().unwrap();
            assert!(('\u{E000}'..='\u{F8FF}').contains(&glyph), "{item:?}");
        }
        screen.click("Copy Link", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(
            pick.take(),
            Some(ViewPick::CopyUrl("https://ci.example.org/9".into()))
        );
        let text = screen.text(|ui| frame(&mut view, &mut pick, ui));
        assert!(
            !text.contains("Copy Link"),
            "a choice closes the menu: {text}"
        );
        // The row the menu was of is the selected one: what the palette's
        // Open and Copy Link act on.
        assert_eq!(
            view.selected_link(View::Checks),
            Some("https://ci.example.org/9")
        );
        // A check with no log: the menu's items are there and do nothing,
        // and a click elsewhere puts it away.
        screen.right_click("no log", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(view.table.state.selected, Some(1));
        assert_eq!(view.selected_link(View::Checks), None);
        screen.click("Copy Link", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(pick, None);
        screen.click("Fix the parser", |ui| frame(&mut view, &mut pick, ui));
        let text = screen.text(|ui| frame(&mut view, &mut pick, ui));
        assert!(!text.contains("Copy Link"), "{text}");
        screen.click("Open Log in Browser", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(pick, None, "nothing to open for a check with no log");
        // A view of the repository itself has no row to act on, and what
        // a palette command asks is handed over once.
        assert_eq!(view.selected_link(View::Status), None);
        view.ask(ViewPick::CopyUrl("https://ci.example.org/9".into()));
        assert_eq!(
            view.take_asked(),
            Some(ViewPick::CopyUrl("https://ci.example.org/9".into()))
        );
        assert_eq!(view.take_asked(), None);
    }

    #[test]
    fn only_a_web_address_is_opened_as_a_log() {
        assert_eq!(
            web_url("https://ci.example.org/9"),
            Some("https://ci.example.org/9")
        );
        assert_eq!(
            web_url(" http://127.0.0.1:3000/a/b "),
            Some("http://127.0.0.1:3000/a/b")
        );
        for not in [
            "",
            "file:///etc/passwd",
            "javascript:alert(1)",
            "/ada/demo/actions/1",
            "ftp://x",
        ] {
            assert_eq!(web_url(not), None, "{not:?}");
        }
    }

    #[test]
    fn the_table_is_built_once_per_answer_and_the_selection_follows_its_check() {
        let i18n = I18n::load("en");
        let mut view = placed();
        let first = vec![
            named("gate", CheckState::Running, "", ""),
            named("lint", CheckState::Success, "", ""),
        ];
        view.set_checks((Some(head()), Ok(first.clone())));
        view.table.sync(view.checks_rev, &i18n, &first);
        assert_eq!(view.table.rows.len(), 2);
        assert_eq!(view.table.rows[0], vec!["gate", "Running", ""]);
        assert_eq!(view.table.tones, vec![Tone::Waiting, Tone::Good]);
        // The same answer: nothing is built again.
        view.table.rows.push(vec!["kept".into()]);
        view.table.sync(view.checks_rev, &i18n, &first);
        assert_eq!(view.table.rows.len(), 3);
        // The next answer, in another order: built again, and the selected
        // check is still the selected one.
        view.table.state.selected = Some(1);
        let next = vec![
            named("lint", CheckState::Success, "", ""),
            named("build", CheckState::Success, "", ""),
            named("gate", CheckState::Failed, "exit 1", ""),
        ];
        view.set_checks((Some(head()), Ok(next.clone())));
        view.table.sync(view.checks_rev, &i18n, &next);
        assert_eq!(view.table.rows.len(), 3);
        assert_eq!(view.table.state.selected, Some(0));
        assert_eq!(view.table.rows[2], vec!["gate", "Failed", "exit 1"]);
        // A check that is gone takes the selection with it.
        view.table.state.selected = Some(1);
        view.set_checks((Some(head()), Ok(first.clone())));
        view.table.sync(view.checks_rev, &i18n, &first);
        assert_eq!(view.table.state.selected, None);
    }

    /// A mock forge: answers each request with the first route whose text
    /// the target contains, and counts what it was asked.
    struct Mock {
        base: String,
        seen: Arc<StdMutex<Vec<String>>>,
        /// Each request's Authorization header, in the order of `seen`.
        auths: Arc<StdMutex<Vec<String>>>,
    }

    impl Mock {
        fn serve(routes: Vec<(&'static str, u16, Value)>) -> Mock {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let seen = Arc::new(StdMutex::new(Vec::new()));
            let log = seen.clone();
            let auths = Arc::new(StdMutex::new(Vec::new()));
            let auth_log = auths.clone();
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let Ok(mut stream) = stream else { continue };
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap_or(0) == 0 {
                        continue;
                    }
                    let target = line
                        .split_whitespace()
                        .nth(1)
                        .unwrap_or_default()
                        .to_string();
                    let mut auth = String::new();
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0
                            || header.trim().is_empty()
                        {
                            break;
                        }
                        if let Some((name, value)) = header.split_once(':')
                            && name.eq_ignore_ascii_case("authorization")
                        {
                            auth = value.trim().to_string();
                        }
                    }
                    auth_log.lock().unwrap().push(auth);
                    let (status, answer) = routes
                        .iter()
                        .find(|(part, ..)| target.contains(part))
                        .map(|(_, status, answer)| (*status, answer.to_string()))
                        .unwrap_or((404, json!({"message": "Not Found"}).to_string()));
                    log.lock().unwrap().push(target);
                    let _ = write!(
                        stream,
                        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{answer}",
                        answer.len()
                    );
                }
            });
            Mock { base, seen, auths }
        }

        fn asked(&self, part: &str) -> usize {
            self.seen
                .lock()
                .unwrap()
                .iter()
                .filter(|t| t.contains(part))
                .count()
        }
    }

    fn git(root: &Path, args: &[&str]) {
        hs_git::git_with_env(root, args, &[]).unwrap_or_else(|e| panic!("git {args:?}: {e}"));
    }

    /// A repository with one commit; with `pushed`, a remote-tracking
    /// branch holds it.
    fn repo(pushed: bool) -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        git(root, &["init", "-b", "main"]);
        git(root, &["config", "user.name", "Ada"]);
        git(root, &["config", "user.email", "ada@example.org"]);
        git(root, &["config", "commit.gpgsign", "false"]);
        std::fs::write(root.join("a.txt"), "a").unwrap();
        git(root, &["add", "a.txt"]);
        git(root, &["commit", "-m", "Add the parser"]);
        if pushed {
            git(root, &["update-ref", "refs/remotes/origin/main", "HEAD"]);
        }
        dir
    }

    /// What the pane sees of the repository, HEAD's short id as its
    /// status has it.
    fn on<'a>(
        root: &'a Path,
        cred: &'a GitCredential,
        origin: &'a str,
        head: Option<&'a str>,
    ) -> Seen<'a> {
        Seen {
            root: Some(root),
            cred: Some(cred),
            origin,
            head,
        }
    }

    /// Run frames of the tab in front until no read is on its way.
    fn settle(
        view: &mut ForgeView,
        runtime: &AppRuntime,
        now: f64,
        root: &Path,
        cred: &GitCredential,
        origin: &str,
    ) {
        let token = |_: &GitCredential| Ok(String::from("tok"));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            view.tick(runtime, now, &on(root, cred, origin, None), &token);
            if !view.busy() {
                return;
            }
            assert!(Instant::now() < deadline, "the forge did not answer");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn the_head_is_read_and_whether_it_was_pushed() {
        let local = repo(false);
        let head = head_of(local.path()).unwrap().expect("a commit");
        assert_eq!(head.subject, "Add the parser");
        assert!(head.id.len() >= 40 && head.id.starts_with(&head.short));
        assert!(!head.pushed);
        let pushed = repo(true);
        assert!(head_of(pushed.path()).unwrap().expect("a commit").pushed);
        // Before the first commit there is no head.
        let empty = tempfile::tempdir().unwrap();
        git(empty.path(), &["init", "-b", "main"]);
        assert_eq!(head_of(empty.path()).unwrap(), None);
    }

    #[test]
    fn the_counts_come_from_the_lists_and_the_checks_are_polled_only_by_a_frame() {
        let pull = |n: u64| {
            json!({
                "number": n, "title": "A change", "state": "open", "merged": false,
                "user": {"login": "ada"},
                "head": {"ref": "topic", "repo": {"full_name": "ada/demo"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/demo"}}
            })
        };
        let issue = |n: u64| json!({"number": n, "title": "It crashes", "state": "open"});
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([pull(1), pull(2), pull(3)])),
            ("/issues?", 200, json!([issue(4), issue(5)])),
            (
                "/status",
                200,
                json!({"state": "pending", "statuses": [
                    {"context": "check / gate", "status": "pending"},
                    {"context": "check / lint", "status": "success"}
                ]}),
            ),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();

        // First shown: everything is read, once.
        settle(&mut view, &runtime, 10.0, repo.path(), &cred, &origin);
        let section = view.section().expect("a forge");
        assert_eq!(
            section.state,
            SectionState::Ready {
                pulls: Some(Count { n: 3, more: false }),
                issues: Some(Count { n: 2, more: false }),
                checks: Dot::Read(Some(CheckState::Pending)),
            }
        );
        assert_eq!(
            view.head.as_ref().map(|h| h.subject.as_str()),
            Some("Add the parser")
        );
        assert_eq!((mock.asked("/pulls?"), mock.asked("/issues?")), (1, 1));
        assert_eq!(mock.asked("/status"), 1);

        // A frame before the poll is due asks nothing.
        settle(
            &mut view,
            &runtime,
            10.0 + POLL_SECONDS - 1.0,
            repo.path(),
            &cred,
            &origin,
        );
        assert_eq!(mock.asked("/status"), 1);
        // A frame with the poll due: the checks alone are read again.
        settle(
            &mut view,
            &runtime,
            10.0 + POLL_SECONDS,
            repo.path(),
            &cred,
            &origin,
        );
        assert_eq!(mock.asked("/status"), 2);
        assert_eq!((mock.asked("/pulls?"), mock.asked("/issues?")), (1, 1));

        // Refresh reads everything again.
        view.refresh();
        settle(&mut view, &runtime, 30.0, repo.path(), &cred, &origin);
        assert_eq!((mock.asked("/pulls?"), mock.asked("/status")), (2, 3));
    }

    /// Run frames of the tab in front until `done`.
    fn frames_until(
        view: &mut ForgeView,
        runtime: &AppRuntime,
        root: &Path,
        cred: &GitCredential,
        origin: &str,
        done: impl Fn(&ForgeView) -> bool,
    ) {
        let token = |_: &GitCredential| Ok(String::from("tok"));
        let deadline = Instant::now() + Duration::from_secs(30);
        loop {
            view.tick(runtime, 1.0, &on(root, cred, origin, None), &token);
            if done(view) {
                return;
            }
            assert!(Instant::now() < deadline, "the forge did not answer");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn new_pull() -> NewPull {
        NewPull {
            title: "Add the parser".into(),
            body: "Why and how.".into(),
            head: "topic".into(),
            base: "main".into(),
            draft: false,
        }
    }

    #[test]
    fn a_pull_request_is_created_once_and_the_list_is_read_again() {
        let made = json!({
            "number": 9, "title": "Add the parser", "state": "open", "merged": false,
            "user": {"login": "ada"},
            "head": {"ref": "topic", "repo": {"full_name": "ada/demo"}},
            "base": {"ref": "main", "repo": {"full_name": "ada/demo"}}
        });
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([])),
            ("/pulls", 201, made),
            ("/issues?", 200, json!([])),
            ("/commits/", 200, json!({"statuses": []})),
            ("/repos/ada/demo", 200, json!({"default_branch": "main"})),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
        assert_eq!(mock.asked("/pulls?"), 1);
        assert_eq!(
            view.default_branch, None,
            "not asked for until it is wanted"
        );

        // The panel opens: the default branch is asked for, once.
        view.pulls_view.draft.open = true;
        frames_until(&mut view, &runtime, repo.path(), &cred, &origin, |v| {
            v.default_branch.is_some()
        });
        assert_eq!(view.default_branch.as_deref(), Some("main"));
        settle(&mut view, &runtime, 2.0, repo.path(), &cred, &origin);
        let before = mock.seen.lock().unwrap().len();

        // Create: one request, a second click while it is on its way is
        // not a second pull request.
        view.create(Create::Pull(new_pull()));
        view.create(Create::Pull(new_pull()));
        frames_until(&mut view, &runtime, repo.path(), &cred, &origin, |v| {
            !v.creating && !v.busy()
        });
        let seen = mock.seen.lock().unwrap()[before..].to_vec();
        let posts = seen.iter().filter(|t| t.ends_with("/pulls")).count();
        assert_eq!(posts, 1, "{seen:?}");
        // The answer: the number for the toast, the panel done with, and
        // the list read again.
        assert_eq!(view.take_notice(), Some(Notice::Pull(9)));
        assert_eq!(view.take_notice(), None, "said once");
        assert!(!view.pulls_view.draft.open);
        assert_eq!(mock.asked("/pulls?"), 2);
        let i18n = I18n::load("en");
        assert_eq!(
            Notice::Pull(9).text(&i18n, Some(Host::Forgejo)),
            ("Pull request #9 created.".to_string(), false)
        );
        assert_eq!(
            Notice::Pull(9).text(&i18n, Some(Host::GitLab)),
            ("Merge request !9 created.".to_string(), false)
        );
    }

    #[test]
    fn an_issue_is_created_with_the_repositorys_labels_and_the_list_is_read_again() {
        let made = json!({"number": 6, "title": "It crashes", "state": "open"});
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([])),
            ("/issues?", 200, json!([])),
            ("/issues", 201, made),
            (
                "/labels",
                200,
                json!([{"id": 4, "name": "bug"}, {"id": 9, "name": "ui"}]),
            ),
            ("/commits/", 200, json!({"statuses": []})),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
        assert_eq!(
            mock.asked("/labels"),
            0,
            "not asked for until they are wanted"
        );

        // The panel opens: the labels are asked for, once.
        view.open_create_issue();
        frames_until(&mut view, &runtime, repo.path(), &cred, &origin, |v| {
            !v.labels.is_empty()
        });
        assert_eq!(view.label_names, vec!["bug", "ui"]);
        settle(&mut view, &runtime, 2.0, repo.path(), &cred, &origin);
        assert_eq!(mock.asked("/labels"), 1);

        view.create(Create::Issue {
            title: "It crashes".into(),
            body: "Steps.".into(),
            labels: view.labels.clone(),
        });
        frames_until(&mut view, &runtime, repo.path(), &cred, &origin, |v| {
            !v.creating && !v.busy()
        });
        assert_eq!(view.take_notice(), Some(Notice::Issue(6)));
        assert!(!view.issues_view.draft.open, "the panel is done with");
        assert_eq!(mock.asked("/issues?"), 2, "the list is read again");
        assert_eq!(mock.asked("/pulls?"), 1, "and only that list");
        let i18n = I18n::load("en");
        assert_eq!(
            Notice::Issue(6).text(&i18n, Some(Host::Forgejo)),
            ("Issue #6 created.".to_string(), false)
        );
        // An issue is onto no branch: only a protected remote asks first.
        let create = Create::Issue {
            title: "x".into(),
            body: String::new(),
            labels: Vec::new(),
        };
        let patterns = vec!["prod".to_string()];
        assert_eq!(guarded_target(&patterns, &origin, &create), None);
        let prod = "https://git.example.org/team/prod-api.git";
        assert_eq!(guarded_target(&patterns, prod, &create), Some(prod));
    }

    #[test]
    fn an_issue_list_holds_no_pull_request_on_any_host() {
        let issue = json!({
            "number": 21, "title": "It crashes", "state": "open",
            "user": {"login": "ada"}, "author": {"username": "ada"}, "iid": 21
        });
        let pull_as_issue = json!({
            "number": 12, "title": "Add the parser", "state": "open", "pull_request": {}
        });
        // GitHub lists pull requests among its issues: they are dropped.
        // Forgejo is asked for issues only; GitLab's issues are a list of
        // their own.
        for (kind, origin_path, asked) in [
            (
                HostKind::GitHub,
                "ada/demo",
                "/repos/ada/demo/issues?state=open",
            ),
            (
                HostKind::Forgejo,
                "ada/demo",
                "/issues?state=open&type=issues",
            ),
            (
                HostKind::GitLab,
                "group/sub/demo",
                "/projects/group%2Fsub%2Fdemo/issues?",
            ),
        ] {
            let mock = Mock::serve(vec![
                (
                    "/issues?",
                    200,
                    json!([issue.clone(), pull_as_issue.clone()]),
                ),
                ("/pulls?", 200, json!([])),
                ("/merge_requests?", 200, json!([])),
                ("/commits/", 200, json!({"statuses": [], "check_runs": []})),
                ("/pipelines", 200, json!([])),
            ]);
            let cred = cred(kind, &mock.base);
            let origin = format!("{}/{origin_path}.git", mock.base);
            let repo = repo(true);
            let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
            let mut view = ForgeView::default();
            settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
            assert_eq!(
                mock.asked(asked),
                1,
                "{kind:?}: {:?}",
                mock.seen.lock().unwrap()
            );
            if kind == HostKind::GitHub {
                assert_eq!(
                    view.issues.open(),
                    Some(&Ok(Count { n: 1, more: false })),
                    "the pull request is not counted"
                );
            }
            let i18n = I18n::load("en");
            let mut screen = Screen::new();
            let text = screen.text(|ui| {
                view.issues_ui(ui, &Theme::dark(), &i18n);
            });
            assert!(text.contains("It crashes"), "{kind:?}: {text}");
            if kind == HostKind::GitHub {
                assert!(!text.contains("Add the parser"), "{text}");
            }
        }
    }

    #[test]
    fn a_create_onto_a_protected_pattern_asks_first() {
        let patterns = vec!["prod".to_string(), " Release ".to_string(), String::new()];
        let onto = |base: &str| {
            Create::Pull(NewPull {
                base: base.into(),
                ..new_pull()
            })
        };
        let url = "https://git.example.org/ada/demo.git";
        assert_eq!(guarded_target(&patterns, url, &onto("main")), None);
        assert_eq!(guarded_target(&[], url, &onto("production")), None);
        // The base branch matches: the question names it.
        let create = onto("release/1.0");
        assert_eq!(guarded_target(&patterns, url, &create), Some("release/1.0"));
        // The remote matches: every create onto it asks, and names it.
        let prod = "git@git.example.org:team/prod-api.git";
        let create = onto("main");
        assert_eq!(guarded_target(&patterns, prod, &create), Some(prod));
        let i18n = I18n::load("en");
        assert_eq!(
            i18n.t_args("git-forge-confirm-create", &[("target", "release/1.0")]),
            "\"release/1.0\" matches a protected pattern. Create it anyway?"
        );
    }

    #[test]
    fn a_refused_create_keeps_what_was_written_and_says_why() {
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([])),
            (
                "/pulls",
                422,
                json!({"message": "pull request already exists"}),
            ),
            ("/issues?", 200, json!([])),
            ("/commits/", 200, json!({"statuses": []})),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
        view.pulls_view.draft.open = true;
        view.default_asked = true;
        view.create(Create::Pull(new_pull()));
        frames_until(&mut view, &runtime, repo.path(), &cred, &origin, |v| {
            !v.creating
        });
        let Some(Notice::Failed(why)) = view.take_notice() else {
            panic!("refused");
        };
        assert!(why.contains("pull request already exists"), "{why}");
        assert!(!why.contains("tok"), "{why}");
        let i18n = I18n::load("en");
        let (text, refused) = Notice::Failed(why).text(&i18n, Some(Host::Forgejo));
        assert!(
            refused && text.starts_with("The server answered 422"),
            "{text}"
        );
        assert!(view.pulls_view.draft.open, "the panel stays, to try again");
        assert_eq!(
            mock.asked("/pulls?"),
            1,
            "nothing was made: nothing is read"
        );

        // A locked vault refuses the create without a request.
        let before = mock.seen.lock().unwrap().len();
        view.create(Create::Pull(new_pull()));
        let locked = |_: &GitCredential| Err(String::from("Unlock the vault first."));
        view.tick(
            &runtime,
            3.0,
            &on(repo.path(), &cred, &origin, None),
            &locked,
        );
        assert_eq!(
            view.take_notice(),
            Some(Notice::Failed("Unlock the vault first.".into()))
        );
        assert!(!view.creating);
        assert_eq!(mock.seen.lock().unwrap().len(), before);
    }

    #[test]
    fn another_state_and_the_next_page_are_read_when_the_view_asks() {
        let pull = |n: u64| {
            json!({
                "number": n, "title": "A change", "state": "open", "merged": false,
                "user": {"login": "ada"},
                "head": {"ref": "topic", "repo": {"full_name": "ada/demo"}},
                "base": {"ref": "main", "repo": {"full_name": "ada/demo"}}
            })
        };
        let page: Vec<Value> = (1..=crate::forge::PAGE as u64).map(pull).collect();
        let mock = Mock::serve(vec![
            ("state=closed", 200, json!([pull(900)])),
            ("page=2", 200, json!([pull(51), pull(52)])),
            ("/pulls?", 200, Value::Array(page)),
            ("/issues?", 200, json!([])),
            ("/commits/", 200, json!({"statuses": []})),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
        // A full page: there may be more, and the tree says so.
        assert_eq!(
            view.pulls.open(),
            Some(&Ok(Count {
                n: crate::forge::PAGE,
                more: true
            }))
        );
        assert_eq!(mock.asked("page=2"), 0);
        // Load More: the next page, once.
        view.pulls.load_more();
        settle(&mut view, &runtime, 2.0, repo.path(), &cred, &origin);
        assert_eq!(mock.asked("page=2"), 1);
        assert_eq!(
            view.pulls.open(),
            Some(&Ok(Count {
                n: crate::forge::PAGE + 2,
                more: false
            }))
        );
        // Closed: its rows are read, and the open ones again for the
        // tree's count - which stays the open rows'.
        view.pulls.set_state(crate::forge::ListState::Closed);
        settle(&mut view, &runtime, 3.0, repo.path(), &cred, &origin);
        assert_eq!(mock.asked("state=closed"), 1);
        assert_eq!(
            mock.asked("/pulls?state=open"),
            3,
            "the first page, page 2, the count"
        );
        assert_eq!(
            view.pulls.open(),
            Some(&Ok(Count {
                n: crate::forge::PAGE,
                more: true
            }))
        );
    }

    #[test]
    fn a_head_that_was_never_pushed_is_not_asked_about() {
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([])),
            ("/issues?", 200, json!([])),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(false);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
        assert_eq!(mock.asked("/commits/"), 0);
        assert!(view.no_checks() && view.combined.is_none());
        assert_eq!(view.head.as_ref().map(|h| h.pushed), Some(false));
        assert_eq!(view.due(1.0e6), Reads::default());
    }

    #[test]
    fn a_refusal_and_a_locked_vault_are_the_sections_error_state() {
        let mock = Mock::serve(vec![
            ("/pulls?", 401, json!({"message": "Bad credentials"})),
            ("/issues?", 401, json!({"message": "Bad credentials"})),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        settle(&mut view, &runtime, 1.0, repo.path(), &cred, &origin);
        let Some(SectionState::Failed(e)) = view.section().map(|s| s.state) else {
            panic!("a refusal is the error state");
        };
        assert!(e.contains("refused the credentials (401)"), "{e}");
        assert!(!e.contains("tok"), "the token is in no sentence: {e}");
        // A refusal is not asked again until Refresh.
        assert_eq!(view.due(1.0e6), Reads::default());

        // The vault is locked: nothing is sent, and the section says so.
        let before = mock.seen.lock().unwrap().len();
        let mut view = ForgeView::default();
        let locked = |_: &GitCredential| Err(String::from("Unlock the vault first."));
        view.tick(
            &runtime,
            1.0,
            &on(repo.path(), &cred, &origin, None),
            &locked,
        );
        assert!(!view.busy());
        assert_eq!(
            view.section().map(|s| s.state),
            Some(SectionState::Failed("Unlock the vault first."))
        );
        assert_eq!(mock.seen.lock().unwrap().len(), before);
        // Still locked: frame after frame asks nothing and stays refused.
        view.tick(
            &runtime,
            2.0,
            &on(repo.path(), &cred, &origin, None),
            &locked,
        );
        assert_eq!(view.due(2.0), Reads::default());
        assert_eq!(mock.seen.lock().unwrap().len(), before);
        // Unlocked: what the lock refused is read, the next time the tab
        // is in front.
        view.vault_unlocked();
        assert_eq!(view.due(3.0), EVERYTHING);
        // An unlock is nothing to a view the lock refused nothing of.
        let mut read = placed();
        quiet(&mut read);
        read.vault_unlocked();
        assert_eq!(read.due(3.0), Reads::default());
    }

    #[test]
    fn the_poll_slows_down_and_ends_when_the_checks_stop_changing() {
        // Every 15 seconds for ten minutes after the last change, every
        // minute after that, and not at all after an hour.
        assert_eq!(poll_every(0.0), Some(POLL_SECONDS));
        assert_eq!(poll_every(FAST_FOR_SECONDS - 1.0), Some(POLL_SECONDS));
        assert_eq!(poll_every(FAST_FOR_SECONDS), Some(SLOW_POLL_SECONDS));
        assert_eq!(poll_every(WATCH_SECONDS - 1.0), Some(SLOW_POLL_SECONDS));
        assert_eq!(poll_every(WATCH_SECONDS), None);

        // A check that never ends: a manual job nobody starts.
        let stuck = || (Some(head()), Ok(vec![check(CheckState::Pending)]));
        let mut view = placed();
        quiet(&mut view);
        view.answered(stuck(), 100.0);
        assert_eq!(view.changed_at, 100.0, "the first answer is a change");
        assert!(!view.due(100.0 + POLL_SECONDS - 1.0).checks);
        assert!(view.due(100.0 + POLL_SECONDS).checks);
        // The same answer again and again: the watch began at 100.
        let mut now = 100.0;
        let mut polls = 0;
        while now < 100.0 + 2.0 * WATCH_SECONDS {
            now += 1.0;
            if view.due(now).checks {
                view.answered(stuck(), now);
                polls += 1;
            }
        }
        assert_eq!(view.changed_at, 100.0);
        // Ten minutes at 15 s (115 .. 685), fifty more at 60 s
        // (745 .. 3685), then nothing.
        assert_eq!(polls, 39 + 50, "the poll ends");
        assert_eq!(view.due(1.0e6), Reads::default());
        // The checks change: fast again from then.
        view.answered((Some(head()), Ok(vec![check(CheckState::Running)])), 9000.0);
        assert_eq!(view.changed_at, 9000.0);
        assert!(view.due(9000.0 + POLL_SECONDS).checks);
        // And a read that was asked for - Refresh, a push, a new head -
        // begins the watch again even when the answer is the same.
        let mut view = placed();
        quiet(&mut view);
        view.answered(stuck(), 0.0);
        assert!(!view.due(WATCH_SECONDS + 1.0).checks, "the watch had ended");
        view.refresh();
        assert!(view.due(WATCH_SECONDS + 1.0).checks);
    }

    #[test]
    fn a_new_head_without_a_push_has_its_own_checks_read_and_not_the_old_dot() {
        let mut view = placed();
        quiet(&mut view);
        // The pane's status says where HEAD is; the checks read are its.
        view.see_head(Some("a1b2c3d"));
        view.answered((Some(head()), Ok(vec![check(CheckState::Failed)])), 10.0);
        assert_eq!(view.due(1000.0), Reads::default(), "ended: nothing is due");
        fn dot(view: &ForgeView) -> Dot<'_> {
            match view.section().map(|s| s.state) {
                Some(SectionState::Ready { checks, .. }) => checks,
                other => panic!("{other:?}"),
            }
        }
        assert_eq!(dot(&view), Dot::Read(Some(CheckState::Failed)));
        // The same head seen again, frame after frame: nothing.
        view.see_head(Some("a1b2c3d"));
        assert_eq!(view.due(1000.0), Reads::default());
        // A checkout of another branch: the red dot is not that
        // commit's, and its checks are read.
        view.see_head(Some("0f0f0f0"));
        assert_eq!(dot(&view), Dot::Unread, "the old dot is gone at once");
        assert!(view.head.is_none() && view.checks.is_none());
        let due = view.due(1000.0);
        assert!(due.checks && !due.pulls && !due.issues, "{due:?}");
        // Seen once: the same new head on the next frames asks nothing more.
        view.checks_stale = false;
        view.see_head(Some("0f0f0f0"));
        assert!(!view.due(1000.0).checks);
        // The status catching up with a head the forge read first is no
        // change of head.
        view.answered((Some(head()), Ok(Vec::new())), 20.0);
        view.see_head(Some("a1b2c3d"));
        assert_eq!(dot(&view), Dot::Read(None));
        assert!(!view.due(1000.0).checks);
    }

    #[test]
    fn a_checkout_is_seen_by_the_frame_after_it_and_the_new_head_is_asked_about() {
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([])),
            ("/issues?", 200, json!([])),
            (
                "/status",
                200,
                json!({"statuses": [{"context": "gate", "status": "failure"}]}),
            ),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        let token = |_: &GitCredential| Ok(String::from("tok"));
        let frames = |view: &mut ForgeView, now: f64, head: &str| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                let seen = on(repo.path(), &cred, &origin, Some(head));
                view.tick(&runtime, now, &seen, &token);
                if !view.busy() {
                    return;
                }
                assert!(Instant::now() < deadline, "the forge did not answer");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        let read = view_head_of(&repo);
        frames(&mut view, 1.0, &read);
        assert_eq!(mock.asked("/status"), 1);
        assert_eq!(view.combined, Some(CheckState::Failed));
        // The same head, long after: the checks have ended, nothing is asked.
        frames(&mut view, 500.0, &read);
        assert_eq!(mock.asked("/status"), 1);
        // The pane's status reports another head - no push was made.
        frames(&mut view, 501.0, "0f0f0f0");
        assert_eq!(mock.asked("/status"), 2, "the new head's checks are read");
        assert_eq!((mock.asked("/pulls?"), mock.asked("/issues?")), (1, 1));
        // And once: the frames after it ask nothing.
        frames(&mut view, 502.0, "0f0f0f0");
        frames(&mut view, 503.0, "0f0f0f0");
        assert_eq!(mock.asked("/status"), 2);
    }

    /// HEAD's short id, as `git status` gives the pane.
    fn view_head_of(repo: &tempfile::TempDir) -> String {
        let out = hs_git::git_with_env(repo.path(), &["rev-parse", "HEAD"], &[]).unwrap();
        String::from_utf8_lossy(&out)
            .trim()
            .chars()
            .take(7)
            .collect()
    }

    #[test]
    fn the_client_is_built_once_for_the_reads_and_again_on_refresh() {
        let mock = Mock::serve(vec![
            ("/pulls?", 200, json!([])),
            ("/issues?", 200, json!([])),
            (
                "/status",
                200,
                json!({"statuses": [{"context": "gate", "status": "pending"}]}),
            ),
        ]);
        let cred = cred(HostKind::Forgejo, &mock.base);
        let origin = format!("{}/ada/demo.git", mock.base);
        let repo = repo(true);
        let runtime = AppRuntime::new(Arc::new(NoopWaker)).unwrap();
        let mut view = ForgeView::default();
        // The vault hands out a new token each time it is asked, so the
        // header says which client a request was made with.
        let asked = std::cell::Cell::new(0);
        let token = |_: &GitCredential| {
            asked.set(asked.get() + 1);
            Ok(format!("tok-{}", asked.get()))
        };
        let frames = |view: &mut ForgeView, now: f64| {
            let deadline = Instant::now() + Duration::from_secs(30);
            loop {
                view.tick(
                    &runtime,
                    now,
                    &on(repo.path(), &cred, &origin, None),
                    &token,
                );
                if !view.busy() {
                    return;
                }
                assert!(Instant::now() < deadline, "the forge did not answer");
                std::thread::sleep(Duration::from_millis(10));
            }
        };
        frames(&mut view, 1.0);
        assert!(view.client.get().is_some(), "kept after the first read");
        // Two polls: the same client, whatever the vault says now.
        frames(&mut view, 1.0 + POLL_SECONDS);
        frames(&mut view, 1.0 + 2.0 * POLL_SECONDS);
        assert_eq!(mock.asked("/status"), 3);
        let auths = mock.auths.lock().unwrap().clone();
        assert_eq!(auths.len(), 5);
        assert!(
            auths.iter().all(|a| a == "token tok-1"),
            "one client for every read: {auths:?}"
        );
        assert!(asked.get() >= 3, "the vault is still asked: a lock is seen");
        // Refresh: a new client, with the token as it is now.
        view.refresh();
        frames(&mut view, 100.0);
        let auths = mock.auths.lock().unwrap().clone();
        let last = auths.last().unwrap();
        assert_ne!(last, "token tok-1", "{auths:?}");
        assert!(auths[5..].iter().all(|a| a == last), "{auths:?}");
    }
}
