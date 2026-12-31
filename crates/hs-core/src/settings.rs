//! Typed settings with defaults, stored as `settings.toml` in the data folder.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::storage;

pub const SCHEMA: u32 = 1;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Settings {
    pub schema: u32,
    pub general: General,
    pub appearance: Appearance,
    pub updates: Updates,
    pub security: Security,
    pub terminal: Terminal,
    pub editor: Editor,
    pub ai: Ai,
    pub accessibility: Accessibility,
    pub browser: Browser,
    pub git: Git,
    pub containers: Containers,
    pub queue: Queue,
    pub automation: Automation,
    pub tracker: Tracker,
    pub idm: Idm,
    pub analytics: Analytics,
    pub etl: Etl,
    pub email: Email,
    pub scratchpad: Scratchpad,
    pub api: Api,
}

/// A container registry and how to sign in to it.
///
/// The password is a `secret:<ulid>` like every other credential here,
/// so it lives in the vault and never in `settings.toml` - and it
/// reaches `docker login` on **stdin**, never as an argument, because
/// an argument is visible to anything that can list processes.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Registry {
    /// What to call it in the list ("Docker Hub", "Harbour").
    pub name: String,
    /// The registry host `docker login` takes: `docker.io`, `ghcr.io`,
    /// `nexus.example.com:8082`. Empty means Docker Hub, which is what
    /// the CLI assumes when given no host at all.
    pub url: String,
    pub user: String,
    /// `secret:<ulid>`, or typed text until the form saves it.
    pub password: String,
}

impl Registry {
    /// The host `docker login` is given. Empty stays empty: that is
    /// Docker Hub's own default, and guessing a hostname for it would
    /// sign in to the wrong place.
    pub fn host(&self) -> &str {
        self.url.trim()
    }

    /// A sign-in with no user cannot be attempted.
    pub fn is_usable(&self) -> bool {
        !self.user.trim().is_empty()
    }
}

/// A Helm chart repository, with credentials where it needs them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ChartRepo {
    /// The name `helm repo add` registers it under.
    pub name: String,
    pub url: String,
    /// Optional: a public chart repository needs neither of these.
    pub user: String,
    pub password: String,
}

impl ChartRepo {
    pub fn needs_auth(&self) -> bool {
        !self.user.trim().is_empty()
    }
}

/// Settings → Automation: how often a server is read and how much of a
/// run's log is kept (`docs/tools/automation.md` §7). The servers
/// themselves are connection profiles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Automation {
    /// How often a visible tab re-reads its jobs.
    pub poll_secs: u32,
    /// How much of one run's log is kept, in MB.
    pub log_mb: u32,
}

impl Default for Automation {
    fn default() -> Self {
        Self {
            poll_secs: 10,
            log_mb: 5,
        }
    }
}

/// Settings → Tracker: how often a visible tab re-reads its query
/// (`docs/tools/tracker.md` §7). The trackers themselves are connection
/// profiles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Tracker {
    pub poll_secs: u32,
}

impl Default for Tracker {
    fn default() -> Self {
        Self { poll_secs: 60 }
    }
}

/// Settings → Identity: the bounds every identity server's tab works
/// within (`docs/tools/idm.md` §7). The servers themselves are
/// connection profiles.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Idm {
    /// Rows per page of every list (20-200).
    pub page_size: u32,
    /// How long a read may take before it is reported, in seconds.
    pub timeout_secs: u32,
}

impl Default for Idm {
    fn default() -> Self {
        Self {
            page_size: 50,
            timeout_secs: 15,
        }
    }
}

/// Settings → API Client (docs/tools/api-client.md, the proxy addendum).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct Api {
    pub proxy: ApiProxy,
    /// Send the cookies responses set, and keep them (the cookie
    /// addendum). Off: no request sends or keeps one.
    pub cookies: bool,
    /// The client certificates, by host (the certificates addendum).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub certificates: Vec<ApiCertificate>,
}

impl Default for Api {
    fn default() -> Self {
        Self {
            proxy: ApiProxy::default(),
            cookies: true,
            certificates: Vec::new(),
        }
    }
}

/// The client certificate a host is shown. `passphrase` is a
/// `secret:<ulid>`, never the passphrase itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ApiCertificate {
    /// A host name or address, with `:port` for that port only.
    pub host: String,
    /// A PEM certificate (and chain), or a PKCS#12 file.
    pub cert: String,
    /// The PEM key; empty when `cert` holds it.
    pub key: String,
    pub passphrase: String,
    /// More certificate authorities to trust, PEM; empty for none.
    pub ca: String,
}

impl ApiCertificate {
    /// Whether this entry is for `host` on `port`: the names compared
    /// without case, and the port only when the entry names one.
    pub fn is_for(&self, host: &str, port: u16) -> bool {
        let entry = self.host.trim();
        if entry.is_empty() {
            return false;
        }
        // `[::1]:8443` and `host:8443` name a port; a bare IPv6 address
        // has colons and none.
        let (name, wanted) = match entry.rsplit_once(':') {
            Some((n, p)) if !n.is_empty() && (!n.contains(':') || n.ends_with(']')) => {
                match p.parse::<u16>() {
                    Ok(p) => (n, Some(p)),
                    Err(_) => (entry, None),
                }
            }
            _ => (entry, None),
        };
        let bare = |h: &str| {
            h.trim_matches(|c| c == '[' || c == ']')
                .to_ascii_lowercase()
        };
        bare(name) == bare(host) && wanted.is_none_or(|p| p == port)
    }
}

/// Which proxy the API Client's requests go through.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum ProxyMode {
    /// The operating system's, or the `HTTP_PROXY` family of variables.
    #[default]
    System,
    /// Straight to the host, whatever the system says.
    None,
    /// The one named here.
    Custom,
}

