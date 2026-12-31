//! Terminal tool (docs/tools/terminal.md): one shell session per tab, shell
//! profiles in the sidebar, restart on exit, "open here" via `OpenRequest`.

use std::borrow::Cow;
use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::events::Event;
use hs_core::tool::{
    Accept, CommandDescriptor, OpenRequest, ToastLevel, Tool, ToolCategory, ToolContext,
    ToolDescriptor, ToolFactory,
};
use hs_term::alacritty_terminal::grid::{Dimensions, Scroll};
use hs_term::links::LinkTarget;
use hs_term::search::{self, SearchMatch, SearchQuery};
use hs_term::session::{Session, TermEvent};
use hs_term::shells::ShellProfile;
use hs_term::widget::{TermTheme, TerminalView};
use hs_ui::tip::TipExt;
use serde::{Deserialize, Serialize};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "terminal",
    title_key: "tool-terminal",
    icon: hs_ui::icons::ph::TERMINAL_WINDOW,
    category: ToolCategory::Code,
    accepts: &[Accept::LocalFile],
};

pub struct TerminalFactory;

impl ToolFactory for TerminalFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Box::new(TerminalTool::new(services, state))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct State {
    profile: Option<String>,
    cwd: Option<PathBuf>,
    /// Set when this tab runs a shell **inside a pod** rather than on
    /// this machine (phase 7). Saved with the tab, so a restored tab
    /// reconnects to the pod instead of silently opening PowerShell.
    #[serde(default)]
    cluster: Option<ClusterExec>,
    /// The icon key of the **CLI profile** this tab was opened for, when
    /// it was opened from one.
    ///
    /// A CLI row opens an ordinary shell running the CLI's command line,
    /// so the tab would otherwise wear the shell's glyph and three CLI
    /// tabs would look alike. Resolved once, when the tab is opened, and
    /// kept here because `tab_icon` is asked every frame and is handed
    /// no `Services` (owner's requirement, 2026-10-26).
    #[serde(default)]
    icon: Option<String>,
    /// The CLI's command, so its tab can wear the product it runs
    /// (`psql`, `kubectl`), not only the category picked for it
    /// (CR-0036).
    #[serde(default)]
    cli_command: Option<String>,
}

/// Which container a cluster tab runs its shell in.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct ClusterExec {
    /// The `k8s` connection profile.
    conn_id: String,
    namespace: String,
    pod: String,
    /// Empty for a single-container pod.
    container: String,
}

impl ClusterExec {
    /// The handover address the Containers activity sends:
    /// `k8s://<conn id>/<namespace>/<pod>/<container>`.
    ///
    /// It travels in `OpenRequest::Terminal`'s existing `host` field -
    /// a pod's shell *is* the host this tab is on - so no new variant
    /// is needed and every other tool's match arms are untouched.
    fn parse(host: &str) -> Option<Self> {
        let rest = host.strip_prefix("k8s://")?;
        let mut parts = rest.splitn(4, '/');
        let conn_id = parts.next()?.to_string();
        let namespace = parts.next()?.to_string();
        let pod = parts.next()?.to_string();
        let container = parts.next().unwrap_or_default().to_string();
        if conn_id.is_empty() || pod.is_empty() {
            return None;
        }
        Some(Self {
            conn_id,
            namespace,
            pod,
            container,
        })
    }

    /// What the tab is called: the pod, and the container when the pod
    /// has more than one and the caller said which.
    fn label(&self) -> String {
        if self.container.is_empty() {
            self.pod.clone()
        } else {
            format!("{}/{}", self.pod, self.container)
        }
    }
}

/// A slot the worker that starts a local shell fills: the session, or
/// why the shell could not be started.
type LocalPending = std::sync::Arc<parking_lot::Mutex<Option<Result<Session, String>>>>;

/// A slot the cluster exec worker fills: the transport and reader for
/// a pod's shell, or why it could not be opened.
type ClusterPending = std::sync::Arc<
    parking_lot::Mutex<
        Option<
            Result<
                (
                    hs_container::exec::ExecTransport,
                    hs_container::exec::ExecReader,
                ),
                String,
            >,
        >,
    >,
>;

pub struct TerminalTool {
    state: State,
    /// Set when this tab is the activity's home tab: its name, which is the
    /// activity's rather than a shell's. A restored home tab carries a
    /// saved profile and would otherwise read "PowerShell 7".
    /// Owner's report, 2026-10-17.
    home_title: Option<String>,
    /// A command handed over with the open request, typed when the shell is up.
    pending_command: Option<String>,
    /// Where the cluster exec worker leaves its answer: connecting to a
    /// cluster and opening the stream are async, and the UI thread
    /// never waits (ADR-013).
    cluster_pending: Option<ClusterPending>,
    /// A local shell being started off the UI thread (BUG-0083).
    local_pending: Option<LocalPending>,
    profiles: Arc<Vec<ShellProfile>>,
    /// Whether `profiles` is the detected list yet. Detection runs on its
    /// own thread from the start of the app; a tab made before it has
    /// finished does not wait for it (BUG-0092).
    profiles_known: bool,
    session: Option<Session>,
    view: TerminalView,
    error: Option<String>,
    exit_code: Option<u32>,
    bell: bool,
    find: Find,
    /// Give the terminal keyboard focus on the next frame.
    pending_focus: Option<egui::Id>,
    /// Copy the marked command's output on the next frame.
    copy_requested: bool,
    /// The frame this tab was last drawn on: a gap means it has just
    /// been brought to the front, and the shell takes the keyboard.
    last_ui_frame: Option<u64>,
    /// Frames left in which the shell asks for the keyboard after its tab
    /// came to the front. Two, not one: egui hands focus to the clicked
    /// tab at the end of the click's frame, after the shell asked (the
    /// same lesson as the SSH host row, CR-0048).
    focus_frames: u8,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// Whether each CLI profile's command resolves on PATH, re-checked
    /// every few seconds: resolving stats every PATH entry per PATHEXT,
    /// which the sidebar used to do per profile per frame.
    cli_found: std::collections::HashMap<String, (std::time::Instant, bool)>,
}

const CLI_FOUND_TTL: std::time::Duration = std::time::Duration::from_secs(5);

/// The search bar (Ctrl+Shift+F): query, options and the hits in the grid.
#[derive(Default)]
struct Find {
    open: bool,
    focus: bool,
    query: SearchQuery,
    matches: Vec<SearchMatch>,
    current: Option<usize>,
    error: Option<String>,
}

/// Whether the end of a command is told of, and as a success. One the user
/// interrupted is not: Ctrl+C is 130 to a shell and `STATUS_CONTROL_C_EXIT`
/// to Windows.
fn worth_telling(code: Option<i32>) -> Option<bool> {
    code.filter(|c| !matches!(c, 130 | -1073741510))
        .map(|c| c == 0)
}

impl TerminalTool {
    fn new(services: &Services, state: State) -> Self {
        // Not `profiles()`, which waits for the detection thread: a tab
        // restored at startup held the UI thread half a second there.
        let known = hs_term::shells::ready();
        let profiles_known = known.is_some();
        let profiles = known.unwrap_or_default();
        let font_size = services.settings.read().terminal.font_size;
        let mut t = Self {
            state,
            home_title: None,
            pending_command: None,
            cluster_pending: None,
            local_pending: None,
            profiles,
            profiles_known,
            session: None,
            view: TerminalView::new(egui::Id::new(("hs-terminal", hs_core::new_id())), font_size),
            error: None,
            exit_code: None,
            bell: false,
            find: Find::default(),
            pending_focus: None,
            copy_requested: false,
            last_ui_frame: None,
            focus_frames: 0,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            cli_found: std::collections::HashMap::new(),
        };
        t.apply_settings(services);
        // The shell starts on the first frame that actually draws a
        // terminal. Starting it here would give the home tab a live shell
        // nobody asked for, and the home tab is a dashboard.
        // Owner's requirement, 2026-10-17.
        t
    }

