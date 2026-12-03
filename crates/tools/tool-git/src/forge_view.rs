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
use std::sync::Arc;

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
    Check, CheckState, Forge, Host, Issue, ListState, Place, PullRequest, combined, place_of,
};
use crate::tree::View;

type Slot<T> = Arc<Mutex<Option<T>>>;

/// How often the head's checks are read again while one of them is
/// pending or running.
pub const POLL_SECONDS: f64 = 15.0;

/// How long after a push a head with no checks is still asked about: a
/// CI needs a moment to register its first check for a new commit.
const EXPECT_SECONDS: f64 = 120.0;

/// The radius of the dot a combined check state is drawn as.
pub const DOT_RADIUS: f32 = 4.0;

/// The command that opens Settings → Git on its credentials.
pub const SETTINGS_COMMAND: &str = "settings:git:credentials";

/// One page of a list, and whether the server has more.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Listed<T> {
    pub rows: Vec<T>,
    pub more: bool,
}

/// How many rows a list has open: the first page's, and whether that was
/// all of them.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Count {
    pub n: usize,
    pub more: bool,
}

impl Count {
    fn of<T>(list: &Listed<T>) -> Count {
        Count {
            n: list.rows.len(),
            more: list.more,
        }
    }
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

/// The open pull requests and the open issues, each read or refused.
type Lists = (
    Result<Listed<PullRequest>, String>,
    Result<Listed<Issue>, String>,
);

/// The head commit and its checks.
type HeadChecks = (Option<Head>, Result<Vec<Check>, String>);

/// What a frame decided to read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Reads {
    pub lists: bool,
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
    /// No checks, or none that passed or failed: muted.
    Quiet,
}

pub fn tone(state: Option<CheckState>) -> Tone {
    match state {
        Some(CheckState::Success) => Tone::Good,
        Some(CheckState::Failed) => Tone::Bad,
        Some(CheckState::Pending | CheckState::Running) => Tone::Waiting,
        Some(CheckState::Cancelled | CheckState::Skipped) | None => Tone::Quiet,
    }
}

/// The colour of a [`Tone`]: the tree's dot and the Checks view's State
/// column share it.
pub fn tone_colour(theme: &Theme, tone: Tone) -> egui::Color32 {
    match tone {
        Tone::Good => theme.success,
        Tone::Bad => theme.error,
        Tone::Waiting => theme.warning,
        Tone::Quiet => theme.text_muted,
    }
}