/// The API Client's proxy. `password` is a `secret:<ulid>`, never the
/// password itself.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ApiProxy {
    pub mode: ProxyMode,
    /// `http://host:port` or `https://host:port`.
    pub url: String,
    pub user: String,
    pub password: String,
    /// Hosts reached directly, separated by commas.
    pub no_proxy: String,
}

/// The Scratchpad's own settings (docs/tools/scratchpad.md §3).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Scratchpad {
    /// The font a note is typed in: a built-in font id (`hs_ui::fonts`:
    /// `fira-code-nf`, `jetbrains-mono-nf`, `bitstrom-wera-nf`, `ubuntu`).
    pub font_family: String,
}

impl Default for Scratchpad {
    fn default() -> Self {
        Self {
            // Fira Code Nerd Font Mono (owner, 2026-11-30).
            font_family: "fira-code-nf".into(),
        }
    }
}

/// Settings → ETL: the bounds a Hop project's tab works within
/// (`docs/tools/etl.md` §3.4, §7). The projects are the activity's own
/// list, not settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Etl {
    /// The largest pipeline or workflow file parsed, in megabytes; a
    /// larger one is refused with the reason.
    pub max_file_mb: u32,
    /// The most nodes the canvas draws; beyond it the node list is
    /// offered instead.
    pub max_nodes: u32,
}

impl Default for Etl {
    fn default() -> Self {
        Self {
            max_file_mb: 16,
            max_nodes: 2000,
        }
    }
}

/// Settings → Email: the bounds a mail catcher's tab works within
/// (`docs/tools/email.md` §3.4, §7). The servers are connection profiles,
/// not settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Email {
    /// How often Live re-lists the first page, in seconds.
    pub live_secs: u32,
    /// How many messages one page lists.
    pub page_size: u32,
    /// The largest attachment previewed, in megabytes.
    pub preview_mb: u32,
}

impl Default for Email {
    fn default() -> Self {
        Self {
            live_secs: 5,
            page_size: 50,
            preview_mb: 5,
        }
    }
}

/// Settings → Analytics: the bounds a BI tab works within
/// (`docs/tools/analytics.md` §3.4, §7). The servers are connection
/// profiles, not settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Analytics {
    /// The most rows one run reads; Metabase's own cap for a normal run is
    /// 2,000, so a higher number buys nothing there.
    pub rows_per_run: u32,
    /// How long one request may take before it is reported, in seconds.
    pub timeout_secs: u32,
    /// How many dashboard cards run at once.
    pub cards_at_once: u32,
}

impl Default for Analytics {
    fn default() -> Self {
        Self {
            rows_per_run: 2000,
            timeout_secs: 60,
            cards_at_once: 4,
        }
    }
}

/// Settings → Queue: the bounds every broker tab works within
/// (`docs/tools/queue.md` §7). The brokers themselves are connection
/// profiles, not settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Queue {
    /// How many messages Peek reads when nothing else is asked for.
    pub peek_count: u32,
    /// How often a visible tab re-reads its destinations' figures.
    pub poll_secs: u32,
    /// How long an MQTT tab listens before it shows what it saw.
    pub mqtt_window_secs: u32,
}

impl Default for Queue {
    fn default() -> Self {
        Self {
            peek_count: 10,
            poll_secs: 5,
            mqtt_window_secs: 3,
        }
    }
}

/// Settings → Containers: the guards and limits that apply to every
/// container host (`docs/tools/containers.md` §10.7, ADR-026). The hosts
/// themselves are connection profiles, not settings.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Containers {
    /// Confirm before stopping, restarting or killing something.
    pub confirm_stop: bool,
    /// Require the name to be typed before a remove or a namespace
    /// delete - the same bar the other destructive actions use.
    pub confirm_remove_by_name: bool,
    /// A protected environment's hosts are read-only however the
    /// profile is marked. On, because a production cluster is not a
    /// place to discover a mis-click.
    pub protected_read_only: bool,
    /// Mask Kubernetes Secret values until revealed.
    pub mask_secret_values: bool,
    /// Offer `system prune` at all. Off, and never offered on a
    /// protected environment whatever this says.
    pub allow_prune: bool,
    /// How often a live pane re-reads its inventory.
    pub refresh_secs: u32,
    /// Stream `/events` and `/stats`. Worth turning off on a slow link,
    /// where the streams cost more than they tell.
    pub stream_stats: bool,
    pub page_size: u32,
    /// How much history a Logs tab opened from here starts with.
    pub log_tail_lines: u32,
    /// Always dry-run an apply and show the diff first. On: this is the
    /// guard that makes an assistant-written manifest safe to apply.
    pub apply_dry_run_first: bool,
    /// Where Save to Manifests writes, relative to the workspace when
    /// it is not absolute. Empty means `manifests/`.
    pub manifest_dir: String,
    /// Registries this workspace can sign in to, so pulling a private
    /// image does not need a `docker login` in a terminal first
    /// (owner's request, 2026-10-24).
    pub registries: Vec<Registry>,
    /// Helm chart repositories, with credentials where needed.
    pub chart_repos: Vec<ChartRepo>,
    /// What Shell runs inside a container.
    ///
    /// No single answer is right: a minimal image has no bash, and a
    /// distroless one (portainer, measured 2026-10-24) has no shell at
    /// all and answers `stat /bin/sh: no such file or directory`. The
    /// default suits most images and this is where someone whose images
    /// differ says so once. Empty falls back to `/bin/sh`.
    pub exec_shell: String,
}

impl Default for Containers {
    fn default() -> Self {
        Self {
            confirm_stop: true,
            confirm_remove_by_name: true,
            protected_read_only: true,
            mask_secret_values: true,
            allow_prune: false,
            refresh_secs: 5,
            stream_stats: true,
            page_size: 500,
            log_tail_lines: 2000,
            apply_dry_run_first: true,
            manifest_dir: String::new(),
            registries: Vec::new(),
            chart_repos: Vec::new(),
            exec_shell: "/bin/sh".into(),
        }
    }
}