    fn profile(&self, services: &Services) -> Option<ShellProfile> {
        let wanted = self.state.profile.clone().or_else(|| {
            let d = services.settings.read().terminal.default_profile.clone();
            (!d.is_empty()).then_some(d)
        });
        wanted
            .and_then(|id| self.profiles.iter().find(|p| p.id == id).cloned())
            .or_else(|| self.profiles.first().cloned())
    }

    fn apply_settings(&mut self, services: &Services) {
        let st = services.settings.read();
        self.view.font_size = st.terminal.font_size;
        self.view.copy_on_select = st.terminal.copy_on_select;
        self.view.right_click_copy_paste = st.terminal.right_click_copy_paste;
        self.view.link_detection = st.terminal.link_detection;
        self.view.show_commands = true;
    }

    /// Re-run the search over the current grid; keeps the current hit near
    /// where it was, or picks the newest one.
    fn run_search(&mut self) {
        let Some(sess) = &self.session else {
            return;
        };
        self.find.error = None;
        let re = match self.find.query.compile() {
            Ok(Some(re)) => re,
            Ok(None) => {
                self.find.matches.clear();
                self.find.current = None;
                self.sync_view();
                return;
            }
            Err(e) => {
                self.find.error = Some(e);
                self.find.matches.clear();
                self.find.current = None;
                self.sync_view();
                return;
            }
        };
        let previous = self
            .find
            .current
            .and_then(|i| self.find.matches.get(i))
            .copied();
        self.find.matches = search::search(&sess.term.lock(), &re);
        self.find.current = match previous {
            Some(p) => self
                .find
                .matches
                .iter()
                .rposition(|m| (m.line, m.start) <= (p.line, p.start))
                .or(self.find.matches.len().checked_sub(1)),
            None => self.find.matches.len().checked_sub(1),
        };
        self.sync_view();
        self.reveal_current();
    }

    /// Step through hits: `older` moves up the scrollback.
    fn step(&mut self, older: bool) {
        self.run_search();
        let n = self.find.matches.len();
        if n == 0 {
            return;
        }
        let i = self.find.current.unwrap_or(n - 1);
        self.find.current = Some(if older { (i + n - 1) % n } else { (i + 1) % n });
        self.sync_view();
        self.reveal_current();
    }

    fn sync_view(&mut self) {
        if self.find.open {
            self.view.search_matches = self.find.matches.clone();
            self.view.search_current = self.find.current;
        } else {
            self.view.search_matches.clear();
            self.view.search_current = None;
        }
    }

    /// Scroll so the current hit is on screen.
    fn reveal_current(&self) {
        let (Some(sess), Some(m)) = (
            &self.session,
            self.find.current.and_then(|i| self.find.matches.get(i)),
        ) else {
            return;
        };
        let mut t = sess.term.lock();
        let offset = t.grid().display_offset() as i32;
        let rows = t.grid().screen_lines() as i32;
        let visible = m.line >= -offset && m.line < rows - offset;
        if !visible {
            let target = search::offset_for_line(m.line, rows as usize, t.grid().history_size());
            t.scroll_display(Scroll::Delta(target as i32 - offset));
        }
    }

    fn open_find(&mut self) {
        self.find.open = true;
        self.find.focus = true;
        // Seed with the selection, like most terminals.
        if let Some(sess) = &self.session
            && let Some(sel) = sess.term.lock().selection_to_string()
            && !sel.is_empty()
            && !sel.contains('\n')
        {
            self.find.query.text = sel;
        }
        self.run_search();
    }

    fn close_find(&mut self) {
        self.find.open = false;
        self.sync_view();
        if let Some(sess) = &self.session {
            sess.term.lock().scroll_display(Scroll::Bottom);
        }
        let id = self.view.id;
        self.pending_focus = Some(id);
    }