/// The locale key of a check state's word.
pub fn state_key(state: CheckState) -> &'static str {
    match state {
        CheckState::Pending => "git-forge-state-pending",
        CheckState::Running => "git-forge-state-running",
        CheckState::Success => "git-forge-state-success",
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
    /// A list that was refused on its own has no count; `checks` is the
    /// head's combined state.
    Ready {
        pulls: Option<Count>,
        issues: Option<Count>,
        checks: Option<CheckState>,
    },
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
    /// A row's right-click menu: the row and where it was opened.
    menu: Option<(usize, egui::Pos2)>,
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
        self.menu = None;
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
        let resp = DataTable {
            theme,
            columns: &self.columns,
            rows: &self.rows,
            row_height: hs_ui::table::ROW_HEIGHT,
            show_filter: false,
            copy_row_label: "",
            // The view has a menu of its own, below.
            built_in_menu: false,
            row_icons: None,
            empty_hint: empty.as_deref(),
        }
        .show_coloured(ui, &mut self.state, &|row, column| {
            let tone = (column == STATE_COLUMN).then(|| tones.get(row)).flatten()?;
            Some(tone_colour(theme, *tone))
        });
        let link = |row: usize| checks.get(row).and_then(|c| web_url(&c.url));
        let mut pick = None;
        if let Some(row) = resp.double_clicked
            && let Some(url) = link(row)
        {
            pick = Some(ViewPick::OpenUrl(url.to_string()));
        }
        if let Some(row) = resp.secondary {
            self.state.selected = Some(row);
            self.menu = ui.input(|i| i.pointer.interact_pos()).map(|at| (row, at));
        }
        if let Some((row, at)) = self.menu {
            let (asked, close) = row_menu(ui, i18n, at, link(row));
            if close {
                self.menu = None;
            }
            pick = asked.or(pick);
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
    /// The open pull requests and issues, first page; `None` until the
    /// first answer.
    pulls: Option<Result<Listed<PullRequest>, String>>,
    issues: Option<Result<Listed<Issue>, String>>,
    lists_stale: bool,
    lists_loading: bool,
    lists_slot: Slot<Lists>,
    /// The commit the checks are of.
    head: Option<Head>,
    checks: Option<Result<Vec<Check>, String>>,
    /// What the checks add up to: the dot.
    combined: Option<CheckState>,
    /// A check is pending or running: the reason to poll.
    unfinished: bool,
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
        self.lists_loading || self.checks_loading
    }

    /// Read everything again on the next frame: Refresh.
    pub fn refresh(&mut self) {
        self.lists_stale = true;
        self.checks_stale = true;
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
            lists_stale: place.is_some(),
            checks_stale: place.is_some(),
            place,
            ..Self::default()
        };
    }

    /// Take what the runtime left.
    fn take(&mut self, now: f64) {
        let lists = self.lists_slot.lock().take();
        if let Some((pulls, issues)) = lists {
            self.lists_loading = false;
            self.pulls = Some(pulls);
            self.issues = Some(issues);
        }
        let checks = self.checks_slot.lock().take();
        if let Some(answer) = checks {
            self.checks_loading = false;
            self.checks_read_at = now;
            self.set_checks(answer);
        }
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
    /// Refresh, a push), and the checks again every [`POLL_SECONDS`]
    /// while one is pending or running. A refused read ends the poll; so
    /// does the last check ending.
    fn due(&self, now: f64) -> Reads {
        if self.place.is_none() {
            return Reads::default();
        }
        let waiting = self.unfinished || (self.no_checks() && now < self.expect_until);
        let poll = waiting && now - self.checks_read_at >= POLL_SECONDS;
        Reads {
            lists: self.lists_stale && !self.lists_loading,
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
        root: Option<&Path>,
        cred: Option<&GitCredential>,
        origin: &str,
        token: &dyn Fn(&GitCredential) -> Result<String, String>,
    ) {
        self.place_from(cred, origin);
        self.take(now);
        let reads = self.due(now);
        if !reads.lists && !reads.checks {
            return;
        }
        let (Some(cred), Some(place), Some(root)) = (self.cred.clone(), self.place.clone(), root)
        else {
            return;
        };
        if reads.lists {
            self.lists_stale = false;
        }
        if reads.checks {
            self.checks_stale = false;
        }
        let token = match token(&cred) {
            Ok(token) => token,
            // What was to be read is refused; what was not stays.
            Err(e) => {
                if reads.lists {
                    self.pulls = Some(Err(e.clone()));
                    self.issues = Some(Err(e.clone()));
                }
                if reads.checks {
                    self.checks_read_at = now;
                    let head = self.head.take();
                    self.set_checks((head, Err(e)));
                }
                return;
            }
        };
        if reads.lists {
            self.lists_loading = true;
            let slot = self.lists_slot.clone();
            let (cred, token, place) = (cred.clone(), token.clone(), place.clone());
            runtime.spawn(async move {
                let answer = open_lists(&cred, &token, place).await;
                *slot.lock() = Some(answer);
            });
        }
        if reads.checks {
            self.checks_loading = true;
            let slot = self.checks_slot.clone();
            let root = root.to_path_buf();
            runtime.spawn(async move {
                let answer = head_checks(&cred, &token, place, root).await;
                *slot.lock() = Some(answer);
            });
        }
    }

    /// The tree's Forge section; `None` for a repository with no forge.
    pub fn section(&self) -> Option<Section<'_>> {
        let place = self.place.as_ref()?;
        let state = match (&self.pulls, &self.issues) {
            (Some(Err(e)), Some(Err(_))) => SectionState::Failed(e),
            (Some(pulls), Some(issues)) => SectionState::Ready {
                pulls: pulls.as_ref().ok().map(Count::of),
                issues: issues.as_ref().ok().map(Count::of),
                checks: self.combined,
            },
            _ => SectionState::Loading,
        };
        Some(Section {
            host: place.host,
            state,
            busy: self.busy(),
        })
    }

    /// The Pull Requests view (Merge Requests on GitLab). FEAT-0164
    /// builds the list here; until then the view says what was read.
    pub fn pulls_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) -> Option<ViewPick> {
        let Some(host) = self.host() else {
            return no_forge(ui, theme, i18n);
        };
        let [kind, _, _] = kinds(host);
        let busy = self.busy();
        let count = self.pulls.as_ref().map(|r| r.as_ref().map(Count::of));
        form::pane(ui, |ui| {
            let refresh = view_head(ui, theme, i18n, &kind, "git-forge-pulls-sub", busy, |_| {});
            unbuilt_list(ui, theme, i18n, count).or(refresh.then_some(ViewPick::Refresh))
        })
    }

    /// The Issues view. FEAT-0165 builds the list here; until then the
    /// view says what was read.
    pub fn issues_ui(&mut self, ui: &mut egui::Ui, theme: &Theme, i18n: &I18n) -> Option<ViewPick> {
        let Some(host) = self.host() else {
            return no_forge(ui, theme, i18n);
        };
        let [_, kind, _] = kinds(host);
        let busy = self.busy();
        let count = self.issues.as_ref().map(|r| r.as_ref().map(Count::of));
        form::pane(ui, |ui| {
            let refresh = view_head(ui, theme, i18n, &kind, "git-forge-issues-sub", busy, |_| {});
            unbuilt_list(ui, theme, i18n, count).or(refresh.then_some(ViewPick::Refresh))
        })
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

/// The open pull requests and the open issues, first page each. Read one
/// after the other: a refusal of the first is usually the second's too.
async fn open_lists(cred: &GitCredential, token: &str, place: Place) -> Lists {
    let forge = match Forge::new(cred, token, place) {
        Ok(forge) => forge,
        Err(e) => return (Err(e.clone()), Err(e)),
    };
    let pulls = forge.pulls(ListState::Open, 1).await;
    let issues = forge.issues(ListState::Open, 1).await;
    (
        pulls.map(|(rows, more)| Listed { rows, more }),
        issues.map(|(rows, more)| Listed { rows, more }),
    )
}

/// The head commit, read from the repository on the blocking pool, and
/// its checks from the server. A repository with no commits has neither;
/// a head that was never pushed is not asked about.
async fn head_checks(cred: &GitCredential, token: &str, place: Place, root: PathBuf) -> HeadChecks {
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
    let checks = match Forge::new(cred, token, place) {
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
fn view_head(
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

/// A check's right-click menu, each item with its glyph; a check with no
/// log has the items disabled, not left out. Returns what was asked for
/// and whether the menu is to close.
fn row_menu(
    ui: &egui::Ui,
    i18n: &I18n,
    at: egui::Pos2,
    link: Option<&str>,
) -> (Option<ViewPick>, bool) {
    let mut pick = None;
    let area = egui::Area::new(ui.id().with("git-forge-check-menu"))
        .order(egui::Order::Foreground)
        .fixed_pos(at)
        .show(ui.ctx(), |ui| {
            egui::Frame::menu(ui.style()).show(ui, |ui| {
                // Each label whole, whatever room is left beside the pointer.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                ui.add_enabled_ui(link.is_some(), |ui| {
                    let url = link.unwrap_or_default();
                    let open = &i18n.t("git-forge-open-log");
                    if form::menu_item(ui, ph::ARROW_SQUARE_OUT, open).clicked() {
                        pick = Some(ViewPick::OpenUrl(url.to_string()));
                    }
                    let copy = &i18n.t("git-forge-copy-link");
                    if form::menu_item(ui, ph::COPY, copy).clicked() {
                        pick = Some(ViewPick::CopyUrl(url.to_string()));
                    }
                });
            });
        });
    // A click anywhere else, or Escape, puts the menu away. The click that
    // opened it is at the menu's own corner, and so inside it.
    let away = ui.input(|i| {
        i.key_pressed(egui::Key::Escape)
            || (i.pointer.any_click()
                && i.pointer
                    .interact_pos()
                    .is_some_and(|p| !area.response.rect.contains(p)))
    });
    let close = pick.is_some() || away;
    (pick, close)
}

/// A view that waits for its first answer.
fn loading(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    form::centred_row(ui, |ui| {
        ui.spinner();
        ui.label(egui::RichText::new(text).color(theme.text_muted));
    });
}

/// A view's error state: the refusal as a sentence, and Open Settings.
/// Returns whether the button was clicked.
fn failed(ui: &mut egui::Ui, theme: &Theme, i18n: &I18n, error: &str) -> bool {
    form::note(ui, theme, ph::WARNING, &hs_core::fmt::sentence(error));
    ui.add_space(form::ROW_GAP);
    form::button(ui, theme, ph::GEAR, &i18n.t("git-forge-open-settings")).clicked()
}

/// The body of a list view that is not built yet: its loading and error
/// states, and the count of open rows already read.
fn unbuilt_list(
    ui: &mut egui::Ui,
    theme: &Theme,
    i18n: &I18n,
    count: Option<Result<Count, &String>>,
) -> Option<ViewPick> {
    match count {
        None => loading(ui, theme, &i18n.t("git-forge-loading")),
        Some(Err(e)) => {
            if failed(ui, theme, i18n, e) {
                return Some(ViewPick::Settings);
            }
        }
        Some(Ok(count)) => {
            ui.label(i18n.t_args("git-forge-open-count", &[("count", &count_label(count))]));
            ui.add_space(form::ROW_GAP);
            form::hint(ui, theme, &i18n.t("git-forge-view-pending"));
        }
    }
    None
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
        ui.label(egui::RichText::new(i18n.t("git-no-commits")).color(theme.text_muted));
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
                    egui::vec2(900.0, 700.0),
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
        assert_eq!(
            view.due(0.0),
            Reads {
                lists: true,
                checks: true
            }
        );
    }

    #[test]
    fn the_place_is_worked_out_again_only_when_its_inputs_change() {
        let c = cred(HostKind::Forgejo, "https://git.example.org");
        let origin = "https://git.example.org/ada/demo.git";
        let mut view = ForgeView::default();
        view.place_from(Some(&c), origin);
        view.pulls = Some(Ok(Listed {
            rows: Vec::new(),
            more: false,
        }));
        // The same inputs: what was read stays.
        view.place_from(Some(&c), origin);
        assert!(view.pulls.is_some());
        // Another origin: another repository, nothing read of it yet.
        view.place_from(Some(&c), "https://git.example.org/ada/other.git");
        assert!(view.pulls.is_none() && view.lists_stale);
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
        view.pulls = Some(Ok(Listed {
            rows: (1..=3).map(pull).collect(),
            more: false,
        }));
        view.issues = Some(Err("not found (404)".into()));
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
        view.pulls = Some(Err("the server refused the credentials (401)".into()));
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
        view.lists_stale = false;
        view.checks_stale = false;
        view.checks_read_at = 100.0;
        // One still running beside a failure: the dot is red, the poll goes on.
        view.set_checks((
            Some(head()),
            Ok(vec![check(CheckState::Failed), check(CheckState::Running)]),
        ));
        assert_eq!(view.combined, Some(CheckState::Failed));
        assert!(!view.due(100.0 + POLL_SECONDS - 0.1).checks, "not yet");
        assert!(view.due(100.0 + POLL_SECONDS).checks);
        assert!(!view.due(100.0 + POLL_SECONDS).lists, "only the checks");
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
        view.lists_stale = false;
        view.checks_stale = false;
        view.pushed(1000.0);
        assert_eq!(
            view.due(1000.0),
            Reads {
                lists: true,
                checks: true
            },
            "a push reads everything again"
        );
        // The first answer after the push: the CI has registered nothing yet.
        view.lists_stale = false;
        view.checks_stale = false;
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
        view.lists_stale = false;
        view.checks_stale = false;
        view.lists_loading = true;
        view.checks_loading = true;
        view.refresh();
        assert_eq!(view.due(5.0), Reads::default(), "one read at a time");
        view.lists_loading = false;
        view.checks_loading = false;
        assert_eq!(
            view.due(5.0),
            Reads {
                lists: true,
                checks: true
            }
        );
    }

    #[test]
    fn a_state_has_one_tone_and_the_dot_and_the_word_share_its_colour() {
        assert_eq!(tone(Some(CheckState::Success)), Tone::Good);
        assert_eq!(tone(Some(CheckState::Failed)), Tone::Bad);
        assert_eq!(tone(Some(CheckState::Pending)), Tone::Waiting);
        assert_eq!(tone(Some(CheckState::Running)), Tone::Waiting);
        assert_eq!(tone(Some(CheckState::Cancelled)), Tone::Quiet);
        assert_eq!(tone(Some(CheckState::Skipped)), Tone::Quiet);
        assert_eq!(tone(None), Tone::Quiet);
        let theme = Theme::dark();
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
            "git-forge-view-pending",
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
            i18n.t_args("git-forge-open-count", &[("count", "50+")]),
            "Open: 50+"
        );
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
        // No forge: the view says what one takes.
        let mut none = ForgeView::default();
        let text = screen.text(|ui| {
            none.pulls_ui(ui, &theme, &i18n);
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
        // Read: the count of open rows.
        view.pulls = Some(Ok(Listed {
            rows: Vec::new(),
            more: false,
        }));
        let text = screen.text(|ui| {
            view.pulls_ui(ui, &theme, &i18n);
        });
        assert!(
            text.contains("Pull Requests") && text.contains("Open: 0"),
            "{text}"
        );
        // Refused: the sentence and Open Settings, which the pane is told of.
        view.issues = Some(Err("the server refused the credentials (401)".into()));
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
            pick = view.pulls_ui(ui, &theme, &i18n).or(pick.take());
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
        assert!(view.table.menu.is_some());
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
        assert!(view.table.menu.is_none(), "the menu closes on a choice");
        // A check with no log: the menu's items are there and do nothing,
        // and a click elsewhere puts it away.
        screen.right_click("no log", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(view.table.state.selected, Some(1));
        screen.click("Copy Link", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(pick, None);
        screen.click("Fix the parser", |ui| frame(&mut view, &mut pick, ui));
        assert!(view.table.menu.is_none());
        screen.click("Open Log in Browser", |ui| frame(&mut view, &mut pick, ui));
        assert_eq!(pick, None, "nothing to open for a check with no log");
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
    }

    impl Mock {
        fn serve(routes: Vec<(&'static str, u16, Value)>) -> Mock {
            let listener = TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let seen = Arc::new(StdMutex::new(Vec::new()));
            let log = seen.clone();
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
                    loop {
                        let mut header = String::new();
                        if reader.read_line(&mut header).unwrap_or(0) == 0
                            || header.trim().is_empty()
                        {
                            break;
                        }
                    }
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
            Mock { base, seen }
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
            view.tick(runtime, now, Some(root), Some(cred), origin, &token);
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
                checks: Some(CheckState::Pending),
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
        // The tab is not in front: no frame, and so no request, however
        // long the check stays pending - the view has no timer of its own.
        std::thread::sleep(Duration::from_millis(300));
        assert_eq!(mock.asked("/status"), 1);
        // Back in front with the poll due: the checks alone are read again.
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
            Some(repo.path()),
            Some(&cred),
            &origin,
            &locked,
        );
        assert!(!view.busy());
        assert_eq!(
            view.section().map(|s| s.state),
            Some(SectionState::Failed("Unlock the vault first."))
        );
        assert_eq!(mock.seen.lock().unwrap().len(), before);
    }
}