/// Settings → Editor → Git: how commits are made and what is protected
/// (docs/tools/git.md §5, §10).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Git {
    /// A remote whose URL, or a branch whose name, contains one of these
    /// is protected: a force push is refused there and a branch delete or
    /// a discard asks twice.
    pub protected_patterns: Vec<String>,
    /// `git pull --rebase` rather than a merge.
    pub pull_rebase: bool,
    /// Add a Signed-off-by trailer to every commit.
    pub signoff: bool,
    /// Stash untracked files too (`git stash -u`).
    pub stash_untracked: bool,
    /// Where the Git activity clones a fetched project unless the form
    /// says otherwise. Empty means "ask" (docs/tools/git-activity.md §3).
    pub clone_folder: String,
    /// Clone a host's repository with `--depth 1` (FEAT-0102).
    pub shallow_clones: bool,
    /// The branch names and prefixes the Git Flow panel works with.
    pub flow: GitFlow,
    /// The terminal profile Open Terminal starts in the repository root;
    /// empty means the Terminal activity's default shell.
    pub terminal_profile: String,
    /// The repositories whose own filter commands the user has seen and
    /// trusted, each with the commands it was trusted with (BUG-0221).
    pub trusted_repos: Vec<TrustedRepo>,
}

/// A repository trusted to run the filter commands its own config names.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct TrustedRepo {
    /// The work tree's root.
    pub path: String,
    /// The commands, as `hs_git::trust::text` writes them: another
    /// command is another question.
    pub commands: String,
}

impl Default for Git {
    fn default() -> Self {
        Self {
            protected_patterns: vec!["prod".into(), "release".into()],
            pull_rebase: true,
            signoff: false,
            stash_untracked: true,
            clone_folder: String::new(),
            shallow_clones: false,
            flow: GitFlow::default(),
            terminal_profile: String::new(),
            trusted_repos: Vec::new(),
        }
    }
}

/// The git-flow branching model, as names: the Git activity builds its
/// Start / Finish verbs from these with plain git, so no `git-flow`
/// extension is needed (docs/tools/git-activity.md §5.4).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct GitFlow {
    pub production: String,
    pub develop: String,
    pub feature: String,
    pub release: String,
    pub hotfix: String,
    pub version_tag_prefix: String,
}

impl Default for GitFlow {
    fn default() -> Self {
        Self {
            production: "main".into(),
            develop: "develop".into(),
            feature: "feature/".into(),
            release: "release/".into(),
            hotfix: "hotfix/".into(),
            version_tag_prefix: "v".into(),
        }
    }
}

/// Settings → Browser: defaults for new pages.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Browser {
    pub home_url: String,
    pub adblock: bool,
    pub javascript: bool,
    /// Force a dark rendering on every page by default.
    pub dark: bool,
    /// Extra hosts to refuse, one per entry, in addition to the bundled list.
    pub blocklist: Vec<String>,
    /// Inspect docks the inspector under the page instead of opening
    /// WebView2's own window. The web view then listens for the Chrome
    /// DevTools Protocol on a local port, which any process on this machine
    /// can drive, so this is off until it is asked for
    /// (docs/06-security.md).
    pub devtools_panel: bool,
    /// Show the favourites bar under the address bar, as Chrome shows its
    /// bookmarks bar. Owner's requirement, 2026-10-18.
    pub favorites_bar: bool,
}

impl Default for Browser {
    fn default() -> Self {
        Self {
            home_url: "https://duckduckgo.com".into(),
            adblock: true,
            javascript: true,
            dark: false,
            blocklist: Vec::new(),
            devtools_panel: false,
            favorites_bar: true,
        }
    }
}

/// Settings → Accessibility. Read Aloud and reduced motion are off by
/// default; the assistants' microphone is on wherever an engine exists.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Accessibility {
    /// Show the Read Aloud button in the title bar.
    pub tts_enabled: bool,
    /// Speech rate, -10 (slowest) … 10 (fastest), 0 = the voice's default.
    pub tts_rate: i32,
    /// Skip toast slide and spinner animation.
    pub reduce_motion: bool,
    /// Show the microphone toggle in the AI assistants (speech to text
    /// through the operating system's dictation engine).
    pub stt_enabled: bool,
    /// Recogniser culture such as `en-US`; empty = the engine's default.
    pub stt_language: String,
    /// A listening session ends on its own after this many seconds
    /// (5–600), so a forgotten microphone does not stay open.
    pub stt_max_secs: u32,
}