    fn find_bar(&mut self, ui: &mut egui::Ui, s: &Services, theme: &hs_ui::theme::Theme) {
        use hs_ui::icons::ph;
        let edit = hs_ui::form::line_edit(&mut self.find.query.text)
            .hint_text(s.t("terminal-find-placeholder"))
            .desired_width(220.0);
        // `add_sized`, not `add`: a `TextEdit` in a wrapping row takes
        // whatever width is left rather than asking for its own, and the
        // row break before it leaves none - so it collapsed to a sliver
        // and the buttons after it wrapped on top of it (CR-0027).
        let r = ui.add_sized([220.0, hs_ui::form::field_height(ui)], edit);
        if self.find.focus {
            r.request_focus();
            self.find.focus = false;
        }
        let mut changed = r.changed();
        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            let shift = ui.input(|i| i.modifiers.shift);
            self.step(!shift);
            r.request_focus();
        }
        if (r.has_focus() || r.lost_focus()) && ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            self.close_find();
            return;
        }
        // Labelled framed toggles: "Aa" and ".*" said nothing to anyone
        // who had not met them (owner's report, CR-0027).
        changed |= hs_ui::form::toggle_button(
            ui,
            &mut self.find.query.case_sensitive,
            &format!("{} {}", ph::TEXT_AA, s.t("find-match-case")),
        )
        .tip(s.t("terminal-find-case"))
        .clicked();
        changed |= hs_ui::form::toggle_button(
            ui,
            &mut self.find.query.regex,
            &format!("{} {}", ph::ASTERISK, s.t("find-regex")),
        )
        .tip(s.t("terminal-find-regex"))
        .clicked();
        if changed {
            self.find.current = None;
            self.run_search();
        }
        let status = if self.find.error.is_some() {
            s.t("terminal-find-bad-regex")
        } else if self.find.query.text.is_empty() {
            String::new()
        } else if self.find.matches.is_empty() {
            s.t("terminal-find-none")
        } else {
            let total = if self.find.matches.len() >= search::MAX_MATCHES {
                format!("{}+", search::MAX_MATCHES)
            } else {
                self.find.matches.len().to_string()
            };
            let current = self.find.current.map(|i| i + 1).unwrap_or(0).to_string();
            s.i18n.t_args(
                "terminal-find-count",
                &[("current", &current), ("total", &total)],
            )
        };
        let label = ui.label(egui::RichText::new(status).weak());
        if let Some(e) = &self.find.error {
            label.tip(e.clone());
        }
        if hs_ui::toolbar::btn(ui, theme, ph::ARROW_UP, &s.t("terminal-find-older"))
            .tip(s.t("terminal-find-prev"))
            .clicked()
        {
            self.step(true);
        }
        if hs_ui::toolbar::btn(ui, theme, ph::ARROW_DOWN, &s.t("terminal-find-newer"))
            .tip(s.t("terminal-find-next"))
            .clicked()
        {
            self.step(false);
        }
        if hs_ui::toolbar::btn(ui, theme, ph::X, &s.t("find-close"))
            .tip(s.t("terminal-find-close"))
            .clicked()
        {
            self.close_find();
        }
    }

    /// The shell's folder: from a `user@host: dir` title when the prompt
    /// sets one, else the folder the tab was opened in.
    fn shell_dirs(&self, services: &Services) -> Vec<PathBuf> {
        let mut out = Vec::new();
        if let Some(sess) = &self.session
            && let Some((_, dir)) = sess.title.split_once(": ")
        {
            let dir = dir.trim();
            if let Some(rest) = dir.strip_prefix('~') {
                if let Some(home) = home_dir() {
                    out.push(home.join(rest.trim_start_matches(['/', '\\'])));
                }
            } else if !dir.is_empty() {
                out.push(PathBuf::from(dir));
            }
        }
        if let Some(c) = &self.state.cwd {
            out.push(c.clone());
        }
        out.push(services.workspace.read().root().to_path_buf());
        out
    }

    fn open_link(&self, target: LinkTarget, ui: &egui::Ui, cx: &mut ToolContext) {
        match target {
            LinkTarget::Url(url) => {
                // Shift+click opens the link in HyperStack's own browser.
                if ui.input(|i| i.modifiers.shift) {
                    cx.open("browser", Some(OpenRequest::Url { url }));
                } else {
                    ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                }
            }
            LinkTarget::Path { path, line, .. } => {
                let p = if let Some(rest) = path.strip_prefix("~/") {
                    home_dir()
                        .map(|h| h.join(rest))
                        .unwrap_or_else(|| PathBuf::from(&path))
                } else {
                    PathBuf::from(&path)
                };
                let found = if p.is_absolute() {
                    p.exists().then_some(p)
                } else {
                    self.shell_dirs(cx.services)
                        .into_iter()
                        .map(|d| d.join(&p))
                        .find(|c| c.exists())
                };
                match found {
                    Some(f) if f.is_dir() => cx.open(
                        "terminal",
                        Some(OpenRequest::Terminal {
                            cwd: Some(f.to_string_lossy().to_string()),
                            host: None,
                            profile: self.state.profile.clone(),
                            command: None,
                        }),
                    ),
                    Some(f) => cx.open(
                        "editor",
                        Some(OpenRequest::File {
                            uri: f.to_string_lossy().to_string(),
                            line,
                        }),
                    ),
                    None => {
                        let msg = cx
                            .services
                            .i18n
                            .t_args("terminal-link-missing", &[("path", &path)]);
                        cx.toast(ToastLevel::Warning, msg);
                    }
                }
            }
        }
    }

    /// The home tab: the shells this machine offers, what is open, and
    /// the last picture of each terminal. Owner's requirement, 2026-10-17.
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("terminal");
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        // The shells in the order the user put them in, so the grid and
        // the sidebar never disagree about which comes first.
        let saved = s.settings.read().terminal.shell_order.clone();
        let shells: Vec<(String, String, String, hs_ui::icons::ConnIcon)> =
            ordered_shells(&self.profiles, &saved)
                .iter()
                .map(|p| {
                    (
                        p.id.clone(),
                        p.name.clone(),
                        p.exe.clone(),
                        shell_conn_icon(&p.id),
                    )
                })
                .collect();
        let mut add_cli = false;
        let mut open: Option<String> = None;
        let mut focus: Option<u64> = None;
        egui::ScrollArea::vertical()
            .id_salt("terminal-dashboard")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                hs_ui::dashboard::head(
                    ui,
                    &theme,
                    DESCRIPTOR.icon,
                    &s.t("tool-terminal"),
                    &s.t("terminal-dashboard-sub"),
                );
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::stats(
                    ui,
                    &theme,
                    &[
                        hs_ui::dashboard::Stat {
                            icon: hs_ui::icons::ph::TERMINAL,
                            value: &shells.len().to_string(),
                            label: &s.t("dash-shells"),
                            picture: None,
                        },
                        hs_ui::dashboard::Stat {
                            icon: hs_ui::icons::ph::COLUMNS,
                            value: &tabs.len().to_string(),
                            label: &s.t("dash-open-tabs"),
                            picture: None,
                        },
                    ],
                );
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("dash-start-here"));
                if hs_ui::dashboard::actions(
                    ui,
                    &theme,
                    &[format!(
                        "{} {}",
                        hs_ui::icons::ph::PLUS,
                        s.t("dash-add-cli")
                    )],
                )
                .is_some()
                {
                    add_cli = true;
                }
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("dash-saved-shells"));
                hs_ui::dashboard::grid(
                    ui,
                    &theme,
                    "terminal-saved-shells",
                    shells.len(),
                    &s.t("dash-no-shells"),
                    |ui, i, w| {
                        let (id, name, exe, icon) = &shells[i];
                        if hs_ui::dashboard::item_button_icon(ui, &theme, *icon, name, exe, w)
                            .clicked()
                        {
                            open = Some(id.clone());
                        }
                    },
                );
                hs_ui::dashboard::rule(ui, &theme);

                if let Some(id) = hs_ui::dashboard::open_tabs_section(ui, &theme, &tabs, &labels) {
                    focus = Some(id);
                }
                ui.add_space(8.0);
            });
        if add_cli {
            cx.actions.push(hs_core::tool::Action::RunCommand {
                id: "settings:terminal:cli:new".into(),
            });
        }
        if let Some(profile) = open {
            cx.open(
                "terminal",
                Some(OpenRequest::Terminal {
                    cwd: None,
                    host: None,
                    profile: Some(profile),
                    command: None,
                }),
            );
        }
        if let Some(tab_id) = focus {
            cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
        }
    }

    /// Start a shell **inside a pod**, through the cluster's API
    /// server.
    ///
    /// The Containers activity hands this over exactly as it hands a
    /// Docker exec over (§10.1): the difference is that there is no
    /// local command to run, so the transport is built here instead of
    /// being typed into a shell. `hs-container` is a driver library
    /// rather than a tool crate, so depending on it is the same
    /// arrangement the Logs activity already has (ADR-004).
    fn start_cluster(&mut self, services: &Services, target: ClusterExec) {
        self.error = None;
        self.exit_code = None;
        self.session = None;
        let Some(profile) = services.connections.read().by_id(&target.conn_id).cloned() else {
            self.error = Some(services.t("terminal-no-cluster"));
            return;
        };
        let fields = hs_container::ContainerFields::from_table(&profile.fields);
        let shell = services.settings.read().containers.exec_shell.clone();
        // The shell is the user's to choose: a minimal image has no
        // bash and a distroless one has no shell at all, so a failure
        // here has to be visible and editable rather than guessed at.
        let line: Vec<String> = shell
            .split_whitespace()
            .map(str::to_string)
            .collect::<Vec<_>>();
        let line = if line.is_empty() {
            vec!["/bin/sh".to_string()]
        } else {
            line
        };
        let waker = services.runtime.waker();
        let slot: ClusterPending = std::sync::Arc::new(parking_lot::Mutex::new(None));
        let out = slot.clone();
        self.cluster_pending = Some(slot);
        services.runtime.spawn(async move {
            let result = async {
                let client = hs_container::k8s::connect(&fields)
                    .await
                    .map_err(|e| e.to_string())?;
                hs_container::exec::exec(
                    &client,
                    &target.namespace,
                    &target.pod,
                    &target.container,
                    &line,
                )
                .await
                .map_err(|e| e.to_string())
            }
            .await;
            *out.lock() = Some(result);
            waker.request_repaint();
        });
    }

    /// Build the session once the cluster has answered.
    fn drain_cluster(&mut self, services: &Services) {
        let Some(result) = self.cluster_pending.as_ref().and_then(|s| s.lock().take()) else {
            return;
        };
        self.cluster_pending = None;
        let (transport, reader) = match result {
            Ok(pair) => pair,
            Err(e) => {
                self.error = Some(e);
                return;
            }
        };
        let waker = services.runtime.waker();
        let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
        let scrollback = services.settings.read().terminal.scrollback;
        let name = self
            .state
            .cluster
            .as_ref()
            .map(|c| c.pod.clone())
            .unwrap_or_default();
        let profile = ShellProfile::new(&format!("k8s:{name}"), &name, "", "k8s", &[]);
        match Session::with_transport(
            profile,
            Box::new(transport),
            reader,
            100,
            30,
            scrollback,
            waker,
        ) {
            Ok(sess) => self.session = Some(sess),
            Err(e) => self.error = Some(e),
        }
    }

    /// Take the detected shells when they are there. Nothing is asked
    /// for meanwhile: the app is woken when they are found
    /// (`hs_term::shells::wake_when_found`).
    fn sync_profiles(&mut self) {
        if self.profiles_known {
            return;
        }
        if let Some(found) = hs_term::shells::ready() {
            self.profiles = found;
            self.profiles_known = true;
        }
    }

    fn start(&mut self, services: &Services) {
        self.error = None;
        self.exit_code = None;
        // A start still under way is not this one's: its answer is dropped.
        self.local_pending = None;
        // A local shell cannot be chosen before the shells are known. The
        // pane's first-frame rule starts it once they are; nothing is
        // lost, a command and the focus wait for the session as ever.
        if !self.profiles_known && self.state.cluster.is_none() {
            return;
        }
        // A tab opened against a pod runs that pod's shell, not a local
        // one: `profile` would otherwise start a PowerShell beside it.
        if let Some(target) = self.state.cluster.clone() {
            self.start_cluster(services, target);
            return;
        }
        let Some(profile) = self.profile(services) else {
            self.error = Some(services.t("terminal-no-shell"));
            return;
        };
        self.state.profile = Some(profile.id.clone());
        let waker = services.runtime.waker();
        let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
        let scrollback = services.settings.read().terminal.scrollback;
        let cwd = self
            .state
            .cwd
            .clone()
            .filter(|p| p.is_dir())
            .or_else(|| Some(services.workspace.read().root().to_path_buf()));
        // Starting a shell opens a pseudo-terminal and a process, which
        // takes half a second and more on Windows: on the blocking pool,
        // with the pane's spinner meanwhile, never on the UI thread
        // (BUG-0083).
        let slot: LocalPending = Arc::new(parking_lot::Mutex::new(None));
        let out = slot.clone();
        self.local_pending = Some(slot);
        let wake = waker.clone();
        let marks = services
            .settings
            .read()
            .terminal
            .shell_integration
            .then(|| services.paths.cache_dir().join("shell-marks"));
        self.view.command = None;
        services.runtime.spawn_blocking(move || {
            let profile = match marks {
                Some(files) => hs_term::integration::with_marks(profile, &files),
                None => profile,
            };
            let started = Session::spawn(profile, cwd.as_deref(), 100, 30, scrollback, waker);
            *out.lock() = Some(started);
            wake();
        });
    }

    /// Go to the command before or after the one marked.
    fn step_command(&mut self, older: bool) {
        let Some(sess) = &self.session else { return };
        let mut term = sess.term.lock();
        let commands = sess.commands.lock();
        self.view.command = commands.step(self.view.command, older);
        match self.view.command {
            Some(id) => commands.reveal(&mut term, id),
            // Past the newest: back to the prompt.
            None => term.scroll_display(Scroll::Bottom),
        }
    }

    /// What the marked command printed, or the last one; and whether all of
    /// it is still in the scrollback.
    fn command_output(&self) -> Option<(String, bool)> {
        let sess = self.session.as_ref()?;
        let term = sess.term.lock();
        let commands = sess.commands.lock();
        let c = self
            .view
            .command
            .and_then(|id| commands.get(id))
            .or_else(|| commands.iter().next_back())?;
        Some(commands.output(&term, c))
    }

    fn copy_output(&self, ctx: &egui::Context, cx: &mut ToolContext) {
        let s = cx.services;
        let (level, text) = match self.command_output() {
            None => (ToastLevel::Info, s.t("terminal-no-marks")),
            Some((text, _)) if text.is_empty() => (ToastLevel::Info, s.t("terminal-output-empty")),
            Some((text, whole)) => {
                let key = if whole {
                    "terminal-output-copied"
                } else {
                    "terminal-output-cut"
                };
                let lines = text.lines().count().to_string();
                ctx.copy_text(text);
                let said = s.i18n.t_args(key, &[("lines", &lines)]);
                (ToastLevel::Success, said)
            }
        };
        cx.toast(level, text);
    }

    /// Take the shell the worker started, or why it could not.
    fn drain_local(&mut self) {
        let Some(started) = self.local_pending.as_ref().and_then(|s| s.lock().take()) else {
            return;
        };
        self.local_pending = None;
        match started {
            Ok(session) => self.session = Some(session),
            Err(e) => self.error = Some(e),
        }
    }
}

impl TerminalTool {
    /// What this tab is, as a product: `None` on the dashboard, as
    /// [`Tool::tab_icon`] (CR-0036).
    fn tab_conn_icon(&self) -> Option<hs_ui::icons::ConnIcon> {
        if self.home_title.is_some() {
            return None;
        }
        if self.state.cluster.is_some() {
            return Some(hs_ui::icons::product_icon(
                "kubernetes",
                hs_ui::icons::ph::POLYGON,
            ));
        }
        if let Some(key) = &self.state.icon {
            return Some(hs_ui::icons::cli_conn_icon(
                self.state.cli_command.as_deref().unwrap_or_default(),
                cli_icon(key),
            ));
        }
        self.state.profile.as_deref().map(shell_conn_icon)
    }
}

impl Tool for TerminalTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    /// Which shell this tab is running.
    fn subtitle(&self) -> Option<String> {
        self.state.profile.clone()
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn set_home_tab(&mut self, home: bool, services: &Services) {
        self.home_title = home.then(|| services.t("tool-terminal"));
    }

    /// The glyph this tab's own row wears in the sidebar: the CLI's when
    /// it was opened from one, the pod's for a shell inside a pod, and
    /// otherwise the shell profile's - so PowerShell, cmd, Git Bash and
    /// WSL are told apart in the strip (owner's requirement,
    /// 2026-10-26).
    fn tab_icon(&self) -> Option<&'static str> {
        if self.home_title.is_some() {
            return None;
        }
        if self.state.cluster.is_some() {
            return Some(hs_ui::icons::ph::POLYGON);
        }
        // A CLI's mark is the product's, as its sidebar row and the header
        // band draw it, not only the category the user picked.
        if self.state.icon.is_some() {
            return self.tab_conn_icon().map(|c| c.glyph);
        }
        self.state.profile.as_deref().map(shell_icon)
    }

    /// The product's logo on the tab: the CLI's, the pod's cluster's or
    /// the shell's (CR-0036).
    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_conn_icon()?.uri()
    }

    /// The product's colour for the tab's glyph, where it has no logo.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_conn_icon()?.brand()
    }

    /// The shell this tab is running, what version of it is installed,
    /// the profile it was opened from and where the executable lives.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.home_title.is_some() {
            return None;
        }
        // A pod's shell belongs to the pod, not to a local executable:
        // the name says where it is and the rest would be about the
        // wrong machine.
        if let Some(c) = &self.state.cluster {
            return Some(
                hs_ui::icons::product_icon("kubernetes", hs_ui::icons::ph::POLYGON)
                    .header(c.label()),
            );
        }
        let id = self.state.profile.clone().unwrap_or_default();
        let profile = self.profiles.iter().find(|p| p.id == id);
        let name = profile
            .map(|p| p.name.clone())
            .unwrap_or_else(|| self.title().to_string());
        Some(
            self.tab_conn_icon()
                // No profile: the activity's glyph, which is what the tab
                // falls back to.
                .unwrap_or(hs_ui::icons::ConnIcon::glyph(DESCRIPTOR.icon))
                .header(name.clone())
                .fact(
                    "Version",
                    hs_core::versions::cached(&format!("shell:{id}")).unwrap_or_default(),
                )
                // The profile is only worth saying when it is not simply
                // the shell's own name repeated.
                .fact(
                    "Profile",
                    profile
                        .map(|p| p.name.clone())
                        .filter(|p| *p != name)
                        .unwrap_or_default(),
                )
                .plain(profile.map(|p| p.exe.clone()).unwrap_or_default()),
        )
    }

    fn title(&self) -> Cow<'_, str> {
        // The home tab is the activity's; it has no shell of its own.
        if let Some(name) = &self.home_title {
            return Cow::Borrowed(name);
        }
        // A pod's shell is named after the pod: the shell inside it
        // sets a title of its own ("sh") that says nothing about where
        // it is running.
        if let Some(c) = &self.state.cluster {
            return Cow::Owned(c.label());
        }
        // The profile name until the shell sets a real title (a bare exe path
        // or an empty string is not one).
        let profile_name = self
            .state
            .profile
            .as_ref()
            .and_then(|id| self.profiles.iter().find(|p| p.id == *id))
            .map(|p| p.name.clone());
        match &self.session {
            Some(s) => {
                let t = s.title.trim();
                let looks_like_path = t.is_empty()
                    || t.to_ascii_lowercase().ends_with(".exe")
                    || t.contains('\\')
                    || t.starts_with('/');
                if looks_like_path {
                    Cow::Owned(profile_name.unwrap_or_else(|| "Terminal".into()))
                } else {
                    Cow::Borrowed(s.title.as_str())
                }
            }
            None => Cow::Owned(profile_name.unwrap_or_else(|| "Terminal".into())),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        // No profile picker and no size readout. The tab *is* its shell -
        // its name and icon say which - and another one is opened from
        // the sidebar, which is the only place that lists them; the
        // columns and rows are a detail of the moment, not an action
        // (owner's requirement, 2026-10-26).
        if hs_ui::toolbar::btn(
            ui,
            &theme,
            hs_ui::icons::ph::ARROW_CLOCKWISE,
            &s.t("terminal-restart"),
        )
        .clicked()
        {
            self.session = None;
            self.start(s);
        }
        if hs_ui::toolbar::btn(ui, &theme, hs_ui::icons::ph::ERASER, &s.t("terminal-clear"))
            .clicked()
            && let Some(sess) = &self.session
        {
            // Clear screen and scrollback (xterm: ESC c would reset; use CSI 3J + 2J + H).
            sess.write(b"\x1b[3J\x1b[2J\x1b[H");
        }
        let any = self
            .session
            .as_ref()
            .is_some_and(|s| !s.commands.lock().is_empty());
        let mut act = |icon: &str, key: &str, tip: String| {
            hs_ui::toolbar::btn_enabled(ui, &theme, any, icon, &s.t(key))
                .tip(tip)
                .tip_disabled(s.t("terminal-no-marks"))
                .clicked()
        };
        use hs_ui::icons::ph;
        if act(
            ph::ARROW_UP,
            "terminal-previous-command",
            "Ctrl+Shift+Up".into(),
        ) {
            self.step_command(true);
        }
        if act(
            ph::ARROW_DOWN,
            "terminal-next-command",
            "Ctrl+Shift+Down".into(),
        ) {
            self.step_command(false);
        }
        let tip = s.t("terminal-copy-output-tip");
        if act(ph::COPY, "terminal-copy-output", tip) {
            self.copy_requested = true;
        }
        if self.bell {
            ui.colored_label(
                egui::Color32::from_rgb(0xD9, 0xB0, 0x2A),
                hs_ui::icons::BELL,
            );
        }
        if self.find.open {
            // The find controls get a row of their own under the main
            // one. Drawn straight into the toolbar's wrapping row they
            // squeezed up against its right edge and the rest wrapped on
            // top of them, so the row break is followed by a plain
            // horizontal strip (CR-0027).
            hs_ui::toolbar::row_break(ui, &theme);
            let width = hs_ui::toolbar::outer_rect(ui)
                .map(|o| o.width())
                .unwrap_or_else(|| ui.max_rect().width());
            ui.allocate_ui_with_layout(
                egui::vec2(width, hs_ui::form::field_height(ui)),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| self.find_bar(ui, s, &theme),
            );
        } else if hs_ui::toolbar::btn(
            ui,
            &theme,
            hs_ui::icons::ph::MAGNIFYING_GLASS,
            &s.t("terminal-find"),
        )
        .tip("Ctrl+Shift+F")
        .clicked()
        {
            self.open_find();
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if hs_ui::toolbar::btn(ui, &theme, hs_ui::icons::ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("terminal");
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        self.sync_profiles();
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        hs_ui::form::header_bar(ui, &theme, |ui| {
            ui.label(
                egui::RichText::new(s.t("terminal-profiles"))
                    .strong()
                    .size(15.0),
            );
        });
        let current = self.state.profile.clone().unwrap_or_default();
        // Detected shells, in the order the user put them in.
        let saved = s.settings.read().terminal.shell_order.clone();
        let profiles = ordered_shells(&self.profiles, &saved);
        egui::ScrollArea::vertical()
            .id_salt("terminal-shells-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("terminal-shells");
                let mut open_id: Option<String> = None;
                for (i, p) in profiles.iter().enumerate() {
                    let icon = shell_conn_icon(&p.id);
                    reorder.row(ui, i, |ui| {
                        if hs_ui::form::conn_list_row(
                            ui,
                            &theme,
                            p.id == current,
                            icon,
                            &p.name,
                            Some(&p.exe),
                        )
                        .tip(s.t("terminal-open-in-new-tab"))
                        .clicked()
                        {
                            open_id = Some(p.id.clone());
                        }
                    });
                    ui.add_space(2.0);
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent) {
                    let mut ids: Vec<String> = profiles.iter().map(|p| p.id.clone()).collect();
                    hs_ui::reorder::move_item(&mut ids, from, to);
                    s.settings.write().terminal.shell_order = ids;
                    let _ = s.save_settings();
                    ui.ctx().request_repaint();
                }
                if let Some(id) = open_id {
                    cx.open(
                        "terminal",
                        Some(OpenRequest::Terminal {
                            cwd: None,
                            host: None,
                            profile: Some(id),
                            command: None,
                        }),
                    );
                }
                // CLI tools from Settings -> Terminal, below the shells.
                let cli: Vec<hs_core::settings::CliProfile> = s
                    .settings
                    .read()
                    .terminal
                    .cli
                    .iter()
                    .filter(|c| c.enabled)
                    .cloned()
                    .collect();
                if !cli.is_empty() {
                    ui.add_space(8.0);
                    ui.label(
                        egui::RichText::new(s.t("settings-terminal-cli"))
                            .small()
                            .strong()
                            .color(theme.text_muted),
                    );
                }
                let mut open_cli: Option<(String, Option<String>)> = None;
                let now = std::time::Instant::now();
                for c in &cli {
                    let found = match self.cli_found.get(&c.command) {
                        Some((at, found)) if now.duration_since(*at) < CLI_FOUND_TTL => *found,
                        _ => {
                            let found = hs_core::env_path::find(&c.command).is_some();
                            self.cli_found.insert(c.command.clone(), (now, found));
                            found
                        }
                    };
                    let line = if found {
                        c.command_line()
                    } else {
                        format!("{} - {}", c.command_line(), s.t("terminal-cli-not-found"))
                    };
                    let row = hs_ui::form::conn_list_row(
                        ui,
                        &theme,
                        false,
                        hs_ui::icons::cli_conn_icon(&c.command, cli_icon(&c.icon)),
                        &c.name,
                        Some(&line),
                    );
                    if found && row.clicked() {
                        let cwd = if c.cwd.trim().is_empty() {
                            None
                        } else if c.cwd.trim() == "{{workspace}}" {
                            Some(s.workspace.read().root().to_string_lossy().to_string())
                        } else {
                            Some(c.cwd.trim().to_string())
                        };
                        open_cli = Some((c.command_line(), cwd));
                    }
                    ui.add_space(2.0);
                }
                if let Some((command, cwd)) = open_cli {
                    let shell = self
                        .state
                        .profile
                        .clone()
                        .or_else(|| {
                            let d = s.settings.read().terminal.default_profile.clone();
                            (!d.is_empty()).then_some(d)
                        })
                        .or_else(|| self.profiles.first().map(|p| p.id.clone()));
                    cx.open(
                        "terminal",
                        Some(OpenRequest::Terminal {
                            cwd,
                            host: None,
                            profile: shell,
                            command: Some(command),
                        }),
                    );
                }
                ui.add_space(10.0);
                hs_ui::form::note(
                    ui,
                    &theme,
                    hs_ui::icons::ph::LIGHTBULB,
                    &s.t("terminal-hint"),
                );
            });
        true
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.sync_profiles();
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        // A tab brought to the front - clicked in the strip, or by any
        // other route - hands the keyboard to its shell, so typing works
        // without a click in it. Only on that frame, and never over the
        // find field the user opened in this tab.
        let frame = ui.ctx().cumulative_frame_nr();
        if became_active(self.last_ui_frame, frame) && !self.find.open {
            self.focus_frames = 2;
            ui.ctx().request_repaint();
        }
        self.last_ui_frame = Some(frame);
        // What version of this shell is installed, asked once on the
        // blocking pool and cached for the session.
        if let Some(id) = self.state.profile.clone()
            && let Some(p) = self.profiles.iter().find(|p| p.id == id)
        {
            let args: &[&str] = match id.as_str() {
                // `cmd` has no version flag; its banner carries one.
                "cmd" => &["/c", "ver"],
                _ => &["--version"],
            };
            let exe = p.exe.clone();
            hs_core::versions::ensure(&cx.services.runtime, &format!("shell:{id}"), &exe, args);
        }
        // A cluster shell is opened on the runtime; take the answer at
        // frame start, as every background result arrives (ADR-013).
        self.drain_cluster(cx.services);
        self.drain_local();
        if std::mem::take(&mut self.copy_requested) {
            self.copy_output(ui.ctx(), cx);
        }
        if let Some(sess) = &self.session
            && !sess.has_bell_hook()
        {
            let jobs = cx.services.jobs.clone();
            let (tab, title) = (cx.tab_id, self.title().into_owned());
            sess.on_bell(Box::new(move || {
                jobs.report(hs_core::jobs::Finished {
                    kind: hs_core::jobs::FinishedKind::Bell,
                    tool: "terminal".into(),
                    title: title.clone(),
                    tab: Some(tab),
                });
            }));
            let jobs = cx.services.jobs.clone();
            let title = self.title().into_owned();
            sess.on_command(Box::new(move |e| {
                if let Some(ok) = worth_telling(e.code) {
                    let title = match e.program.as_str() {
                        "" => title.clone(),
                        program => format!("{program} · {title}"),
                    };
                    jobs.report(hs_core::jobs::Finished {
                        kind: hs_core::jobs::FinishedKind::Work { took: e.took, ok },
                        tool: "terminal".into(),
                        title,
                        tab: Some(tab),
                    });
                }
            }));
        }
        // First draw of a real terminal tab: this is where the shell is
        // asked for, since the tool is created before anyone knows which
        // tab it is.
        if self.session.is_none()
            && self.error.is_none()
            && self.cluster_pending.is_none()
            && self.local_pending.is_none()
            && (self.profiles_known || self.state.cluster.is_some())
        {
            self.start(cx.services);
        }
        // The assistant takes its column first, so the terminal is narrower
        // while it is open rather than partly hidden behind it.
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        let outer = ui;
        let ui = &mut content;
        if let Some(cmd) = self.pending_command.take() {
            match &self.session {
                Some(sess) => sess.write(format!("{cmd}\r").as_bytes()),
                None => self.pending_command = Some(cmd),
            }
        }
        let s = cx.services;
        if let Some(sess) = &mut self.session {
            for ev in sess.drain_events() {
                match ev {
                    TermEvent::Bell => self.bell = true,
                    TermEvent::Exit => self.exit_code = sess.exited(),
                    TermEvent::ClipboardStore(text) => ui.ctx().copy_text(text),
                    TermEvent::Title(_) => {}
                }
            }
        }
        let theme = TermTheme::for_theme(&hs_ui::theme::Theme::from_settings(
            &s.settings.read().appearance,
        ));
        let mut find_requested = false;
        let mut link = None;
        match (&mut self.session, &self.error) {
            (Some(sess), _) => {
                if let Some(id) = self.pending_focus.take() {
                    ui.memory_mut(|m| m.request_focus(id));
                }
                if self.focus_frames > 0 {
                    // Never over the find field, or a field elsewhere
                    // that has the keyboard (the strip's rename field).
                    if !self.find.open && !hs_ui::form::focus_is_elsewhere(ui.ctx(), self.view.id) {
                        ui.memory_mut(|m| m.request_focus(self.view.id));
                    }
                    self.focus_frames -= 1;
                }
                let r = self.view.show(ui, sess, &theme);
                if r.clicked {
                    self.bell = false;
                }
                if !r.input.is_empty() {
                    self.view.command = None;
                }
                find_requested = r.find_requested;
                link = r.link;
                if let Some(code) = sess.exited().or(self.exit_code) {
                    let rect = ui.max_rect();
                    let overlay =
                        egui::Rect::from_center_size(rect.center(), egui::vec2(320.0, 80.0));
                    ui.painter().rect_filled(
                        overlay,
                        egui::CornerRadius::same(8),
                        egui::Color32::from_black_alpha(200),
                    );
                    ui.scope_builder(
                        egui::UiBuilder::new().max_rect(overlay.shrink(12.0)),
                        |ui| {
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    s.i18n
                                        .t_args("terminal-exited", &[("code", &code.to_string())]),
                                );
                                if ui
                                    .button(format!(
                                        "{} {}",
                                        hs_ui::icons::ph::ARROW_CLOCKWISE,
                                        s.t("terminal-restart")
                                    ))
                                    .clicked()
                                {
                                    self.session = None;
                                    self.start(s);
                                }
                            });
                        },
                    );
                }
            }
            (None, Some(err)) => {
                ui.colored_label(egui::Color32::from_rgb(0xE5, 0x4D, 0x4D), err);
                if ui
                    .button(format!(
                        "{} {}",
                        hs_ui::icons::ph::ARROW_CLOCKWISE,
                        s.t("terminal-restart")
                    ))
                    .clicked()
                {
                    self.start(s);
                }
            }
            (None, None) => {
                // The shell is being started off the UI thread: say which,
                // rather than a bare spinner in an empty pane.
                let shell = self
                    .state
                    .cluster
                    .as_ref()
                    .map(|c| c.pod.clone())
                    .or_else(|| {
                        let id = self.state.profile.as_ref()?;
                        self.profiles
                            .iter()
                            .find(|p| p.id == *id)
                            .map(|p| p.name.clone())
                    })
                    .unwrap_or_default();
                let line = if self.profiles_known || self.state.cluster.is_some() {
                    s.i18n.t_args("terminal-starting", &[("shell", &shell)])
                } else {
                    s.t("terminal-finding-shells")
                };
                hs_ui::form::pane(ui, |ui| {
                    hs_ui::form::centred_row(ui, |ui| {
                        ui.spinner();
                        ui.label(line);
                    });
                });
            }
        }
        if find_requested {
            self.open_find();
        }
        if let Some(link) = link {
            self.open_link(link, ui, cx);
        }
        if self.assistant.open {
            let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
            let ctx = self
                .session
                .as_ref()
                .map(|session| {
                    format!(
                        "Recent visible terminal output:\n{}",
                        session.visible_text(80)
                    )
                })
                .unwrap_or_else(|| {
                    format!(
                        "Terminal session title: {}\nExit code: {:?}",
                        self.title(),
                        self.exit_code
                    )
                });
            self.assistant.set_context("terminal state", ctx);
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(s, "terminal");
            }
            let Some(panel) = assistant_rect else {
                // Too narrow to split: the toggle stays on and the column
                // returns when there is room for it.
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
                    self.assistant.can_insert = self.session.is_some();
                    self.assistant.can_run = self.session.is_some();
                    let out = self.assistant.ui(ui, s, &theme, "terminal");
                    if let Some(block) = out.use_block
                        && let Some(session) = &self.session
                    {
                        // Insert types it for review; Insert and Run adds the
                        // Return the user would press (ADR-019).
                        session.write(block.trim_end().as_bytes());
                        if out.run {
                            session.write(b"\r");
                        }
                    }
                });
        }
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        let mut out = Vec::new();
        if let Some(session) = &self.session {
            let screen = session.visible_text(200);
            if !screen.trim().is_empty() {
                out.push(hs_core::tool::Speakable::new("Terminal screen", screen));
            }
        }
        if let Some(a) = self.assistant.last_answer() {
            out.push(hs_core::tool::Speakable::new("Assistant's last answer", a));
        }
        out
    }

    fn printable(&self) -> Option<hs_core::tool::Printable> {
        let session = self.session.as_ref()?;
        let screen = session.visible_text(10_000);
        Some(hs_core::tool::Printable {
            title: self.title().to_string(),
            subtitle: "Terminal".into(),
            html: hs_core::html::pre(&screen),
        })
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![
            CommandDescriptor {
                id: "terminal.ai".into(),
                title: "AI: Toggle Assistant".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "terminal.restart".into(),
                title: "Terminal: Restart".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "terminal.clear".into(),
                title: "Terminal: Clear".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "terminal.find".into(),
                title: "Terminal: Find".into(),
                shortcut_action: Some("terminal.find".into()),
            },
            CommandDescriptor {
                id: "terminal.previous_command".into(),
                title: "Terminal: Previous Command".into(),
                shortcut_action: Some("terminal.previous_command".into()),
            },
            CommandDescriptor {
                id: "terminal.next_command".into(),
                title: "Terminal: Next Command".into(),
                shortcut_action: Some("terminal.next_command".into()),
            },
            CommandDescriptor {
                id: "terminal.copy_output".into(),
                title: "Terminal: Copy Output of Command".into(),
                shortcut_action: Some("terminal.copy_output".into()),
            },
            CommandDescriptor {
                id: "terminal.new".into(),
                title: "Terminal: New Terminal".into(),
                shortcut_action: Some("terminal.new".into()),
            },
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        match id {
            "terminal.ai" => {
                self.assistant.toggle("terminal");
                true
            }
            "terminal.restart" => {
                self.session = None;
                self.start(cx.services);
                true
            }
            "terminal.find" => {
                self.open_find();
                true
            }
            "terminal.previous_command" => {
                self.step_command(true);
                true
            }
            "terminal.next_command" => {
                self.step_command(false);
                true
            }
            "terminal.copy_output" => {
                self.copy_requested = true;
                true
            }
            "terminal.clear" => {
                if let Some(s) = &self.session {
                    s.write(b"\x1b[3J\x1b[2J\x1b[H");
                }
                true
            }
            "terminal.new" => {
                cx.open(
                    "terminal",
                    Some(OpenRequest::Terminal {
                        cwd: self
                            .state
                            .cwd
                            .as_ref()
                            .map(|p| p.to_string_lossy().to_string()),
                        host: None,
                        profile: self.state.profile.clone(),
                        command: None,
                    }),
                );
                true
            }
            _ => false,
        }
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or_default()
    }

    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {
        if let Event::SettingsChanged = ev {
            self.apply_settings(cx.services);
        }
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Terminal {
                cwd,
                host,
                profile,
                command,
            } => {
                // A `k8s://` host means this tab runs a shell inside a
                // pod; anything else is a shell on this machine.
                self.state.cluster = host.as_deref().and_then(ClusterExec::parse);
                if let Some(p) = profile {
                    self.state.profile = Some(p);
                }
                if let Some(c) = cwd {
                    self.state.cwd = Some(PathBuf::from(c));
                }
                // Which CLI, if this is one: the command line is what
                // the sidebar's CLI rows are built from, so matching on
                // it needs no new field in `OpenRequest::Terminal` and
                // leaves every other tool's match arms alone.
                if let Some(cmd) = command.as_deref() {
                    let st = cx.services.settings.read();
                    let cli = st.terminal.cli.iter().find(|c| c.command_line() == cmd);
                    self.state.icon = cli.map(|c| c.icon.clone());
                    self.state.cli_command = cli.map(|c| c.command.clone());
                }
                self.session = None;
                self.start(cx.services);
                self.pending_command = command;
                // The shell is what was asked for: the caret goes there,
                // not to whatever the sidebar row left focused (CR-0048).
                self.pending_focus = Some(self.view.id);
                true
            }
            OpenRequest::File { uri, .. } => {
                // "Open terminal here" with a file: use its folder.
                let path = PathBuf::from(uri.strip_prefix("file://").unwrap_or(&uri));
                let dir = if path.is_dir() {
                    Some(path)
                } else {
                    path.parent().map(|p| p.to_path_buf())
                };
                if dir.is_some() {
                    self.state.cwd = dir;
                    self.session = None;
                    self.start(cx.services);
                    self.pending_focus = Some(self.view.id);
                    true
                } else {
                    cx.toast(ToastLevel::Warning, "No folder to open a terminal in.");
                    false
                }
            }
            _ => false,
        }
    }
}