impl Default for Accessibility {
    fn default() -> Self {
        Self {
            tts_enabled: false,
            tts_rate: 0,
            reduce_motion: false,
            stt_enabled: true,
            stt_language: String::new(),
            stt_max_secs: 60,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct General {
    /// Name of the workspace to open at startup (folder name under workspaces/).
    pub startup_workspace: String,
    pub restore_tabs: bool,
    /// Fluent locale, e.g. "en"; empty = detect from the OS.
    pub language: String,
    pub show_fallback_notice: bool,
    /// Home's first-run guide was hidden (FEAT-0261): it is not shown
    /// again for an empty workspace, only when asked for.
    pub guide_hidden: bool,
    /// Maximum number of undo steps kept by tools that implement their own
    /// history (image/icon edits today). Clamped to 1..=100.
    pub undo_limit: u32,
    /// The lowest level the app's log records and the Logs dock shows:
    /// `error`, `warn`, `info`, `debug` or `trace`.
    pub log_level: String,
    /// Shift pressed twice on its own opens Search Everywhere (FEAT-0182).
    pub double_shift_search: bool,
    /// Work that ends while another window is in front asks for attention
    /// on the taskbar and is in the notifications (FEAT-0231).
    pub notify_done: bool,
    /// The shortest work that counts, in seconds.
    pub notify_done_after: u32,
    /// How often Home's environment health asks again, in minutes; 0 is
    /// never (FEAT-0232).
    pub health_every: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Appearance {
    /// "dark" | "light" | "system". Empty (settings written before the mode
    /// existed) means "whatever `theme` is", so an old `theme = "github-light"`
    /// keeps showing that light scheme.
    pub mode: String,
    /// The colour scheme used in dark mode (`hs_ui::theme::Theme::schemes`).
    pub theme: String,
    /// The colour scheme used in light mode.
    pub light_theme: String,
    pub ui_font_size: f32,
    /// Interface font id (`hs_ui::fonts`): "" = default, "system:<family>" for an installed font.
    pub ui_font: String,
    /// How emoji are drawn (`hs_ui::emoji::Style`): "noto-color",
    /// "twemoji" or "single-colour" (FEAT-0147).
    pub emoji: String,
    pub min_tab_width: f32,
    /// Minimum width of a file tab inside an editor project tab.
    pub min_file_tab_width: f32,
    /// Which colour a pinned Scratchpad note's mark is drawn in: one of
    /// [`PIN_COLOURS`] by id. The pin is the one place a note says "this
    /// one stays", so the owner picks the colour (CR-0041).
    #[serde(default = "default_pin_colour")]
    pub pin_colour: String,
    /// How tall a row of the window's tab strip is (CR-0029).
    #[serde(default = "default_tab_height")]
    pub tab_height: f32,
    /// How tall a row of an inner strip is - the editor's file tabs, the
    /// browser's pages, a database tab's queries. Never taller than
    /// [`Appearance::tab_height`]; `sub_tab_height()` enforces that.
    #[serde(default = "default_sub_tab_height")]
    pub sub_tab_height: f32,
    pub tab_gap: f32,
    pub sidebar_width: f32,
    /// Per-activity sidebar widths, keyed by tool id; an activity without
    /// an entry starts at `sidebar_width`. Each activity's sidebar lists
    /// different things, so one width rarely suits them all.
    #[serde(default)]
    pub sidebar_widths: std::collections::HashMap<String, f32>,
    pub dock_height: f32,
    pub ui_zoom: f32,
    /// How much air a row has in tables, lists and trees: "comfortable"
    /// or "compact" (`hs_ui::density`, FEAT-0260).
    pub density: String,
    /// Show each tool's name under its icon in the activity rail.
    pub rail_labels: bool,
    /// Each activity's icon in its own colour; off, the icons take the
    /// theme's text colour (the default). Owner's rule, 2026-10-23.
    #[serde(default)]
    pub rail_coloured: bool,
    /// A contrasting ring around each **coloured** activity icon - light
    /// on a dark theme, dark on a light one - so the glyph separates
    /// from the panel behind it. Does nothing while `rail_coloured` is
    /// off: a plain icon is the theme's text colour already, and a ring
    /// round that reads as a glow. Owner's requirement, 2026-10-26.
    pub rail_icon_outline: bool,
    /// Each activity's name under its icon in Home's toolbar too, every
    /// icon at one fixed width (CR-0038). Off by default: the toolbar is
    /// icons only and the names are under the rail's icons already.
    #[serde(default)]
    pub home_toolbar_labels: bool,
    /// Tool ids in the order the rail shows them; ids missing here follow
    /// in their default order. Home is always first and Settings last.
    /// Since 2026-10-23 only the seed for a workspace that has no `[rail]`
    /// of its own (`workspace::RailPrefs`); the rail reads the workspace.
    pub rail_order: Vec<String>,
    /// Tool ids kept out of the rail. A tool is never unreachable because
    /// of this: anything that opens one of its tabs (saving a connection
    /// for it, Ctrl+clicking a link, opening a remote file in the editor)
    /// puts its entry back.
    pub rail_hidden: Vec<String>,
    /// Activities drawing **generic** glyphs in their work pane lists
    /// instead of the Material item icons, keyed by tool id. Material
    /// icons are the default, so an activity is in this set only once
    /// someone turns it off (FEAT-0084); an id that is not in
    /// [`MATERIAL_ICON_TOOLS`] is ignored, since the other activities
    /// have no file- or item-shaped lists to draw.
    #[serde(default)]
    pub material_icons_off: std::collections::BTreeSet<String>,
}

/// The activities whose work-pane lists can draw Material item icons, and
/// so the only ones the Appearance card offers a switch for (FEAT-0084).
/// The Browser joined for its favourites folders and saved logins
/// (CR-0060). The rest - API Client, Terminal, Automation, Tracker,
/// Graphics, Devtools and Logs - have no file- or item-shaped lists.
pub const MATERIAL_ICON_TOOLS: &[&str] = &[
    "scratchpad",
    "editor",
    "git",
    "ssh",
    "containers",
    "db",
    "nosql",
    "redis",
    "s3",
    "queue",
    "analytics",
    "etl",
    "browser",
];

/// A window tab row's height. Taller than it was before CR-0029, where
/// the strip read as cramped beside the toolbar under it.
pub const TAB_HEIGHT_RANGE: std::ops::RangeInclusive<f32> = 28.0..=48.0;
/// An inner strip's. Its own floor, since it is the smaller of the two.
pub const SUB_TAB_HEIGHT_RANGE: std::ops::RangeInclusive<f32> = 22.0..=44.0;

/// The colours a pin may be drawn in: `(id, hex)`. Eight that read on
/// a dark scheme and on a light one; the name each is shown under comes
/// from the locale (`pin-colour-<id>`).
pub const PIN_COLOURS: &[(&str, &str)] = &[
    ("red", "#E54D4D"),
    ("orange", "#E8833A"),
    ("amber", "#D9B02A"),
    ("green", "#3CB371"),
    ("teal", "#2FB3A8"),
    ("blue", "#3F9CEE"),
    ("violet", "#8B5CF6"),
    ("pink", "#E05A9C"),
];

/// The hex for a pin colour id, falling back to the first of
/// [`PIN_COLOURS`] for an id the file does not know.
pub fn pin_colour_hex(id: &str) -> &'static str {
    PIN_COLOURS
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, hex)| *hex)
        .unwrap_or(PIN_COLOURS[0].1)
}

fn default_pin_colour() -> String {
    PIN_COLOURS[0].0.to_string()
}

fn default_tab_height() -> f32 {
    36.0
}

fn default_sub_tab_height() -> f32 {
    30.0
}

impl Appearance {
    /// The window strip's row height, kept inside [`TAB_HEIGHT_RANGE`]
    /// however the file was edited.
    pub fn tab_height(&self) -> f32 {
        self.tab_height
            .clamp(*TAB_HEIGHT_RANGE.start(), *TAB_HEIGHT_RANGE.end())
    }