fn home_dir() -> Option<PathBuf> {
    std::env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from)
}

/// A glyph per shell family for the sidebar list.
/// Detected shells in the saved order: the ones named in `saved` first, in
/// that order, then anything else as detected — so installing a new shell
/// shows it without the saved list having to be rewritten, and uninstalling
/// one leaves no gap.
/// Whether a tab drawn on frame `now` has just come to the front: it was
/// never drawn, or the frame before this one did not draw it. `ui` runs
/// only for a visible tab, and a second pass of the same frame is not a
/// new arrival.
fn became_active(last: Option<u64>, now: u64) -> bool {
    last.is_none_or(|l| now > l.saturating_add(1))
}

fn ordered_shells(detected: &[ShellProfile], saved: &[String]) -> Vec<ShellProfile> {
    let mut out: Vec<ShellProfile> = saved
        .iter()
        .filter_map(|id| detected.iter().find(|p| p.id == *id).cloned())
        .collect();
    for p in detected {
        if !out.iter().any(|q| q.id == p.id) {
            out.push(p.clone());
        }
    }
    out
}

/// The sidebar icon for a CLI profile's stored key.
fn cli_icon(key: &str) -> &'static str {
    use hs_ui::icons::ph;
    match key {
        "database" => ph::DATABASE,
        "cloud" => ph::CLOUD,
        "sparkle" => ph::SPARKLE,
        _ => ph::TERMINAL_WINDOW,
    }
}

/// The glyph for a shell profile, in its own brand where one exists.
///
/// The codepoints are the bundled Nerd Font's (`hs_ui::fonts` installs
/// it as the last fallback). A **WSL** profile is named after its
/// distribution - `wsl:Ubuntu-24.04` - so it wears that distribution's
/// logo without anything having to be probed (owner's requirement,
/// 2026-10-26).
///
/// PowerShell 7 and Windows PowerShell share one brand, so they are told
/// apart by two different drawings of it: the terminal-and-chevron mark
/// for the cross-platform `pwsh`, the solid logo for the one Windows
/// ships. Nushell has no logo in Nerd Fonts at all, so it takes the
/// windowed terminal rather than a borrowed brand.
/// A shell profile's product (CR-0036): PowerShell's, Git's, bash's,
/// zsh's, fish's or Nushell's logo; a WSL profile its distribution's.
/// cmd has no logo and wears Material's console in Windows blue; the
/// plain POSIX shells (sh, dash, ksh) have no mark at all and take their
/// glyph in the theme's text colour (CR-0079).
/// A Unix shell detected by path (`sh:/usr/bin/zsh`) is told by its file
/// name. Settings → Terminal and Settings → Editor draw the same marks.
pub fn shell_conn_icon(id: &str) -> hs_ui::icons::ConnIcon {
    use hs_ui::icons::{os_conn_icon, plain_mark, product_icon};
    if let Some(distro) = id.strip_prefix("wsl:") {
        return os_conn_icon(hs_ssh::os::HostOs::from_name(distro).id());
    }
    let glyph = shell_icon(id);
    match shell_key(id).as_str() {
        "pwsh" | "powershell" => product_icon("powershell", glyph),
        "git-bash" => product_icon("git", glyph),
        "bash" => product_icon("bash", glyph),
        "zsh" => product_icon("zsh", glyph),
        "fish" => product_icon("fish", glyph),
        "nu" | "nushell" => product_icon("nushell", glyph),
        "cmd" => product_icon("console-windows", glyph),
        _ => plain_mark(glyph),
    }
}