    /// An inner strip's row height: inside its own range, and never
    /// taller than the window strip's, so the main tabs stay the ones
    /// that read as main (owner's requirement, CR-0029).
    pub fn sub_tab_height(&self) -> f32 {
        self.sub_tab_height
            .clamp(*SUB_TAB_HEIGHT_RANGE.start(), *SUB_TAB_HEIGHT_RANGE.end())
            .min(self.tab_height())
    }

    /// Whether `tool` draws Material item icons. True unless someone has
    /// turned that activity off; an activity outside
    /// [`MATERIAL_ICON_TOOLS`] is always false, so a caller that asks
    /// about one gets generic glyphs rather than a surprise.
    pub fn material_icons(&self, tool: &str) -> bool {
        MATERIAL_ICON_TOOLS.contains(&tool) && !self.material_icons_off.contains(tool)
    }

    /// Turn Material item icons on or off for one activity.
    pub fn set_material_icons(&mut self, tool: &str, on: bool) {
        if on {
            self.material_icons_off.remove(tool);
        } else {
            self.material_icons_off.insert(tool.to_string());
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Updates {
    pub enabled: bool,
    /// "stable" | "beta"
    pub channel: String,
    /// "notify" | "install_on_exit"
    pub when_found: String,
    /// Override of the forge URL (mirror); empty = default.
    pub source: String,
    pub last_check: Option<String>,
    pub skipped_version: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Security {
    /// "vault" | "keyring"
    pub secret_store: String,
    pub relock_after_minutes: u32,
    pub clear_clipboard_after_seconds: u32,
    pub remember_master_password_on_this_pc: bool,
    /// How many months the audit log keeps; 0 keeps every one.
    pub audit_months: u32,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            general: General::default(),
            appearance: Appearance::default(),
            updates: Updates::default(),
            security: Security::default(),
            terminal: Terminal::default(),
            editor: Editor::default(),
            ai: Ai::default(),
            accessibility: Accessibility::default(),
            browser: Browser::default(),
            git: Git::default(),
            containers: Containers::default(),
            queue: Queue::default(),
            automation: Automation::default(),
            tracker: Tracker::default(),
            idm: Idm::default(),
            analytics: Analytics::default(),
            etl: Etl::default(),
            email: Email::default(),
            scratchpad: Scratchpad::default(),
            api: Api::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Terminal {
    /// Shell profile id ("pwsh", "cmd", "git-bash", "wsl:Ubuntu", …); empty = first detected.
    pub default_profile: String,
    pub font_size: f32,
    /// Font id (`hs_ui::fonts`): a bundled id or "system:<family>".
    pub font_family: String,
    pub scrollback: usize,
    pub copy_on_select: bool,
    /// Right-click copies the selection or pastes the clipboard (PuTTY style).
    pub right_click_copy_paste: bool,
    /// Ctrl+click opens URLs and `path:line:col` locations.
    pub link_detection: bool,
    /// Ask PowerShell, bash and zsh to mark their commands (OSC 133).
    pub shell_integration: bool,
    /// Shell profile ids in the order the sidebar lists them. Shells that
    /// are not named here follow, in the order they were detected, so a
    /// newly installed shell appears without the list being rewritten.
    pub shell_order: Vec<String>,
    /// CLI tools the Terminal activity lists below its shells, in order.
    /// Owner's request, 2026-10-19.
    pub cli: Vec<CliProfile>,
}

/// One CLI tool that opens as a terminal: `mysql`, `psql`, `claude`,
/// `opencode` or anything the user adds.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct CliProfile {
    pub id: String,
    pub name: String,
    /// The executable, resolved through PATH/PATHEXT when it starts.
    pub command: String,
    /// Passed to the shell as a command line, so quoting stays the user's.
    pub args: String,
    /// Empty starts in the activity's default folder; `{{workspace}}` is the
    /// workspace folder.
    pub cwd: String,
    /// A sidebar icon key: `terminal`, `database`, `cloud` or `sparkle`.
    pub icon: String,
    pub enabled: bool,
}

impl Default for CliProfile {
    fn default() -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            command: String::new(),
            args: String::new(),
            cwd: String::new(),
            icon: "terminal".into(),
            enabled: true,
        }
    }
}

impl CliProfile {
    /// The line typed into the shell when the profile opens.
    pub fn command_line(&self) -> String {
        let args = self.args.trim();
        if args.is_empty() {
            self.command.trim().to_string()
        } else {
            format!("{} {}", self.command.trim(), args)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Editor {
    pub font_size: f32,
    /// Font id (`hs_ui::fonts`): a bundled id or "system:<family>".
    pub font_family: String,
    /// Right-click copies the selection or pastes the clipboard (PuTTY style).
    pub right_click_copy_paste: bool,
    /// The file in small at the right edge of an editor.
    pub minimap: bool,
    /// Keep earlier versions of a file when it is saved (FEAT-0253).
    pub local_history: bool,
    pub local_history_days: u32,
    /// For all files together.
    pub local_history_mb: u32,
    pub trim_trailing_whitespace: bool,
    pub insert_final_newline: bool,
    /// Reload an unmodified buffer silently when the file changes on disk.
    pub auto_reload: bool,
    /// Lay out a JSON file that arrives on one line (a source map, a
    /// minified payload) when it is opened.
    pub format_minified_on_open: bool,
    /// Start language servers for the languages that have one on `PATH`.
    pub lsp_enabled: bool,
    /// Open the completion list while typing (Ctrl+Space always works).
    pub completion_on_type: bool,
    /// Format Document before a save asked for by hand.
    pub format_on_save: bool,
    /// A formatter command per language. Only one that is switched on is used.
    pub formatters: Vec<LanguageServer>,
    /// The user's own snippets, offered in completion.
    pub snippets: Vec<Snippet>,
    /// Per-language changes to the built-in server table.
    pub language_servers: Vec<LanguageServer>,
    /// Per-adapter changes to the built-in debug adapter table.
    pub debug_adapters: Vec<DebugAdapter>,
    /// How to start Maven for a project that uses it; empty = `mvn` from
    /// PATH. A full path is accepted (quoted when it has spaces).
    /// Owner's requirement, 2026-10-17.
    pub maven_command: String,
    /// How to start Gradle; empty = `gradle` from PATH.
    pub gradle_command: String,
    /// Prefer the project's own `mvnw`/`gradlew` over either of those: the
    /// wrapper pins the version a project expects, so it wins by default.
    pub prefer_wrapper: bool,
    /// Shell profile id for the editor's own terminal ("pwsh", "cmd",
    /// "git-bash", "wsl:Ubuntu", …). Empty means PowerShell 7 where it is
    /// installed, else the Terminal tool's default, else the first shell
    /// detected. Owner's requirement, 2026-10-17.
    pub terminal_profile: String,
}

/// A snippet of the user's (Settings → Editor → Snippets).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Snippet {
    /// `hs_editor::languages::Language::name`.
    pub language: String,
    /// What is typed for it.
    pub prefix: String,
    pub description: String,
    /// `$1`, `${1:name}` and `$0` are its tab stops.
    pub body: String,
}

/// One debug adapter as the user set it (Settings → Editor → Debug
/// Adapters): an empty `command` keeps the built-in one, `args` are split
/// on whitespace (`{port}` stands for the port of a TCP adapter).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct DebugAdapter {
    pub id: String,
    pub command: String,
    pub args: String,
    pub enabled: bool,
}

/// One language's server as the user set it (Settings → Editor →
/// Language Servers): an empty `command` keeps the built-in one, `args`
/// are split on whitespace.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct LanguageServer {
    pub language: String,
    pub command: String,
    pub args: String,
    pub enabled: bool,
}

/// The optional AI assistant (ADR-019): the services it may call. Nothing
/// is sent anywhere until the user adds a provider and asks something.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Ai {
    pub providers: Vec<AiProvider>,
    /// `AiProvider::id` used for a new chat; empty = the first one.
    pub default_provider: String,
    /// How many rounds Cascade may run on its own before it stops and asks.
    pub max_rounds: u32,
    /// The user's changes to the assistant's prompt buttons: their order,
    /// their names, what they ask, and which are hidden. Global rather
    /// than per workspace (owner's rule, 2026-10-23): a prompt is how
    /// someone likes to ask a question, not a property of a project.
    pub prompts: crate::prompts::Prompts,
}

impl Default for Ai {
    fn default() -> Self {
        Self {
            providers: Vec::new(),
            default_provider: String::new(),
            max_rounds: 4,
            prompts: crate::prompts::Prompts::default(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct AiProvider {
    pub id: String,
    pub name: String,
    pub kind: crate::ai::Provider,
    /// Empty = the kind's default endpoint.
    pub base_url: String,
    /// `secret:<ulid>` in the vault, or empty for a local server without one.
    pub api_key: String,
    /// The model a new chat starts with.
    pub model: String,
    /// AWS region (Bedrock only).
    pub region: String,
    /// Azure OpenAI API version (Azure only); empty uses the default.
    pub api_version: String,
    /// `secret:<ulid>` of the AWS secret access key (Bedrock only).
    pub secret_key: String,
    /// How a self-hosted image server is driven (image kinds only).
    pub image: crate::ai::ImageWorkflow,
    /// Whether this provider's model can be sent a picture (chat kinds
    /// only). Auto reads the model's name; see [`crate::ai::VisionSupport`].
    pub vision: crate::ai::VisionSupport,
    /// The fal.ai endpoint chosen for each purpose (fal.ai only).
    pub fal: crate::ai_fal::FalModels,
}

impl AiProvider {
    /// Whether a chat request to this provider, using `model`, may carry a
    /// picture. `model` is the chat's own choice, which may differ from
    /// the provider's default.
    pub fn sends_images(&self, model: &str) -> bool {
        let model = if model.trim().is_empty() {
            self.model.as_str()
        } else {
            model
        };
        self.kind.accepts_images() && self.vision.allows(model)
    }
}

impl Ai {
    /// The provider a new chat uses: the default when it chats, else the
    /// first chat provider.
    pub fn chosen(&self) -> Option<&AiProvider> {
        self.providers
            .iter()
            .find(|p| p.id == self.default_provider && p.kind.chats())
            .or_else(|| self.providers.iter().find(|p| p.kind.chats()))
    }
    /// The providers an assistant may talk to.
    pub fn chat_providers(&self) -> Vec<AiProvider> {
        self.providers
            .iter()
            .filter(|p| p.kind.chats())
            .cloned()
            .collect()
    }
    /// The providers that make pictures (1min.AI and the self-hosted
    /// image servers).
    pub fn image_providers(&self) -> Vec<AiProvider> {
        self.providers
            .iter()
            .filter(|p| p.kind.generates_images())
            .cloned()
            .collect()
    }
}

impl AiProvider {
    pub fn config(&self, model: &str) -> crate::ai::AiConfig {
        crate::ai::AiConfig {
            provider: self.kind,
            base_url: self.base_url.clone(),
            model: if model.is_empty() {
                self.model.clone()
            } else {
                model.to_string()
            },
            region: self.region.clone(),
            api_version: self.api_version.clone(),
            image: self.image.clone(),
        }
    }
}

impl Default for Editor {
    fn default() -> Self {
        Self {
            font_size: 13.0,
            font_family: "jetbrains-mono-nf".into(),
            right_click_copy_paste: true,
            minimap: true,
            local_history: true,
            local_history_days: 30,
            local_history_mb: 200,
            trim_trailing_whitespace: false,
            insert_final_newline: false,
            auto_reload: true,
            format_minified_on_open: true,
            lsp_enabled: true,
            completion_on_type: true,
            format_on_save: false,
            formatters: Vec::new(),
            snippets: Vec::new(),
            language_servers: Vec::new(),
            debug_adapters: Vec::new(),
            terminal_profile: String::new(),
            maven_command: String::new(),
            gradle_command: String::new(),
            prefer_wrapper: true,
        }
    }
}

impl Default for Terminal {
    fn default() -> Self {
        Self {
            default_profile: String::new(),
            font_size: 13.0,
            font_family: "jetbrains-mono-nf".into(),
            scrollback: 10_000,
            copy_on_select: false,
            right_click_copy_paste: true,
            link_detection: true,
            shell_integration: true,
            shell_order: Vec::new(),
            cli: Vec::new(),
        }
    }
}

impl Default for General {
    fn default() -> Self {
        Self {
            startup_workspace: "default".into(),
            restore_tabs: true,
            language: String::new(),
            show_fallback_notice: true,
            guide_hidden: false,
            undo_limit: 20,
            log_level: "info".into(),
            double_shift_search: true,
            notify_done: true,
            notify_done_after: 10,
            health_every: 0,
        }
    }
}

impl Default for Appearance {
    fn default() -> Self {
        Self {
            mode: "dark".into(),
            theme: "dark".into(),
            light_theme: "light".into(),
            ui_font_size: 14.0,
            ui_font: String::new(),
            // Noto Color (owner, 2026-11-30).
            emoji: "noto-color".into(),
            min_tab_width: 140.0,
            min_file_tab_width: 160.0,
            pin_colour: default_pin_colour(),
            tab_height: default_tab_height(),
            sub_tab_height: default_sub_tab_height(),
            tab_gap: 4.0,
            sidebar_width: 260.0,
            sidebar_widths: std::collections::HashMap::new(),
            dock_height: 220.0,
            ui_zoom: 1.0,
            density: "comfortable".into(),
            rail_labels: true,
            rail_coloured: false,
            // On, so turning the colours on gives the contrast this was
            // asked for without a second trip to Settings. The field
            // default comes from here, not from `bool`: the `default` on
            // the *container* is what fills a missing field, and a
            // `#[serde(default)]` on the field itself would quietly make
            // it `false` for everyone who already has a settings file.
            rail_icon_outline: true,
            home_toolbar_labels: false,
            rail_order: Vec::new(),
            rail_hidden: Vec::new(),
            // Empty: Material item icons are on for every activity that
            // has them until someone turns one off (FEAT-0084).
            material_icons_off: std::collections::BTreeSet::new(),
        }
    }
}

impl Default for Updates {
    fn default() -> Self {
        Self {
            enabled: true,
            channel: "stable".into(),
            when_found: "notify".into(),
            source: String::new(),
            last_check: None,
            skipped_version: None,
        }
    }
}

impl Default for Security {
    fn default() -> Self {
        Self {
            secret_store: "vault".into(),
            relock_after_minutes: 15,
            clear_clipboard_after_seconds: 30,
            remember_master_password_on_this_pc: false,
            audit_months: 12,
        }
    }
}

impl Settings {
    /// Load, or return defaults when the file does not exist yet. A file from a
    /// newer build is an error the caller must show.
    pub fn load(path: &Path) -> storage::Result<Self> {
        if !path.exists() {
            return Ok(Self::default());
        }
        let mut s: Settings = storage::read_toml_versioned(path, SCHEMA)?;
        s.schema = SCHEMA;
        Ok(s)
    }

    pub fn save(&self, path: &Path) -> storage::Result<()> {
        storage::write_toml(path, self)
    }
}

#[cfg(test)]
mod tests {

    /// Material item icons are on for the activities that have lists
    /// and meaningless for the rest, and the setting stores only the
    /// exceptions so a fresh install writes nothing (FEAT-0084).
    #[test]
    fn material_icons_are_on_by_default_and_only_for_the_listed_activities() {
        let mut a = Appearance::default();
        assert!(
            a.material_icons_off.is_empty(),
            "nothing written by default"
        );
        for tool in MATERIAL_ICON_TOOLS {
            assert!(a.material_icons(tool), "{tool} starts on");
        }
        for tool in ["logs", "terminal", "automation", "tracker", "api"] {
            assert!(!a.material_icons(tool), "{tool} has no item lists");
        }

        a.set_material_icons("editor", false);
        assert!(!a.material_icons("editor"));
        assert!(
            a.material_icons("git"),
            "one activity off does not affect another"
        );
        assert_eq!(a.material_icons_off.len(), 1);

        a.set_material_icons("editor", true);
        assert!(a.material_icons("editor"));
        assert!(
            a.material_icons_off.is_empty(),
            "back on removes the exception rather than storing a true"
        );

        // Turning an activity off that was never on is not a way in.
        a.set_material_icons("logs", false);
        assert!(!a.material_icons("logs"));
    }

    /// The Browser has its own switch in the Material Icon list, and
    /// turning it off survives a save and load (CR-0060).
    #[test]
    fn the_browser_is_in_the_material_list_and_its_switch_round_trips() {
        assert!(MATERIAL_ICON_TOOLS.contains(&"browser"));
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("settings.toml");
        let mut s = Settings::default();
        assert!(s.appearance.material_icons("browser"), "on by default");
        s.appearance.set_material_icons("browser", false);
        s.save(&p).unwrap();
        let back = Settings::load(&p).unwrap();
        assert!(!back.appearance.material_icons("browser"));
        assert!(back.appearance.material_icons("editor"));
    }
    use super::*;

    #[test]
    fn a_client_certificate_is_for_its_host_and_for_a_port_only_when_it_names_one() {
        let cert = |host: &str| ApiCertificate {
            host: host.into(),
            ..ApiCertificate::default()
        };
        assert!(cert("api.example.com").is_for("API.Example.com", 443));
        assert!(cert(" api.example.com ").is_for("api.example.com", 8443));
        assert!(!cert("api.example.com").is_for("www.example.com", 443));
        assert!(!cert("example.com").is_for("api.example.com", 443));
        assert!(cert("api.example.com:8443").is_for("api.example.com", 8443));
        assert!(!cert("api.example.com:8443").is_for("api.example.com", 443));
        assert!(cert("10.0.0.5:8443").is_for("10.0.0.5", 8443));
        // IPv6: the URL's host comes in brackets, and a bare address has
        // colons that are not a port.
        assert!(cert("[::1]:8443").is_for("[::1]", 8443));
        assert!(!cert("[::1]:8443").is_for("[::1]", 443));
        assert!(cert("::1").is_for("[::1]", 443));
        assert!(!cert("").is_for("", 443));
    }

    #[test]
    fn client_certificates_are_written_only_when_there_are_some() {
        let mut settings = Settings::default();
        let text = toml::to_string(&settings).unwrap();
        assert!(!text.contains("certificates"), "{text}");
        settings.api.certificates.push(ApiCertificate {
            host: "api.example.com".into(),
            cert: "C:/certs/client.pem".into(),
            passphrase: "secret:01ARZ3NDEKTSV4RRFFQ69G5FAV".into(),
            ..ApiCertificate::default()
        });
        let text = toml::to_string(&settings).unwrap();
        let back: Settings = toml::from_str(&text).unwrap();
        assert_eq!(back.api.certificates, settings.api.certificates);
    }

    #[test]
    fn tab_heights_round_trip_and_the_inner_strip_never_outgrows_the_main_one() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("settings.toml");
        let mut s = Settings::default();
        s.appearance.tab_height = 42.0;
        s.appearance.sub_tab_height = 34.0;
        s.save(&p).unwrap();
        let back = Settings::load(&p).unwrap();
        assert_eq!(back.appearance.tab_height(), 42.0);
        assert_eq!(back.appearance.sub_tab_height(), 34.0);

        // An inner strip asked to be taller than the window's is held to
        // the window's, so the main tabs stay the main ones.
        let mut a = Appearance {
            tab_height: 30.0,
            sub_tab_height: 44.0,
            ..Default::default()
        };
        assert_eq!(a.sub_tab_height(), 30.0);

        // And a file edited to something absurd is clamped, not obeyed.
        a.tab_height = 400.0;
        a.sub_tab_height = 1.0;
        assert_eq!(a.tab_height(), *TAB_HEIGHT_RANGE.end());
        assert_eq!(a.sub_tab_height(), *SUB_TAB_HEIGHT_RANGE.start());
    }

    #[test]
    fn defaults_round_trip_and_missing_fields_fill_in() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("settings.toml");
        let s = Settings::default();
        s.save(&p).unwrap();
        assert_eq!(Settings::load(&p).unwrap(), s);
        std::fs::write(&p, "schema = 1\n[appearance]\nmin_tab_width = 200.0\n").unwrap();
        let s2 = Settings::load(&p).unwrap();
        assert_eq!(s2.appearance.min_tab_width, 200.0);
        assert_eq!(s2.appearance.min_file_tab_width, 160.0);
        assert_eq!(s2.appearance.tab_gap, 4.0);
        // The tab heights are new, so a settings file written before
        // them has to come back with the defaults rather than zero.
        assert_eq!(s2.appearance.tab_height, 36.0);
        assert_eq!(s2.appearance.sub_tab_height, 30.0);
        assert_eq!(s2.general.startup_workspace, "default");
        // A file written before the Scratchpad's font setting (CR-0104)
        // and the ETL limits comes back with their defaults.
        assert_eq!(s2.scratchpad.font_family, "fira-code-nf");
        // And before the emoji style (FEAT-0147): Noto Color.
        assert_eq!(s2.appearance.emoji, "noto-color");
        assert_eq!((s2.etl.max_file_mb, s2.etl.max_nodes), (16, 2000));
    }

    /// A settings file written before the outline existed must come back
    /// with it **on**, not with `bool`'s own default.
    ///
    /// The `#[serde(default)]` that fills a missing field is the one on
    /// the *container*, so the value comes from `Appearance::default()`.
    /// Putting the attribute on the field instead would silently hand
    /// everyone `false` - the trap a new `f32` fell into once already.
    #[test]
    fn an_older_settings_file_gains_the_icon_outline_switched_on() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("settings.toml");
        std::fs::write(
            &p,
            "schema = 1
[appearance]
rail_labels = true
rail_coloured = true
",
        )
        .unwrap();
        let s = Settings::load(&p).unwrap();
        assert!(s.appearance.rail_coloured, "the file said so");
        assert!(
            s.appearance.rail_icon_outline,
            "a file written before the field existed must take the struct's default"
        );
    }
    #[test]
    fn a_cli_profile_builds_its_command_line() {
        let mut profile = CliProfile {
            command: "mysql".into(),
            ..Default::default()
        };
        assert_eq!(profile.command_line(), "mysql");
        profile.args = " -u root -p shop ".into();
        assert_eq!(profile.command_line(), "mysql -u root -p shop");
        assert!(
            CliProfile::default().enabled,
            "a new profile is shown unless it is switched off"
        );
    }
}