/// A shell id as the icon tables name it: `sh:/bin/zsh` → `zsh`, any
/// other id as it is.
fn shell_key(id: &str) -> String {
    match id.strip_prefix("sh:") {
        Some(path) => std::path::Path::new(path.trim())
            .file_stem()
            .map(|s| s.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default(),
        None => id.to_string(),
    }
}

fn shell_icon(id: &str) -> &'static str {
    use hs_ui::icons::ph;
    if let Some(distro) = id.strip_prefix("wsl:") {
        return hs_ui::icons::os_icon(hs_ssh::os::HostOs::from_name(distro).id());
    }
    match shell_key(id).as_str() {
        // nf-cod-terminal_powershell
        "pwsh" => "\u{ebc7}",
        // nf-seti-powershell
        "powershell" => "\u{e683}",
        // nf-cod-terminal_cmd
        "cmd" => "\u{ebc4}",
        // Git Bash keeps the branch mark: the codicon at U+EBCA draws a
        // cube in this font, not a shell prompt, and a wrong glyph is
        // worse than a plain one.
        "git-bash" => ph::GIT_BRANCH,
        // Nushell has no logo in Nerd Fonts, so it takes the windowed
        // terminal - still its own glyph, and not the bare fallback an
        // unrecognised shell gets.
        "nu" | "nushell" => ph::TERMINAL_WINDOW,
        _ => ph::TERMINAL,
    }
}

#[cfg(test)]
mod order_tests {
    use super::*;

    #[test]
    fn a_command_the_user_interrupted_is_not_told_of() {
        assert_eq!(worth_telling(Some(0)), Some(true));
        assert_eq!(worth_telling(Some(101)), Some(false));
        assert_eq!(worth_telling(Some(130)), None);
        assert_eq!(worth_telling(Some(-1073741510)), None);
        assert_eq!(worth_telling(None), None);
    }

    /// The shell takes focus on the frame its tab comes to the front,
    /// not on every frame while it stays there.
    #[test]
    fn focus_is_taken_only_when_the_tab_comes_to_the_front() {
        assert!(became_active(None, 0));
        assert!(!became_active(Some(10), 10), "second pass of one frame");
        assert!(!became_active(Some(10), 11), "still in front");
        assert!(became_active(Some(10), 12), "another tab was in front");
        assert!(became_active(Some(10), 500));
    }

    fn p(id: &str) -> ShellProfile {
        ShellProfile::new(id, id, "", id, &[])
    }

    #[test]
    fn every_shell_wears_a_logo_or_a_coloured_glyph() {
        use hs_ui::icons::ConnTint;
        for id in [
            "pwsh",
            "powershell",
            "cmd",
            "git-bash",
            "wsl:Ubuntu-24.04",
            "wsl:Debian",
            "nu",
            "sh:/bin/bash",
            "sh:/usr/bin/zsh",
            "sh:/usr/bin/fish",
            "sh:/bin/sh",
            "sh:/usr/bin/nu",
        ] {
            let icon = shell_conn_icon(id);
            assert!(
                icon.image.is_some() || icon.tint != ConnTint::Default,
                "{id} has neither a logo nor a colour"
            );
        }
        for (id, logo) in [
            ("sh:/bin/bash", "bash"),
            ("sh:/usr/bin/zsh", "zsh"),
            ("sh:/usr/local/bin/fish", "fish"),
            ("pwsh", "powershell"),
            ("git-bash", "git"),
            ("nu", "nushell"),
            ("sh:/usr/bin/nu", "nushell"),
            ("cmd", "console-windows"),
        ] {
            assert_eq!(
                shell_conn_icon(id).image,
                Some(format!("bytes://product/{logo}.svg").as_str()),
                "{id}"
            );
        }
    }

    #[test]
    fn a_saved_shell_order_is_followed_and_new_shells_still_appear() {
        let detected = [p("pwsh"), p("cmd"), p("nu")];
        let ids = |v: Vec<ShellProfile>| v.into_iter().map(|s| s.id).collect::<Vec<_>>();

        // Nothing saved: detection order.
        assert_eq!(ids(ordered_shells(&detected, &[])), ["pwsh", "cmd", "nu"]);

        // Saved order wins, and a shell detected since then follows.
        let saved = ["nu".to_string(), "pwsh".to_string()];
        assert_eq!(
            ids(ordered_shells(&detected, &saved)),
            ["nu", "pwsh", "cmd"]
        );

        // A saved shell that is no longer installed leaves no gap.
        let saved = ["gone".to_string(), "cmd".to_string()];
        assert_eq!(
            ids(ordered_shells(&detected, &saved)),
            ["cmd", "pwsh", "nu"]
        );
    }
}
