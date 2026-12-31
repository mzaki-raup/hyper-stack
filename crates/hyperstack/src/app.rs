//! The application shell (docs/04 §1): top bar, tab strip, environment banner,
//! activity rail + sidebar, main area, bottom dock,
//! status bar, palette, settings, toasts and the vault dialogs.

use hs_ui::tip::TipExt;
use std::collections::HashMap;
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::Color32;
use hs_core::Services;
use hs_core::events::Event;
use hs_core::logging::Logging;
use hs_core::paths::DataDir;
use hs_core::presentation::{self, shown};
use hs_core::runtime::EguiWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, DragItem, OpenRequest, ToastLevel, ToolContext, ToolFactory};
use hs_core::workspace::Registry;
use hs_ui::dialog::{self, DialogResult, PasswordDialogState, PasswordLabels};
use hs_ui::env_banner::EnvBanner;
use hs_ui::palette::{self, PaletteItem, PaletteLabels, PaletteMode, PaletteState};
use hs_ui::tabs::{TabMenuAction, TabStrip, TabStripLabels};
use hs_ui::theme::Theme;
use hs_ui::toast::Toasts;
use secrecy::SecretString;

use crate::bootstrap;
use crate::dock::{self, DockState};
use crate::launcher::{self, LauncherState};
use crate::settings_ui::{self, SettingsEffect, SharedSettings};
use crate::tabspace::TabSpace;
use crate::tools::home::{HomeRequest, SharedHome};

/// The workspace create/delete modal.
#[derive(Default)]
enum WorkspaceDialog {
    #[default]
    None,
    New {
        name: String,
        /// Workspace to seed environments and connections from, by name.
        /// `None` starts empty.
        copy_from: Option<String>,
        /// Logo file the user picked, copied into the workspace on create.
        icon: Option<std::path::PathBuf>,
    },
    ConfirmDelete {
        name: String,
        delete_files: bool,
    },
}

/// An `egui` image for a logo file, read as bytes and decoded by the installed
/// PNG/SVG loaders. The cache key carries the file's size and mtime so replacing the
/// logo shows the new image instead of the cached old one.
/// Returns `None` when the file is missing or unreadable.
///
/// The title bar, Home and Settings ask for it on every frame they draw,
/// so the file is not read on every frame (BUG-0080): see [`logo_bytes`].
pub(crate) fn logo_image(path: &std::path::Path) -> Option<egui::Image<'static>> {
    let (uri, bytes) = logo_bytes(path, Instant::now())?;
    Some(egui::Image::from_bytes(uri, bytes))
}

/// How long a logo is drawn from memory before its file is looked at
/// again. A replaced logo shows within this; nothing else waits on it.
const LOGO_RECHECK: Duration = Duration::from_secs(1);

/// A logo file as it was when last looked at.
struct LogoEntry {
    checked: Instant,
    /// The file's time and size; `None` when it was not there.
    stamp: Option<(Option<std::time::SystemTime>, u64)>,
    image: Option<(String, egui::load::Bytes)>,
}

thread_local! {
    /// Logos by file. Only the UI thread draws them.
    static LOGOS: std::cell::RefCell<HashMap<std::path::PathBuf, LogoEntry>> =
        std::cell::RefCell::new(HashMap::new());
    /// Which file is each workspace folder's logo, and when that was asked.
    static WS_LOGO_FILES: std::cell::RefCell<HashMap<std::path::PathBuf, (Instant, Option<std::path::PathBuf>)>> =
        std::cell::RefCell::new(HashMap::new());
}

/// A logo's uri and bytes, from memory. The file is looked at (one
/// `metadata` call) at most once in [`LOGO_RECHECK`], and read again only
/// when its time or size changed; `now` is a parameter for the test.
fn logo_bytes(path: &std::path::Path, now: Instant) -> Option<(String, egui::load::Bytes)> {
    LOGOS.with(|logos| {
        let mut logos = logos.borrow_mut();
        if let Some(entry) = logos.get(path)
            && now.saturating_duration_since(entry.checked) < LOGO_RECHECK
        {
            return entry.image.clone();
        }
        let stamp = std::fs::metadata(path)
            .ok()
            .map(|m| (m.modified().ok(), m.len()));
        if let Some(entry) = logos.get_mut(path)
            && stamp.is_some()
            && entry.stamp == stamp
        {
            entry.checked = now;
            return entry.image.clone();
        }
        let image = stamp.and_then(|(modified, _)| {
            let bytes = std::fs::read(path).ok()?;
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            bytes.hash(&mut hasher);
            let content_hash = hasher.finish();
            let modified = modified
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_millis())
                .unwrap_or(0);
            let uri = format!(
                "{}?v={modified}-{}-{content_hash:x}",
                path.display().to_string().replace('\\', "/"),
                bytes.len()
            );
            Some((uri, egui::load::Bytes::from(bytes)))
        });
        logos.insert(
            path.to_path_buf(),
            LogoEntry {
                checked: now,
                stamp,
                image: image.clone(),
            },
        );
        image
    })
}

/// The workspace logo image for a workspace folder, if it has one. Which
/// file that is (up to eight `icon.<ext>` names tried) is asked of the
/// disk at most once in [`LOGO_RECHECK`] too.
pub(crate) fn ws_logo_image(root: &std::path::Path) -> Option<egui::Image<'static>> {
    let now = Instant::now();
    let file = WS_LOGO_FILES.with(|files| {
        let mut files = files.borrow_mut();
        if let Some((checked, file)) = files.get(root)
            && now.saturating_duration_since(*checked) < LOGO_RECHECK
        {
            return file.clone();
        }
        let file = hs_core::workspace::workspace_icon_file(root);
        files.insert(root.to_path_buf(), (now, file.clone()));
        file
    })?;
    logo_image(&file)
}

// How big a workspace mark is drawn beside its name. The logo is what
// says which project you are in, so it is large enough to recognise at a
// glance and centred on the text. Owner's rule, 2026-10-23.
/// The title bar's workspace button.
pub(crate) const WS_MARK_TITLE: f32 = 22.0;
/// A menu or combo row that names a workspace.
pub(crate) const WS_MARK_ROW: f32 = 20.0;
/// The Workspaces list, where the logo is the point of the row.
pub(crate) const WS_MARK_LIST: f32 = 34.0;

/// What a click on a workspace row in the switcher menu asked for.
enum WsRow {
    Switch,
    Delete,
}

/// A workspace row in the switcher menu. Tall enough to be a comfortable
/// target along its whole length, which is the point of it being one row
/// rather than a label beside an icon.
const WS_MENU_ROW_H: f32 = 26.0;
/// The slice of a row the Delete button owns.
const WS_MENU_TRASH_W: f32 = 24.0;
/// The gap each end of a row, and between the logo and the name.
const WS_MENU_PAD: f32 = 8.0;
/// A ceiling on the measured width, so one pathological name cannot
/// stretch the menu across the window.
const WS_MENU_MAX: f32 = 420.0;

/// How wide the switcher menu has to be: the longest name laid out in
/// full, plus the logo, the padding each end and the room the Delete
/// button needs on the right (owner's request, 2026-10-24).
///
/// Measured rather than left to egui, which sized the popup from a row
/// whose Delete button claimed every pixel going and left most of the
/// menu empty.
fn ws_menu_width(ui: &egui::Ui, names: &[String], can_delete: bool, new_label: &str) -> f32 {
    let font = egui::FontId::proportional(14.0);
    let text_w = |t: &str, f: egui::FontId| {
        ui.fonts_mut(|fonts| {
            fonts
                .layout_no_wrap(t.to_string(), f, egui::Color32::WHITE)
                .size()
                .x
        })
    };
    let widest = names
        .iter()
        .map(|n| text_w(n, font.clone()))
        .fold(0.0_f32, f32::max);
    let rows = WS_MENU_PAD
        + WS_MARK_ROW
        + WS_MENU_PAD
        + widest
        + if can_delete {
            WS_MENU_PAD + WS_MENU_TRASH_W
        } else {
            WS_MENU_PAD
        };
    // New Workspace… is a plain menu item and must not be the thing that
    // wraps, so it is part of the measurement.
    let new_item = text_w(&format!("x {new_label}"), font) + 2.0 * WS_MENU_PAD;
    rows.max(new_item).min(WS_MENU_MAX)
}

/// A workspace's logo at `size`, or its lettered tile (CR-0082).
/// Inside a horizontal row egui centres both on the text beside them.
pub(crate) fn ws_mark(
    ui: &mut egui::Ui,
    name: &str,
    logo: Option<egui::Image<'static>>,
    size: f32,
) {
    match logo {
        Some(img) => {
            ui.add(
                img.fit_to_exact_size(egui::vec2(size, size))
                    .corner_radius(4.0),
            );
        }
        None => {
            hs_ui::lettered::tile(ui, name, size);
        }
    }
}

/// A workspace's mark for a dropdown row or closed box (CR-0081): its
/// logo, or its lettered tile (CR-0082), at the row size.
pub(crate) fn ws_dropdown_mark(
    name: &str,
    logo: Option<egui::Image<'static>>,
) -> hs_ui::form::Mark {
    match logo {
        Some(img) => hs_ui::form::Mark::image(img.corner_radius(4.0)),
        None => hs_ui::form::Mark::tile(name),
    }
    .sized(WS_MARK_ROW)
}

/// An environment's mark for a dropdown row or closed box (CR-0081): its
/// tier's glyph and colour, the red shield when protected (FEAT-0106);
/// `None` (no environment) is the muted environment glyph.
pub(crate) fn env_dropdown_mark(
    theme: &hs_ui::theme::Theme,
    env: Option<&hs_core::environments::Environment>,
) -> hs_ui::form::Mark {
    match env {
        Some(e) => {
            let (glyph, colour) = hs_ui::envmark::env_mark(e, theme);
            hs_ui::form::Mark::glyph(glyph, Some(colour))
        }
        None => hs_ui::form::Mark::glyph(hs_ui::icons::ENVIRONMENT, Some(theme.text_muted)),
    }
}

/// The application icon, shown beside the name in the top bar.
fn app_logo() -> egui::Image<'static> {
    egui::Image::from_bytes(
        "bytes://hyperstack-logo.png",
        include_bytes!("../../../assets/icon/hyperstack-64.png").as_slice(),
    )
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum VaultDialog {
    None,
    Create,
    Unlock,
    ChangeMaster,
}

/// What the shell asked a native file dialog for; the answer meets it
/// again in `take_file_answer` (BUG-0098).
enum ShellAsk {
    /// The folder of the project being added in Settings → Editor.
    NewProject,
    ImportEnvironment,
    ExportEnvironment {
        name: String,
        rows: Vec<tool_api::env_export::Row>,
        format: tool_api::env_export::Format,
        omitted: usize,
    },
    ExportSettings,
    ImportSettings,
    /// The OpenSSH config whose hosts become connections (FEAT-0261).
    ImportSshConfig,
    /// The DBeaver `data-sources.json` whose connections are imported
    /// (FEAT-0264).
    ImportDbeaver,
    /// Where to save the snip; a cancel leaves it on the clipboard.
    Snip(egui::ColorImage),
}

/// What the blocking pool did with a file the shell asked for
/// (BUG-0166): `take_file_answer` hands the file's work over, and
/// `take_file_work` applies this on a later frame.
enum ShellLanded {
    /// A file was written: the toast that says so, or why not.
    Written(Result<String, String>),
    /// An environment file read and parsed: its name and rows.
    Environment(Result<(String, Vec<tool_api::model::Kv>), String>),
    /// A settings file read.
    Settings(Result<Box<hs_core::portable::Bundle>, String>),
    /// An OpenSSH config read: the hosts it names.
    SshHosts(Result<Vec<hs_ssh::openssh::Host>, String>),
    /// A DBeaver `data-sources.json` read: its database connections.
    DbConnections(Result<tool_db::dbeaver::Import, String>),
}

/// Settings export/import waits for the master password first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PortableDialog {
    None,
    Export,
    Import,
}

/// A workspace's tabs, kept alive while another workspace is in front.
///
/// Switching workspaces used to drop the whole `TabSpace` and rebuild
/// the target's from its saved layout - every tool with it. A browser
/// tab lost its session, an SSH tab its shell, a database tab its
/// connection, and switching back got a fresh copy of each that had to
/// log in again (owner's report, 2026-10-29). Now the leaving
/// workspace's space is parked here, tools and all, and taken back out
/// when the workspace is returned to. A parked tool is never drawn, so
/// it holds exactly the state it had, and the browser host keeps its
/// web views hidden rather than destroyed because the tool - and its
/// entry in the hub - is still alive.
struct ParkedWorkspace {
    tabs: TabSpace,
    group: Option<String>,
    sidebar_open: bool,
    dock_open: bool,
}

pub struct HyperStackApp {
    services: Services,
    registry: Registry,
    factories: Vec<Box<dyn ToolFactory>>,
    theme: Theme,
    tabs: TabSpace,
    /// Tabs of the workspaces that are not in front, by workspace name.
    parked: HashMap<String, ParkedWorkspace>,
    /// The component whose tabs the strip shows (a factory id); the rail switches it.
    group: Option<String>,
    window_state: crate::window_state::WindowState,
    window_poll: Instant,
    /// When presentation mode last looked at the connections' names.
    names_learned: Instant,
    launcher: LauncherState,
    palette: PaletteState,
    /// Shift pressed twice on its own opens Search Everywhere (FEAT-0182).
    double_shift: hs_core::shortcuts::DoubleTap,
    /// The palette's list as it was last built, with its mode and when:
    /// built when the palette opens and once a second while it stays
    /// open, not on every frame (BUG-0093).
    palette_list: Option<(PaletteMode, Instant, Vec<PaletteItem>)>,
    /// What every tool has saved, for Quick Open and Search Everywhere
    /// (FEAT-0224): the list last read, and the reading the palette's
    /// opening started.
    saved: Vec<crate::saved::Saved>,
    saved_reading: Option<hs_core::runtime::Offload<Vec<crate::saved::Saved>>>,
    toasts: Toasts,
    /// What a background command (a registry sign-in, a `helm repo
    /// add`) said. Filled on a worker and drained into `toasts` at
    /// frame start, because a toast may only be pushed from the UI
    /// thread (ADR-013).
    background_said: std::sync::Arc<parking_lot::Mutex<Vec<(ToastLevel, String)>>>,
    /// Which ends of work are told while another window is in front.
    away: crate::away::Away,
    /// The native file dialog the shell asked for and what it was for;
    /// the answer is taken at the start of a frame (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<ShellAsk>,
    /// The files the shell is reading or writing off the UI thread
    /// (BUG-0166).
    file_work: Vec<hs_core::runtime::Offload<ShellLanded>>,
    /// Logos and icons picked in Settings, being copied off the UI thread:
    /// the toast to show, and whether it is the workspace's logo.
    copies: Vec<(hs_core::runtime::Offload<Result<String, String>>, bool)>,
    settings_ui: SharedSettings,
    dock: DockState,
    dock_open: bool,
    sidebar_open: bool,
    /// An inner tab has the window (FEAT-0198): the title bar keeps the
    /// logo, Snip, Read Aloud and Restore; the row of inner tabs and the
    /// tab's content are drawn, and nothing else. Not kept across a
    /// restart.
    maximized: bool,
    status: String,
    logging: Logging,
    vault_dialog: VaultDialog,
    password: PasswordDialogState,
    /// A master password being worked on off the UI thread: the vault
    /// created, unlocked or re-keyed (BUG-0084).
    vault_work: Option<crate::vault_work::VaultWork>,
    /// The same for the unlock that an export or import asks for.
    portable_work: Option<crate::vault_work::VaultWork>,
    confirm_close: Option<u64>,
    /// Settings -> Editor -> Project List -> Remove From List: the
    /// project waiting on a yes, as (id, name). The folder is never
    /// touched - see the dialog body.
    confirm_remove_project: Option<(String, String)>,
    /// Remove From List on a Git repository, awaiting the owner's yes.
    confirm_remove_repo: Option<(String, String)>,
    /// Remove From List on a saved connection, from an activity's
    /// sidebar (FEAT-0094): (id, name). Unlike a project or repository,
    /// this deletes the profile and its vault credentials.
    confirm_remove_connection: Option<(String, String)>,
    /// Connections removed a moment ago, while their toast still offers
    /// Undo (FEAT-0262): the profile is out of the list, its secrets
    /// are still in the vault, and `settle_held_connections` takes
    /// those out once the toast is gone.
    held_connections: Vec<(Instant, hs_core::connections::HeldRemoval)>,
    /// The hosts read from an OpenSSH config, awaiting the owner's yes
    /// (FEAT-0261).
    ssh_import: Option<Vec<hs_ssh::openssh::Host>>,
    /// Database connections read from a DBeaver file, waiting for a yes
    /// (FEAT-0264), with how many the file held that cannot be imported.
    db_import: Option<(Vec<tool_db::dbeaver::Found>, usize)>,
    /// Home's Recent menu (CR-0067), awaiting a yes: `Some(i)` removes
    /// closed tab `i`, `None` clears Recent.
    confirm_forget_closed: Option<Option<usize>>,
    last_input: Instant,
    /// When a secret copied from Settings → Security leaves the clipboard.
    clear_clipboard_at: Option<Instant>,
    last_layout_save: Instant,
    /// Hash of the tab states last written, so tool inputs that change
    /// without touching the strip (a devtools field, an API draft) are
    /// persisted too (polled every few seconds).
    layout_fingerprint: u64,
    layout_dirty_since: Option<Instant>,
    /// The open workspace's `workspace.toml` has a changed rail/sidebar
    /// preference (a sidebar drag, mostly) waiting for the layout save.
    meta_dirty: bool,
    pending_actions: Vec<Action>,
    /// The Notes menu of the header band (FEAT-0242).
    notes_menu: crate::tools::note_links::NotesMenu,
    fallback_notice_open: bool,
    first_frame_done: bool,
    /// The CJK fallback font has been installed, or there is none
    /// (BUG-0105).
    fallback_fonts_installed: bool,
    confirm_revert: bool,
    workspace_dialog: WorkspaceDialog,
    update_badge: Option<String>,
    notifications_open: bool,
    notifications_opened_this_frame: bool,
    /// Clear All was asked for and waits on its confirmation (CR-0067).
    confirm_clear_notifications: bool,
    home: SharedHome,
    tts: hs_core::tts::Tts,
    portable: PortableDialog,
    /// Where the active tab's content was drawn this frame, for Snip.
    main_rect: egui::Rect,
    /// The tab the drag that is on came from, kept while other tabs are
    /// brought to the front under it (FEAT-0223).
    drag_from: Option<Option<u64>>,
    /// A URL to open in the browser at the end of the frame (Print…).
    pending_open_url: Option<String>,
    browser_hub: tool_browser::SharedBrowser,
    browser_host: crate::browser_host::BrowserHost,
    mail_view: crate::mail_view::MailView,
    /// A thumbnail of the active tab's pane was asked for this frame, and
    /// which tab it is of. The picture arrives on the next frame, by which
    /// time the active tab could have changed. Owner's requirement,
    /// 2026-10-17.
    thumb_wanted: Option<u64>,
    /// A thumbnail being cropped, shrunk and encoded off the UI thread.
    thumb_work: Option<ThumbWork>,
    /// The layout, the window's place and the settings, written in order
    /// off the UI thread (BUG-0091).
    saver: crate::saver::Saver,
    /// A workspace picked to open, and whether the frame that says so has
    /// been drawn. Opening one loads its files and builds every tab it
    /// had, in one frame; that frame comes after the one that says
    /// "Opening <name>…", so the window explains the wait it is about to
    /// have (BUG-0091).
    switching: Option<(String, bool)>,
    /// The last picture of each tab, as an egui image URI.
    thumbs: std::collections::HashMap<u64, String>,
    /// When the last thumbnail was taken, so this costs a screenshot every
    /// few seconds rather than every frame.
    thumb_at: Option<f64>,
    /// A screenshot was requested; crop to the tab (`false`) or keep the window.
    snip: Option<Snip>,
}

impl HyperStackApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        paths: DataDir,
        logging: Logging,
        open: Vec<std::path::PathBuf>,
    ) -> Self {
        hs_ui::fonts::prefetch_system_fonts();
        {
            // The CJK fallback is read on the scan thread; a frame installs
            // it once it has been looked for (BUG-0105).
            let ctx = cc.egui_ctx.clone();
            hs_ui::fonts::wake_when_fallback_read(move || ctx.request_repaint());
        }
        hs_term::shells::prefetch();
        hs_ui::icons::install_fonts(&cc.egui_ctx);
        hs_ui::icons::install_image_loaders(&cc.egui_ctx);
        let waker = Arc::new(EguiWaker(cc.egui_ctx.clone()));
        {
            // A pane waiting for the shells is drawn again when they are
            // found, not on a timer.
            let ctx = cc.egui_ctx.clone();
            hs_term::shells::wake_when_found(move || ctx.request_repaint());
        }
        let boot = match bootstrap::services(paths, waker, KdfParams::DEFAULT) {
            Ok(b) => b,
            Err(e) => {
                tracing::error!("bootstrap failed: {e}");
                panic!("HyperStack could not start: {e}");
            }
        };
        let services = boot.services;
        logging.redactor.follow(services.audit.redactor());
        {
            let audit = services.audit.clone();
            let keep = services.settings.read().security.audit_months;
            services.runtime.handle().spawn_blocking(move || {
                if let Err(e) = audit.prune(keep) {
                    tracing::warn!("old audit records not removed: {e}");
                }
            });
        }
        hs_core::file_dialog::install(services.runtime.clone());
        hs_ui::theme::sync_system(&cc.egui_ctx);
        let theme = Theme::from_settings(&services.settings.read().appearance);
        hs_ui::theme::install(&cc.egui_ctx, &services.settings.read().appearance);
        hs_ui::fonts::install(&cc.egui_ctx, &font_choice(&services));
        hs_ui::emoji::install(&cc.egui_ctx, emoji_style(&services));
        hs_ui::scroll::install(&cc.egui_ctx);
        // `{{name}}` references show their value on hover in every shared
        // field and editor (owner, 2026-11-07).
        hs_ui::varpeek::install(&cc.egui_ctx, &services);
        hs_ui::theme::apply_font_size(
            &cc.egui_ctx,
            services.settings.read().appearance.ui_font_size,
        );
        cc.egui_ctx
            .set_zoom_factor(services.settings.read().appearance.ui_zoom);

        {
            let level = services.settings.read().general.log_level.clone();
            if !logging.set_filter(&level) {
                tracing::warn!("log level {level:?} could not be applied");
            }
        }
        let settings_hub = SharedSettings::default();
        let home_hub = SharedHome::default();
        let browser_hub = crate::browser_host::new_hub();
        let graphics_hub = tool_graphics::GraphicsHub::shared(&services);
        let factories = crate::tools::factories(
            settings_hub.clone(),
            home_hub.clone(),
            browser_hub.clone(),
            graphics_hub,
        );
        home_hub.lock().tools = factories.iter().map(|f| f.descriptor().clone()).collect();
        home_hub.lock().guide = guide_due(&services);
        settings_hub.lock().state.ai.activity_icons = factories
            .iter()
            .map(|f| (f.descriptor().id, f.descriptor().icon))
            .collect();
        settings_hub.lock().state.rail_tools = factories
            .iter()
            .map(|f| {
                (
                    f.descriptor().id.to_string(),
                    services.t(f.descriptor().title_key),
                )
            })
            .collect();
        let mut app = Self {
            thumb_wanted: None,
            thumb_work: None,
            saver: crate::saver::Saver::new(&services.runtime),
            switching: None,
            thumb_at: None,
            thumbs: std::collections::HashMap::new(),
            fallback_notice_open: services.paths.fallback_reason.is_some()
                && services.settings.read().general.show_fallback_notice,
            dock_open: false,
            sidebar_open: true,
            maximized: false,
            services,
            registry: boot.registry,
            factories,
            theme,
            tabs: TabSpace::new(),
            parked: HashMap::new(),
            group: None,
            window_state: crate::window_state::WindowState::default(),
            window_poll: Instant::now(),
            names_learned: Instant::now(),
            launcher: LauncherState::default(),
            palette: PaletteState::default(),
            double_shift: Default::default(),
            palette_list: None,
            saved: Vec::new(),
            saved_reading: None,
            toasts: Toasts::default(),
            background_said: Default::default(),
            away: Default::default(),
            file_ask: Default::default(),
            file_work: Vec::new(),
            copies: Vec::new(),
            settings_ui: settings_hub,
            dock: DockState::default(),
            status: String::new(),
            logging,
            vault_dialog: VaultDialog::None,
            password: PasswordDialogState::default(),
            vault_work: None,
            portable_work: None,
            confirm_close: None,
            confirm_remove_project: None,
            confirm_remove_repo: None,
            confirm_remove_connection: None,
            held_connections: Vec::new(),
            ssh_import: None,
            db_import: None,
            confirm_forget_closed: None,
            last_input: Instant::now(),
            clear_clipboard_at: None,
            last_layout_save: Instant::now(),
            layout_fingerprint: 0,
            layout_dirty_since: None,
            meta_dirty: false,
            pending_actions: Vec::new(),
            notes_menu: Default::default(),
            first_frame_done: false,
            fallback_fonts_installed: false,
            confirm_revert: false,
            workspace_dialog: WorkspaceDialog::None,
            update_badge: None,
            notifications_open: false,
            notifications_opened_this_frame: false,
            confirm_clear_notifications: false,
            home: home_hub,
            tts: hs_core::tts::Tts::new(),
            portable: PortableDialog::None,
            main_rect: egui::Rect::NOTHING,
            drag_from: None,
            pending_open_url: None,
            browser_hub,
            browser_host: crate::browser_host::BrowserHost::default(),
            mail_view: Default::default(),
            snip: None,
        };
        if let Some(e) = boot.settings_error {
            app.toasts.push(ToastLevel::Warning, e);
        }
        app.status = app.services.t("status-ready");
        app.restore_layout();
        app.vault_dialog = if app.services.secrets.exists() {
            VaultDialog::Unlock
        } else {
            VaultDialog::Create
        };
        app.password.reset();
        app.maybe_auto_check_updates();
        // Files and folders from the command line open in the editor;
        // pictures in the graphics tool, as the editor itself sends them
        // (BUG-0057).
        for p in open {
            let tool = crate::drops::opener(&p);
            let uri = p.to_string_lossy().to_string();
            app.open_tool(tool, Some(OpenRequest::File { uri, line: None }));
        }
        app
    }

    /// Daily automatic check (docs/09 §5.2), unless disabled.
    fn maybe_auto_check_updates(&mut self) {
        let (enabled, last, channel, source, skipped) = {
            let st = self.services.settings.read();
            (
                st.updates.enabled,
                st.updates.last_check.clone(),
                st.updates.channel.clone(),
                st.updates.source.clone(),
                st.updates.skipped_version.clone(),
            )
        };
        if !enabled {
            return;
        }
        let due = match last
            .as_deref()
            .and_then(|l| chrono::DateTime::parse_from_rfc3339(l).ok())
        {
            Some(t) => {
                chrono::Utc::now().signed_duration_since(t.with_timezone(&chrono::Utc))
                    > chrono::Duration::hours(24)
            }
            None => true,
        };
        if due {
            self.services.updater.check(
                hs_core::update::Channel::from_setting(&channel),
                Some(source),
                skipped,
            );
        }
    }

    fn start_update_check(&mut self) {
        let (channel, source, skipped) = {
            let st = self.services.settings.read();
            (
                st.updates.channel.clone(),
                st.updates.source.clone(),
                st.updates.skipped_version.clone(),
            )
        };
        self.services.updater.check(
            hs_core::update::Channel::from_setting(&channel),
            Some(source),
            skipped,
        );
    }

    /// Reacts to status changes of the updater once per frame.
    fn poll_updater(&mut self, ctx: &egui::Context) {
        use hs_core::updater::UpdateStatus;
        match self.services.updater.status() {
            UpdateStatus::Checking => ctx.request_repaint_after(Duration::from_millis(300)),
            UpdateStatus::UpToDate { checked_at } => {
                let stale = self.services.settings.read().updates.last_check.as_deref()
                    != Some(checked_at.as_str());
                if stale {
                    self.services.settings.write().updates.last_check = Some(checked_at);
                    let _ = self.services.save_settings();
                }
                self.update_badge = None;
            }
            UpdateStatus::Available { candidate, .. } => {
                let v = candidate.version.to_string();
                if self.update_badge.as_deref() != Some(v.as_str()) {
                    self.update_badge = Some(v.clone());
                    self.toasts.push(
                        ToastLevel::Info,
                        self.services
                            .i18n
                            .t_args("update-toast-available", &[("version", &v)]),
                    );
                    self.services.settings.write().updates.last_check =
                        Some(chrono::Utc::now().to_rfc3339_opts(chrono::SecondsFormat::Secs, true));
                    let _ = self.services.save_settings();
                }
            }
            UpdateStatus::Downloading { .. } => {
                ctx.request_repaint_after(Duration::from_millis(250))
            }
            UpdateStatus::Ready { .. } => {
                let on_exit = self.services.settings.read().updates.when_found == "install_on_exit";
                if on_exit && ctx.input(|i| i.viewport().close_requested()) {
                    self.install_update(ctx);
                }
            }
            _ => {}
        }
    }

    fn install_update(&mut self, ctx: &egui::Context) {
        use hs_core::updater::UpdateStatus;
        if let UpdateStatus::Ready { version, path } = self.services.updater.status() {
            self.save_layout_now();
            match self.services.updater.install(&path, &version) {
                // The new version is already up and waiting for this pid:
                // a slow exit here is what made it give up and open
                // beside us (owner's report, 2026-10-25).
                Ok(()) => {
                    arm_shutdown_watchdog();
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close)
                }
                Err(e) => self.toasts.push(ToastLevel::Error, e),
            }
        }
    }

    /// Index into `self.factories`, so callers can borrow the factory and
    /// `self.tabs` at the same time (disjoint fields).
    fn factory_index(&self, id: &str) -> Option<usize> {
        self.factories.iter().position(|f| f.descriptor().id == id)
    }

    fn restore_layout(&mut self) {
        let mut layout = self.services.workspace.read().load_layout();
        // Home and Settings are pinned app surfaces, not workspace tabs.
        // Remove them and the legacy Welcome tab from saved layouts before
        // restoring; they are re-created below.
        layout
            .tabs
            .retain(|t| !is_mandatory(&t.tool) && t.tool != "hello");
        if layout
            .active
            .is_some_and(|a| !layout.tabs.iter().any(|t| t.id == a))
        {
            layout.active = layout.tabs.first().map(|t| t.id);
        }
        let restore_tabs = self.services.settings.read().general.restore_tabs;
        restore_saved(
            &mut self.tabs,
            &layout,
            &self.factories,
            &self.services,
            restore_tabs,
        );
        // Home is in front at start and after a change of workspace,
        // whatever tab was in front when the layout was saved (CR-0120,
        // CR-0121): the tabs are restored behind it.
        let restored_active = None;
        self.sidebar_open = layout.sidebar_open || layout.tabs.is_empty();
        self.dock_open = layout.dock_open;
        self.ensure_mandatory_tabs(restored_active);
        self.group = self
            .active_factory()
            .as_deref()
            .map(|f| group_of(f).to_string());
    }

    /// Home and Settings are present in every workspace, pinned, once. They
    /// are app surfaces, not part of the workspace's saved layout. Opening
    /// them must not steal focus from a restored work tab; on an empty
    /// layout Home is the landing tab.
    fn ensure_mandatory_tabs(&mut self, restored_active: Option<u64>) {
        for fid in MANDATORY {
            let ids: Vec<u64> = self
                .tabs
                .tabs
                .iter()
                .filter(|t| t.factory_id == *fid)
                .map(|t| t.id)
                .collect();
            for id in ids.iter().skip(1) {
                self.tabs.close(*id);
            }
            let id = ids.first().copied().or_else(|| {
                let i = self.factory_index(fid)?;
                Some(
                    self.tabs
                        .open(self.factories[i].as_ref(), &self.services, None),
                )
            });
            if let Some(id) = id {
                self.tabs.set_pinned(id, true);
            }
        }
        // Home sits first in the strip, Settings right after it.
        for (want, fid) in MANDATORY.iter().enumerate() {
            if let Some(at) = self.tabs.tabs.iter().position(|t| t.factory_id == *fid)
                && at != want
                && want < self.tabs.tabs.len()
            {
                self.tabs.reorder(at, want);
            }
        }
        let landing = restored_active.or_else(|| {
            self.tabs
                .tabs
                .iter()
                .find(|t| t.factory_id == "home")
                .map(|t| t.id)
        });
        if let Some(active) = landing {
            self.tabs.activate(active);
        }
    }

    /// Factory id of the active tab.
    /// Whether the tab in front shows a row of inner tabs, one of which
    /// can be maximized to the window (FEAT-0198). A main tab cannot.
    fn can_maximize(&self) -> bool {
        self.tabs
            .active
            .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
            .is_some_and(|t| !(t.home && t.tool.home_is_dashboard()) && t.tool.inner_tabs())
    }

    fn active_factory(&self) -> Option<String> {
        self.tabs
            .active
            .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
            .map(|t| t.factory_id.clone())
    }

    /// Ids of the tabs in the current group, in strip order.
    fn group_tab_ids(&self) -> Vec<u64> {
        self.tabs
            .tabs
            .iter()
            .filter(|t| {
                self.group
                    .as_deref()
                    .is_none_or(|g| group_of(&t.factory_id) == g)
            })
            .map(|t| t.id)
            .collect()
    }

    /// Show one component's tabs: keep the active tab if it belongs there,
    /// else activate the group's most recent tab, else open a fresh one.
    fn select_group(&mut self, factory_id: &str) {
        let factory_id = group_of(factory_id);
        self.group = Some(factory_id.to_string());
        if self.active_factory().as_deref().map(group_of) == Some(factory_id) {
            return;
        }
        match self.group_tab_ids().last().copied() {
            Some(id) => self.tabs.activate(id),
            None => self.open_tool(factory_id, None),
        }
    }

    /// After a close or a restore the active tab may sit outside the group.
    fn ensure_active_in_group(&mut self) {
        let Some(g) = self.group.clone() else { return };
        if self.active_factory().as_deref().map(group_of) == Some(g.as_str()) {
            return;
        }
        match self.group_tab_ids().last().copied() {
            Some(id) => self.tabs.activate(id),
            None => self.tabs.active = None,
        }
    }

    /// Let the active tab's tool run `cmd`; whether it took it.
    fn active_tool_runs(&mut self, cmd: &str) -> bool {
        let Some(a) = self.tabs.active else {
            return false;
        };
        let env = self.services.environments.read().active.clone();
        let mut actions = Vec::new();
        let mut ran = false;
        if let Some(t) = self.tabs.get_mut(a) {
            let mut cx = ToolContext {
                services: &self.services,
                tab_id: a,
                env_id: env.as_deref(),
                actions: &mut actions,
                is_home: false,
            };
            ran = crate::stall::timed(&t.factory_id, "command", || {
                t.tool.run_command(cmd, &mut cx)
            });
        }
        self.pending_actions.extend(actions);
        ran
    }

    /// The activities this workspace shows on its rail, in its order,
    /// without the two fixed entries (Home above them, Settings below).
    fn rail_tools(&self) -> Vec<&'static str> {
        let s = &self.services;
        let prefs = {
            let st = s.settings.read();
            s.workspace.read().meta.rail_prefs(&st.appearance)
        };
        let ids: Vec<&'static str> = self.factories.iter().map(|f| f.descriptor().id).collect();
        rail_order(&ids, &prefs.order)
            .into_iter()
            .filter(|id| !prefs.hidden.iter().any(|h| h == id))
            .collect()
    }

    /// Alt+PageDown / Alt+PageUp: the next or the previous activity on the
    /// rail, top to bottom and round again - Home, the activities this
    /// workspace shows, Settings. It is the rail's own click, so an
    /// activity with no tab yet opens its first one.
    fn cycle_activity(&mut self, step: i32) {
        let mut rail = vec!["home"];
        rail.extend(self.rail_tools());
        rail.push("settings");
        if let Some(id) = next_on_rail(&rail, self.group.as_deref(), step) {
            self.select_group(id);
        }
    }

    /// Ctrl+Tab and Ctrl+PageDown, and their reverses, cycle within the
    /// group. The active tool is asked first: an activity that is one tab
    /// holding pages of its own (the Browser) turns those instead.
    fn cycle_tab(&mut self, step: i32) {
        if self.active_tool_runs(if step < 0 {
            "tab.cycle_back"
        } else {
            "tab.cycle"
        }) {
            return;
        }
        let ids = self.group_tab_ids();
        if ids.is_empty() {
            return;
        }
        let cur = self
            .tabs
            .active
            .and_then(|a| ids.iter().position(|i| *i == a))
            .unwrap_or(0) as i32;
        let n = ids.len() as i32;
        let idx = ((cur + step) % n + n) % n;
        self.tabs.activate(ids[idx as usize]);
    }

    /// The 1720 × 860 minimum is strict (owner's rule, 2026-10-23). The
    /// viewport carries it, which stops a user dragging an edge under it, but
    /// Windows applies that only to user-driven sizing: a `SetWindowPos` from
    /// another process (a screenshot harness, a window manager) sails straight
    /// through. So the size is checked every frame and pushed back. A
    /// maximised, fullscreen or minimised window is left alone, and a pixel of
    /// tolerance keeps rounding from fighting the window manager every frame.
    fn enforce_min_size(&self, ctx: &egui::Context) {
        let (inner, odd) = ctx.input(|i| {
            let vp = i.viewport();
            (
                vp.inner_rect.map(|r| r.size()),
                vp.maximized.unwrap_or(false)
                    || vp.minimized.unwrap_or(false)
                    || vp.fullscreen.unwrap_or(false),
            )
        });
        let Some(inner) = inner else { return };
        if odd {
            return;
        }
        let min = egui::Vec2::from(crate::window_state::WindowState::MIN_SIZE);
        if inner.x < min.x - 1.0 || inner.y < min.y - 1.0 {
            ctx.send_viewport_cmd(egui::ViewportCommand::InnerSize(egui::vec2(
                inner.x.max(min.x),
                inner.y.max(min.y),
            )));
        }
    }

    /// Window geometry and panel sizes, saved with the layout (debounced, and on close).
    fn save_window_state(&mut self, ctx: &egui::Context) {
        if let Some(st) =
            ctx.input(|i| crate::window_state::WindowState::from_viewport(i.viewport()))
            && st != self.window_state
        {
            let file = self.services.paths.root().join("window.toml");
            let place = st.clone();
            self.saver.soon(move || place.save(&file));
            self.window_state = st;
        }
        let services = self.services.clone();
        self.saver.soon(move || {
            let _ = services.save_settings();
        });
    }

    fn save_layout(&mut self) {
        let mut layout = self
            .tabs
            .to_layout(self.services.environments.read().active.clone());
        layout
            .tabs
            .retain(|t| !is_mandatory(&t.tool) && t.tool != "hello");
        if layout.active.is_some_and(|active| {
            self.tabs
                .tabs
                .iter()
                .any(|t| t.id == active && is_mandatory(&t.factory_id))
        }) {
            layout.active = layout.tabs.first().map(|t| t.id);
        }
        layout.sidebar_open = self.sidebar_open;
        layout.dock_open = self.dock_open;
        self.layout_fingerprint = layout_fingerprint(&layout);
        // Written by the saver, off the UI thread and behind the writes
        // already asked for; the job owns the file's path, so it is this
        // workspace's layout whatever is open by the time it runs.
        let write = self.services.workspace.read().layout_write(&layout);
        self.saver.soon(move || {
            if let Err(e) = write() {
                tracing::warn!("layout not saved: {e}");
            }
        });
        if self.meta_dirty {
            if let Err(e) = self.services.workspace.read().save_meta() {
                tracing::warn!("workspace.toml not saved: {e}");
            }
            self.meta_dirty = false;
        }
        self.tabs.dirty = false;
        self.layout_dirty_since = None;
        self.last_layout_save = Instant::now();
    }

    /// `save_layout`, and wait until it and everything asked for before
    /// it is on disk: for the moments that cannot go on without it - the
    /// app closing, an update taking over, a workspace being left.
    fn save_layout_now(&mut self) {
        self.save_layout();
        if !self.saver.flush(SAVE_WAIT) {
            tracing::warn!("the layout was still being written after {SAVE_WAIT:?}");
        }
    }

    /// Bring `name` in front, keeping the workspace being left alive.
    ///
    /// The leaving workspace's tabs are parked, tools and all; the
    /// target's are taken back out if it was parked earlier, or built
    /// from its saved layout the first time it is opened this session.
    /// Either way the layout on disk is written first, so a crash
    /// between here and the next save loses nothing.
    fn switch_to_workspace(&mut self, name: &str) {
        let leaving = self.services.workspace.read().meta.name.clone();
        if leaving == name {
            return;
        }
        self.save_layout_now();
        match bootstrap::switch_workspace(&self.services, &mut self.registry, name) {
            Ok(()) => {
                let parked = ParkedWorkspace {
                    tabs: std::mem::take(&mut self.tabs),
                    group: self.group.take(),
                    sidebar_open: self.sidebar_open,
                    dock_open: self.dock_open,
                };
                self.parked.insert(leaving, parked);
                match self.parked.remove(name) {
                    Some(p) => {
                        self.tabs = p.tabs;
                        self.group = p.group;
                        self.sidebar_open = p.sidebar_open;
                        self.dock_open = p.dock_open;
                        self.tabs.dirty = true;
                        // A workspace that was left this session comes
                        // back on Home too, its tabs as they were.
                        let tabs = self.tabs.tabs.iter();
                        if let Some(home) = home_of(tabs.map(|t| (t.id, t.factory_id.as_str()))) {
                            self.tabs.activate(home);
                            self.group = Some(group_of("home").to_string());
                        }
                    }
                    None => {
                        self.tabs = TabSpace::new();
                        self.restore_layout();
                    }
                }
            }
            Err(e) => self.toasts.push(ToastLevel::Error, e),
        }
    }

    /// Settings live in one tab: focus it if open, else open it; optionally jump to a page.
    fn open_settings(&mut self, page: Option<settings_ui::Page>) {
        self.group = Some("settings".into());
        if let Some(p) = page {
            self.settings_ui.lock().state.page = p;
        }
        if let Some(id) = self
            .tabs
            .tabs
            .iter()
            .find(|t| t.factory_id == "settings")
            .map(|t| t.id)
        {
            self.tabs.activate(id);
        } else {
            self.open_tool("settings", None);
        }
    }

    /// Select a saved profile in the Settings form, so Edit This
    /// Connection lands on the profile itself rather than on the page.
    fn select_connection_in_settings(&mut self, id: &str) {
        let Some(c) = self.services.connections.read().by_id(id).cloned() else {
            return;
        };
        let fields = toml::to_string_pretty(&c.fields).unwrap_or_default();
        let mut ui = self.settings_ui.lock();
        ui.state.conn_selected = Some(c.id.clone());
        ui.state.conn_draft = Some((c, fields));
    }

    /// Open Settings -> Editor with `id` already selected, so Edit This
    /// Project Settings lands on the project rather than on the list.
    fn select_project_in_settings(&mut self, id: &str) {
        let Some(p) = self.services.projects.read().by_id(id).cloned() else {
            return;
        };
        let mut ui = self.settings_ui.lock();
        ui.state.project_selected = Some(p.id.clone());
        ui.state.project_draft = Some(settings_ui::ProjectDraft::open(p));
    }

    /// Put a tool's rail entry back when something opens one of its tabs.
    /// Hiding an entry is a tidying choice, not a ban: a link Ctrl+clicked
    /// in the editor, a remote file opened from SFTP or a connection saved
    /// for a tool all bring its icon back rather than sending the user to
    /// Settings to wonder where the tab went.
    pub(crate) fn reveal_rail(&mut self, factory_id: &str) {
        let id = group_of(factory_id);
        let appearance = self.services.settings.read().appearance.clone();
        let mut ws = self.services.workspace.write();
        let prefs = ws.meta.rail_prefs_mut(&appearance);
        let before = prefs.hidden.len();
        prefs.hidden.retain(|h| h != id);
        if prefs.hidden.len() == before {
            return;
        }
        if let Err(e) = ws.save_meta() {
            tracing::warn!("workspace.toml not saved: {e}");
        }
    }

    /// A tab of this tool that is not bound to any connection, the active
    /// one for preference.
    fn unbound_tab(&self, factory_id: &str) -> Option<u64> {
        let active = self.tabs.active;
        let mut candidates = self
            .tabs
            .tabs
            .iter()
            .filter(|t| {
                t.factory_id == factory_id
                    && t.tool.current_connection().is_none()
                    // A dashboard holds no connection and never will: it
                    // is the thing that lists them, so binding one to it
                    // would replace the dashboard with a connection.
                    && !(t.home && t.tool.home_is_dashboard())
            })
            .map(|t| t.id);
        let first = candidates.next()?;
        if candidates.clone().any(|id| Some(id) == active) {
            return active;
        }
        if Some(first) == active {
            return Some(first);
        }
        Some(first)
    }

    fn open_tool(&mut self, factory_id: &str, request: Option<OpenRequest>) {
        self.open_tool_in(factory_id, request, true);
    }

    /// Open a tool for `request`; with `reuse`, a tab that already shows the
    /// item (or would take it, `Tool::uri_affinity`) gets it instead.
    fn open_tool_in(&mut self, factory_id: &str, request: Option<OpenRequest>, reuse: bool) {
        self.reveal_rail(factory_id);
        // Home and Settings are single tabs: a second request focuses them.
        if is_mandatory(factory_id)
            && let Some(id) = self
                .tabs
                .tabs
                .iter()
                .find(|t| t.factory_id == factory_id)
                .map(|t| t.id)
        {
            self.group = Some(group_of(factory_id).to_string());
            self.tabs.activate(id);
            return;
        }
        // An activity with a dashboard home (Graphics) opened with no
        // particular request goes to that dashboard, where the user picks
        // what to do, rather than straight into a blank working tab.
        //
        // `reuse` is what tells the two apart. Without it this branch also
        // answered an explicit **new tab** - New Note in the Scratchpad
        // sidebar, and the strip's `+` - by focusing the dashboard that
        // was already in front, which reads as a dead button (owner's
        // report, 2026-10-25).
        if reuse
            && request.is_none()
            && let Some(id) = self
                .tabs
                .tabs
                .iter()
                .find(|t| t.factory_id == factory_id && t.home && t.tool.home_is_dashboard())
                .map(|t| t.id)
        {
            self.group = Some(group_of(factory_id).to_string());
            self.tabs.activate(id);
            return;
        }
        // A tool that is one tab per workspace (the browser) focuses the
        // tab it already has and hands it the request, rather than opening
        // a second one.
        if let Some(id) = self
            .tabs
            .tabs
            .iter()
            .find(|t| t.factory_id == factory_id && t.tool.single_tab())
            .map(|t| t.id)
        {
            self.focus_and_open(id, factory_id, request);
            return;
        }
        // Project roots are unique in the main window even when an editor
        // action would normally force a new tab. File tabs may be duplicated
        // deliberately; project roots may not.
        if factory_id == "editor"
            && let Some(OpenRequest::File { uri, .. }) = &request
            && std::path::Path::new(uri.strip_prefix("file://").unwrap_or(uri)).is_dir()
            && let Some(id) = self
                .tabs
                .tabs
                .iter()
                .filter(|t| t.factory_id == "editor")
                .find(|t| t.tool.uri_affinity(uri) == Some(0))
                .map(|t| t.id)
        {
            self.focus_and_open(id, factory_id, request);
            return;
        }
        // A web address goes to the browser tab that exists (as a new page).
        if let Some(OpenRequest::Url { .. }) = &request
            && let Some(id) = self
                .tabs
                .tabs
                .iter()
                .find(|t| t.factory_id == "browser")
                .map(|t| t.id)
        {
            self.focus_and_open(id, factory_id, request);
            return;
        }
        // One tab per file: a request for something a tab of this tool already
        // shows focuses that tab (and lets it jump to the requested line).
        if reuse && let Some(OpenRequest::File { uri, .. }) = &request {
            let want = normalize_uri(uri);
            let active = self.tabs.active;
            let existing = self
                .tabs
                .tabs
                .iter()
                .find(|t| {
                    t.factory_id == factory_id
                        // A dashboard shows nothing of its own, so it never
                        // answers a request for an item.
                        && !(t.home && t.tool.home_is_dashboard())
                        && t.tool
                            .current_uri()
                            .is_some_and(|u| normalize_uri(&u) == want)
                })
                .map(|t| t.id)
                .or_else(|| {
                    // A tab that holds the item elsewhere (an editor with
                    // the file in another row, or its project): best rank
                    // wins, the active tab on a tie.
                    self.tabs
                        .tabs
                        .iter()
                        .filter(|t| t.factory_id == factory_id)
                        .filter(|t| !(t.home && t.tool.home_is_dashboard()))
                        .filter_map(|t| t.tool.uri_affinity(uri).map(|r| (r, t.id)))
                        .min_by_key(|(r, id)| (*r, Some(*id) != active))
                        .map(|(_, id)| id)
                });
            if let Some(id) = existing {
                self.focus_and_open(id, factory_id, request);
                return;
            }
        }
        // How many tabs a connection may have, and what to do once it has
        // them: SSH gives a host up to three sessions, every other tool one.
        if reuse && let Some(OpenRequest::Connection { id: conn }) = &request {
            let bound: Vec<u64> = self
                .tabs
                .tabs
                .iter()
                .filter(|t| {
                    t.factory_id == factory_id && t.tool.current_connection() == Some(conn.as_str())
                })
                .map(|t| t.id)
                .collect();
            if bound.len() >= tabs_per_connection(factory_id) {
                // At the limit: focus one it already has (the active tab
                // when that is one of them), and let `open` reconnect it.
                let active = self.tabs.active;
                let id = bound
                    .iter()
                    .copied()
                    .find(|id| Some(*id) == active)
                    .or_else(|| bound.last().copied());
                if let Some(id) = id {
                    self.focus_and_open(id, factory_id, request);
                    return;
                }
            }
            // Room for another, so bind a tab of this tool that holds no
            // connection yet rather than leaving it blank beside the new
            // one — Home opens exactly such a tab.
            if let Some(id) = self.unbound_tab(factory_id) {
                self.focus_and_open(id, factory_id, request);
                return;
            }
        }
        let Some(i) = self.factory_index(factory_id) else {
            self.toasts
                .push(ToastLevel::Error, format!("No tool '{factory_id}'"));
            return;
        };
        let id = self
            .tabs
            .open(self.factories[i].as_ref(), &self.services, None);
        // The **first** tab of an activity becomes its home tab, and a
        // dashboard home draws the dashboard whatever it was handed - so
        // a request into an activity the user has never opened used to
        // be swallowed in silence (View Logs on a container, with the
        // Logs activity never visited, landed on the Logs dashboard).
        // Let that first tab be the dashboard it wants to be, and open a
        // working tab beside it for the request.
        let id = if (request.is_some() || !reuse)
            && self
                .tabs
                .tabs
                .iter()
                .find(|t| t.id == id)
                .is_some_and(|t| t.home && t.tool.home_is_dashboard())
        {
            self.tabs
                .open(self.factories[i].as_ref(), &self.services, None)
        } else {
            id
        };
        self.group = Some(group_of(factory_id).to_string());
        if let Some(req) = request {
            let mut actions = Vec::new();
            let env = self.services.environments.read().active.clone();
            if let Some(t) = self.tabs.get_mut(id) {
                let mut cx = ToolContext {
                    services: &self.services,
                    tab_id: id,
                    env_id: env.as_deref(),
                    actions: &mut actions,
                    is_home: false,
                };
                crate::stall::timed(&t.factory_id, "open", || t.tool.open(req, &mut cx));
            }
            self.pending_actions.extend(actions);
        }
    }

    /// Home's Incident Timeline, around a moment when one is given.
    fn show_timeline(&mut self, at: Option<chrono::DateTime<chrono::Utc>>) {
        self.select_group("home");
        let mut home = self.home.lock();
        home.compare = false;
        home.timeline = true;
        if at.is_some() {
            home.timeline_at = at;
        }
    }

    /// Focus an existing tab and hand it the request (jump to a line,
    /// reconnect a dropped connection).
    /// Focus the tab a Problems row came from and show that record
    /// (docs/tools/logs.md §15.2).
    ///
    /// By `current_uri`, not by tool: the point is to reach the exact
    /// tab that posted it, and two tabs of one activity are two
    /// different places. A tab that has since closed is reported rather
    /// than silently ignored - a dead row is worse than an error.
    fn jump_to_problem(&mut self, origin: &hs_core::problems::Origin) {
        let found = self
            .tabs
            .tabs
            .iter()
            .find(|t| t.tool.current_uri().as_deref() == Some(origin.uri.as_str()))
            .map(|t| t.id);
        let Some(id) = found else {
            let text = self
                .services
                .i18n
                .t_args("problems-tab-gone", &[("name", &origin.label)]);
            self.toasts.push(ToastLevel::Warning, text);
            return;
        };
        let request = origin.line.map(|line| OpenRequest::Text {
            mime: tool_logs::GOTO_MIME.to_string(),
            body: line.to_string(),
        });
        self.focus_and_open(id, &origin.tool, request);
    }

    fn focus_and_open(&mut self, id: u64, factory_id: &str, request: Option<OpenRequest>) {
        self.group = Some(group_of(factory_id).to_string());
        self.tabs.activate(id);
        let mut actions = Vec::new();
        let env = self.services.environments.read().active.clone();
        if let (Some(t), Some(req)) = (self.tabs.get_mut(id), request) {
            let mut cx = ToolContext {
                services: &self.services,
                tab_id: id,
                env_id: env.as_deref(),
                actions: &mut actions,
                is_home: false,
            };
            crate::stall::timed(&t.factory_id, "open", || t.tool.open(req, &mut cx));
        }
        self.pending_actions.extend(actions);
    }

    fn open_launcher_tab(&mut self) {
        // The launcher is the "no active tab" state: clear the active tab and focus search.
        self.tabs.active = None;
        self.launcher.focus_search = true;
        self.launcher.query.clear();
    }

    /// Close every tab that was showing the connection, host or
    /// container `id`.
    ///
    /// Removing a saved profile used to leave its tabs open: the tool
    /// then drew its "this has been deleted" empty state for ever, with
    /// the deleted thing's name still on the tab. Closing is the honest
    /// answer, and the owner asked for it in every activity
    /// (2026-10-26). `force`, because the thing the tab would ask about
    /// saving is the thing that has just been removed.
    fn close_tabs_for_connection(&mut self, id: &str) {
        let doomed: Vec<u64> = self
            .tabs
            .tabs
            .iter()
            .filter(|t| t.tool.current_connection() == Some(id))
            .map(|t| t.id)
            .collect();
        for t in doomed {
            self.close_tab(t, true);
        }
    }

    /// Close every tab showing the saved item `item`, or one under it
    /// (BUG-0139): the same rule as a deleted connection, for the saved
    /// things that are not connections - a log source, an ETL project,
    /// an API request, a note.
    fn close_tabs_showing(&mut self, item: &str) {
        let doomed: Vec<u64> = self
            .tabs
            .tabs
            .iter()
            .filter(|t| {
                t.tool
                    .saved_item()
                    .is_some_and(|k| shows_saved_item(&k, item))
            })
            .map(|t| t.id)
            .collect();
        for t in doomed {
            self.close_tab(t, true);
        }
    }

    /// Close every tab that belongs to the project at `root`.
    ///
    /// Two signals, because one is not enough: a tab's `current_uri` is
    /// the **file** it has open, which is `None` for a project tab that
    /// has opened nothing yet - so matching on that alone left exactly
    /// the tabs a removal is most likely to mean (owner's report,
    /// 2026-10-27). `project_roots` is what a tool says about the
    /// folders it holds, which is the question actually being asked.
    fn close_tabs_under(&mut self, root: &std::path::Path) {
        let want = hs_core::projects::normalise(root);
        if want.is_empty() {
            return;
        }
        let doomed: Vec<u64> = self
            .tabs
            .tabs
            .iter()
            .filter(|t| {
                let under = |p: &str| p == want || p.starts_with(&format!("{want}/"));
                // The folders the tool says it holds...
                if t.tool
                    .project_roots()
                    .iter()
                    .any(|r| under(&hs_core::projects::normalise(r)))
                {
                    return true;
                }
                // ...or a file it has open inside the project.
                t.tool
                    .current_uri()
                    .map(|u| {
                        under(&hs_core::projects::normalise(std::path::Path::new(
                            u.strip_prefix("file://").unwrap_or(&u),
                        )))
                    })
                    .unwrap_or(false)
            })
            .map(|t| t.id)
            .collect();
        for t in doomed {
            self.close_tab(t, true);
        }
    }

    /// Close the tabs of one activity whose `project_roots` are at or
    /// under `root` - Remove From List in the Git activity, where the
    /// editor's tab on the same folder must stay open.
    fn close_tool_tabs_under(&mut self, factory_id: &str, root: &std::path::Path) {
        let want = hs_core::projects::normalise(root);
        if want.is_empty() {
            return;
        }
        let doomed: Vec<u64> = self
            .tabs
            .tabs
            .iter()
            .filter(|t| t.factory_id == factory_id)
            .filter(|t| {
                t.tool.project_roots().iter().any(|r| {
                    let p = hs_core::projects::normalise(r);
                    p == want || p.starts_with(&format!("{want}/"))
                })
            })
            .map(|t| t.id)
            .collect();
        for t in doomed {
            self.close_tab(t, true);
        }
    }

    /// Pin or unpin a tab. A tool that keeps its own pin - the
    /// Scratchpad, whose notes are pinned in the sidebar - is told
    /// instead of the shell's own flag being set, so the two cannot
    /// disagree (CR-0041).
    fn pin_tab(&mut self, id: u64, pinned: bool, services: &Services) {
        let tool_owns = self
            .tabs
            .get_mut(id)
            .is_some_and(|t| t.tool.tab_pinned().is_some());
        if tool_owns {
            if let Some(t) = self.tabs.get_mut(id) {
                t.tool.set_tab_pinned(pinned, services);
            }
            return;
        }
        self.tabs.set_pinned(id, pinned);
    }

    fn close_tab(&mut self, id: u64, force: bool) {
        // Mandatory shell tabs and an activity's permanent home tab both
        // stay. Checking here covers Close Others and Close to the Right
        // as well, which close through this.
        if self
            .tabs
            .tabs
            .iter()
            .any(|t| t.id == id && (is_mandatory(&t.factory_id) || t.home))
        {
            return;
        }
        // A pinned Scratchpad note stays until it is unpinned, however
        // the close was asked for - the cross, Ctrl+W, a middle click or
        // a sweep (owner's rule, CR-0041).
        if self
            .tabs
            .get_mut(id)
            .is_some_and(|t| !t.tool.tab_closable())
        {
            return;
        }
        let needs_confirm = self
            .tabs
            .get_mut(id)
            .is_some_and(|t| t.tool.on_close() == hs_core::tool::CloseDecision::AskUnsavedChanges);
        if needs_confirm && !force {
            self.confirm_close = Some(id);
            return;
        }
        self.tabs.close(id);
        self.ensure_active_in_group();
    }

    fn reopen_closed(&mut self, index: Option<usize>) {
        let idx = match index {
            Some(i) if i < self.tabs.closed.len() => i,
            Some(_) => return,
            None => {
                if self.tabs.closed.is_empty() {
                    return;
                }
                self.tabs.closed.len() - 1
            }
        };
        let closed = self.tabs.closed.remove(idx);
        if let Some(i) = self.factory_index(&closed.factory_id) {
            self.tabs.open(
                self.factories[i].as_ref(),
                &self.services,
                Some(closed.state),
            );
        }
    }

    fn run_action(&mut self, action: &str) {
        match action {
            // The active tool first: in the Browser a new tab is a new
            // page of its own strip.
            "tab.new" => {
                if !self.active_tool_runs(action) {
                    self.open_launcher_tab();
                }
            }
            "tab.close" => {
                if let Some(a) = self.tabs.active {
                    self.close_tab(a, false);
                }
            }
            "tab.reopen" => self.reopen_closed(None),
            "tab.note" => {
                use crate::tools::note_links;
                let services = self.services.clone();
                let about = self
                    .tabs
                    .active
                    .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
                    .and_then(|t| note_links::subject(&services, &t.factory_id, t.tool.as_ref()));
                match about {
                    Some(link) => {
                        note_links::new_note(&services, link, &mut self.pending_actions);
                    }
                    None => self.pending_actions.push(Action::Toast {
                        level: ToastLevel::Info,
                        text: services.t("notes-nothing"),
                    }),
                }
            }
            "tab.next" | "tab.cycle" => self.cycle_tab(1),
            "tab.prev" | "tab.cycle_back" => self.cycle_tab(-1),
            "activity.next" => self.cycle_activity(1),
            "activity.prev" => self.cycle_activity(-1),
            "palette.commands" => self.palette.toggle(PaletteMode::Commands),
            "palette.quick_open" => self.palette.toggle(PaletteMode::QuickOpen),
            "palette.everywhere" => self.palette.toggle(PaletteMode::Everywhere),
            "view.sidebar" => self.sidebar_open = !self.sidebar_open,
            "view.dock" => self.dock_open = !self.dock_open,
            "view.maximize_tab" => match toggled_maximize(self.maximized, self.can_maximize()) {
                Some(on) => self.maximized = on,
                None => self
                    .toasts
                    .push(ToastLevel::Info, self.services.t("tab-maximize-none")),
            },
            "terminal.new" => self.open_tool("terminal", None),
            "app.settings" => self.open_settings(None),
            "app.presentation" => self.toggle_presentation(),
            "app.audit" => self.open_settings(Some(settings_ui::Page::Audit)),
            "home.show" => self.select_group("home"),
            "guide.show" => {
                self.select_group("home");
                let mut home = self.home.lock();
                home.compare = false;
                home.timeline = false;
                home.guide = true;
            }
            "guide.hide" => {
                self.home.lock().guide = false;
                self.services.settings.write().general.guide_hidden = true;
                let _ = self.services.save_settings();
            }
            "guide.settings" => {
                self.portable = PortableDialog::Import;
                self.password.reset();
            }
            "guide.dbeaver" => {
                self.file_ask.ask(ShellAsk::ImportDbeaver, || {
                    hs_core::file_dialog::Dialog::new()
                        .add_filter("data-sources.json", &["json"])
                        .pick_file()
                });
            }
            "guide.ssh" => {
                self.file_ask.ask(ShellAsk::ImportSshConfig, || {
                    // Where such a file usually is; the folder is only
                    // where the dialog opens, nothing in it is read.
                    let dir = std::path::PathBuf::from(hs_ssh::config::expand_home("~/.ssh"));
                    let dialog = hs_core::file_dialog::Dialog::new();
                    if dir.is_dir() {
                        dialog.set_directory(dir).pick_file()
                    } else {
                        dialog.pick_file()
                    }
                });
            }
            "guide.env" => {
                self.file_ask.ask(ShellAsk::ImportEnvironment, || {
                    hs_core::file_dialog::Dialog::new()
                        .add_filter("Environment JSON", &["json"])
                        .pick_file()
                });
            }
            "guide.api" => self.run_in_tool("api", "api.import"),
            "guide.aws" => self.run_in_tool("s3", "s3.import_aws"),
            "home.health" => {
                self.select_group("home");
                let mut home = self.home.lock();
                home.compare = false;
                home.timeline = false;
                home.check_health = true;
            }
            "home.compare" => {
                self.select_group("home");
                let mut home = self.home.lock();
                home.compare = true;
                home.timeline = false;
            }
            "home.timeline" => self.show_timeline(None),
            "tts.stop" => self.tts.stop(),
            "snip.tab" => self.request_snip(Snip::Tab),
            "snip.window" => self.request_snip(Snip::Window),
            "snip.pane" => self.request_snip(Snip::Pane),
            "print.tab" => self.print_active(),
            "settings:connections" => self.open_settings(Some(settings_ui::Page::Connections)),
            "settings:containers" => self.open_settings(Some(settings_ui::Page::Containers)),
            "settings:queue" => self.open_settings(Some(settings_ui::Page::Queue)),
            "settings:automation" => self.open_settings(Some(settings_ui::Page::Automation)),
            "settings:tracker" => self.open_settings(Some(settings_ui::Page::Tracker)),
            "settings:identity" => self.open_settings(Some(settings_ui::Page::Identity)),
            "settings:analytics" => self.open_settings(Some(settings_ui::Page::Analytics)),
            "settings:email" => self.open_settings(Some(settings_ui::Page::Email)),
            "settings:editor" => self.open_settings(Some(settings_ui::Page::Editor)),
            // The ETL activity's routes (docs/tools/etl.md §3.4): the page,
            // an empty Add Hop Project form, and one project's form.
            "settings:etl" => self.open_settings(Some(settings_ui::Page::Etl)),
            "settings:etl:new" => {
                self.open_settings(Some(settings_ui::Page::Etl));
                let mut ui = self.settings_ui.lock();
                ui.state.etl_selected = None;
                ui.state.etl_draft = Some(hs_core::projects::ProjectEntry::default());
                ui.state.focus_form = true;
            }
            // An empty Add Hop Server form, on the same page (§4.9.1).
            "settings:etl-server:new" => {
                self.open_settings(Some(settings_ui::Page::Etl));
                let mut ui = self.settings_ui.lock();
                ui.state.etl_selected = None;
                ui.state.etl_draft = None;
                ui.state.open_kind_draft(hs_core::connections::ETL_KINDS[0]);
                ui.state.focus_form = true;
            }
            _ if action.starts_with("settings:etl:") => {
                let id = action.trim_start_matches("settings:etl:").to_string();
                self.open_settings(Some(settings_ui::Page::Etl));
                let entry = tool_etl::project::list(&self.services)
                    .read()
                    .by_id(&id)
                    .cloned();
                if let Some(entry) = entry {
                    let mut ui = self.settings_ui.lock();
                    ui.state.etl_selected = Some(id);
                    ui.state.etl_draft = Some(entry);
                }
            }
            // Add, from an activity whose kinds each have their own form:
            // an empty form of the page's first kind, Name focused; the
            // Kind field switches it (CR-0044, over FEAT-0093's landing
            // on the kind buttons).
            "settings:containers:new"
            | "settings:queue:new"
            | "settings:automation:new"
            | "settings:tracker:new"
            | "settings:identity:new"
            | "settings:analytics:new"
            | "settings:email:new" => {
                use hs_core::connections as c;
                let (page, kind) = match action {
                    "settings:containers:new" => {
                        (settings_ui::Page::Containers, c::CONTAINER_KINDS[0])
                    }
                    "settings:queue:new" => (settings_ui::Page::Queue, c::QUEUE_KINDS[0]),
                    "settings:automation:new" => {
                        (settings_ui::Page::Automation, c::AUTOMATION_KINDS[0])
                    }
                    "settings:identity:new" => (settings_ui::Page::Identity, c::IDM_KINDS[0]),
                    "settings:analytics:new" => {
                        (settings_ui::Page::Analytics, c::ANALYTICS_KINDS[0])
                    }
                    "settings:email:new" => (settings_ui::Page::Email, c::EMAIL_KINDS[0]),
                    _ => (settings_ui::Page::Tracker, c::TRACKER_KINDS[0]),
                };
                self.open_settings(Some(page));
                let mut ui = self.settings_ui.lock();
                ui.state.open_kind_draft(kind);
                ui.state.focus_form = true;
            }
            // Manage, from a dashboard: the page with the list section
            // scrolled to the top (CR-0044).
            "settings:editor:projects" => {
                self.open_settings(Some(settings_ui::Page::Editor));
                self.settings_ui.lock().state.focus_section =
                    Some(settings_ui::FocusSection::ProjectList);
            }
            "settings:git:repos" => {
                self.open_settings(Some(settings_ui::Page::Git));
                self.settings_ui.lock().state.focus_section =
                    Some(settings_ui::FocusSection::GitRepos);
            }
            // Add a project: Settings -> Editor with an empty form in
            // the detail column. `:pick` also opens the folder chooser,
            // which is what the Editor sidebar's + means by "add a
            // folder" (owner's requirement, 2026-10-27).
            "settings:project:new" | "settings:project:new:pick" => {
                self.open_settings(Some(settings_ui::Page::Editor));
                let draft = settings_ui::ProjectDraft::blank();
                if action.ends_with(":pick") {
                    // The folder lands in the draft on the frame it is
                    // picked (`take_file_answer`).
                    self.file_ask.ask(ShellAsk::NewProject, || {
                        hs_core::file_dialog::Dialog::new().pick_folder()
                    });
                }
                let mut ui = self.settings_ui.lock();
                ui.state.project_selected = None;
                ui.state.project_draft = Some(draft);
                ui.state.focus_form = true;
            }
            // Add a connection of a given kind, from an activity's
            // dashboard: Settings -> Connections with an empty form
            // already set to that kind, so the reader is not left to
            // pick "db" out of a list after asking for an SSH host
            // (owner's requirement, 2026-10-29).
            // The kind decides the page: a container, queue, automation
            // or tracker kind has its own, and the form takes the focus
            // (FEAT-0093).
            _ if action.starts_with("settings:connection:new:") => {
                let kind = action
                    .trim_start_matches("settings:connection:new:")
                    .to_string();
                self.open_settings(Some(settings_ui::page_for_kind(&kind)));
                let c = hs_core::connections::ConnectionProfile {
                    name: "new".into(),
                    kind,
                    ..Default::default()
                };
                let mut ui = self.settings_ui.lock();
                ui.state.conn_selected = Some(c.id.clone());
                ui.state.conn_draft = Some((c, String::new()));
                ui.state.focus_form = true;
            }
            // Add CLI, from the Terminal dashboard: Settings -> Terminal
            // with an empty CLI form open.
            "settings:terminal:cli:new" => {
                self.open_settings(Some(settings_ui::Page::Terminal));
                let mut ui = self.settings_ui.lock();
                ui.state.cli_draft = Some(hs_core::settings::CliProfile::default());
                ui.state.focus_form = true;
            }
            "settings:terminal" => self.open_settings(Some(settings_ui::Page::Terminal)),
            // Edit This Connection, from any activity's sidebar: the page
            // opens with that profile already selected in its form, so the
            // user is not left to find it in the list again.
            // Add a Translation from a Cassandra tab's connect error: the
            // profile's form, with a row from the advertised address to the
            // first contact point, for the user to check and save
            // (FEAT-0175).
            _ if action.starts_with("settings:connection-translate:") => {
                if let Some((id, addr)) = tool_nosql::ui::parse_translate_command(action) {
                    self.open_settings(Some(settings_ui::Page::Connections));
                    self.select_connection_in_settings(&id);
                    let mut ui = self.settings_ui.lock();
                    if let Some((draft, _)) = &mut ui.state.conn_draft {
                        settings_ui::add_translation_to_draft(draft, &addr);
                    }
                }
            }
            _ if action.starts_with("settings:connection:") => {
                let id = action
                    .trim_start_matches("settings:connection:")
                    .to_string();
                self.open_settings(Some(settings_ui::Page::Connections));
                self.select_connection_in_settings(&id);
            }
            // Edit This Project Settings, from the Editor's sidebar: the
            // same gesture as Edit This Connection, and the same promise -
            // the page opens with that project already in its form.
            // Remove From List, from the Editor's sidebar. It asks first,
            // and the folder is never touched.
            _ if action.starts_with("project:remove:") => {
                let id = action.trim_start_matches("project:remove:").to_string();
                if let Some(p) = self.services.projects.read().by_id(&id) {
                    self.confirm_remove_project = Some((id.clone(), p.label()));
                }
            }
            _ if action.starts_with("settings:project:") => {
                let id = action.trim_start_matches("settings:project:").to_string();
                self.open_settings(Some(settings_ui::Page::Editor));
                self.select_project_in_settings(&id);
            }
            // The Git activity's routes (docs/tools/git-activity.md §3, §4):
            // the page, the Add Repository form (local, or on the Remote
            // source for Clone From Host), one repository's form, and
            // Remove From List, which asks first and never touches the
            // folder.
            "settings:git" => self.open_settings(Some(settings_ui::Page::Git)),
            "settings:git:credentials" => {
                self.open_settings(Some(settings_ui::Page::Git));
                self.settings_ui.lock().state.focus_section =
                    Some(settings_ui::FocusSection::GitCredentials);
            }
            "settings:git:repo:new" | "settings:git:repo:new:remote" => {
                self.open_settings(Some(settings_ui::Page::Git));
                let source = if action.ends_with(":remote") {
                    hs_core::git_repos::Source::Remote
                } else {
                    hs_core::git_repos::Source::Local
                };
                let mut ui = self.settings_ui.lock();
                ui.state.repo_selected = None;
                ui.state.repo_draft = Some(settings_ui::RepoDraft::blank(source));
                ui.state.focus_form = true;
            }
            _ if action.starts_with("settings:git:repo:") => {
                let id = action.trim_start_matches("settings:git:repo:").to_string();
                self.open_settings(Some(settings_ui::Page::Git));
                if let Some(r) = self.services.git_repos.read().by_id(&id).cloned() {
                    let mut ui = self.settings_ui.lock();
                    ui.state.repo_selected = Some(r.id.clone());
                    ui.state.repo_draft = Some(settings_ui::RepoDraft::open(r));
                }
            }
            _ if action.starts_with("connection:remove:") => {
                let id = action.trim_start_matches("connection:remove:").to_string();
                if let Some(c) = self.services.connections.read().by_id(&id) {
                    self.confirm_remove_connection = Some((id.clone(), c.name.clone()));
                }
            }
            _ if action.starts_with("git:remove:") => {
                let id = action.trim_start_matches("git:remove:").to_string();
                if let Some(r) = self.services.git_repos.read().by_id(&id) {
                    self.confirm_remove_repo = Some((id.clone(), r.label()));
                }
            }
            _ if action.starts_with("settings:container:") => {
                let id = action.trim_start_matches("settings:container:").to_string();
                self.open_settings(Some(settings_ui::Page::Containers));
                self.select_connection_in_settings(&id);
            }
            "settings:ai" => self.open_settings(Some(settings_ui::Page::Ai)),
            "ws.new" => {
                self.workspace_dialog = WorkspaceDialog::New {
                    name: String::new(),
                    copy_from: None,
                    icon: None,
                }
            }
            "app.shortcuts" => self.open_settings(Some(settings_ui::Page::Shortcuts)),
            "vault.lock" => {
                self.services.secrets.lock();
                self.services.events.publish(Event::VaultLocked);
                self.toasts
                    .push(ToastLevel::Info, self.services.t("vault-locked-toast"));
            }
            "vault.unlock" => {
                self.vault_dialog = if self.services.secrets.exists() {
                    VaultDialog::Unlock
                } else {
                    VaultDialog::Create
                };
                self.password.reset();
            }
            "layout.save" => {
                self.save_layout();
                self.toasts
                    .push(ToastLevel::Success, self.services.t("toast-layout-saved"));
            }
            "zoom.in" | "zoom.out" => {
                let mut s = self.services.settings.write();
                let z = s.appearance.ui_zoom + if action == "zoom.in" { 0.1 } else { -0.1 };
                s.appearance.ui_zoom = z.clamp(0.75, 2.0);
            }
            "density.toggle" => {
                {
                    let mut s = self.services.settings.write();
                    let next = hs_ui::density::Density::from_id(&s.appearance.density).other();
                    s.appearance.density = next.id().to_string();
                    hs_ui::density::set(next);
                }
                let _ = self.services.save_settings();
            }
            "undo.delete" => match self.toasts.take_action() {
                Some(command) => self.run_action(&command),
                None => self
                    .toasts
                    .push(ToastLevel::Info, self.services.t("undo-nothing")),
            },
            "env.switch" => self.palette.open(PaletteMode::Commands),
            other => {
                if let Some(env) = other.strip_prefix("env:") {
                    self.services.environments.write().active = if env.is_empty() {
                        None
                    } else {
                        Some(env.to_string())
                    };
                    self.services.events.publish(Event::EnvironmentSwitched {
                        env_id: self.services.environments.read().active.clone(),
                    });
                    self.tabs.dirty = true;
                } else if let Some(ws) = other.strip_prefix("ws.delete:") {
                    self.workspace_dialog = WorkspaceDialog::ConfirmDelete {
                        name: ws.to_string(),
                        delete_files: false,
                    };
                } else if let Some(ws) = other.strip_prefix("ws:") {
                    // Said on this frame, done on the next.
                    if ws != self.services.workspace.read().meta.name {
                        self.switching = Some((ws.to_string(), false));
                    }
                } else if let Some(at) = other.strip_prefix("home.timeline:") {
                    if let Ok(at) = chrono::DateTime::parse_from_rfc3339(at) {
                        self.show_timeline(Some(at.to_utc()));
                    }
                } else if let Some(id) = other.strip_prefix("connection.undo:") {
                    self.restore_connection(id);
                } else if let Some(rest) = other.strip_prefix("tool-undo:")
                    && let Some((factory, command)) = rest.split_once(':')
                {
                    self.run_in_tool(factory, command);
                } else if let Some(tool) = other.strip_prefix("open:") {
                    self.open_tool(tool, None);
                } else if let Some(i) = other.strip_prefix("saved:") {
                    if let Some(saved) = i.parse().ok().and_then(|i: usize| self.saved.get(i)) {
                        let (tool, request) = (saved.tool, saved.item.request.clone());
                        self.open_tool(tool, Some(request));
                    }
                } else if let Some(rest) = other.strip_prefix("qo:")
                    && let Some((tab, item)) = rest.split_once(':')
                    && let Ok(tab) = tab.parse::<u64>()
                {
                    // A quick-open item: hand it back to the tab that offered it.
                    let env = self.services.environments.read().active.clone();
                    let mut actions = Vec::new();
                    if let Some(t) = self.tabs.get_mut(tab) {
                        let mut cx = ToolContext {
                            services: &self.services,
                            tab_id: tab,
                            env_id: env.as_deref(),
                            actions: &mut actions,
                            is_home: false,
                        };
                        crate::stall::timed(&t.factory_id, "open", || {
                            t.tool.open(
                                OpenRequest::File {
                                    uri: item.to_string(),
                                    line: None,
                                },
                                &mut cx,
                            )
                        });
                        self.tabs.activate(tab);
                    }
                    self.pending_actions.extend(actions);
                } else if let Some(a) = self.tabs.active {
                    // "tool:<cmd>" from the palette, or a bare action id from a
                    // shortcut (file.save, file.open, …): the active tool decides.
                    let cmd = other.strip_prefix("tool:").unwrap_or(other);
                    let env = self.services.environments.read().active.clone();
                    let mut actions = Vec::new();
                    if let Some(t) = self.tabs.get_mut(a) {
                        let mut cx = ToolContext {
                            services: &self.services,
                            tab_id: a,
                            env_id: env.as_deref(),
                            actions: &mut actions,
                            is_home: false,
                        };
                        if !crate::stall::timed(&t.factory_id, "command", || {
                            t.tool.run_command(cmd, &mut cx)
                        }) && cmd == "file.new"
                        {
                            cx.open("editor", None);
                        }
                    }
                    self.pending_actions.extend(actions);
                }
            }
        }
    }

    fn palette_items(&self) -> Vec<PaletteItem> {
        self.palette_items_for(self.palette.mode)
    }

    fn palette_items_for(&self, mode: PaletteMode) -> Vec<PaletteItem> {
        let s = &self.services;
        let km = s.shortcuts.read();
        let sc = |a: &str| km.get(a).map(|c| c.display());
        let mut items = Vec::new();
        // Icons as the rest of the app draws them (CR-0066): an
        // activity in its rail colour while Coloured Activity Icons is
        // on, a connection in its product's mark, a file in its Material
        // icon when the tool has Material icons on.
        let (rail_coloured, theme) = {
            let st = s.settings.read();
            (
                st.appearance.rail_coloured,
                hs_ui::theme::Theme::from_settings(&st.appearance),
            )
        };
        let tint = |id: &str| rail_coloured.then(|| activity_colour(id));
        let material = |id: &str| s.settings.read().appearance.material_icons(id);
        match mode {
            // Search Everywhere is the other two lists in one, narrowed
            // by its tab: All, Files, Saved, Actions (FEAT-0182, FEAT-0224).
            PaletteMode::Everywhere => {
                let tab = self.palette.tab;
                let file = |id: &str| id.starts_with("qo:");
                let saved = |id: &str| id.starts_with("saved:") || id.starts_with("conn:");
                if tab != 3 {
                    items.extend(
                        self.palette_items_for(PaletteMode::QuickOpen)
                            .into_iter()
                            .filter(|i| (tab != 2 && file(&i.id)) || (tab != 1 && saved(&i.id))),
                    );
                }
                if tab == 0 || tab == 3 {
                    items.extend(self.palette_items_for(PaletteMode::Commands));
                }
            }
            PaletteMode::Commands => {
                let shell = [
                    (
                        "palette.everywhere",
                        "cmd-search-everywhere",
                        hs_ui::icons::ph::MAGNIFYING_GLASS,
                    ),
                    // Every row has a glyph, so the names line up (CR-0066).
                    ("tab.new", "cmd-new-tab", hs_ui::icons::ph::PLUS),
                    ("tab.close", "cmd-close-tab", hs_ui::icons::ph::X),
                    (
                        "tab.reopen",
                        "cmd-reopen-tab",
                        hs_ui::icons::ph::ARROW_COUNTER_CLOCKWISE,
                    ),
                    ("tab.note", "cmd-note-tab", hs_ui::icons::ph::NOTE),
                    ("tab.next", "cmd-next-tab", hs_ui::icons::ph::ARROW_RIGHT),
                    ("tab.prev", "cmd-prev-tab", hs_ui::icons::ph::ARROW_LEFT),
                    (
                        "activity.next",
                        "cmd-next-activity",
                        hs_ui::icons::ph::ARROW_DOWN,
                    ),
                    (
                        "activity.prev",
                        "cmd-prev-activity",
                        hs_ui::icons::ph::ARROW_UP,
                    ),
                    (
                        "view.sidebar",
                        "cmd-toggle-sidebar",
                        hs_ui::icons::ph::SIDEBAR,
                    ),
                    (
                        "view.dock",
                        "cmd-toggle-dock",
                        hs_ui::icons::ph::SQUARE_HALF_BOTTOM,
                    ),
                    (
                        "view.maximize_tab",
                        "cmd-maximize-tab",
                        hs_ui::icons::MAXIMIZE,
                    ),
                    ("app.settings", "cmd-settings", hs_ui::icons::ph::GEAR),
                    (
                        "app.presentation",
                        "cmd-presentation",
                        hs_ui::icons::ph::PRESENTATION,
                    ),
                    ("home.health", "cmd-health", hs_ui::icons::ph::HEARTBEAT),
                    (
                        "home.compare",
                        "cmd-compare-envs",
                        hs_ui::icons::ph::ARROWS_LEFT_RIGHT,
                    ),
                    (
                        "home.timeline",
                        "cmd-timeline",
                        hs_ui::icons::ph::CLOCK_COUNTER_CLOCKWISE,
                    ),
                    (
                        "app.audit",
                        "cmd-audit",
                        hs_ui::icons::ph::LIST_MAGNIFYING_GLASS,
                    ),
                    ("app.shortcuts", "cmd-shortcuts", hs_ui::icons::ph::KEYBOARD),
                    (
                        "layout.save",
                        "cmd-save-layout",
                        hs_ui::icons::ph::FLOPPY_DISK,
                    ),
                    (
                        "zoom.in",
                        "cmd-zoom-in",
                        hs_ui::icons::ph::MAGNIFYING_GLASS_PLUS,
                    ),
                    (
                        "zoom.out",
                        "cmd-zoom-out",
                        hs_ui::icons::ph::MAGNIFYING_GLASS_MINUS,
                    ),
                    ("density.toggle", "cmd-row-density", hs_ui::icons::ph::ROWS),
                    (
                        "undo.delete",
                        "cmd-undo-delete",
                        hs_ui::icons::ph::ARROW_COUNTER_CLOCKWISE,
                    ),
                    ("guide.show", "cmd-guide", hs_ui::icons::ph::SIGNPOST),
                    (
                        "guide.ssh",
                        "cmd-import-ssh",
                        hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                    ),
                    (
                        "guide.dbeaver",
                        "cmd-import-dbeaver",
                        hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                    ),
                ];
                for (id, key, glyph) in shell {
                    items.push(PaletteItem {
                        id: id.into(),
                        title: s.t(key),
                        subtitle: None,
                        icon: Some(glyph.into()),
                        shortcut: sc(id),
                        image: None,
                        colour: None,
                    });
                }
                let vault_cmd = if s.secrets.is_locked() {
                    ("vault.unlock", "cmd-unlock-vault")
                } else {
                    ("vault.lock", "cmd-lock-vault")
                };
                items.push(PaletteItem {
                    id: vault_cmd.0.into(),
                    title: s.t(vault_cmd.1),
                    subtitle: None,
                    icon: Some(hs_ui::icons::LOCK.into()),
                    shortcut: sc("vault.lock"),
                    image: None,
                    colour: None,
                });
                for f in &self.factories {
                    let d = f.descriptor();
                    items.push(PaletteItem {
                        id: format!("open:{}", d.id),
                        title: s
                            .i18n
                            .t_args("cmd-open-tool", &[("tool", &s.t(d.title_key))]),
                        subtitle: Some(s.t(d.category.label_key())),
                        icon: Some(d.icon.into()),
                        shortcut: None,
                        image: None,
                        colour: tint(d.id),
                    });
                }
                if let Some(a) = self.tabs.active
                    && let Some(t) = self.tabs.tabs.iter().find(|t| t.id == a)
                {
                    for c in t.tool.commands() {
                        items.push(PaletteItem {
                            id: format!("tool:{}", c.id),
                            title: c.title,
                            subtitle: Some(t.tool.title().to_string()),
                            icon: Some(t.tool.descriptor().icon.into()),
                            // The tab's own keys where it has them
                            // (FEAT-0181).
                            shortcut: c
                                .shortcut_action
                                .as_deref()
                                .and_then(|a| km.get_in(&t.factory_id, a))
                                .map(|c| c.display()),
                            image: None,
                            colour: tint(&t.factory_id),
                        });
                    }
                }
                items.push(PaletteItem {
                    id: "env:".into(),
                    title: s
                        .i18n
                        .t_args("cmd-switch-env", &[("name", &s.t("env-none"))]),
                    subtitle: None,
                    icon: Some(hs_ui::icons::ENVIRONMENT.into()),
                    shortcut: None,
                    image: None,
                    colour: None,
                });
                for e in s.environments.read().all() {
                    items.push(PaletteItem {
                        id: format!("env:{}", e.id),
                        title: s.i18n.t_args("cmd-switch-env", &[("name", &e.name)]),
                        subtitle: e.protected.then(|| s.t("env-protected")),
                        icon: Some(hs_ui::icons::ENVIRONMENT.into()),
                        shortcut: None,
                        image: None,
                        colour: None,
                    });
                }
                for w in &self.registry.workspaces {
                    items.push(PaletteItem {
                        id: format!("ws:{}", w.name),
                        title: s.i18n.t_args("cmd-switch-workspace", &[("name", &w.name)]),
                        subtitle: Some(w.path.clone()),
                        icon: Some(hs_ui::icons::WORKSPACE.into()),
                        shortcut: None,
                        image: None,
                        // The workspace's lettered-tile colour (CR-0082).
                        colour: Some(hs_ui::palette8::by_name(&w.name)),
                    });
                }
            }
            PaletteMode::QuickOpen => {
                for f in &self.factories {
                    let d = f.descriptor();
                    items.push(PaletteItem {
                        id: format!("open:{}", d.id),
                        title: s.t(d.title_key),
                        subtitle: Some(s.t(d.category.label_key())),
                        icon: Some(d.icon.into()),
                        shortcut: None,
                        image: None,
                        colour: tint(d.id),
                    });
                }
                for c in s.connections.read().all() {
                    let mark = hs_ui::icons::profile_conn_icon(c);
                    items.push(PaletteItem {
                        id: format!("conn:{}", c.id),
                        title: c.name.clone(),
                        subtitle: Some(hs_core::connections::kind_label(&c.kind).to_string()),
                        icon: Some(mark.glyph.to_string()),
                        shortcut: None,
                        image: mark.uri().map(|u| egui::ImageSource::Uri(u.into())),
                        colour: mark.fixed_colour(&theme),
                    });
                }
                for e in s.environments.read().all() {
                    items.push(PaletteItem {
                        id: format!("env:{}", e.id),
                        title: e.name.clone(),
                        subtitle: Some(s.t("settings-environments")),
                        icon: Some(hs_ui::icons::ENVIRONMENT.into()),
                        shortcut: None,
                        image: None,
                        colour: None,
                    });
                }
                // Files and other items the open tools contribute (the active tab first,
                // then the others, without repeating an item).
                let mut seen = std::collections::HashSet::new();
                let mut order: Vec<&crate::tabspace::TabEntry> = self.tabs.tabs.iter().collect();
                if let Some(a) = self.tabs.active {
                    order.sort_by_key(|t| t.id != a);
                }
                for t in order {
                    for q in t.tool.quick_open_items() {
                        if !seen.insert(q.id.clone()) {
                            continue;
                        }
                        let title = q.title;
                        items.push(PaletteItem {
                            id: format!("qo:{}:{}", t.id, q.id),
                            title: title.clone(),
                            subtitle: Some(q.subtitle),
                            icon: Some(hs_ui::icons::ph::FILE.into()),
                            shortcut: None,
                            image: material(&t.factory_id)
                                .then(|| hs_ui::fileicons::for_file(&title)),
                            colour: tint(&t.factory_id),
                        });
                    }
                }
                for (i, saved) in self.saved.iter().enumerate() {
                    let item = &saved.item;
                    items.push(PaletteItem {
                        id: format!("saved:{i}"),
                        title: item.title.clone(),
                        subtitle: Some(item.subtitle.clone()),
                        icon: Some(item.icon.into()),
                        shortcut: None,
                        image: material(saved.tool).then(|| hs_ui::fileicons::for_file(item.like)),
                        colour: tint(saved.tool),
                    });
                }
            }
        }
        items
    }

    fn handle_pending_actions(&mut self) {
        let actions = std::mem::take(&mut self.pending_actions);
        for a in actions {
            match a {
                Action::OpenTool {
                    factory_id,
                    request,
                } => self.open_tool(&factory_id, request),
                Action::OpenToolNewTab {
                    factory_id,
                    request,
                } => self.open_tool_in(&factory_id, request, false),
                Action::FocusTab { tab_id } => self.tabs.activate(tab_id),
                Action::CloseSelf => {
                    if let Some(a) = self.tabs.active {
                        self.close_tab(a, true);
                    }
                }
                Action::CloseTabsShowing { item } => self.close_tabs_showing(&item),
                Action::Toast { level, text } => {
                    match level {
                        ToastLevel::Error => tracing::error!(target: "hyperstack::tool", "{text}"),
                        ToastLevel::Warning => tracing::warn!(target: "hyperstack::tool", "{text}"),
                        ToastLevel::Info | ToastLevel::Success => {
                            tracing::info!(target: "hyperstack::tool", "{text}")
                        }
                    }
                    self.toasts.push(level, text)
                }
                Action::ToastUndo {
                    text,
                    factory_id,
                    command,
                } => {
                    tracing::info!(target: "hyperstack::tool", "{text}");
                    let label = self.services.t("undo");
                    self.toasts.push_action(
                        ToastLevel::Info,
                        text,
                        hs_ui::toast::ToastAction {
                            icon: hs_ui::icons::ph::ARROW_COUNTER_CLOCKWISE,
                            label,
                            command: format!("tool-undo:{factory_id}:{command}"),
                        },
                    );
                }
                Action::SetStatus { text } => self.status = text,
                Action::SetTitle { .. } => {}
                Action::RunCommand { id } => self.run_action(&id),
            }
        }
    }

    /// The hosts of an OpenSSH config, read on the pool: those not saved
    /// yet wait for a yes; none, and a toast says which kind of none.
    fn ssh_hosts_read(&mut self, hosts: Vec<hs_ssh::openssh::Host>) {
        let s = self.services.clone();
        if hosts.is_empty() {
            self.toasts.push(ToastLevel::Info, s.t("ssh-import-none"));
            return;
        }
        let fresh = new_ssh_hosts(&s.connections.read(), hosts);
        if fresh.is_empty() {
            self.toasts
                .push(ToastLevel::Info, s.t("ssh-import-all-there"));
        } else {
            self.ssh_import = Some(fresh);
        }
    }

    /// The yes: each host becomes an SSH connection.
    fn import_ssh_hosts(&mut self, hosts: Vec<hs_ssh::openssh::Host>) {
        let s = self.services.clone();
        let mut done = 0usize;
        let mut failed = None;
        {
            let mut connections = s.connections.write();
            for host in new_ssh_hosts(&connections, hosts) {
                match connections.upsert(ssh_profile(&host)) {
                    Ok(()) => done += 1,
                    Err(e) => failed = Some(e.to_string()),
                }
            }
        }
        if done > 0 {
            s.events.publish(Event::ConnectionsChanged);
            self.toasts.push(
                ToastLevel::Success,
                s.i18n.t_args("ssh-imported", &[("n", &done.to_string())]),
            );
        }
        if let Some(e) = failed {
            self.toasts.push(ToastLevel::Error, e);
        }
    }

    /// The connections of a DBeaver file, read on the pool: those not
    /// saved yet wait for a yes (FEAT-0264).
    fn db_connections_read(&mut self, read: tool_db::dbeaver::Import) {
        let s = self.services.clone();
        if read.connections.is_empty() {
            let key = match read.skipped {
                0 => "db-import-none",
                _ => "db-import-none-known",
            };
            self.toasts.push(ToastLevel::Info, s.t(key));
            return;
        }
        let fresh = new_db_connections(&s.connections.read(), read.connections);
        if fresh.is_empty() {
            self.toasts
                .push(ToastLevel::Info, s.t("db-import-all-there"));
        } else {
            self.db_import = Some((fresh, read.skipped));
        }
    }

    /// The yes: each becomes a database connection, without a password.
    fn import_db_connections(&mut self, found: Vec<tool_db::dbeaver::Found>) {
        let s = self.services.clone();
        let mut done = 0usize;
        let mut failed = None;
        {
            let mut connections = s.connections.write();
            for f in new_db_connections(&connections, found) {
                match connections.upsert(db_profile(&f)) {
                    Ok(()) => done += 1,
                    Err(e) => failed = Some(e.to_string()),
                }
            }
        }
        if done > 0 {
            s.events.publish(Event::ConnectionsChanged);
            self.toasts.push(
                ToastLevel::Success,
                s.i18n.t_args("db-imported", &[("n", &done.to_string())]),
            );
        }
        if let Some(e) = failed {
            self.toasts.push(ToastLevel::Error, e);
        }
    }

    /// Remove a connection so that the delete can be undone (FEAT-0262):
    /// out of the list now, with a toast that offers Undo; its secrets
    /// stay in the vault until that toast is gone.
    fn remove_connection_held(
        &mut self,
        id: &str,
        name: &str,
    ) -> Result<(), hs_core::connections::RemoveError> {
        let s = self.services.clone();
        let held = s.connections.write().remove_held(id, s.secrets.as_ref())?;
        if let Some(held) = held {
            self.held_connections.push((Instant::now(), held));
            self.toasts.push_action(
                ToastLevel::Info,
                s.i18n.t_args("conn-removed", &[("name", name)]),
                hs_ui::toast::ToastAction {
                    icon: hs_ui::icons::ph::ARROW_COUNTER_CLOCKWISE,
                    label: s.t("undo"),
                    command: format!("connection.undo:{id}"),
                },
            );
        }
        Ok(())
    }

    /// Undo on a removed connection's toast: back in the list, in its
    /// row, with the secrets it never lost.
    fn restore_connection(&mut self, id: &str) {
        let Some(at) = self
            .held_connections
            .iter()
            .position(|(_, h)| h.profile.id == id)
        else {
            return;
        };
        let (_, held) = self.held_connections.remove(at);
        let s = self.services.clone();
        let name = held.profile.name.clone();
        let res = s.connections.write().restore(held);
        match res {
            Ok(()) => {
                s.events.publish(Event::ConnectionsChanged);
                self.toasts.push(
                    ToastLevel::Success,
                    s.i18n.t_args("conn-restored", &[("name", &name)]),
                );
            }
            Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
        }
    }

    /// The removed connections whose toast is gone (`all`: every one,
    /// before the workspace or the app goes) stay removed: their secrets
    /// leave the vault. Should the vault have locked meanwhile, the
    /// profile is put back instead, so no secret is left with nothing
    /// pointing at it.
    fn settle_held_connections(&mut self, all: bool) {
        if self.held_connections.is_empty() {
            return;
        }
        let due = |at: &Instant| all || at.elapsed() >= hs_ui::toast::ACTION_TTL;
        let (settle, keep): (Vec<_>, Vec<_>) = std::mem::take(&mut self.held_connections)
            .into_iter()
            .partition(|(at, _)| due(at));
        self.held_connections = keep;
        let s = self.services.clone();
        for (_, held) in settle {
            let res = s
                .connections
                .read()
                .purge_removed(&held, s.secrets.as_ref());
            if let Err(e) = res {
                let name = held.profile.name.clone();
                let back = s.connections.write().restore(held);
                s.events.publish(Event::ConnectionsChanged);
                tracing::warn!("a removed connection's secrets stayed: {e}");
                match back {
                    Ok(()) => self.toasts.push(
                        ToastLevel::Warning,
                        s.i18n.t_args("conn-remove-put-back", &[("name", &name)]),
                    ),
                    Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                }
            }
        }
    }

    /// Run `command` in a tab of the activity `factory`: the one in
    /// front if it is one, else any, else a new one. An Undo's way back
    /// to the tool that deleted the item, whose own tab may have closed
    /// with it.
    fn run_in_tool(&mut self, factory: &str, command: &str) {
        let of = |t: &crate::tabspace::TabEntry| t.factory_id == factory;
        let front = self
            .tabs
            .active
            .filter(|a| self.tabs.tabs.iter().any(|t| t.id == *a && of(t)));
        let mut tab = front.or_else(|| self.tabs.tabs.iter().find(|t| of(t)).map(|t| t.id));
        if tab.is_none() {
            self.open_tool(factory, None);
            tab = self.tabs.active;
        }
        let Some(tab) = tab else {
            return;
        };
        let env = self.services.environments.read().active.clone();
        let mut actions = Vec::new();
        if let Some(t) = self.tabs.get_mut(tab) {
            let mut cx = ToolContext {
                services: &self.services,
                tab_id: tab,
                env_id: env.as_deref(),
                actions: &mut actions,
                is_home: false,
            };
            crate::stall::timed(&t.factory_id, "command", || {
                t.tool.run_command(command, &mut cx)
            });
        }
        self.pending_actions.extend(actions);
    }

    /// Sign in to a saved registry with `docker login`.
    ///
    /// The password is read from the vault here and written to the
    /// command's **stdin**; it is never an argument, because an
    /// argument list is readable by anything that can see the process
    /// table.
    fn registry_sign_in(&mut self, index: usize) {
        let Some(reg) = self
            .services
            .settings
            .read()
            .containers
            .registries
            .get(index)
            .cloned()
        else {
            return;
        };
        let password = match self.reveal_secret(&reg.password) {
            Ok(p) => p,
            Err(e) => {
                self.toasts.push(ToastLevel::Error, e);
                return;
            }
        };
        // The local engine: signing in is a credential store on this
        // machine, not something done to a particular host.
        let engine = hs_container::Engine::new("docker", Default::default());
        let inv = hs_container::registry::login(&engine, reg.host(), &reg.user);
        let env = engine.env();
        let name = if reg.name.trim().is_empty() {
            reg.host().to_string()
        } else {
            reg.name.clone()
        };
        let name = if name.is_empty() {
            "Docker Hub".to_string()
        } else {
            name
        };
        let waker = self.services.runtime.waker();
        let said_to = self.background_said.clone();
        self.services.runtime.spawn_blocking(move || {
            let said = hs_container::registry::run_with_secret(&inv, &env, &password);
            let row = match said {
                Ok(text) if text.trim().is_empty() => {
                    (ToastLevel::Success, format!("{name}: signed in"))
                }
                Ok(text) => (ToastLevel::Success, format!("{name}: {}", text.trim())),
                Err(e) => (ToastLevel::Error, format!("{name}: {e}")),
            };
            said_to.lock().push(row);
            waker.request_repaint();
        });
    }

    /// `helm repo add`, with the password on stdin when there is one.
    fn chart_repo_add(&mut self, index: usize) {
        let Some(repo) = self
            .services
            .settings
            .read()
            .containers
            .chart_repos
            .get(index)
            .cloned()
        else {
            return;
        };
        let password = if repo.needs_auth() {
            match self.reveal_secret(&repo.password) {
                Ok(p) => p,
                Err(e) => {
                    self.toasts.push(ToastLevel::Error, e);
                    return;
                }
            }
        } else {
            String::new()
        };
        let inv = hs_container::registry::helm_repo_add(&repo.name, &repo.url, &repo.user);
        let name = repo.name.clone();
        let waker = self.services.runtime.waker();
        let said_to = self.background_said.clone();
        self.services.runtime.spawn_blocking(move || {
            let said = hs_container::registry::run_with_secret(&inv, &[], &password);
            let row = match said {
                Ok(text) if text.trim().is_empty() => {
                    (ToastLevel::Success, format!("{name}: added"))
                }
                Ok(text) => (ToastLevel::Success, format!("{name}: {}", text.trim())),
                Err(e) => (ToastLevel::Error, format!("{name}: {e}")),
            };
            said_to.lock().push(row);
            waker.request_repaint();
        });
    }

    /// Resolve a `secret:<ulid>` for a command that is about to run.
    fn reveal_secret(&self, value: &str) -> Result<String, String> {
        if value.is_empty() {
            return Ok(String::new());
        }
        match hs_core::secrets::SecretRef::parse(value) {
            Some(r) => {
                if self.services.secrets.is_locked() {
                    return Err(self.services.t("s3-vault-locked"));
                }
                self.services
                    .secrets
                    .get(&r)
                    .map(|s| {
                        use secrecy::ExposeSecret;
                        s.expose_secret().to_string()
                    })
                    .map_err(|e| e.to_string())
            }
            // Text the form has not saved to the vault yet.
            None => Ok(value.to_string()),
        }
    }

    fn apply_settings_effects(&mut self, effects: Vec<SettingsEffect>, ctx: &egui::Context) {
        for e in effects {
            match e {
                SettingsEffect::SettingsChanged => {
                    if let Err(err) = self.services.save_settings() {
                        self.toasts.push(ToastLevel::Error, err.to_string());
                    }
                    let level = self.services.settings.read().general.log_level.clone();
                    self.logging.set_filter(&level);
                    self.dock.min_level = crate::dock::level_from_name(&level);
                }
                // Signing in and adding a chart repository both run a
                // command that is handed a secret on stdin, so both go
                // to a worker: the UI thread never blocks (ADR-013).
                SettingsEffect::RegistrySignIn(i) => self.registry_sign_in(i),
                SettingsEffect::ChartRepoAdd(i) => self.chart_repo_add(i),
                SettingsEffect::ThemeChanged => {
                    let (appearance, zoom) = {
                        let s = self.services.settings.read();
                        (s.appearance.clone(), s.appearance.ui_zoom)
                    };
                    self.theme = Theme::from_settings(&appearance);
                    hs_ui::theme::install(ctx, &appearance);
                    hs_ui::theme::apply_font_size(
                        ctx,
                        self.services.settings.read().appearance.ui_font_size,
                    );
                    ctx.set_zoom_factor(zoom);
                    self.services.events.publish(Event::ThemeChanged);
                    let _ = self.services.save_settings();
                }
                SettingsEffect::FontsChanged => {
                    hs_ui::fonts::install(ctx, &font_choice(&self.services));
                    hs_ui::emoji::install(ctx, emoji_style(&self.services));
                    let _ = self.services.save_settings();
                }
                SettingsEffect::CheckUpdates => self.start_update_check(),
                SettingsEffect::DownloadUpdate => {
                    if let hs_core::updater::UpdateStatus::Available {
                        candidate,
                        asset,
                        exe,
                        ..
                    } = self.services.updater.status()
                    {
                        self.services
                            .updater
                            .download(&self.services.jobs, candidate, asset, exe);
                    }
                }
                SettingsEffect::InstallUpdate => self.install_update(ctx),
                SettingsEffect::RevertUpdate => self.confirm_revert = true,
                SettingsEffect::SkipUpdate(tag) => {
                    self.services.settings.write().updates.skipped_version = Some(tag);
                    let _ = self.services.save_settings();
                    self.services
                        .updater
                        .set_status(hs_core::updater::UpdateStatus::Idle);
                    self.update_badge = None;
                }
                SettingsEffect::LockVault => self.run_action("vault.lock"),
                SettingsEffect::ChangeMasterPassword => {
                    self.vault_dialog = VaultDialog::ChangeMaster;
                    self.password.reset();
                }
                SettingsEffect::EnvironmentsChanged => {
                    self.services.events.publish(Event::EnvironmentsChanged);
                    self.toasts
                        .push(ToastLevel::Success, self.services.t("toast-saved"));
                }
                SettingsEffect::ConnectionsChanged => {
                    self.services.events.publish(Event::ConnectionsChanged);
                    self.toasts
                        .push(ToastLevel::Success, self.services.t("toast-saved"));
                }
                SettingsEffect::ConfirmRemoveProject(id, name) => {
                    self.confirm_remove_project = Some((id, name));
                }
                SettingsEffect::CloseTabsShowing(item) => self.close_tabs_showing(&item),
                SettingsEffect::CloseTabsForConnection(id) => self.close_tabs_for_connection(&id),
                SettingsEffect::ConfirmRemoveRepo(id, name) => {
                    self.confirm_remove_repo = Some((id, name));
                }
                SettingsEffect::OpenRepo(path) => {
                    self.reveal_rail("git");
                    self.open_tool(
                        "git",
                        Some(OpenRequest::File {
                            uri: path.to_string_lossy().to_string(),
                            line: None,
                        }),
                    );
                }
                SettingsEffect::OpenConnection { tool, id } => {
                    // Settings saved it a moment ago, so the activity reads
                    // the profile the user is looking at. `open_tool` focuses
                    // the tab that already has it, or opens a new one.
                    self.services.events.publish(Event::ConnectionsChanged);
                    self.reveal_rail(&tool);
                    self.open_tool(&tool, Some(OpenRequest::Connection { id }));
                }
                SettingsEffect::OpenProject(root) => {
                    self.reveal_rail("editor");
                    self.open_tool(
                        "editor",
                        Some(OpenRequest::File {
                            uri: root.to_string_lossy().to_string(),
                            line: None,
                        }),
                    );
                }
                SettingsEffect::DeleteWorkspace => {
                    let name = self.services.workspace.read().meta.name.clone();
                    self.workspace_dialog = WorkspaceDialog::ConfirmDelete {
                        name,
                        delete_files: true,
                    };
                }
                SettingsEffect::RenameWorkspace(name) => {
                    let old_name = self.services.workspace.read().meta.name.clone();
                    let result = self.registry.rename_open(
                        &self.services.paths,
                        &mut self.services.workspace.write(),
                        &name,
                    );
                    match result {
                        Ok(()) => {
                            if self.services.settings.read().general.startup_workspace == old_name {
                                self.services.settings.write().general.startup_workspace =
                                    name.clone();
                            }
                            self.settings_ui.lock().state.ws_name =
                                Some((name.clone(), name.clone()));
                            self.services
                                .events
                                .publish(Event::WorkspaceSwitched { name: name.clone() });
                            if let Err(e) = self.services.save_settings() {
                                self.toasts.push(ToastLevel::Error, e.to_string());
                            } else {
                                self.toasts.push(
                                    ToastLevel::Success,
                                    self.services
                                        .i18n
                                        .t_args("settings-workspace-renamed", &[("name", &name)]),
                                );
                            }
                        }
                        Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                }
                // The tabs' logo is loaded once per workspace; a new or
                // removed logo is the other time it is read (CR-0043).
                SettingsEffect::WorkspaceLogoChanged => {
                    hs_ui::icons::reload_workspace_logo(ctx);
                    ctx.request_repaint();
                }
                SettingsEffect::FileCopied(work, logo) => self.copies.push((work, logo)),
                SettingsEffect::Toast(level, text) => self.toasts.push(level, text),
                SettingsEffect::ImportEnvironment => {
                    self.file_ask.ask(ShellAsk::ImportEnvironment, || {
                        hs_core::file_dialog::Dialog::new()
                            .add_filter("Environment JSON", &["json"])
                            .pick_file()
                    });
                }
                SettingsEffect::ExportEnvironment(format) => {
                    // Copy the draft's rows before the file dialog: the
                    // settings lock must not be held while a native dialog
                    // is open.
                    let payload = {
                        let hub = self.settings_ui.lock();
                        hub.state.env_draft.as_ref().map(|(draft, vars)| {
                            let rows = vars
                                .iter()
                                .filter(|r| r.enabled && !r.key.trim().is_empty())
                                .map(|r| tool_api::env_export::Row {
                                    key: r.key.trim().to_string(),
                                    value: r.value.clone(),
                                    secret: r.secret,
                                })
                                .collect::<Vec<_>>();
                            (draft.name.clone(), rows)
                        })
                    };
                    let Some((name, rows)) = payload else {
                        continue;
                    };
                    let omitted = tool_api::env_export::omitted_secrets(&rows);
                    let stem = name
                        .chars()
                        .map(|c| {
                            if c.is_alphanumeric() || c == '-' || c == '_' {
                                c
                            } else {
                                '-'
                            }
                        })
                        .collect::<String>();
                    let file_name = format!("{stem}-{}.json", format.id());
                    self.file_ask.ask(
                        ShellAsk::ExportEnvironment {
                            name,
                            rows,
                            format,
                            omitted,
                        },
                        || {
                            hs_core::file_dialog::Dialog::new()
                                .add_filter("Environment JSON", &["json"])
                                .set_file_name(file_name)
                                .save_file()
                        },
                    );
                }
                SettingsEffect::ExportSettings => {
                    self.portable = PortableDialog::Export;
                    self.password.reset();
                }
                SettingsEffect::ImportSettings => {
                    self.portable = PortableDialog::Import;
                    self.password.reset();
                }
                SettingsEffect::SpeakSample(text) => {
                    let rate = self.services.settings.read().accessibility.tts_rate;
                    if let Err(e) = self.tts.speak(&text, rate) {
                        self.toasts.push(ToastLevel::Error, e);
                    }
                }
                SettingsEffect::StopSpeaking => self.tts.stop(),
                SettingsEffect::RunInTerminal(command) => {
                    self.open_tool(
                        "terminal",
                        Some(OpenRequest::Terminal {
                            cwd: None,
                            host: None,
                            profile: None,
                            command: Some(command.clone()),
                        }),
                    );
                    let msg = self
                        .services
                        .i18n
                        .t_args("settings-install-running", &[("command", &command)]);
                    self.toasts.push(ToastLevel::Info, msg);
                }
                SettingsEffect::OpenUrl(url) => self.pending_open_url = Some(url),
                SettingsEffect::RunAction(id) => self.run_action(&id),
                SettingsEffect::CopySecret(value) => {
                    // The next frame starts its timer.
                    hs_ui::varpeek::copy_secret(ctx, value);
                    self.toasts.push(
                        hs_core::tool::ToastLevel::Info,
                        self.services.t("settings-cred-copied"),
                    );
                }
                SettingsEffect::SyncEnvironments { from, to } => {
                    let result = (|| {
                        let src = self.registry.peek(&self.services.paths, &from)?;
                        let dst = self.registry.peek(&self.services.paths, &to)?;
                        Registry::clone_environments(&src, &dst)
                    })();
                    match result {
                        Ok(n) => {
                            let current = self.services.workspace.read().meta.name.clone();
                            if to == current {
                                let dir = self.services.workspace.read().environments_dir();
                                *self.services.environments.write() =
                                    hs_core::environments::Environments::load(&dir);
                                self.services.events.publish(Event::EnvironmentsChanged);
                            }
                            self.toasts.push(
                                ToastLevel::Success,
                                self.services.i18n.t_args(
                                    "settings-workspace-envs-copied",
                                    &[("count", &n.to_string()), ("to", &to)],
                                ),
                            );
                        }
                        Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                }
            }
        }
    }

    /// New Workspace and Delete Workspace modals.
    /// One workspace in the switcher menu: the logo, the name and the
    /// Delete button, drawn as **one** row that is clickable along its
    /// whole length.
    ///
    /// It used to be a logo beside a `selectable_label`, so only the few
    /// pixels of the name itself switched workspace and everything
    /// around it was dead (owner's report, 2026-10-24). The Delete
    /// button is interacted with after the row and therefore sits on top
    /// of it, which is what keeps the two apart.
    fn ws_menu_row(
        &self,
        ui: &mut egui::Ui,
        name: &str,
        root: &std::path::Path,
        current: bool,
        can_delete: bool,
    ) -> Option<WsRow> {
        let width = ui.available_width();
        let (rect, resp) =
            ui.allocate_exact_size(egui::vec2(width, WS_MENU_ROW_H), egui::Sense::click());
        let trash = can_delete.then(|| {
            let r = egui::Rect::from_min_size(
                egui::pos2(
                    rect.right() - WS_MENU_TRASH_W - WS_MENU_PAD / 2.0,
                    rect.top(),
                ),
                egui::vec2(WS_MENU_TRASH_W, rect.height()),
            );
            let resp = ui
                .interact(r, ui.id().with(("ws-delete", name)), egui::Sense::click())
                .on_hover_cursor(egui::CursorIcon::PointingHand);
            (r, resp)
        });
        let over_trash = trash.as_ref().is_some_and(|(_, r)| r.hovered());

        let theme = &self.theme;
        let fill = if current {
            theme.accent.linear_multiply(0.30)
        } else if resp.hovered() {
            theme.surface_hover
        } else {
            egui::Color32::TRANSPARENT
        };
        if fill != egui::Color32::TRANSPARENT {
            ui.painter()
                .rect_filled(rect, egui::CornerRadius::same(4), fill);
        }

        let mark = egui::Rect::from_min_size(
            egui::pos2(
                rect.left() + WS_MENU_PAD,
                rect.center().y - WS_MARK_ROW / 2.0,
            ),
            egui::vec2(WS_MARK_ROW, WS_MARK_ROW),
        );
        match ws_logo_image(root) {
            Some(img) => img.corner_radius(3.0).paint_at(ui, mark),
            None => hs_ui::lettered::paint(ui.painter(), mark, name),
        }

        // The name stops where the Delete button starts, so the two
        // never overlap however long the name is.
        let text_left = mark.right() + WS_MENU_PAD;
        let text_right = rect.right()
            - if can_delete {
                WS_MENU_PAD + WS_MENU_TRASH_W
            } else {
                WS_MENU_PAD
            };
        let mut job = egui::text::LayoutJob::single_section(
            name.to_string(),
            egui::TextFormat::simple(
                egui::FontId::proportional(14.0),
                if current { theme.accent } else { theme.text },
            ),
        );
        job.wrap = egui::text::TextWrapping::truncate_at_width((text_right - text_left).max(1.0));
        let galley = ui.painter().layout_job(job);
        let elided = galley.elided;
        ui.painter().galley(
            egui::pos2(text_left, rect.center().y - galley.size().y / 2.0),
            galley,
            theme.text,
        );
        // A name the row could not show in full is worth a tooltip; one
        // that fits would only repeat itself.
        if elided {
            resp.clone().tip(name);
        }

        if let Some((trash_rect, trash_resp)) = trash {
            ui.painter().text(
                trash_rect.center(),
                egui::Align2::CENTER_CENTER,
                hs_ui::icons::TRASH,
                egui::FontId::proportional(14.0),
                if trash_resp.hovered() {
                    theme.error
                } else {
                    theme.text_muted
                },
            );
            if trash_resp.clicked() {
                return Some(WsRow::Delete);
            }
        }
        // `over_trash` is belt and braces: the Delete button is on top,
        // so the row should not see that click at all.
        if resp.clicked() && !over_trash && !current {
            return Some(WsRow::Switch);
        }
        None
    }

    fn workspace_dialogs(&mut self, ctx: &egui::Context) {
        let s = self.services.clone();
        let theme = self.theme.clone();
        match &mut self.workspace_dialog {
            WorkspaceDialog::None => {}
            WorkspaceDialog::New {
                name,
                copy_from,
                icon,
            } => {
                let mut create = false;
                let mut cancel = false;
                let ws_roots: Vec<(String, std::path::PathBuf)> = self
                    .registry
                    .workspaces
                    .iter()
                    .map(|w| (w.name.clone(), s.paths.resolve_path(&w.path)))
                    .collect();
                let modal = egui::Modal::new(egui::Id::new("hs-ws-new")).show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.heading(s.t("workspace-new-title"));
                    ui.add_space(6.0);
                    hs_ui::form::hint(ui, &theme, &s.t("workspace-new-hint"));
                    ui.add_space(8.0);
                    hs_ui::form::centred_row(ui, |ui| {
                        ui.label(s.t("workspace-name"));
                        let r = hs_ui::form::text_field(ui, name, &s.t("workspace-name-hint"));
                        r.request_focus();
                        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                            create = true;
                        }
                    });
                    ui.add_space(8.0);
                    // The row is the logo's height before it opens, so the
                    // label and buttons sit on the logo's middle line (CR-0061).
                    let logo_row = egui::Layout::left_to_right(egui::Align::Center);
                    ui.allocate_ui_with_layout(
                        egui::vec2(ui.available_width(), 40.0),
                        logo_row,
                        |ui| {
                            ui.label(s.t("workspace-logo"));
                            let (rect, _) = ui
                                .allocate_exact_size(egui::vec2(40.0, 40.0), egui::Sense::hover());
                            ui.painter().rect_filled(rect, 6.0, theme.surface);
                            if let Some(img) = icon.as_ref().and_then(|p| logo_image(p)) {
                                img.fit_to_exact_size(egui::vec2(36.0, 36.0))
                                    .paint_at(ui, rect.shrink(2.0));
                            } else {
                                hs_ui::lettered::paint(ui.painter(), rect.shrink(2.0), name);
                            }
                            ui.add_space(6.0);
                            let choose = hs_ui::form::button(
                                ui,
                                &theme,
                                hs_ui::icons::ph::IMAGE,
                                &s.t("workspace-logo-choose"),
                            )
                            .clicked();
                            if let Some(p) =
                                hs_core::file_dialog::one("workspace-dialog-logo", choose, || {
                                    hs_core::file_dialog::Dialog::new()
                                        .add_filter("Image", hs_core::workspace::ICON_EXTS)
                                        .pick_file()
                                })
                            {
                                *icon = Some(p);
                            }
                            if icon.is_some()
                                && hs_ui::form::button(
                                    ui,
                                    &theme,
                                    hs_ui::icons::TRASH,
                                    &s.t("workspace-logo-remove"),
                                )
                                .clicked()
                            {
                                *icon = None;
                            }
                        },
                    );
                    ui.add_space(2.0);
                    hs_ui::form::hint(ui, &theme, &s.t("workspace-logo-hint"));
                    ui.add_space(8.0);
                    hs_ui::form::centred_row(ui, |ui| {
                        ui.label(s.t("workspace-copy-from"));
                        let none = s.t("workspace-copy-none");
                        let selected = copy_from.clone().unwrap_or_else(|| none.clone());
                        let none_mark = hs_ui::form::Mark::glyph(
                            hs_ui::icons::WORKSPACE,
                            Some(theme.text_muted),
                        )
                        .sized(WS_MARK_ROW);
                        let mark_of = |name: &str| {
                            ws_dropdown_mark(
                                name,
                                ws_roots
                                    .iter()
                                    .find(|(n, _)| n == name)
                                    .and_then(|(_, root)| ws_logo_image(root)),
                            )
                        };
                        let selected_mark = match copy_from.as_deref() {
                            Some(n) => mark_of(n),
                            None => none_mark.clone(),
                        };
                        let grown = hs_ui::form::growing_combo(ui, egui::Id::new("ws-copy-from"));
                        hs_ui::form::mark_combo(ui, grown, selected_mark, selected, |ui| {
                            hs_ui::form::mark_selectable_value(
                                ui, copy_from, None, none_mark, &none,
                            );
                            for (n, _) in &ws_roots {
                                hs_ui::form::mark_selectable_value(
                                    ui,
                                    copy_from,
                                    Some(n.clone()),
                                    mark_of(n),
                                    n,
                                );
                            }
                        });
                    });
                    ui.add_space(2.0);
                    hs_ui::form::hint(ui, &theme, &s.t("workspace-copy-from-hint"));
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if hs_ui::form::primary_button(
                            ui,
                            &theme,
                            &format!("{} {}", hs_ui::icons::ph::PLUS, s.t("workspace-create")),
                        )
                        .clicked()
                        {
                            create = true;
                        }
                        if hs_ui::form::button(ui, &theme, hs_ui::icons::ph::X, &s.t("cancel"))
                            .clicked()
                        {
                            cancel = true;
                        }
                    });
                });
                if modal.should_close() {
                    cancel = true;
                }
                if create && !name.trim().is_empty() {
                    let name = name.trim().to_string();
                    let copy_from = copy_from.clone();
                    let icon = icon.clone();
                    self.workspace_dialog = WorkspaceDialog::None;
                    self.create_workspace(&name, copy_from.as_deref(), icon.as_deref());
                } else if cancel {
                    self.workspace_dialog = WorkspaceDialog::None;
                }
            }
            WorkspaceDialog::ConfirmDelete { name, delete_files } => {
                let name = name.clone();
                let mut files = *delete_files;
                let mut decide: Option<bool> = None;
                let modal = egui::Modal::new(egui::Id::new("hs-ws-del")).show(ctx, |ui| {
                    ui.set_width(440.0);
                    ui.heading(s.t("workspace-delete-title"));
                    ui.add_space(6.0);
                    ui.label(s.i18n.t_args("workspace-delete-body", &[("name", &name)]));
                    ui.add_space(6.0);
                    ui.checkbox(&mut files, s.t("workspace-delete-files"));
                    ui.add_space(12.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if hs_ui::form::danger_button(
                            ui,
                            &theme,
                            &format!("{} {}", hs_ui::icons::TRASH, s.t("delete")),
                        )
                        .clicked()
                        {
                            decide = Some(true);
                        }
                        if hs_ui::form::button(ui, &theme, hs_ui::icons::ph::X, &s.t("cancel"))
                            .clicked()
                        {
                            decide = Some(false);
                        }
                    });
                });
                if let WorkspaceDialog::ConfirmDelete { delete_files, .. } =
                    &mut self.workspace_dialog
                {
                    *delete_files = files;
                }
                if modal.should_close() && decide.is_none() {
                    decide = Some(false);
                }
                match decide {
                    Some(true) => {
                        self.workspace_dialog = WorkspaceDialog::None;
                        self.delete_workspace(&name, files);
                    }
                    Some(false) => self.workspace_dialog = WorkspaceDialog::None,
                    None => {}
                }
            }
        }
    }

    fn create_workspace(
        &mut self,
        name: &str,
        copy_from: Option<&str>,
        icon: Option<&std::path::Path>,
    ) {
        // Load the chosen source workspace read-only (never through
        // `Registry::open`, which would move `last_opened`).
        let source = copy_from.and_then(|src| {
            if src == self.services.workspace.read().meta.name {
                return Some(self.services.workspace.read().clone());
            }
            let entry = self.registry.workspaces.iter().find(|w| w.name == src)?;
            let root = self.services.paths.resolve_path(&entry.path);
            hs_core::workspace::Workspace::open_or_create(&root, src).ok()
        });
        // The logo is copied on the blocking pool once the workspace is
        // there (BUG-0166); the title bar takes it when it lands.
        let result = self
            .registry
            .create(&self.services.paths, name, source.as_ref(), None);
        match result {
            Ok(ws) => {
                if let Some(src) = icon.map(std::path::Path::to_path_buf) {
                    let root = ws.root().to_path_buf();
                    self.copies.push((
                        self.services.runtime.offload(move || {
                            hs_core::workspace::set_workspace_icon(&root, &src)
                                .map(|_| String::new())
                                .map_err(|e| e.to_string())
                        }),
                        true,
                    ));
                }
                self.switch_to_workspace(name);
                self.toasts.push(
                    ToastLevel::Success,
                    self.services
                        .i18n
                        .t_args("workspace-created", &[("name", name)]),
                );
            }
            Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
        }
    }

    fn delete_workspace(&mut self, name: &str, delete_files: bool) {
        let remaining: Vec<String> = self
            .registry
            .names()
            .into_iter()
            .filter(|n| n != name)
            .collect();
        let Some(next) = remaining.first().cloned() else {
            self.toasts
                .push(ToastLevel::Error, self.services.t("workspace-delete-last"));
            return;
        };
        let switch_away = self.services.workspace.read().meta.name == name;
        if switch_away {
            self.switch_to_workspace(&next);
        }
        self.parked.remove(name);
        // A startup preference pointing at the deleted workspace would
        // fail at the next launch; the registry's own fallback takes over.
        if self.services.settings.read().general.startup_workspace == name {
            self.services
                .settings
                .write()
                .general
                .startup_workspace
                .clear();
            let _ = self.services.save_settings();
        }
        match self
            .registry
            .remove(&self.services.paths, name, delete_files)
        {
            Ok(()) => self.toasts.push(
                ToastLevel::Success,
                self.services
                    .i18n
                    .t_args("workspace-deleted", &[("name", name)]),
            ),
            Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
        }
    }

    fn vault_dialogs(&mut self, ctx: &egui::Context) {
        use crate::vault_work::{Step, VaultWork};
        let s = self.services.clone();
        // The answer to a password given on an earlier frame.
        if let Some(work) = &self.vault_work
            && let Some(done) = work.finished()
        {
            let step = work.step;
            self.vault_work = None;
            self.password.busy = None;
            match (step, done) {
                (Step::Unlock, Err(_)) => {
                    // The dialog stays for another try.
                    self.password.error = Some(s.t("vault-wrong"));
                    self.password.password.clear();
                    self.password.just_opened = true;
                }
                (step, done) => {
                    match (step, done) {
                        (Step::Create | Step::Unlock, Ok(())) => {
                            self.services.events.publish(Event::VaultUnlocked);
                            self.toasts
                                .push(ToastLevel::Success, s.t("vault-unlocked-toast"));
                        }
                        (Step::ChangeMaster, Ok(())) => {
                            self.toasts.push(ToastLevel::Success, s.t("toast-saved"))
                        }
                        (_, Err(e)) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                    self.password = PasswordDialogState::default();
                    self.vault_dialog = VaultDialog::None;
                }
            }
        }
        // (title, body, confirm, ok, cancel, mismatch) keys, the step, and
        // what the dialog says while the step runs.
        let (keys, step, doing) = match self.vault_dialog {
            VaultDialog::None => return,
            VaultDialog::Create => (
                [
                    "vault-create-title",
                    "vault-create-body",
                    "vault-password-confirm",
                    "vault-create",
                    "vault-later",
                    "vault-mismatch",
                ],
                Step::Create,
                "vault-creating",
            ),
            VaultDialog::Unlock => (
                [
                    "vault-unlock-title",
                    "",
                    "",
                    "vault-unlock",
                    "vault-later",
                    "vault-wrong",
                ],
                Step::Unlock,
                "vault-unlocking",
            ),
            VaultDialog::ChangeMaster => (
                [
                    "settings-vault-change",
                    "vault-create-body",
                    "vault-password-confirm",
                    "save",
                    "cancel",
                    "vault-mismatch",
                ],
                Step::ChangeMaster,
                "vault-changing",
            ),
        };
        let said = keys.map(|k| if k.is_empty() { String::new() } else { s.t(k) });
        let [title, body, confirm, ok, cancel, mismatch] = &said;
        let password = s.t("vault-password");
        let labels = PasswordLabels {
            title,
            body,
            password: &password,
            confirm: (!confirm.is_empty()).then_some(confirm.as_str()),
            ok,
            cancel,
            mismatch,
        };
        match dialog::password(ctx, &self.theme, &mut self.password, &labels) {
            Some(Ok(pw)) => {
                // Deriving the key takes most of a second: off the UI
                // thread, with the dialog saying what it is doing.
                self.password.error = None;
                self.password.busy = Some(s.t(doing));
                self.vault_work = Some(VaultWork::start(
                    &s.runtime,
                    s.secrets.clone(),
                    step,
                    SecretString::from(pw),
                ));
            }
            Some(Err(())) => {
                self.password = PasswordDialogState::default();
                self.vault_dialog = VaultDialog::None;
            }
            None => {}
        }
    }

    fn top_bar(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        // The same air above and below the row, so the pickers and buttons
        // never sit on the bar's bottom rule (owner, 2026-11-10); the
        // panel's height is these margins and the 38 px buttons
        // (`TOP_BAR_HEIGHT`).
        egui::Frame::new()
            .inner_margin(egui::Margin {
                left: 10,
                right: 10,
                top: TOP_BAR_MARGIN_Y,
                bottom: TOP_BAR_MARGIN_Y,
            })
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;
                    ui.add(app_logo().fit_to_exact_size(egui::vec2(22.0, 22.0)));
                    ui.label(
                        egui::RichText::new(s.t("app-name"))
                            .strong()
                            .size(16.0)
                            .color(self.theme.accent),
                    );
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let theme = self.theme.clone();
                        // A maximized inner tab keeps the logo, Snip and
                        // Read Aloud, and Restore beside them (FEAT-0198).
                        if self.maximized {
                            if hs_ui::form::icon_button(
                                ui,
                                &theme,
                                hs_ui::icons::RESTORE,
                                20.0,
                                true,
                            )
                            .tip(s.t("tab-restore-tip"))
                            .clicked()
                            {
                                self.maximized = false;
                            }
                            if s.settings.read().accessibility.tts_enabled {
                                self.tts_menu(ui);
                            }
                            self.snip_menu(ui);
                            self.presentation_mark(ui);
                            return;
                        }
                        if hs_ui::form::icon_button(ui, &theme, hs_ui::icons::SETTINGS, 20.0, false)
                            .tip(s.t("settings"))
                            .clicked()
                        {
                            self.open_settings(None);
                        }
                        let locked = s.secrets.is_locked();
                        let lock_icon = if locked {
                            hs_ui::icons::LOCK
                        } else {
                            hs_ui::icons::UNLOCK
                        };
                        let r = hs_ui::form::icon_button(ui, &theme, lock_icon, 20.0, false);
                        // Vault state colour on top of the button glyph.
                        ui.painter().text(
                            r.rect.center(),
                            egui::Align2::CENTER_CENTER,
                            lock_icon,
                            egui::FontId::proportional(20.0),
                            if locked { theme.warning } else { theme.success },
                        );
                        if r.tip(if locked {
                            s.t("vault-tip-locked")
                        } else {
                            s.t("vault-tip-unlocked")
                        })
                        .clicked()
                        {
                            self.pending_actions.push(Action::RunCommand {
                                id: if locked {
                                    "vault.unlock".into()
                                } else {
                                    "vault.lock".into()
                                },
                            });
                        }
                        if s.settings.read().accessibility.tts_enabled {
                            self.tts_menu(ui);
                        }
                        self.snip_menu(ui);
                        self.presentation_mark(ui);
                        if hs_ui::form::icon_button(ui, &theme, hs_ui::icons::BELL, 20.0, false)
                            .tip(s.t("notifications"))
                            .clicked()
                        {
                            self.notifications_open = !self.notifications_open;
                            self.notifications_opened_this_frame = self.notifications_open;
                        }
                        if hs_ui::form::icon_button(ui, &theme, hs_ui::icons::SEARCH, 20.0, false)
                            .tip(s.t("quick-open"))
                            .clicked()
                        {
                            self.palette.open(PaletteMode::QuickOpen);
                        }
                        // The two pickers sit here, left of Quick Open and
                        // behind a separator: they say *where you are*,
                        // which is a different kind of thing from the
                        // actions beside them (owner's requirement,
                        // 2026-10-26). Each is wrapped in its own
                        // left-to-right group so its label stays on its
                        // left; in this right-to-left layout the one added
                        // first ends up rightmost, so Environment comes
                        // before Workspace.
                        // The pair is fenced on both sides, and each
                        // separator keeps its own breathing room rather
                        // than touching the control next to it (owner's
                        // requirement, 2026-10-26).
                        ui.add_space(SWITCHER_GAP);
                        ui.separator();
                        ui.add_space(SWITCHER_GAP);
                        // Still right-to-left here, so each item added
                        // lands further left: the control first and its
                        // label second puts the label on the control's
                        // left, and the Environment pair before the
                        // Workspace pair puts Workspace leftmost. A
                        // nested `horizontal` inherits this direction
                        // (labels on the wrong side) and a nested
                        // `with_layout` takes all the width that is left,
                        // so neither is the way to group a pair here.
                        //
                        // These two labels are not hints: they name what
                        // the window is pointed at, which is the first
                        // thing to check before running anything, so they
                        // are bold, a little over body size and in the
                        // full text colour rather than small and muted.
                        let name = |t: String| {
                            egui::RichText::new(t)
                                .size(SWITCHER_LABEL_SIZE)
                                .strong()
                                .color(theme.text)
                        };
                        // Both pickers are a field's height: the
                        // workspace's mark filled the old, shorter button
                        // edge to edge, and the environment box was
                        // shorter still. Buttons and combo boxes take
                        // their height from `interact_size` (owner,
                        // 2026-11-10).
                        let compact = ui.spacing().interact_size.y;
                        ui.spacing_mut().interact_size.y = hs_ui::form::field_height(ui);
                        self.environment_switcher(ui);
                        ui.label(name(s.t("env-label")));
                        // The two pickers are separate questions - which
                        // project, and which environment of it - so a rule
                        // divides them rather than a gap alone (owner's
                        // requirement, 2026-10-26).
                        ui.add_space(SWITCHER_GAP);
                        ui.separator();
                        ui.add_space(SWITCHER_GAP);
                        self.workspace_switcher(ui);
                        ui.label(name(s.t("workspace-label")));
                        ui.spacing_mut().interact_size.y = compact;
                        ui.add_space(SWITCHER_GAP);
                        ui.separator();
                        ui.add_space(SWITCHER_GAP);
                    });
                });
            });
    }

    /// The workspace picker: which set of connections, environments and
    /// tabs is open.
    fn workspace_switcher(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        // Workspace switcher.
        let ws_name = s.workspace.read().meta.name.clone();
        let ws_root = s.workspace.read().root().to_path_buf();
        let ws_logo = ws_logo_image(&ws_root);
        // No logo: the button keeps a tile's room and the tile is painted
        // into it once laid out (CR-0082).
        let tile_id = egui::Id::new("ws-title-tile");
        let workspace_button = match ws_logo {
            Some(image) => egui::Button::image_and_text(
                image
                    .fit_to_exact_size(egui::vec2(WS_MARK_TITLE, WS_MARK_TITLE))
                    .corner_radius(4.0),
                ws_name.clone(),
            ),
            None => egui::Button::new((
                egui::Atom::custom(tile_id, egui::Vec2::splat(WS_MARK_TITLE)),
                ws_name.clone(),
            )),
        }
        .right_text(hs_ui::icons::CARET_DOWN);
        let rows: Vec<(String, std::path::PathBuf)> = self
            .registry
            .workspaces
            .iter()
            .map(|w| (w.name.clone(), s.paths.resolve_path(&w.path)))
            .collect();
        // One workspace must always remain.
        let can_delete = rows.len() > 1;
        let new_label = s.t("workspace-new");
        let names: Vec<String> = rows.iter().map(|(n, _)| n.clone()).collect();
        let menu_w = ws_menu_width(ui, &names, can_delete, &new_label);
        // `Popup::menu` rather than `MenuButton`, because this
        // menu is not in a menu bar and the width has to be
        // ours to set.
        let ws_atoms = workspace_button.atom_ui(ui);
        if let Some(rect) = ws_atoms.rect(tile_id) {
            hs_ui::lettered::paint(ui.painter(), rect, &ws_name);
        }
        let ws_response = ws_atoms.response;
        egui::Popup::menu(&ws_response).width(menu_w).show(|ui| {
            ui.set_width(menu_w);
            for (n, root) in rows {
                match self.ws_menu_row(ui, &n, &root, n == ws_name, can_delete) {
                    Some(WsRow::Switch) => {
                        self.pending_actions.push(Action::RunCommand {
                            id: format!("ws:{n}"),
                        });
                        ui.close();
                    }
                    Some(WsRow::Delete) => {
                        self.pending_actions.push(Action::RunCommand {
                            id: format!("ws.delete:{n}"),
                        });
                        ui.close();
                    }
                    None => {}
                }
            }
            ui.separator();
            if hs_ui::form::selectable_label(
                ui,
                false,
                format!("{} {new_label}", hs_ui::icons::TAB_NEW),
            )
            .clicked()
            {
                self.pending_actions.push(Action::RunCommand {
                    id: "ws.new".into(),
                });
            }
        });
    }

    /// The environment picker: which set of variables and guards applies.
    fn environment_switcher(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        // Environment switcher
        let (active_name, active_col, active_mark) = {
            let envs = s.environments.read();
            match envs.active_env() {
                Some(e) => (
                    e.name.clone(),
                    self.theme.env_colour(&e.name, e.colour.as_deref()),
                    env_dropdown_mark(&self.theme, Some(e)),
                ),
                None => (
                    s.t("env-none"),
                    self.theme.text_muted,
                    env_dropdown_mark(&self.theme, None),
                ),
            }
        };
        // The protected state is the mark's red shield (FEAT-0106).
        let label = egui::RichText::new(active_name).color(active_col);
        let grown = hs_ui::form::growing_combo(ui, egui::Id::new("env"));
        hs_ui::form::mark_combo(ui, grown, active_mark, label, |ui| {
            if hs_ui::form::mark_selectable(
                ui,
                s.environments.read().active.is_none(),
                env_dropdown_mark(&self.theme, None),
                s.t("env-none"),
            )
            .clicked()
            {
                self.pending_actions
                    .push(Action::RunCommand { id: "env:".into() });
            }
            let list: Vec<(String, String, Option<String>, hs_ui::form::Mark)> = s
                .environments
                .read()
                .all()
                .iter()
                .map(|e| {
                    (
                        e.id.clone(),
                        e.name.clone(),
                        e.colour.clone(),
                        env_dropdown_mark(&self.theme, Some(e)),
                    )
                })
                .collect();
            let active = s.environments.read().active.clone();
            for (id, name, colour, mark) in list {
                let col = self.theme.env_colour(&name, colour.as_deref());
                let txt = egui::RichText::new(name).color(col);
                if hs_ui::form::mark_selectable(ui, active.as_deref() == Some(&id), mark, txt)
                    .clicked()
                {
                    self.pending_actions.push(Action::RunCommand {
                        id: format!("env:{id}"),
                    });
                }
            }
        });
    }

    fn tab_strip(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        let (min_w, gap, height) = {
            let st = s.settings.read();
            (
                st.appearance.min_tab_width,
                st.appearance.tab_gap,
                st.appearance.tab_height(),
            )
        };
        let labels = TabStripLabels {
            new_tab: s.t("tab-new"),
            close: s.t("tab-close"),
            close_others: s.t("tab-close-others"),
            close_left: s.t("tab-close-left"),
            close_right: s.t("tab-close-right"),
            pin: s.t("tab-pin"),
            unpin: s.t("tab-unpin"),
            duplicate: s.t("tab-duplicate"),
            duplicate_blocked: s.t("tab-duplicate-blocked"),
            copy_path: s.t("editor-copy-path"),
            maximize: String::new(),
        };
        let activity_title = |id: &str| -> String {
            self.factories
                .iter()
                .find(|f| f.descriptor().id == id)
                .map(|f| self.services.t(f.descriptor().title_key))
                .unwrap_or_else(|| id.to_string())
        };
        let material = |id: &str| s.settings.read().appearance.material_icons(id);
        let look = crate::tabspace::ViewLook {
            coloured: s.settings.read().appearance.rail_coloured,
            logo: hs_ui::icons::workspace_logo_uri(ui.ctx(), &s),
        };
        let all = self.tabs.views(&activity_title, &material, &look);
        // Index map from the strip's slice back into the full tab list, so
        // reorder and close-left/right keep working on the filtered strip.
        let group = self.group.clone();
        let index_map: Vec<usize> = all
            .iter()
            .enumerate()
            .filter(|(_, v)| {
                group
                    .as_deref()
                    .is_none_or(|g| group_of(&v.factory_id) == g)
            })
            .map(|(i, _)| i)
            .collect();
        let views: Vec<_> = index_map.iter().map(|&i| all[i].clone()).collect();
        let group_ids: Vec<u64> = views.iter().map(|v| v.id).collect();
        let strip = TabStrip {
            theme: &self.theme,
            min_width: min_w,
            gap,
            active: self.tabs.active,
            labels: &labels,
            compact: false,
            show_new_tab: shows_new_tab(self.group.as_deref()),
            height: Some(height),
            maximize: None,
        };
        let r = strip.show(ui, &views);
        if let Some(id) = r.activated {
            self.tabs.activate(id);
        }
        if let Some(id) = r.close {
            self.close_tab(id, false);
        }
        if let Some((from, to)) = r.reorder
            && let (Some(&from), Some(&to)) = (index_map.get(from), index_map.get(to))
        {
            self.tabs.reorder(from, to);
        }
        if r.new_tab {
            match self.group.clone() {
                // The Editor's tabs are projects, and a project is added
                // in one place: the `+` takes the user to the form in
                // Settings rather than opening an untitled buffer that
                // belongs to nothing (owner's requirement, 2026-10-27).
                Some(g) if g == "editor" => {
                    self.run_action("settings:project:new");
                }
                // The same for the Git activity: its tabs are repositories,
                // and a repository is added on the form in Settings -> Git
                // (FEAT-0093).
                Some(g) if g == "git" => {
                    self.run_action("settings:git:repo:new");
                }
                // A new tab of this activity, not "open this activity":
                // for one with a dashboard home those are different
                // things, and the second does nothing when the dashboard
                // is what the `+` was clicked from.
                Some(g) => self.open_tool_in(&g, None, false),
                None => self.open_launcher_tab(),
            }
        }
        if let Some((id, action)) = r.menu {
            match action {
                TabMenuAction::Close => self.close_tab(id, false),
                TabMenuAction::CloseOthers => {
                    for other in self.tabs.close_others(id) {
                        if group_ids.contains(&other) {
                            self.close_tab(other, false);
                        }
                    }
                }
                TabMenuAction::CloseLeft => {
                    for other in self.tabs.close_side(id, true) {
                        if group_ids.contains(&other) {
                            self.close_tab(other, false);
                        }
                    }
                }
                TabMenuAction::CloseRight => {
                    // A pinned tab is drawn at the strip's head, so
                    // "to the right" is every closable tab, whatever
                    // its place in the list. The pinned ones are spared
                    // either way (owner's rule, CR-0029/CR-0041).
                    let pinned = self.tabs.tabs.iter().any(|t| t.id == id && t.pinned)
                        || self
                            .tabs
                            .tabs
                            .iter()
                            .any(|t| t.id == id && t.tool.tab_pinned() == Some(true));
                    let doomed = if pinned {
                        self.tabs.close_others(id)
                    } else {
                        self.tabs.close_side(id, false)
                    };
                    for other in doomed {
                        if group_ids.contains(&other) {
                            self.close_tab(other, false);
                        }
                    }
                }
                TabMenuAction::CopyPath | TabMenuAction::Maximize => {}
                TabMenuAction::Pin => self.pin_tab(id, true, &s),
                TabMenuAction::Unpin => {
                    let is_settings = self
                        .tabs
                        .tabs
                        .iter()
                        .any(|t| t.id == id && is_mandatory(&t.factory_id));
                    if !is_settings {
                        self.pin_tab(id, false, &s);
                    }
                }
                TabMenuAction::Duplicate => {
                    // The tool decides what a duplicate *is*: a copy of
                    // the tab for a scratch document, a numbered copy of
                    // the saved document for the API client.
                    let mut actions = Vec::new();
                    let env = self.services.environments.read().active.clone();
                    let dup = self.tabs.get_mut(id).map(|t| {
                        let mut cx = ToolContext {
                            services: &self.services,
                            tab_id: id,
                            env_id: env.as_deref(),
                            actions: &mut actions,
                            is_home: false,
                        };
                        (t.factory_id.clone(), t.tool.duplicate_state(&mut cx))
                    });
                    self.pending_actions.extend(actions);
                    if let Some((fid, state)) = dup
                        && !is_mandatory(&fid)
                        && let Some(i) = self.factory_index(&fid)
                    {
                        self.tabs
                            .open(self.factories[i].as_ref(), &self.services, Some(state));
                    }
                }
            }
        }
    }

    /// The environment stripe: **the open workspace's** active
    /// environment, the same for every tab.
    ///
    /// A tab used to be able to pin itself to a different one - whatever
    /// environment the connection it was opened from named - and the
    /// banner then read "This tab is pinned to …". An environment is a
    /// property of the workspace, not of a tab, and two tabs claiming
    /// different ones is a reading of the window nobody asked for
    /// (owner's requirement, 2026-10-25). `Tool::environment` went with
    /// it, so no tool can re-introduce the tie.
    fn env_banner(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        let envs = s.environments.read();
        let shown = envs.active_env();
        let banner = EnvBanner {
            theme: &self.theme,
            name: shown.map(|e| e.name.as_str()),
            colour: shown
                .map(|e| self.theme.env_colour(&e.name, e.colour.as_deref()))
                .unwrap_or(self.theme.border),
            protected: shown.is_some_and(|e| e.protected),
            mark: match shown {
                Some(e) => hs_ui::envmark::env_mark(e, &self.theme),
                None => (hs_ui::icons::ENVIRONMENT, self.theme.text_muted),
            },
            none_label: &s.t("env-none"),
            protected_label: &s.t("env-protected"),
        };
        banner.show(ui);
    }

    /// Whether the active tab draws a toolbar at all, so the panel can
    /// be left out rather than drawn empty. The two cases are the ones
    /// `toolbar` itself returns early on.
    /// Whether the strip above the pane is worth any height at all: a
    /// tool that draws no toolbar and offers no header gets none, rather
    /// than an empty bar.
    fn has_toolbar(&self) -> bool {
        self.tabs
            .active
            .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
            .is_some_and(|t| {
                !(t.home && t.tool.home_is_dashboard())
                    && (t.tool.draws_toolbar() || t.tool.header().is_some())
            })
    }

    fn toolbar(&mut self, ui: &mut egui::Ui) {
        let Some(a) = self.tabs.active else { return };
        let env = self.services.environments.read().active.clone();
        let mut actions = Vec::new();
        let services = self.services.clone();
        if let Some(t) = self.tabs.get_mut(a) {
            // A dashboard home tab holds no document and no connection, so
            // its activity's toolbar would aim Save, Run and Download at
            // nothing. Owner's report, 2026-10-17.
            if t.home && t.tool.home_is_dashboard() {
                return;
            }
            let is_home = t.home;
            // The band that says what this tab is looking at, above the
            // toolbar and drawn the same way for every activity.
            if let Some(h) = t.tool.header() {
                use crate::tools::note_links;
                let about = note_links::subject(&services, &t.factory_id, t.tool.as_ref());
                hs_ui::header::work_header(ui, &self.theme, &h, |ui| {
                    if let Some(link) = &about {
                        self.notes_menu
                            .show(ui, &services, &self.theme, link, &mut actions);
                    }
                });
            }
            if !t.tool.draws_toolbar() {
                self.pending_actions.extend(actions);
                return;
            }
            egui::Frame::new()
                .inner_margin(egui::Margin {
                    left: 8,
                    right: 8,
                    top: 8,
                    bottom: 8,
                })
                .show(ui, |ui| {
                    // Wrapped, so a narrow window moves buttons onto a
                    // second row instead of clipping them off the right
                    // edge. The hard-right group does not wrap with them:
                    // its corner is held back from the row here and drawn
                    // into by `hs_ui::toolbar::hard_right`, so the AI
                    // Assistant control stays top right however many rows
                    // the buttons take (owner's requirement, 2026-10-26).
                    let outer = ui.available_rect_before_wrap();
                    let salt = egui::Id::new("hs-toolbar").with(a);
                    let reserve = hs_ui::toolbar::right_reserve(ui.ctx(), salt);
                    hs_ui::toolbar::set_outer(ui, salt, outer);
                    let row = egui::Rect::from_min_max(
                        outer.min,
                        egui::pos2((outer.right() - reserve).max(outer.left()), outer.bottom()),
                    );
                    ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| {
                        ui.horizontal_wrapped(|ui| {
                            hs_ui::toolbar::strip_style(ui);
                            let mut cx = ToolContext {
                                services: &services,
                                tab_id: a,
                                env_id: env.as_deref(),
                                actions: &mut actions,
                                is_home,
                            };
                            crate::stall::timed(&t.factory_id, "toolbar", || {
                                t.tool.toolbar(ui, &mut cx)
                            });
                        });
                        hs_ui::toolbar::clear_outer(ui);
                    });
                });
        }
        self.pending_actions.extend(actions);
    }

    /// The activity rail (docs/04 §1): Home first, the tools in the order
    /// from Settings → Appearance → Activity Rail, then the sidebar toggle and
    /// Settings at the bottom. Labels under the icons are optional.
    fn rail(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        // Order and visibility belong to the open workspace (seeded from
        // the global settings the first time); labels and colour are global.
        let (labels, coloured, outlined) = {
            let st = s.settings.read();
            (
                st.appearance.rail_labels,
                st.appearance.rail_coloured,
                st.appearance.rail_icon_outline,
            )
        };
        let theme = self.theme.clone();
        let descs: Vec<(&'static str, &'static str, String)> = self
            .factories
            .iter()
            .map(|f| {
                (
                    f.descriptor().id,
                    f.descriptor().icon,
                    s.t(f.descriptor().title_key),
                )
            })
            .collect();
        let ordered = self.rail_tools();
        // Home stays at the top and the sidebar toggle and Settings at the
        // bottom; only the tools between them scroll, so a window too short
        // for every tool hides none of the three fixed entries. Labelled
        // entries are 50 px; when the tools would not fit at that size they
        // compact to 44 and then 40 px with no gap, and only scroll below
        // that. The decision is taken against the *window* height with the
        // tallest chrome (two tab rows, a toolbar) rather than the height
        // on offer right now, so the rail does not re-flow every time the
        // active activity has a different strip (owner's shots, 2026-10-22).
        let (entry_h, gap, pad) = if labels {
            let worst = ui.ctx().content_rect().height() - RAIL_CHROME_WORST;
            let n = ordered.len() as f32;
            let fits = |entry: f32, gap: f32, pad: f32| {
                n * (entry + gap) <= worst - 2.0 * pad - 3.0 * entry - 3.0 * pad
            };
            if fits(50.0, 2.0, 6.0) {
                (50.0, 2.0, 6.0)
            } else if fits(44.0, 0.0, 4.0) {
                (44.0, 0.0, 4.0)
            } else {
                (40.0, 0.0, 4.0)
            }
        } else {
            (24.0 + 10.0, 4.0, 6.0)
        };
        let label_h = labels.then_some(entry_h);
        let bottom_h = pad + entry_h + pad + entry_h + pad;
        let item = |this: &mut Self, ui: &mut egui::Ui, id: &str| {
            let Some((_, icon, title)) = descs.iter().find(|d| d.0 == id) else {
                return;
            };
            let active = this.group.as_deref() == Some(group_of(id));
            let count = this.tabs.tabs.iter().filter(|t| t.factory_id == id).count();
            let tip = if count > 1 && !is_mandatory(id) {
                format!("{title} ({count})")
            } else {
                title.clone()
            };
            let r = rail_item(
                ui, &theme, id, icon, title, active, coloured, outlined, label_h,
            )
            .tip(tip);
            // A drag that rests on an activity opens it, as a click does
            // (FEAT-0223).
            if r.clicked() || hs_ui::drops::spring(ui.ctx(), r.id, r.rect) {
                this.select_group(id);
                // The strip and main area change next frame; make sure it comes.
                ui.ctx().request_repaint();
            }
        };
        ui.vertical_centered(|ui| {
            ui.add_space(pad);
            item(self, ui, "home");
            ui.add_space(pad);
            let tools_h = (ui.available_height() - bottom_h).max(entry_h);
            egui::ScrollArea::vertical()
                .id_salt("hs-rail-scroll")
                .max_height(tools_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.vertical_centered(|ui| {
                        for id in ordered.iter().filter(|id| !is_mandatory(id)) {
                            item(self, ui, id);
                            ui.add_space(gap);
                        }
                    });
                });
            ui.with_layout(egui::Layout::bottom_up(egui::Align::Center), |ui| {
                ui.add_space(pad);
                item(self, ui, "settings");
                ui.add_space(pad);
                if rail_item(
                    ui,
                    &theme,
                    "sidebar",
                    hs_ui::icons::SIDEBAR,
                    &s.t("sidebar"),
                    self.sidebar_open,
                    coloured,
                    outlined,
                    label_h,
                )
                .tip(s.t("sidebar-toggle"))
                .clicked()
                {
                    self.sidebar_open = !self.sidebar_open;
                }
            });
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui) {
        let Some(a) = self.tabs.active else {
            ui.colored_label(self.theme.text_muted, self.services.t("launcher-title"));
            return;
        };
        let env = self.services.environments.read().active.clone();
        let mut actions = Vec::new();
        let services = self.services.clone();
        let mut drew = false;
        // A sidebar's buttons are the toolbar's size, so the column reads
        // as part of the same app rather than as a smaller one (CR-0027).
        ui.spacing_mut().button_padding = hs_ui::toolbar::BUTTON_PADDING;
        if let Some(t) = self.tabs.get_mut(a) {
            let is_home = t.home;
            let mut cx = ToolContext {
                services: &services,
                tab_id: a,
                env_id: env.as_deref(),
                actions: &mut actions,
                is_home,
            };
            drew = crate::stall::timed(&t.factory_id, "sidebar", || t.tool.sidebar(ui, &mut cx));
        }
        if !drew {
            ui.colored_label(self.theme.text_muted, self.services.t("app-tagline"));
        }
        self.pending_actions.extend(actions);
    }

    fn main_area(&mut self, ui: &mut egui::Ui) {
        if self.tabs.active.is_none() || self.tabs.tabs.is_empty() {
            let descs: Vec<&hs_core::tool::ToolDescriptor> =
                self.factories.iter().map(|f| f.descriptor()).collect();
            let closed: Vec<crate::launcher::RecentTab> = self
                .tabs
                .closed
                .iter()
                .enumerate()
                .map(|(i, c)| (i, c.factory_id.clone(), c.title.clone(), c.icon.clone()))
                .collect();
            let mut r = launcher::show(ui, &self.theme, &self.services, &mut self.launcher, &descs);
            // With no tabs there is no Home sidebar either, so the column
            // that normally carries Pinned and Recent is drawn under the
            // page instead of being lost.
            let side = ui
                .vertical_centered(|ui| {
                    ui.set_width(ui.available_width().min(520.0));
                    ui.add_space(20.0);
                    launcher::side(ui, &self.theme, &self.services, &descs, &closed)
                })
                .inner;
            r.reopen_closed = r.reopen_closed.or(side.reopen_closed);
            r.open_connection = r.open_connection.or(side.open_connection);
            if side.forget_closed.is_some() {
                self.confirm_forget_closed = side.forget_closed;
            }
            if let Some(id) = r.open_tool {
                self.open_tool(&id, None);
            }
            if let Some(i) = r.reopen_closed {
                self.reopen_closed(Some(i));
            }
            if let Some((tool, id)) = r.open_connection {
                self.open_tool(&tool, Some(OpenRequest::Connection { id }));
            }
            return;
        }
        let env = self.services.environments.read().active.clone();
        let services = self.services.clone();
        let mut actions = Vec::new();
        let protected = {
            let envs = services.environments.read();
            envs.active_env().is_some_and(|e| e.protected).then(|| {
                envs.active_env()
                    .map(|e| self.theme.env_colour(&e.name, e.colour.as_deref()))
                    .unwrap_or(self.theme.env_prod)
            })
        };
        let rect = ui.available_rect_before_wrap();
        self.main_rect = rect;
        if let Some(a) = self.tabs.active
            && let Some(t) = self.tabs.get_mut(a)
        {
            let is_home = t.home;
            let mut cx = ToolContext {
                services: &services,
                tab_id: a,
                env_id: env.as_deref(),
                actions: &mut actions,
                is_home,
            };
            crate::stall::timed(&t.factory_id, "pane", || t.tool.ui(ui, &mut cx));
        }
        if let Some(col) = protected {
            hs_ui::env_banner::protected_frame(ui, rect, col);
        }
        self.pending_actions.extend(actions);
    }

    /// Files dragged over the window from the system's file manager, and
    /// let go on it (docs/04, FEAT-0222). The system does not say where
    /// over the window they are, so they are the front tab's or the app's.
    fn file_drops(&mut self, ctx: &egui::Context) {
        let (hovering, dropped) = ctx.input(|i| {
            let paths: Vec<std::path::PathBuf> = i
                .raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect();
            (!i.raw.hovered_files.is_empty(), paths)
        });
        if !hovering && dropped.is_empty() {
            return;
        }
        // Behind a dialog nothing takes a file: the dialog is answered first.
        if self.palette.open || ctx.memory(|m| m.top_modal_layer().is_some()) {
            return;
        }
        let services = self.services.clone();
        let front = self.tabs.active;
        if dropped.is_empty() {
            let hint = front
                .and_then(|id| self.tabs.get_mut(id))
                .filter(|t| !t.home)
                .and_then(|t| {
                    let item = DragItem::Files(Vec::new());
                    t.tool.drop_hint(&item, &services)
                });
            let (rect, text) = match hint {
                Some(text) => (self.main_rect, text),
                None => (ctx.content_rect(), services.t("drop-open-hint")),
            };
            hs_ui::drops::outline(ctx, &self.theme, rect, &text);
            return;
        }
        let env = services.environments.read().active.clone();
        let mut actions = Vec::new();
        let tab = front.and_then(|id| self.tabs.get_mut(id));
        // The editor in front keeps the files dropped on it, in its own tab.
        let editor = tab
            .as_ref()
            .filter(|t| t.factory_id == "editor" && !t.home)
            .map(|t| t.id);
        let mut cx = ToolContext {
            services: &services,
            tab_id: front.unwrap_or_default(),
            env_id: env.as_deref(),
            actions: &mut actions,
            is_home: tab.as_ref().is_some_and(|t| t.home),
        };
        let tool = tab.map(|t| &mut *t.tool as &mut dyn hs_core::tool::Tool);
        let left = crate::drops::give(tool, DragItem::Files(dropped), &mut cx);
        self.pending_actions.extend(actions);
        let Some(DragItem::Files(left)) = left else {
            return;
        };
        let max = crate::drops::MAX_OPENED;
        if left.len() > max {
            self.toasts.push(
                ToastLevel::Warning,
                services.i18n.t_args(
                    "drop-too-many",
                    &[("n", &left.len().to_string()), ("max", &max.to_string())],
                ),
            );
        }
        for p in left.into_iter().take(max) {
            let tool = crate::drops::opener(&p);
            let uri = p.to_string_lossy().to_string();
            let request = Some(OpenRequest::File { uri, line: None });
            match editor {
                Some(id) if tool == "editor" && p.is_file() => {
                    self.focus_and_open(id, tool, request)
                }
                _ => self.open_tool(tool, request),
            }
        }
    }

    /// Something dragged out of one tool: its name at the pointer, the
    /// outline on a tab that takes it, and the drop (docs/04, FEAT-0223).
    /// The strip and the rail bring a tab forward by themselves.
    fn tool_drags(&mut self, ctx: &egui::Context) {
        let Some(dragged) = hs_ui::drops::dragged(ctx) else {
            self.drag_from = None;
            return;
        };
        // A drag starts in the tab in front; dropped there it does nothing.
        let from = *self.drag_from.get_or_insert(self.tabs.active);
        hs_ui::drops::ghost(ctx, &self.theme, &dragged.label);
        let over = ctx
            .pointer_latest_pos()
            .is_some_and(|p| self.main_rect.contains(p));
        let front = self.tabs.active;
        if !over || front == from || ctx.memory(|m| m.top_modal_layer().is_some()) {
            return;
        }
        let services = self.services.clone();
        let Some(tab) = front.and_then(|id| self.tabs.get_mut(id)) else {
            return;
        };
        let hint = (!tab.home)
            .then(|| tab.tool.drop_hint(&dragged.item, &services))
            .flatten();
        let Some(hint) = hint else {
            return;
        };
        if !ctx.input(|i| i.pointer.any_released()) {
            hs_ui::drops::outline(ctx, &self.theme, self.main_rect, &hint);
            return;
        }
        // A remote file is fetched by the tool that listed it.
        let (id, remote) = match (&dragged.item, from) {
            (DragItem::Remote { id }, Some(source)) => (source, Some(id.clone())),
            _ => (tab.id, None),
        };
        let env = services.environments.read().active.clone();
        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: &services,
            tab_id: id,
            env_id: env.as_deref(),
            actions: &mut actions,
            is_home: false,
        };
        if let Some(t) = self.tabs.get_mut(id) {
            match remote {
                Some(file) => t.tool.drag_open(&file, &mut cx),
                None => {
                    crate::drops::give(Some(t.tool.as_mut()), dragged.item.clone(), &mut cx);
                }
            }
        }
        self.pending_actions.extend(actions);
    }

    /// The tabs behind the one in front hand over what they finished.
    fn background_tabs(&mut self) {
        let services = self.services.clone();
        let env = services.environments.read().active.clone();
        let mut actions = Vec::new();
        let front = self.tabs.active;
        for t in self.tabs.tabs.iter_mut().filter(|t| Some(t.id) != front) {
            t.tool.background(&mut ToolContext {
                services: &services,
                tab_id: t.id,
                env_id: env.as_deref(),
                actions: &mut actions,
                is_home: t.home,
            });
        }
        self.pending_actions.extend(actions);
    }

    /// Long work that ended while another window was in front: the taskbar
    /// asks for attention, and the notifications say what it was
    /// (FEAT-0231).
    fn tell_finished(&mut self, ctx: &egui::Context) {
        let here = ctx.input(|i| i.focused);
        if here {
            self.toasts.back();
        }
        let ended = self.services.jobs.take_finished();
        let rule = {
            let g = &self.services.settings.read().general;
            crate::away::Rule {
                on: g.notify_done,
                after: Duration::from_secs(u64::from(g.notify_done_after)),
            }
        };
        let mut told = false;
        for f in self.away.worth_telling(ended, here, rule) {
            let (level, text) = crate::away::words(&self.services.i18n, &f);
            let opens = hs_ui::toast::Opens {
                tool: f.tool,
                tab: f.tab,
            };
            self.toasts.push_away(level, text, opens);
            told = true;
        }
        if told {
            ctx.send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(
                egui::UserAttentionType::Informational,
            ));
        }
    }

    /// Bring the tab a notification came from to the front, or its activity
    /// when the tab is gone or was never known.
    fn open_notified(&mut self, opens: &hs_ui::toast::Opens) {
        let tab = opens
            .tab
            .and_then(|id| self.tabs.tabs.iter().find(|t| t.id == id))
            .map(|t| (t.id, t.factory_id.clone()));
        match tab {
            Some((id, factory)) => self.focus_and_open(id, &factory, None),
            None if self.factory_index(&opens.tool).is_some() => self.select_group(&opens.tool),
            None => {}
        }
    }

    /// Turn presentation mode on or off (docs/06-security.md §7).
    fn toggle_presentation(&mut self) {
        let on = !presentation::on();
        if on {
            self.learn_names();
        }
        presentation::set(on);
        let text = if on {
            "presentation-on"
        } else {
            "presentation-off"
        };
        self.toasts.push(ToastLevel::Info, self.services.t(text));
    }

    fn learn_names(&mut self) {
        presentation::learn(self.services.connections.read().all());
        self.names_learned = Instant::now();
    }

    /// The title bar's mark while presentation mode is on: a click ends it.
    fn presentation_mark(&mut self, ui: &mut egui::Ui) {
        if !presentation::on() {
            return;
        }
        let theme = self.theme.clone();
        let icon = hs_ui::icons::ph::PRESENTATION;
        if hs_ui::form::icon_button(ui, &theme, icon, 20.0, true)
            .tip(self.services.t("presentation-tip"))
            .clicked()
        {
            self.toggle_presentation();
        }
    }

    fn status_bar(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        let theme = self.theme.clone();
        let text = |t: String| egui::RichText::new(t).size(13.0);
        let muted = |t: String| egui::RichText::new(t).size(13.0).color(theme.text_muted);
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(8, 0))
            .show(ui, |ui| {
                ui.horizontal_centered(|ui| {
                    ui.spacing_mut().item_spacing.x = 12.0;
                    if hs_ui::form::icon_button(
                        ui,
                        &theme,
                        hs_ui::icons::DOCK,
                        15.0,
                        self.dock_open,
                    )
                    .tip(s.t("dock-toggle"))
                    .clicked()
                    {
                        self.dock_open = !self.dock_open;
                    }
                    ui.label(text(shown(&self.status).into_owned()));
                    // What is under way: the newest running job, with its
                    // percentage when it reports one. A glyph, not a
                    // spinner: egui's spinner asks for a repaint on every
                    // frame it is drawn, which would run every tab's pane
                    // at the display's rate for as long as a job runs. The
                    // frame loop already comes back four times a second
                    // while one does, and that moves the figure.
                    if let Some(running) = s.jobs.front() {
                        ui.separator();
                        ui.label(text(format!(
                            "{} {}",
                            hs_ui::icons::ph::CIRCLE_NOTCH,
                            shown(&loading_text(&s.i18n, &running))
                        )));
                    }
                    if let Some(title) = s.jobs.serving() {
                        ui.separator();
                        ui.label(text(format!(
                            "{} {}",
                            hs_ui::icons::ph::HARD_DRIVES,
                            shown(&title)
                        )));
                    }
                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 12.0;
                        ui.label(muted(format!("v{}", s.version.version)));
                        ui.separator();
                        ui.label(muted(s.i18n.locale.clone()));
                        let n = s.jobs.running_count();
                        let jobs = s.i18n.t_args("status-jobs", &[("n", &n.to_string())]);
                        if ui
                            .add(
                                egui::Button::new(text(format!("{} {jobs}", hs_ui::icons::JOBS)))
                                    .frame(false),
                            )
                            .on_hover_cursor(egui::CursorIcon::PointingHand)
                            .tip(s.t("status-jobs-tip"))
                            .clicked()
                        {
                            self.dock_open = true;
                            self.dock.tab = dock::DockTab::Jobs;
                        }
                        ui.label(muted(
                            s.i18n.t_args(
                                "tab-count",
                                &[(
                                    "n",
                                    &self
                                        .tabs
                                        .tabs
                                        .iter()
                                        .filter(|t| !is_mandatory(&t.factory_id))
                                        .count()
                                        .to_string(),
                                )],
                            ),
                        ));
                        if let Some(v) = &self.update_badge {
                            let label = egui::RichText::new(format!(
                                "{} {} {v}",
                                hs_ui::icons::ARROW_UP,
                                s.t("update-badge")
                            ))
                            .size(13.0)
                            .color(egui::Color32::WHITE);
                            if ui
                                .add(
                                    egui::Button::new(label)
                                        .fill(theme.accent)
                                        .corner_radius(egui::CornerRadius::same(9)),
                                )
                                .on_hover_cursor(egui::CursorIcon::PointingHand)
                                .clicked()
                            {
                                self.open_settings(Some(settings_ui::Page::About));
                            }
                        }
                    });
                });
            });
    }

    fn handle_home_request(&mut self, r: HomeRequest) {
        match r {
            HomeRequest::OpenTool(id) => self.open_tool(&id, None),
            HomeRequest::ReopenClosed(i) => self.reopen_closed(Some(i)),
            HomeRequest::ForgetClosed(which) => self.confirm_forget_closed = Some(which),
            HomeRequest::OpenConnection { tool, id } => {
                self.open_tool(&tool, Some(OpenRequest::Connection { id }))
            }
            HomeRequest::OpenFolderAsProject => {
                // The same road as the Editor's own + buttons: a project
                // is added in one place, and that place is the form in
                // Settings (owner's requirement, 2026-10-27).
                self.run_action("settings:project:new:pick");
            }
            HomeRequest::NewConnection => {
                self.open_settings(Some(settings_ui::Page::Connections));
                self.settings_ui.lock().state.conn_draft = None;
                self.settings_ui.lock().state.conn_selected = None;
            }
            HomeRequest::NewWorkspace => self.run_action("ws.new"),
            HomeRequest::SwitchWorkspace(name) => self.run_action(&format!("ws:{name}")),
            HomeRequest::OpenSettingsPage(key) => {
                self.open_settings(settings_ui::Page::by_key(key));
            }
            HomeRequest::RunAction(a) => self.run_action(a),
            HomeRequest::Go(to) => {
                use hs_core::timeline::Goto;
                match to {
                    Goto::Tab(origin) => self.jump_to_problem(&origin),
                    Goto::Tool(jump) => self.open_tool(&jump.tool, Some(jump.request)),
                    Goto::AuditLog => self.run_action("app.audit"),
                }
            }
        }
    }

    /// The Read Aloud menu in the title bar: what the active tab offers,
    /// plus Stop while something is being read.
    fn tts_menu(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        let theme = self.theme.clone();
        let speaking = self.tts.is_speaking();
        let items: Vec<hs_core::tool::Speakable> = self
            .tabs
            .active
            .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
            .map(|t| t.tool.speakable())
            .unwrap_or_default();
        let icon = if speaking {
            hs_ui::icons::ph::SPEAKER_HIGH
        } else {
            hs_ui::icons::ph::SPEAKER_NONE
        };
        let r = hs_ui::form::icon_menu(ui, &theme, icon, 20.0, speaking, |ui| {
            ui.set_min_width(240.0);
            ui.label(
                egui::RichText::new(s.t("tts-menu-title"))
                    .strong()
                    .color(theme.text_muted),
            );
            if items.is_empty() {
                ui.label(egui::RichText::new(s.t("tts-nothing")).color(theme.text_muted));
            }
            let rate = s.settings.read().accessibility.tts_rate;
            for it in &items {
                let words = it.text.split_whitespace().count();
                let label = s.i18n.t_args(
                    "tts-read-item",
                    &[("label", &it.label), ("words", &words.to_string())],
                );
                if ui
                    .button(format!("{} {label}", hs_ui::icons::ph::PLAY))
                    .clicked()
                {
                    if let Err(e) = self.tts.speak(&it.text, rate) {
                        self.toasts.push(ToastLevel::Error, e);
                    }
                    ui.close();
                }
            }
            if speaking {
                ui.separator();
                if ui
                    .button(format!("{} {}", hs_ui::icons::ph::STOP, s.t("tts-stop")))
                    .clicked()
                {
                    self.tts.stop();
                    ui.close();
                }
            }
            ui.separator();
            if ui
                .button(format!(
                    "{} {}",
                    hs_ui::icons::SETTINGS,
                    s.t("tts-settings")
                ))
                .clicked()
            {
                self.open_settings(Some(settings_ui::Page::Accessibility));
                ui.close();
            }
        });
        r.tip(s.t("tts-tip"));
    }

    /// Settings export/import: confirm the master password, then pick the
    /// file. The bundle holds settings and shortcuts, never secrets.
    fn portable_dialogs(&mut self, ctx: &egui::Context) {
        if self.portable == PortableDialog::None {
            return;
        }
        use crate::vault_work::{Step, VaultWork};
        let s = self.services.clone();
        let exporting = self.portable == PortableDialog::Export;
        // The answer to a password given on an earlier frame.
        if let Some(work) = &self.portable_work
            && let Some(done) = work.finished()
        {
            self.portable_work = None;
            self.password.busy = None;
            if done.is_err() {
                self.password.error = Some(s.t("vault-wrong"));
                self.password.password.clear();
                self.password.just_opened = true;
            } else {
                self.services.events.publish(Event::VaultUnlocked);
                self.password = PasswordDialogState::default();
                self.portable = PortableDialog::None;
                if exporting {
                    self.export_settings();
                } else {
                    self.import_settings();
                }
                return;
            }
        }
        let labels = PasswordLabels {
            title: &s.t(if exporting {
                "settings-export-title"
            } else {
                "settings-import-title"
            }),
            body: &s.t("settings-portable-password-body"),
            password: &s.t("vault-password"),
            confirm: None,
            ok: &s.t("ok"),
            cancel: &s.t("cancel"),
            mismatch: &s.t("vault-wrong"),
        };
        match dialog::password(ctx, &self.theme, &mut self.password, &labels) {
            Some(Ok(pw)) => {
                if !s.secrets.exists() {
                    self.toasts
                        .push(ToastLevel::Error, s.t("settings-portable-no-vault"));
                    self.password = PasswordDialogState::default();
                    self.portable = PortableDialog::None;
                    return;
                }
                self.password.error = None;
                self.password.busy = Some(s.t("vault-unlocking"));
                self.portable_work = Some(VaultWork::start(
                    &s.runtime,
                    s.secrets.clone(),
                    Step::Unlock,
                    SecretString::from(pw),
                ));
            }
            Some(Err(())) => {
                self.password = PasswordDialogState::default();
                self.portable = PortableDialog::None;
            }
            None => {}
        }
    }

    /// The answer of the file dialog the shell asked for on an earlier
    /// frame, with what it was asked for.
    fn take_file_answer(&mut self, ctx: &egui::Context) {
        self.take_file_work(ctx);
        let Some((ask, paths)) = self.file_ask.take() else {
            return;
        };
        let rt = self.services.runtime.clone();
        let Some(path) = paths.into_iter().next() else {
            if matches!(ask, ShellAsk::Snip(_)) {
                self.toasts
                    .push(ToastLevel::Info, self.services.t("snip-copied"));
            }
            return;
        };
        match ask {
            ShellAsk::NewProject => {
                let mut ui = self.settings_ui.lock();
                if let Some(draft) = &mut ui.state.project_draft {
                    draft.entry = hs_core::projects::ProjectEntry::for_root(path);
                    draft.is_repo = draft.entry.root.join(".git").exists();
                }
            }
            // The file's work goes to the blocking pool; `take_file_work`
            // applies what it did on a later frame (BUG-0166).
            ShellAsk::ImportEnvironment => {
                self.file_work.push(rt.offload(move || {
                    ShellLanded::Environment(
                        std::fs::read_to_string(&path)
                            .map_err(|error| error.to_string())
                            .and_then(|text| tool_api::postman::import_environment_document(&text)),
                    )
                }));
            }
            ShellAsk::ExportEnvironment {
                name,
                rows,
                format,
                omitted,
            } => {
                let text = tool_api::env_export::render(&name, &rows, format);
                let count = rows.len().to_string();
                let msg = if omitted > 0 {
                    self.services.i18n.t_args(
                        "env-exported-secrets",
                        &[
                            ("name", &name),
                            ("count", &count),
                            ("omitted", &omitted.to_string()),
                        ],
                    )
                } else {
                    self.services
                        .i18n
                        .t_args("env-exported", &[("name", &name), ("count", &count)])
                };
                self.file_work.push(rt.offload(move || {
                    ShellLanded::Written(
                        std::fs::write(&path, text)
                            .map(|()| msg)
                            .map_err(|e| e.to_string()),
                    )
                }));
            }
            ShellAsk::ExportSettings => self.export_settings_to(path),
            ShellAsk::ImportSshConfig => {
                let too_big = self.services.t("ssh-import-too-big");
                self.file_work.push(rt.offload(move || {
                    // A config is typed by hand: a file far larger is
                    // not one, and is not read into memory to find out.
                    let size = std::fs::metadata(&path).map(|m| m.len());
                    ShellLanded::SshHosts(match size {
                        Ok(n) if n > hs_ssh::openssh::MAX_BYTES => Err(too_big),
                        Ok(_) => std::fs::read_to_string(&path)
                            .map(|text| hs_ssh::openssh::parse(&text))
                            .map_err(|e| e.to_string()),
                        Err(e) => Err(e.to_string()),
                    })
                }));
            }
            ShellAsk::ImportDbeaver => {
                let too_big = self.services.t("db-import-too-big");
                let not_one = self.services.t("db-import-not-one");
                self.file_work.push(rt.offload(move || {
                    let size = std::fs::metadata(&path).map(|m| m.len());
                    ShellLanded::DbConnections(match size {
                        Ok(n) if n > tool_db::dbeaver::MAX_BYTES => Err(too_big),
                        Ok(_) => std::fs::read_to_string(&path)
                            .map_err(|e| e.to_string())
                            // What the parser says of a wrong file names
                            // JSON; the toast says what was expected.
                            .and_then(|text| tool_db::dbeaver::parse(&text).map_err(|_| not_one)),
                        Err(e) => Err(e.to_string()),
                    })
                }));
            }
            ShellAsk::ImportSettings => {
                self.file_work.push(rt.offload(move || {
                    ShellLanded::Settings(
                        hs_core::portable::read(&path)
                            .map(Box::new)
                            .map_err(|e| e.to_string()),
                    )
                }));
            }
            ShellAsk::Snip(image) => {
                let msg = self
                    .services
                    .i18n
                    .t_args("snip-saved", &[("path", &path.display().to_string())]);
                self.file_work.push(
                    rt.offload(move || ShellLanded::Written(save_png(&image, &path).map(|()| msg))),
                );
            }
        }
    }

    /// What the blocking pool did with the shell's files, applied here at
    /// the start of a frame (BUG-0166).
    fn take_file_work(&mut self, ctx: &egui::Context) {
        let mut copied = Vec::new();
        self.copies.retain(|(work, logo)| match work.take() {
            Some(done) => {
                copied.push((done, *logo));
                false
            }
            None => true,
        });
        for (done, logo) in copied {
            match done {
                Ok(msg) => {
                    if logo {
                        hs_ui::icons::reload_workspace_logo(ctx);
                    }
                    // A new workspace's logo has no toast of its own: the
                    // workspace's creation already said so.
                    if !msg.is_empty() {
                        self.toasts.push(ToastLevel::Success, msg);
                    }
                }
                Err(e) => self.toasts.push(ToastLevel::Error, e),
            }
        }
        let mut landed = Vec::new();
        self.file_work.retain(|work| match work.take() {
            Some(done) => {
                landed.push(done);
                false
            }
            None => true,
        });
        for done in landed {
            match done {
                ShellLanded::Written(Ok(msg)) => self.toasts.push(ToastLevel::Success, msg),
                ShellLanded::Written(Err(e))
                | ShellLanded::Environment(Err(e))
                | ShellLanded::SshHosts(Err(e))
                | ShellLanded::DbConnections(Err(e))
                | ShellLanded::Settings(Err(e)) => self.toasts.push(ToastLevel::Error, e),
                ShellLanded::SshHosts(Ok(hosts)) => self.ssh_hosts_read(hosts),
                ShellLanded::DbConnections(Ok(read)) => self.db_connections_read(read),
                ShellLanded::Environment(Ok((name, imported))) => {
                    self.apply_imported_environment(name, imported)
                }
                ShellLanded::Settings(Ok(bundle)) => self.import_settings_bundle(*bundle, ctx),
            }
        }
    }

    /// An environment file's rows put into the environment being edited.
    fn apply_imported_environment(&mut self, name: String, imported: Vec<tool_api::model::Kv>) {
        let count = imported.iter().filter(|row| row.enabled).count();
        let mut hub = self.settings_ui.lock();
        if let Some((draft, vars)) = &mut hub.state.env_draft {
            if !name.trim().is_empty() {
                draft.name = name;
            }
            for row in imported.into_iter().filter(|row| row.enabled) {
                let secret = hs_core::secrets::SecretRef::parse(&row.value).is_some();
                if let Some(existing) = vars.iter_mut().find(|v| v.key == row.key) {
                    existing.value = row.value;
                    existing.enabled = true;
                    existing.secret = secret;
                } else {
                    vars.push(hs_ui::kv_editor::KvRow {
                        enabled: true,
                        key: row.key,
                        value: row.value,
                        secret,
                    });
                }
            }
            vars.sort_by(|a, b| a.key.cmp(&b.key));
            self.toasts.push(
                ToastLevel::Success,
                self.services.i18n.t_args(
                    "env-imported",
                    &[("name", &draft.name), ("count", &count.to_string())],
                ),
            );
        }
    }

    fn export_settings(&mut self) {
        self.file_ask.ask(ShellAsk::ExportSettings, || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name("hyperstack-settings.toml")
                .add_filter("HyperStack settings", &["toml"])
                .save_file()
        });
    }

    /// The settings bundle made here (it reads the live settings) and
    /// written on the blocking pool (BUG-0166).
    fn export_settings_to(&mut self, path: std::path::PathBuf) {
        let s = self.services.clone();
        let bundle = hs_core::portable::export(
            &s.settings.read(),
            &s.shortcuts.read(),
            &s.version.to_string(),
        );
        let msg = s.i18n.t_args(
            "settings-exported",
            &[("path", &path.display().to_string())],
        );
        self.file_work.push(s.runtime.offload(move || {
            ShellLanded::Written(
                hs_core::portable::write(&path, &bundle)
                    .map(|()| msg)
                    .map_err(|e| e.to_string()),
            )
        }));
    }

    fn import_settings(&mut self) {
        self.file_ask.ask(ShellAsk::ImportSettings, || {
            hs_core::file_dialog::Dialog::new()
                .add_filter("HyperStack settings", &["toml"])
                .pick_file()
        });
    }

    /// A settings file read on the blocking pool, put into the settings.
    fn import_settings_bundle(&mut self, bundle: hs_core::portable::Bundle, ctx: &egui::Context) {
        let s = self.services.clone();
        let report = {
            let mut settings = s.settings.write();
            let mut keymap = s.shortcuts.write();
            hs_core::portable::import(&bundle, &mut settings, &mut keymap)
        };
        if let Err(e) = s.save_settings() {
            self.toasts.push(ToastLevel::Error, e.to_string());
        }
        if let Err(e) = s.shortcuts.read().save(&s.paths.shortcuts_file()) {
            self.toasts.push(ToastLevel::Error, e.to_string());
        }
        self.apply_settings_effects(
            vec![SettingsEffect::ThemeChanged, SettingsEffect::FontsChanged],
            ctx,
        );
        self.toasts.push(
            ToastLevel::Success,
            s.i18n.t_args(
                "settings-imported",
                &[
                    ("added", &report.providers_added.to_string()),
                    ("updated", &report.providers_updated.to_string()),
                    ("keys", &report.shortcuts_set.to_string()),
                ],
            ),
        );
    }

    /// Tell every tool what the window has open, and keep a picture of
    /// the active tab so a dashboard has something to show for it. A tab
    /// that is not active is not drawn at all, so the only picture there
    /// can be is the last one taken while it was on screen.
    fn publish_tabs(&mut self, ctx: &egui::Context) {
        let active = self.tabs.active;
        // Each tab's mark, worked out as the strip works it out, so the
        // dashboard's Open Here card wears the same icon (owner,
        // 2026-11-07).
        let s = self.services.clone();
        let material = |id: &str| s.settings.read().appearance.material_icons(id);
        let look = crate::tabspace::ViewLook {
            coloured: s.settings.read().appearance.rail_coloured,
            logo: hs_ui::icons::workspace_logo_uri(ctx, &s),
        };
        let views = self
            .tabs
            .views(&|id: &str| id.to_string(), &material, &look);
        let tabs: Vec<hs_core::open_tabs::TabInfo> = self
            .tabs
            .tabs
            .iter()
            .zip(views)
            .map(|(t, v)| hs_core::open_tabs::TabInfo {
                id: t.id,
                factory_id: t.factory_id.clone(),
                title: t.tool.title().to_string(),
                subtitle: t.tool.subtitle().unwrap_or_default(),
                // Filled in from the cache below: `set` replaces the list,
                // so the picture has to be put back each frame.
                thumbnail: None,
                home: t.home,
                active: Some(t.id) == active,
                uri: t.tool.current_uri(),
                icon: v.icon.to_string(),
                icon_uri: v
                    .icon_image
                    .as_ref()
                    .and_then(|i| i.uri().map(str::to_string))
                    .or(v.icon_uri),
                icon_colour: v.icon_colour,
                prefix: v.prefix,
            })
            .collect();
        self.services.open_tabs.set(tabs);
        let mut roots = Vec::new();
        for t in &self.tabs.tabs {
            for root in t.tool.project_roots() {
                if !roots.contains(&root) {
                    roots.push(root);
                }
            }
        }
        self.services.open_tabs.set_projects(roots);
        for (id, uri) in &self.thumbs {
            self.services.open_tabs.set_thumbnail(*id, uri.clone());
        }
        // One capture every few seconds, and only when nothing else wants
        // the screenshot machinery.
        let now = ctx.input(|i| i.time);
        let due = self.thumb_at.is_none_or(|at| now - at > THUMB_EVERY);
        if due && self.snip.is_none() && self.thumb_wanted.is_none() && active.is_some() {
            self.thumb_at = Some(now);
            self.thumb_wanted = active;
            ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
        }
    }

    /// Take the picture asked for by `publish_tabs` out of the frame's
    /// events, shrink it and keep it for that tab.
    fn finish_thumb(&mut self, ctx: &egui::Context) {
        // A picture that was being made on an earlier frame.
        if let Some((id, uri, work)) = &self.thumb_work
            && let Some(made) = work.take()
        {
            let (id, uri) = (*id, uri.clone());
            self.thumb_work = None;
            if let Some(png) = made {
                // A fresh URI each time, so egui shows the new picture
                // rather than the cached old one. The previous bytes are
                // dropped with the key.
                if let Some(old) = self.thumbs.insert(id, uri.clone()) {
                    ctx.forget_image(&old);
                }
                ctx.include_bytes(uri, png);
            }
        }
        let Some(id) = self.thumb_wanted else {
            return;
        };
        // Snip wants the same event; let it have it and try again later.
        if self.snip.is_some() {
            return;
        }
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let Some(image) = shot else {
            return;
        };
        self.thumb_wanted = None;
        if self.main_rect == egui::Rect::NOTHING {
            return;
        }
        // Cropping, shrinking and PNG encoding a window's worth of pixels
        // took the frame every three seconds (BUG-0091); the screenshot
        // is shared, so handing it over copies nothing.
        let (rect, ppp) = (self.main_rect, ctx.pixels_per_point());
        let uri = format!("bytes://hs-thumb/{id}-{}.png", self.thumb_at.unwrap_or(0.0));
        let work = self
            .services
            .runtime
            .offload(move || thumbnail_png(&image, rect, ppp));
        self.thumb_work = Some((id, uri, work));
    }

    /// Snip: ask for a screenshot; `finish_snip` crops and delivers it on
    /// the next frame. Mandatory tabs have nothing worth snipping but
    /// snip fine anyway.
    fn request_snip(&mut self, what: Snip) {
        self.snip = Some(what);
    }

    fn finish_snip(&mut self, ctx: &egui::Context) {
        let shot = ctx.input(|i| {
            i.events.iter().find_map(|e| match e {
                egui::Event::Screenshot { image, .. } => Some(image.clone()),
                _ => None,
            })
        });
        let got_shot = shot.is_some();
        if let Some(image) = shot
            && let Some(what) = self.snip.take()
        {
            let ppp = ctx.pixels_per_point();
            let cropped = if what == Snip::Window || self.main_rect == egui::Rect::NOTHING {
                (*image).clone()
            } else {
                // Same clamping as a thumbnail: the rectangle can reach
                // the edge and epaint's own crop does not check.
                crop_pixels(&image, self.main_rect, ppp).unwrap_or_else(|| (*image).clone())
            };
            ctx.copy_image(cropped.clone());
            let s = self.services.clone();
            let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
            let title = self
                .tabs
                .active
                .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
                .map(|t| hs_core::storage::slug(&t.tool.title()))
                .unwrap_or_else(|| "hyperstack".into());
            let file_name = format!("{title}-{stamp}.png");
            let asked = self.file_ask.ask(ShellAsk::Snip(cropped), || {
                hs_core::file_dialog::Dialog::new()
                    .set_file_name(file_name)
                    .add_filter("PNG image", &["png"])
                    .save_file()
            });
            if !asked {
                // Another dialog is up: the picture is on the clipboard.
                self.toasts.push(ToastLevel::Info, s.t("snip-copied"));
            }
        } else if self.snip.is_some() && !got_shot {
            // Request once; eframe answers with Event::Screenshot next frame.
            if !ctx.memory(|m| {
                m.data
                    .get_temp::<bool>(egui::Id::new("hs-snip-asked"))
                    .unwrap_or(false)
            }) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Screenshot(egui::UserData::default()));
                ctx.memory_mut(|m| m.data.insert_temp(egui::Id::new("hs-snip-asked"), true));
            }
            ctx.request_repaint();
        }
        if self.snip.is_none() {
            ctx.memory_mut(|m| m.data.remove::<bool>(egui::Id::new("hs-snip-asked")));
        }
    }

    /// Print…: the active tab's HTML export, written under `tmp/` and opened
    /// in the browser (which prints to paper or PDF).
    fn print_active(&mut self) {
        let s = self.services.clone();
        let printable = self
            .tabs
            .active
            .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
            .and_then(|t| t.tool.printable());
        let Some(p) = printable else {
            self.toasts.push(ToastLevel::Info, s.t("print-nothing"));
            return;
        };
        let dark = self.theme.dark;
        let page = hs_core::html::document(&p.title, &p.subtitle, &p.html, dark);
        let dir = s.paths.tmp();
        let _ = std::fs::create_dir_all(&dir);
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
        let path = dir.join(format!(
            "print-{}-{stamp}.html",
            hs_core::storage::slug(&p.title)
        ));
        if let Err(e) = std::fs::write(&path, page) {
            self.toasts.push(ToastLevel::Error, e.to_string());
            return;
        }
        let url = format!("file:///{}", path.display().to_string().replace('\\', "/"));
        self.pending_open_url = Some(url);
        self.toasts.push(ToastLevel::Success, s.t("print-opened"));
    }

    /// Snip and Print menu in the title bar.
    fn snip_menu(&mut self, ui: &mut egui::Ui) {
        let s = self.services.clone();
        let theme = self.theme.clone();
        let r = hs_ui::form::icon_menu(ui, &theme, hs_ui::icons::ph::CAMERA, 20.0, false, |ui| {
            ui.set_min_width(220.0);
            let km = s.shortcuts.read();
            let key = |a: &str| {
                km.get(a)
                    .map(|c| format!("  {}", c.display()))
                    .unwrap_or_default()
            };
            if ui
                .button(format!(
                    "{} {}{}",
                    hs_ui::icons::ph::CROP,
                    s.t("snip-tab"),
                    key("snip.tab")
                ))
                .clicked()
            {
                self.request_snip(Snip::Tab);
                ui.close();
            }
            // A tab with inner tabs can be snipped with the other open
            // tabs left out of its row, maximized or not (FEAT-0198).
            if self.can_maximize()
                && ui
                    .button(format!(
                        "{} {}{}",
                        hs_ui::icons::ph::FRAME_CORNERS,
                        s.t("snip-pane"),
                        key("snip.pane")
                    ))
                    .clicked()
            {
                self.request_snip(Snip::Pane);
                ui.close();
            }
            if ui
                .button(format!(
                    "{} {}",
                    hs_ui::icons::ph::APP_WINDOW,
                    s.t("snip-window")
                ))
                .clicked()
            {
                self.request_snip(Snip::Window);
                ui.close();
            }
            ui.separator();
            if ui
                .button(format!(
                    "{} {}{}",
                    hs_ui::icons::ph::PRINTER,
                    s.t("print-tab"),
                    key("print.tab")
                ))
                .clicked()
            {
                self.print_active();
                ui.close();
            }
        });
        r.tip(s.t("snip-tip"));
    }

    fn notification_popup(&mut self, ctx: &egui::Context) {
        // Drawn whether or not the popup is still open: the dialog's own
        // click closes the popup.
        if self.confirm_clear_notifications {
            let s = &self.services;
            match hs_ui::dialog::confirm(
                ctx,
                &self.theme,
                "clear-notifications",
                &s.t("notifications-clear-title"),
                &s.t("notifications-clear-body"),
                &s.t("notifications-clear"),
                &s.t("cancel"),
                true,
            ) {
                hs_ui::dialog::DialogResult::Ok => {
                    self.toasts.clear();
                    self.confirm_clear_notifications = false;
                }
                hs_ui::dialog::DialogResult::Cancel => self.confirm_clear_notifications = false,
                _ => {}
            }
        }
        if !self.notifications_open {
            return;
        }
        let theme = self.theme.clone();
        let mut close = false;
        let mut clear = false;
        let mut remove: Option<usize> = None;
        let mut open: Option<hs_ui::toast::Opens> = None;
        let just_opened = std::mem::take(&mut self.notifications_opened_this_frame);
        let response = egui::Area::new(egui::Id::new("hs-notifications"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::RIGHT_TOP, egui::vec2(-12.0, 48.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(theme.panel_bg)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .corner_radius(egui::CornerRadius::same(8))
                    .inner_margin(egui::Margin::same(10))
                    .shadow(egui::epaint::Shadow {
                        offset: [0, 3],
                        blur: 12,
                        spread: 0,
                        color: Color32::from_black_alpha(100),
                    })
                    .show(ui, |ui| {
                        ui.set_width(360.0);
                        ui.horizontal(|ui| {
                            ui.heading(self.services.t("notifications-title"));
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .small_button(hs_ui::icons::TAB_CLOSE)
                                        .tip(self.services.t("close"))
                                        .clicked()
                                    {
                                        close = true;
                                    }
                                    // Disabled, not hidden, when there is
                                    // nothing to clear (CR-0067).
                                    if ui
                                        .add_enabled(
                                            !self.toasts.history.is_empty(),
                                            egui::Button::new(format!(
                                                "{} {}",
                                                hs_ui::icons::ph::BROOM,
                                                self.services.t("notifications-clear")
                                            ))
                                            .small(),
                                        )
                                        .clicked()
                                    {
                                        clear = true;
                                    }
                                },
                            );
                        });
                        ui.separator();
                        let history = &self.toasts.history;
                        if history.is_empty() {
                            ui.colored_label(
                                theme.text_muted,
                                self.services.t("notifications-none"),
                            );
                        } else {
                            egui::ScrollArea::vertical()
                                .max_height(360.0)
                                // An area keeps the height it had, so the
                                // list has to ask for its own (BUG-0222).
                                .min_scrolled_height(360.0)
                                .show(ui, |ui| {
                                    let count = history.len();
                                    for (k, item) in history.iter().rev().take(100).enumerate() {
                                        let (icon, colour) = match item.level {
                                            ToastLevel::Info => {
                                                (hs_ui::icons::INFO, theme.secondary)
                                            }
                                            ToastLevel::Success => {
                                                (hs_ui::icons::CHECK, theme.success)
                                            }
                                            ToastLevel::Warning => {
                                                (hs_ui::icons::WARNING, theme.warning)
                                            }
                                            ToastLevel::Error => (hs_ui::icons::ERROR, theme.error),
                                        };
                                        let row = ui.horizontal_top(|ui| {
                                            ui.colored_label(colour, icon);
                                            ui.vertical(|ui| {
                                                let text = hs_core::presentation::shown(&item.text);
                                                // Text that can be selected takes
                                                // the click from its row.
                                                let label = egui::Label::new(text).wrap();
                                                ui.add(match item.opens {
                                                    Some(_) => label.selectable(false),
                                                    None => label,
                                                });
                                                let elapsed =
                                                    item.at.elapsed().as_secs().to_string();
                                                let relative = self.services.i18n.t_args(
                                                    "notifications-seconds-ago",
                                                    &[("n", &elapsed)],
                                                );
                                                let relative = egui::Label::new(
                                                    egui::RichText::new(relative)
                                                        .small()
                                                        .color(theme.text_muted),
                                                );
                                                ui.add(match item.opens {
                                                    Some(_) => relative.selectable(false),
                                                    None => relative,
                                                });
                                            });
                                        });
                                        // Remove one, or Clear All behind its
                                        // confirmation, from a right-click
                                        // (CR-0067).
                                        let row = row.response.interact(egui::Sense::click());
                                        let row = match &item.opens {
                                            Some(o) => {
                                                let row = row
                                                    .on_hover_cursor(egui::CursorIcon::PointingHand)
                                                    .tip(self.services.t("notifications-open"));
                                                if row.clicked() {
                                                    open = Some(o.clone());
                                                }
                                                row
                                            }
                                            None => row,
                                        };
                                        row.context_menu(|ui| {
                                            if ui
                                                .button(format!(
                                                    "{} {}",
                                                    hs_ui::icons::ph::TRASH,
                                                    self.services.t("remove")
                                                ))
                                                .clicked()
                                            {
                                                remove = Some(count - 1 - k);
                                                ui.close();
                                            }
                                            if ui
                                                .button(format!(
                                                    "{} {}",
                                                    hs_ui::icons::ph::BROOM,
                                                    self.services.t("notifications-clear")
                                                ))
                                                .clicked()
                                            {
                                                clear = true;
                                                ui.close();
                                            }
                                        });
                                        ui.separator();
                                    }
                                });
                        }
                    });
            });
        if notification_popup_should_close(just_opened, response.response.clicked_elsewhere()) {
            close = true;
        }
        if let Some(i) = remove
            && i < self.toasts.history.len()
        {
            self.toasts.history.remove(i);
        }
        if clear {
            self.confirm_clear_notifications = true;
        }
        if let Some(o) = open {
            self.open_notified(&o);
            close = true;
        }
        if close {
            self.notifications_open = false;
        }
    }
}

impl eframe::App for HyperStackApp {
    /// Closing the window drops every tool, which is what ends their
    /// sessions: SSH channels, PTYs, database runners, Redis/NoSQL/S3
    /// clients and in-flight assistant requests all live in the tool
    /// structs. Without this the process exited with the sockets still
    /// open and the servers counting a connection each until they timed
    /// out.
    fn on_exit(&mut self) {
        // From here a tool's `Drop` ends its child processes in place
        // rather than on a thread that would not outlive the exit.
        hs_core::runtime::begin_shutdown();
        self.settle_held_connections(true);
        self.tabs.tabs.clear();
        self.parked.clear();
        self.services.audit.flush(std::time::Duration::from_secs(3));
        // The process leaves through `std::process::exit`, which runs no
        // destructors: flush the log here or its last lines are lost.
        self.logging.flush();
    }

    /// While a native file dialog is up the window paints and takes no
    /// input, as when the dialog was waited for in the frame: the action
    /// that asked cannot be changed under its answer (BUG-0098).
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw_input: &mut egui::RawInput) {
        if hs_core::file_dialog::is_open() {
            raw_input.events.retain(dialog_lets_through);
            raw_input.hovered_files.clear();
            raw_input.dropped_files.clear();
        }
    }

    /// Runs for a hidden window too, which `ui` does not.
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.tell_finished(ctx);
    }

    fn ui(&mut self, root: &mut egui::Ui, frame: &mut eframe::Frame) {
        // Reported when it goes out of scope, if the frame held the window.
        let _watch = crate::stall::Frame::start();
        let ctx = root.ctx().clone();
        let ctx = &ctx;
        // What background commands said, into toasts on the UI thread.
        for (level, text) in std::mem::take(&mut *self.background_said.lock()) {
            self.toasts.push(level, text);
        }
        self.take_file_answer(ctx);
        // The names presentation mode hides follow the saved connections:
        // looked at again each second, as a workspace, an import or an
        // edit can each change them.
        if presentation::on() && self.names_learned.elapsed() >= Duration::from_secs(1) {
            self.learn_names();
        }
        // A workspace picked on an earlier frame, now that the frame
        // saying so has been shown.
        if let Some((name, true)) = self.switching.clone() {
            self.switching = None;
            // The connections are the workspace's: what is held belongs
            // to the one being left.
            self.settle_held_connections(true);
            self.switch_to_workspace(&name);
            self.home.lock().guide = guide_due(&self.services);
        }
        // The CJK fallback, once the scan thread has looked for it: the
        // fonts installed at start-up did not have it yet (BUG-0105).
        if !self.fallback_fonts_installed && hs_ui::fonts::fallback_read() {
            self.fallback_fonts_installed = true;
            if hs_ui::fonts::fallbacks().is_some() {
                hs_ui::fonts::install(ctx, &font_choice(&self.services));
            }
        }
        if !self.first_frame_done {
            self.first_frame_done = true;
            if let Some(st) = self.services.updater.mark_started_ok() {
                self.toasts.push(
                    ToastLevel::Success,
                    self.services
                        .i18n
                        .t_args("update-toast-installed", &[("version", &st.installed)]),
                );
            } else if let Some(st) = self.services.updater.failed_install() {
                self.toasts.push(
                    ToastLevel::Warning,
                    self.services
                        .i18n
                        .t_args("update-toast-failed-install", &[("version", &st.installed)]),
                );
            }
        }
        self.poll_updater(ctx);
        self.finish_snip(ctx);
        // System mode follows the OS: when its preference flips, our own
        // palette (tabs, sidebar, terminal colours) has to flip with egui's.
        if hs_ui::theme::sync_system(ctx)
            && self.services.settings.read().appearance.mode == "system"
        {
            let appearance = self.services.settings.read().appearance.clone();
            self.theme = Theme::from_settings(&appearance);
            hs_ui::theme::install(ctx, &appearance);
            self.services.events.publish(Event::ThemeChanged);
        }
        // Idle tracking for the vault relock.
        if ctx.input(|i| !i.events.is_empty() || i.pointer.any_down()) {
            self.last_input = Instant::now();
        }
        if hs_ui::varpeek::take_secret_copied(ctx) {
            let after = self
                .services
                .settings
                .read()
                .security
                .clear_clipboard_after_seconds;
            // 0 means "leave it alone", which is the only honest reading of
            // a zero timer.
            self.clear_clipboard_at =
                (after > 0).then(|| Instant::now() + Duration::from_secs(u64::from(after)));
        }
        // A copied secret does not sit on the clipboard for ever.
        if let Some(at) = self.clear_clipboard_at
            && Instant::now() >= at
        {
            ctx.copy_text(String::new());
            self.clear_clipboard_at = None;
        }
        if self.clear_clipboard_at.is_some() {
            ctx.request_repaint_after(Duration::from_millis(500));
        }
        let relock = self.services.settings.read().security.relock_after_minutes;
        if relock > 0
            && !self.services.secrets.is_locked()
            && self.last_input.elapsed() > Duration::from_secs(u64::from(relock) * 60)
        {
            self.run_action("vault.lock");
        }

        // Events published since the last frame go to every tab.
        let events = self.services.events.drain();
        if !events.is_empty() {
            let env = self.services.environments.read().active.clone();
            let services = self.services.clone();
            let mut actions = Vec::new();
            for t in &mut self.tabs.tabs {
                let mut cx = ToolContext {
                    services: &services,
                    tab_id: t.id,
                    env_id: env.as_deref(),
                    actions: &mut actions,
                    is_home: false,
                };
                for e in &events {
                    crate::stall::timed(&t.factory_id, "event", || t.tool.on_event(e, &mut cx));
                }
            }
            self.pending_actions.extend(actions);
            if events.iter().any(|e| matches!(e, Event::SettingsChanged)) {
                hs_git::trust::load(&self.services.settings.read());
                let zoom = self.services.settings.read().appearance.ui_zoom;
                ctx.set_zoom_factor(zoom);
            }
        }

        // Global shortcuts (not while typing in the palette).
        if !self.palette.open {
            // The tab in front has keys of its own (an Editor tab has
            // IntelliJ's), which win over the global ones there
            // (FEAT-0181).
            let scope: Option<String> = self.tabs.active.and_then(|a| {
                self.tabs
                    .tabs
                    .iter()
                    .find(|t| t.id == a)
                    .map(|t| t.factory_id.clone())
            });
            let triggered = ctx.input(|i| {
                self.services
                    .shortcuts
                    .read()
                    .triggered_in(i, scope.as_deref())
                    .map(|(a, scoped)| (a.to_string(), scoped))
            });
            if let Some((a, scoped)) = triggered {
                // The keys that turn tabs and activities are taken out of
                // the frame's input: left in, Ctrl+Tab also puts a tab
                // character into a focused multi-line field, and a tab or
                // a page key into a shell. A tab's own keys are taken out
                // too, so Ctrl+Alt+Left goes back and does not also move
                // the cursor a word.
                let combo = {
                    let km = self.services.shortcuts.read();
                    match (&scope, scoped) {
                        (Some(scope), true) => km.get_in(scope, &a),
                        _ => km.get(&a),
                    }
                };
                if (scoped
                    || matches!(
                        a.as_str(),
                        "tab.cycle" | "tab.cycle_back" | "activity.next" | "activity.prev"
                    ))
                    && let Some(c) = combo
                {
                    let mut mods = egui::Modifiers::NONE;
                    if c.ctrl {
                        mods |= egui::Modifiers::COMMAND;
                    }
                    if c.shift {
                        mods |= egui::Modifiers::SHIFT;
                    }
                    if c.alt {
                        mods |= egui::Modifiers::ALT;
                    }
                    ctx.input_mut(|i| i.consume_key(mods, c.key));
                }
                self.run_action(&a);
            }
        }
        // Shift, Shift: Search Everywhere, from any activity (FEAT-0182).
        {
            let (now, shift, disturbed) = ctx.input(|i| {
                let other = i.modifiers.ctrl || i.modifiers.alt || i.modifiers.mac_cmd;
                // What the user did besides Shift. Shift's own press and
                // release arrive as key events too, and are not "another
                // key".
                let busy = i.events.iter().any(|e| {
                    if let egui::Event::Key { key, .. } = e {
                        return !matches!(key, egui::Key::ShiftLeft | egui::Key::ShiftRight);
                    }
                    matches!(
                        e,
                        egui::Event::Text(_)
                            | egui::Event::Paste(_)
                            | egui::Event::Copy
                            | egui::Event::Cut
                            | egui::Event::PointerButton { .. }
                            | egui::Event::MouseWheel { .. }
                            | egui::Event::Touch { .. }
                    )
                });
                (
                    i.time,
                    i.modifiers.shift,
                    other || busy || !i.focused || i.pointer.any_down(),
                )
            });
            if self.double_shift.frame(now, shift, disturbed)
                && self.services.settings.read().general.double_shift_search
            {
                self.palette.toggle(PaletteMode::Everywhere);
            }
        }

        // An inner tab that has the window (FEAT-0198): only where the
        // tab in front still shows inner tabs - going to a tab without
        // them gives the window back.
        if self.maximized && !self.can_maximize() {
            self.maximized = false;
        }
        let maximized = self.maximized;
        hs_ui::tabs::set_maximized(ctx, maximized);
        hs_ui::tabs::set_snip_solo(ctx, snip_solo(self.snip));
        egui::Panel::top("hs-top")
            .exact_size(TOP_BAR_HEIGHT)
            .resizable(false)
            .show(root, |ui| self.top_bar(ui));
        if !maximized {
            egui::Panel::top("hs-tabs")
                .resizable(false)
                .show(root, |ui| {
                    ui.add_space(4.0);
                    self.tab_strip(ui);
                });
        }
        // The banner is the window's, so it stays full width. The
        // toolbar belongs to the **tab**, so it is declared after the
        // rail and the sidebar and takes only what they leave - the work
        // pane's own column, which is where the buttons that act on the
        // pane belong, and which lets the rail and the sidebar start a
        // row higher (owner's requirement, 2026-10-25).
        if !maximized {
            egui::Panel::top("hs-banner")
                .resizable(false)
                .show(root, |ui| self.env_banner(ui));
        }
        let rail_w = if self.services.settings.read().appearance.rail_labels {
            RAIL_WIDTH_LABELS
        } else {
            RAIL_WIDTH
        };
        if !maximized {
            egui::Panel::left("hs-rail")
                .exact_size(rail_w)
                .resizable(false)
                .show(root, |ui| self.rail(ui));
        }
        if self.sidebar_open && !maximized {
            // Each activity keeps its own width (its own egui panel id, so
            // egui's remembered size is per activity too); one not yet
            // dragged starts at the shared default.
            let activity = self.active_factory().unwrap_or_else(|| "home".to_string());
            // The width is the open workspace's (`workspace.toml`, seeded
            // from the global settings), so each workspace keeps its own.
            let (ws_name, w) = {
                let st = self.services.settings.read();
                let ws = self.services.workspace.read();
                let w = ws
                    .meta
                    .rail_prefs(&st.appearance)
                    .sidebar_widths
                    .get(&activity)
                    .copied()
                    .unwrap_or(st.appearance.sidebar_width);
                (ws.meta.name.clone(), w)
            };
            // The upper bound follows the window: a 640 px sidebar saved on
            // a wide monitor must not keep most of a small window.
            let max_w = (root.available_width() * 0.5).clamp(180.0, 640.0);
            // The lower bound is the activity's own when its sidebar holds
            // a tab row that needs more room (CR-0069).
            let min_w = self
                .tabs
                .active
                .and_then(|a| self.tabs.tabs.iter().find(|t| t.id == a))
                .and_then(|t| t.tool.sidebar_min_width())
                .map_or(180.0, |m| {
                    // The tool measures its content; the panel adds its margins.
                    (m + egui::Frame::side_top_panel(root.style())
                        .inner_margin
                        .sum()
                        .x)
                        .max(180.0)
                });
            let max_w = max_w.max(min_w);
            // egui remembers a panel's size by id; the workspace is part of
            // it so a switch does not carry the last one's width over.
            let panel_id = egui::Id::new(("hs-sidebar", ws_name.as_str(), activity.as_str()));
            let r = egui::Panel::left(panel_id)
                .default_size(w.clamp(min_w, max_w))
                .size_range(min_w..=max_w)
                .resizable(true)
                .show(root, |ui| self.sidebar(ui));
            let _ = &r;
            let width = egui::containers::panel::PanelState::load(root.ctx(), panel_id)
                .map(|st| st.outer_rect.width().round())
                .unwrap_or(w);
            if (width - w).abs() >= 1.0 && width >= 180.0 {
                let appearance = self.services.settings.read().appearance.clone();
                self.services
                    .workspace
                    .write()
                    .meta
                    .rail_prefs_mut(&appearance)
                    .sidebar_widths
                    .insert(activity, width);
                self.meta_dirty = true;
                self.layout_dirty_since.get_or_insert(Instant::now());
                self.tabs.dirty = true;
            }
        }
        // After the two left panels, so its width is the work pane's -
        // and skipped entirely when the tab has no toolbar, or an empty
        // strip would sit above a dashboard. The status bar below has
        // been the work pane's width for the same reason.
        if self.has_toolbar() && !maximized {
            egui::Panel::top("hs-toolbar")
                .resizable(false)
                .show(root, |ui| self.toolbar(ui));
        }
        if !maximized {
            egui::Panel::bottom("hs-status")
                .exact_size(32.0)
                .resizable(false)
                .show(root, |ui| self.status_bar(ui));
        }
        if self.dock_open && !maximized {
            let h = self.services.settings.read().appearance.dock_height;
            let logs = self.logging.buffer.clone();
            let max_h = (root.available_height() * 0.6).clamp(100.0, 600.0);
            let r = egui::Panel::bottom("hs-dock")
                .default_size(h.min(max_h))
                .size_range(100.0..=max_h)
                .resizable(true)
                .show(root, |ui| {
                    dock::show(ui, &self.theme, &self.services, &logs, &mut self.dock)
                });
            // A Problems row the user clicked: focus the tab it came
            // from and ask it to show that record.
            if let Some(origin) = r.inner.clone() {
                self.jump_to_problem(&origin);
            }
            let _ = &r;
            let height =
                egui::containers::panel::PanelState::load(root.ctx(), egui::Id::new("hs-dock"))
                    .map(|st| st.outer_rect.height().round())
                    .unwrap_or(h);
            if (height - h).abs() >= 1.0 && height >= 100.0 {
                self.services.settings.write().appearance.dock_height = height;
                self.layout_dirty_since.get_or_insert(Instant::now());
                self.tabs.dirty = true;
            }
        }
        {
            // What only the shell knows and the Home page shows.
            let mut hub = self.home.lock();
            hub.closed = self
                .tabs
                .closed
                .iter()
                .enumerate()
                .map(|(i, c)| (i, c.factory_id.clone(), c.title.clone(), c.icon.clone()))
                .collect();
            hub.workspaces = self.registry.names();
        }
        egui::CentralPanel::default().show(root, |ui| self.main_area(ui));
        let home_requests = std::mem::take(&mut self.home.lock().requests);
        for r in home_requests {
            self.handle_home_request(r);
        }
        self.portable_dialogs(ctx);
        self.file_drops(ctx);
        self.tool_drags(ctx);
        self.background_tabs();
        if let Some(url) = self.pending_open_url.take() {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
        self.finish_thumb(ctx);
        self.publish_tabs(ctx);
        // Native web views sit above egui: hide them under any modal,
        // including one a tool opened for itself.
        let tool_modal = self.browser_hub.lock().tabs.values().any(|t| t.overlay);
        let overlay = tool_modal
            || self.palette.open
            || self.vault_dialog != VaultDialog::None
            || !matches!(self.workspace_dialog, WorkspaceDialog::None)
            || self.portable != PortableDialog::None
            || self.confirm_close.is_some()
            || self.confirm_revert
            || self.notifications_open
            || self.fallback_notice_open
            || self.settings_ui.lock().state.confirm_delete.is_some()
            || self.confirm_remove_project.is_some()
            || self.confirm_remove_repo.is_some()
            || self.confirm_remove_connection.is_some()
            || self.confirm_forget_closed.is_some();
        let (blocklist, devtools_panel) = {
            let st = self.services.settings.read();
            (st.browser.blocklist.clone(), st.browser.devtools_panel)
        };
        self.browser_host.set_devtools_panel(devtools_panel);
        crate::stall::timed("browser", "host", || {
            self.browser_host
                .sync(frame, ctx, &self.browser_hub, overlay, &blocklist)
        });
        let covered = overlay || egui::Popup::is_any_open(ctx);
        let dir = self.services.paths.cache_dir().join("mail-view");
        crate::stall::timed("email", "width view", || {
            self.mail_view.sync(frame, ctx, covered, &dir)
        });

        // Overlays.
        let labels = PaletteLabels {
            placeholder_commands: self.services.t("palette-placeholder"),
            placeholder_quick_open: self.services.t("quick-open-placeholder"),
            placeholder_everywhere: self.services.t("search-everywhere-placeholder"),
            everywhere_tabs: vec![
                self.services.t("search-everywhere-all"),
                self.services.t("search-everywhere-files"),
                self.services.t("search-everywhere-saved"),
                self.services.t("search-everywhere-actions"),
            ],
            no_results: self.services.t("palette-no-results"),
        };
        if !self.palette.open {
            self.palette_list = None;
            // Read again at the next opening, so what was deleted since, or
            // belongs to another workspace, is never offered.
            self.saved.clear();
            self.saved_reading = None;
        } else {
            if self.palette_list.is_none() && self.saved_reading.is_none() {
                let read = crate::saved::reader(&self.factories, &self.services);
                self.saved_reading = Some(self.services.runtime.offload(read));
            }
            // The list on screen stays until the new one is there.
            if let Some(read) = self.saved_reading.as_ref().and_then(|r| r.take()) {
                self.saved = read;
                self.palette_list = None;
            }
            let now = Instant::now();
            let built = self.palette_list.as_ref().map(|(mode, at, _)| (*mode, *at));
            if palette_list_is_stale(built, self.palette.mode, now) {
                let items = self.palette_items();
                self.palette_list = Some((self.palette.mode, now, items));
            }
            let items: &[PaletteItem] = self
                .palette_list
                .as_ref()
                .map(|(_, _, items)| items.as_slice())
                .unwrap_or_default();
            let tab = self.palette.tab;
            let chosen = palette::show(ctx, &self.theme, &mut self.palette, items, &labels);
            if self.palette.tab != tab {
                // Another tab of Search Everywhere is another list.
                self.palette_list = None;
            }
            if let Some(chosen) = chosen {
                if let Some(c) = chosen.strip_prefix("conn:") {
                    let kind = self
                        .services
                        .connections
                        .read()
                        .by_id(c)
                        .map(|p| p.kind.clone());
                    match kind.as_deref().and_then(launcher::tool_for_kind) {
                        Some(tool) => self
                            .open_tool(tool, Some(OpenRequest::Connection { id: c.to_string() })),
                        None => self.toasts.push(
                            ToastLevel::Info,
                            format!("Connection {c}: this tool arrives in a later milestone"),
                        ),
                    }
                } else {
                    self.run_action(&chosen);
                }
            }
        }
        let effects = std::mem::take(&mut self.settings_ui.lock().effects);
        self.apply_settings_effects(effects, ctx);
        let confirm_delete = self.settings_ui.lock().state.confirm_delete.clone();
        if let Some((id, name, is_env)) = confirm_delete {
            let s = self.services.clone();
            let body = if is_env {
                s.i18n.t_args("env-delete-confirm", &[("name", &name)])
            } else {
                s.i18n.t_args("conn-delete-confirm", &[("name", &name)])
            };
            match dialog::confirm(
                ctx,
                &self.theme,
                "delete",
                &s.t("delete"),
                &body,
                &s.t("delete"),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    // A connection takes the vault secrets only it used
                    // with it, as Remove From List does; deleting just the
                    // file left them in the vault (BUG-0043).
                    let res = if is_env {
                        s.environments
                            .write()
                            .remove(&id)
                            .map_err(hs_core::connections::RemoveError::Storage)
                    } else {
                        self.remove_connection_held(&id, &name)
                    };
                    match res {
                        Ok(()) => {
                            {
                                let mut hub = self.settings_ui.lock();
                                if is_env {
                                    hub.state.env_draft = None;
                                    hub.state.env_selected = None;
                                } else {
                                    hub.state.conn_draft = None;
                                    hub.state.conn_selected = None;
                                }
                            }
                            // A tab pointed at a profile that no longer
                            // exists has nothing to show and a name that
                            // lies; it goes with the profile.
                            if !is_env {
                                self.close_tabs_for_connection(&id);
                            }
                        }
                        Err(hs_core::connections::RemoveError::VaultLocked) => self.toasts.push(
                            ToastLevel::Warning,
                            s.i18n
                                .t_args("conn-remove-vault-locked", &[("name", &name)]),
                        ),
                        Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                    self.settings_ui.lock().state.confirm_delete = None;
                }
                DialogResult::Cancel => self.settings_ui.lock().state.confirm_delete = None,
                DialogResult::Open => {}
            }
        }
        if let Some(hosts) = self.ssh_import.clone() {
            let s = self.services.clone();
            let skipped = hosts.iter().filter(|h| !h.skipped.is_empty()).count();
            let mut body = s
                .i18n
                .t_args("ssh-import-confirm", &[("n", &hosts.len().to_string())]);
            if skipped > 0 {
                body.push(' ');
                body.push_str(
                    &s.i18n
                        .t_args("ssh-import-skipped", &[("n", &skipped.to_string())]),
                );
            }
            match dialog::confirm(
                ctx,
                &self.theme,
                "ssh-import",
                &s.t("ssh-import-title"),
                &body,
                &s.t("ssh-import-ok"),
                &s.t("cancel"),
                false,
            ) {
                DialogResult::Ok => {
                    self.ssh_import = None;
                    self.import_ssh_hosts(hosts);
                }
                DialogResult::Cancel => self.ssh_import = None,
                DialogResult::Open => {}
            }
        }
        if let Some((found, skipped)) = self.db_import.clone() {
            let s = self.services.clone();
            let mut body = s
                .i18n
                .t_args("db-import-confirm", &[("n", &found.len().to_string())]);
            if skipped > 0 {
                body.push(' ');
                body.push_str(
                    &s.i18n
                        .t_args("db-import-skipped", &[("n", &skipped.to_string())]),
                );
            }
            match dialog::confirm(
                ctx,
                &self.theme,
                "db-import",
                &s.t("db-import-title"),
                &body,
                &s.t("ssh-import-ok"),
                &s.t("cancel"),
                false,
            ) {
                DialogResult::Ok => {
                    self.db_import = None;
                    self.import_db_connections(found);
                }
                DialogResult::Cancel => self.db_import = None,
                DialogResult::Open => {}
            }
        }
        let confirm_project = self.confirm_remove_project.clone();
        if let Some((id, name)) = confirm_project {
            let s = self.services.clone();
            match dialog::confirm(
                ctx,
                &self.theme,
                "remove-project",
                &s.t("settings-project-remove"),
                // The body says plainly that the folder stays. "Remove"
                // next to a folder path reads as something much worse
                // than it is (owner's requirement, 2026-10-26).
                &s.i18n
                    .t_args("settings-project-remove-confirm", &[("name", &name)]),
                &s.t("settings-project-remove"),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    let root = s.projects.read().by_id(&id).map(|p| p.root.clone());
                    match s.projects.write().remove(&id) {
                        Ok(()) => {
                            {
                                let mut hub = self.settings_ui.lock();
                                hub.state.project_draft = None;
                                hub.state.project_selected = None;
                            }
                            // The tab that had it open goes with it.
                            if let Some(r) = root {
                                self.close_tabs_under(&r);
                            }
                        }
                        Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                    self.confirm_remove_project = None;
                }
                DialogResult::Cancel => self.confirm_remove_project = None,
                DialogResult::Open => {}
            }
        }
        let confirm_connection = self.confirm_remove_connection.clone();
        if let Some((id, name)) = confirm_connection {
            let s = self.services.clone();
            match dialog::confirm(
                ctx,
                &self.theme,
                "remove-connection",
                &s.t("conn-remove-title"),
                // Unlike Remove From List on a project, this one deletes:
                // the body says so, and says the credentials go too.
                &s.i18n.t_args("conn-remove-confirm", &[("name", &name)]),
                &s.t("conn-remove"),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    let res = self.remove_connection_held(&id, &name);
                    match res {
                        Ok(()) => {
                            {
                                let mut hub = self.settings_ui.lock();
                                if hub.state.conn_selected.as_deref() == Some(id.as_str()) {
                                    hub.state.conn_draft = None;
                                    hub.state.conn_selected = None;
                                }
                            }
                            self.close_tabs_for_connection(&id);
                            s.events.publish(Event::ConnectionsChanged);
                        }
                        Err(hs_core::connections::RemoveError::VaultLocked) => self.toasts.push(
                            ToastLevel::Warning,
                            s.i18n
                                .t_args("conn-remove-vault-locked", &[("name", &name)]),
                        ),
                        Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                    self.confirm_remove_connection = None;
                }
                DialogResult::Cancel => self.confirm_remove_connection = None,
                DialogResult::Open => {}
            }
        }
        if let Some(which) = self.confirm_forget_closed {
            let s = self.services.clone();
            let (title, body) = match which {
                Some(_) => (
                    s.t("launcher-remove-recent"),
                    s.t("launcher-remove-recent-body"),
                ),
                None => (
                    s.t("launcher-clear-recent"),
                    s.t("launcher-clear-recent-body"),
                ),
            };
            match dialog::confirm(
                ctx,
                &self.theme,
                "forget-closed",
                &title,
                &body,
                &title,
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    match which {
                        Some(i) => self.tabs.remove_closed(i),
                        None => self.tabs.clear_closed(),
                    }
                    self.confirm_forget_closed = None;
                }
                DialogResult::Cancel => self.confirm_forget_closed = None,
                DialogResult::Open => {}
            }
        }
        let confirm_repo = self.confirm_remove_repo.clone();
        if let Some((id, name)) = confirm_repo {
            let s = self.services.clone();
            match dialog::confirm(
                ctx,
                &self.theme,
                "remove-repo",
                &s.t("git-repo-remove"),
                &s.i18n.t_args("git-repo-remove-confirm", &[("name", &name)]),
                &s.t("git-repo-remove"),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    let path = s.git_repos.read().by_id(&id).map(|r| r.path.clone());
                    // The uploaded icon is the list's own file, so it goes
                    // with the entry; the repository folder never does.
                    s.git_repos.read().remove_icon(&id);
                    match s.git_repos.write().remove(&id) {
                        Ok(()) => {
                            {
                                let mut hub = self.settings_ui.lock();
                                hub.state.repo_draft = None;
                                hub.state.repo_selected = None;
                            }
                            // Only the Git activity's tabs go: an editor
                            // tab on the same folder is the editor's
                            // business, and the folder itself stays.
                            if let Some(p) = path {
                                self.close_tool_tabs_under("git", &p);
                            }
                        }
                        Err(e) => self.toasts.push(ToastLevel::Error, e.to_string()),
                    }
                    self.confirm_remove_repo = None;
                }
                DialogResult::Cancel => self.confirm_remove_repo = None,
                DialogResult::Open => {}
            }
        }
        if let Some(id) = self.confirm_close {
            let s = self.services.clone();
            let title = self
                .tabs
                .tabs
                .iter()
                .find(|t| t.id == id)
                .map(|t| t.tool.title().to_string())
                .unwrap_or_default();
            let body = s.i18n.t_args("tab-unsaved-body", &[("title", &title)]);
            match dialog::confirm(
                ctx,
                &self.theme,
                "close-tab",
                &s.t("tab-unsaved-title"),
                &body,
                &s.t("tab-unsaved-discard"),
                &s.t("tab-unsaved-keep"),
                true,
            ) {
                DialogResult::Ok => {
                    self.tabs.close(id);
                    self.confirm_close = None;
                }
                DialogResult::Cancel => self.confirm_close = None,
                DialogResult::Open => {}
            }
        }
        if self.confirm_revert {
            let s = self.services.clone();
            let prev = s.updater.previous_exe().map(|(_, v)| v).unwrap_or_default();
            let body = s
                .i18n
                .t_args("settings-updates-revert-confirm", &[("version", &prev)]);
            let ok_label = s
                .i18n
                .t_args("settings-updates-revert", &[("version", &prev)]);
            match dialog::confirm(
                ctx,
                &self.theme,
                "revert",
                &s.t("settings-updates-previous"),
                &body,
                &ok_label,
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    self.confirm_revert = false;
                    self.save_layout_now();
                    match s.updater.revert() {
                        Ok(_) => {
                            arm_shutdown_watchdog();
                            ctx.send_viewport_cmd(egui::ViewportCommand::Close)
                        }
                        Err(e) => self.toasts.push(ToastLevel::Error, e),
                    }
                }
                DialogResult::Cancel => self.confirm_revert = false,
                DialogResult::Open => {}
            }
        }
        if self.fallback_notice_open {
            let s = self.services.clone();
            let body = s.i18n.t_args(
                "fallback-body",
                &[("path", &s.paths.root().display().to_string())],
            );
            if dialog::confirm(
                ctx,
                &self.theme,
                "fallback",
                &s.t("fallback-title"),
                &body,
                &s.t("ok"),
                &s.t("close"),
                false,
            ) != DialogResult::Open
            {
                self.fallback_notice_open = false;
                self.services.settings.write().general.show_fallback_notice = false;
                let _ = self.services.save_settings();
            }
        }
        self.vault_dialogs(ctx);
        self.workspace_dialogs(ctx);
        if let Some((name, shown)) = &mut self.switching {
            let text = self
                .services
                .i18n
                .t_args("workspace-opening", &[("name", name)]);
            egui::Area::new(egui::Id::new("hs-workspace-opening"))
                .order(egui::Order::Foreground)
                .anchor(egui::Align2::CENTER_CENTER, egui::Vec2::ZERO)
                .show(ctx, |ui| {
                    egui::Frame::popup(ui.style()).show(ui, |ui| {
                        hs_ui::form::centred_row(ui, |ui| {
                            ui.spinner();
                            ui.label(text);
                        });
                    });
                });
            *shown = true;
            ctx.request_repaint();
        }
        self.handle_pending_actions();
        self.notification_popup(ctx);
        if let Some(command) = self.toasts.show(ctx, &self.theme) {
            self.pending_actions
                .push(Action::RunCommand { id: command });
        }
        self.settle_held_connections(false);

        self.enforce_min_size(ctx);
        // Layout persistence: debounced, and on close.
        if self.tabs.dirty && self.layout_dirty_since.is_none() {
            self.layout_dirty_since = Some(Instant::now());
        }
        let close_requested = ctx.input(|i| i.viewport().close_requested());
        if close_requested
            || self
                .layout_dirty_since
                .is_some_and(|t| t.elapsed() > Duration::from_secs(1))
        {
            self.save_layout();
            self.save_window_state(ctx);
        }
        if close_requested {
            // Everything asked for is on disk before the window goes.
            if !self.saver.flush(SAVE_WAIT) {
                tracing::warn!("still saving after {SAVE_WAIT:?}; closing anyway");
            }
            arm_shutdown_watchdog();
        }
        // Tool inputs change without touching the strip (a devtools field,
        // an API draft): every few seconds compare the saved states with
        // what was last written, so a crash or a kill loses little.
        if self.layout_dirty_since.is_none()
            && self.last_layout_save.elapsed() > Duration::from_secs(5)
        {
            let layout = self
                .tabs
                .to_layout(self.services.environments.read().active.clone());
            if layout_fingerprint(&layout) != self.layout_fingerprint {
                self.save_layout();
            } else {
                self.last_layout_save = Instant::now();
            }
        }
        // Window moves/resizes do not dirty the layout; poll them once a second.
        if self.window_poll.elapsed() > Duration::from_secs(1) {
            self.window_poll = Instant::now();
            if let Some(st) =
                ctx.input(|i| crate::window_state::WindowState::from_viewport(i.viewport()))
                && st != self.window_state
            {
                // Through the saver, as `save_window_state` writes it: the
                // two would otherwise write one file at the same time.
                let file = self.services.paths.root().join("window.toml");
                let place = st.clone();
                self.saver.soon(move || place.save(&file));
                self.window_state = st;
            }
            ctx.request_repaint_after(Duration::from_secs(1));
        }
        if self.tabs.dirty {
            ctx.request_repaint_after(Duration::from_millis(1100));
        }
        if self.services.jobs.running_count() > 0 {
            ctx.request_repaint_after(Duration::from_millis(250));
        }
    }
}

/// The font choices from settings (interface, terminal, editor, Scratchpad).
fn font_choice(s: &Services) -> hs_ui::fonts::FontChoice {
    let st = s.settings.read();
    hs_ui::fonts::FontChoice {
        ui: st.appearance.ui_font.clone(),
        terminal: st.terminal.font_family.clone(),
        editor: st.editor.font_family.clone(),
        scratchpad: st.scratchpad.font_family.clone(),
    }
}

/// How emoji are drawn, from settings (FEAT-0147).
fn emoji_style(s: &Services) -> hs_ui::emoji::Style {
    hs_ui::emoji::Style::from_id(&s.settings.read().appearance.emoji)
}

/// Comparable form of a file URI/path: no `file://`, one separator style,
/// no trailing separator, case-folded on Windows.
fn normalize_uri(uri: &str) -> String {
    let p = uri.strip_prefix("file://").unwrap_or(uri);
    let p = p.replace('\\', "/");
    let p = p.trim_end_matches('/');
    if cfg!(windows) {
        p.to_ascii_lowercase()
    } else {
        p.to_string()
    }
}

fn notification_popup_should_close(just_opened: bool, clicked_elsewhere: bool) -> bool {
    !just_opened && clicked_elsewhere
}

/// Tabs every workspace always has, pinned, in this strip order: they never
/// open twice and cannot be closed or unpinned.
const MANDATORY: &[&str] = &["home", "settings"];

pub(crate) fn is_mandatory(factory_id: &str) -> bool {
    MANDATORY.contains(&factory_id)
}

/// The rail group a tool's tabs show in.
fn group_of(factory_id: &str) -> &str {
    factory_id
}

/// Whether this activity's window strip offers an add-tab button.
///
/// Not every activity: a tab is opened from the sidebar in the ones where
/// a tab *is* a connection, a shell or a saved page, and a + there made an
/// untitled tab nobody asked for. Where a tab is a document the user
/// creates — the editor's files, an API request, a Graphics image, a
/// scratchpad note — the button stays. Owner's requirement, 2026-10-17.
fn shows_new_tab(group: Option<&str>) -> bool {
    !matches!(
        group,
        Some(
            "terminal"
                | "ssh"
                | "db"
                | "nosql"
                | "redis"
                | "s3"
                | "browser"
                | "home"
                | "devtools"
                | "logs"
                // A broker tab is a saved connection, like a database's.
                | "queue"
                | "automation"
                | "tracker"
                // A BI tab is a saved server, like a broker's.
                | "analytics"
                // An ETL tab is a saved Hop project.
                | "etl"
                // An Email tab is a saved mail server.
                | "email"
                // A container tab is a host, picked on the dashboard or
                // in the sidebar; a tab with no host in it is not a new
                // document, it is the dashboard in a closable tab
                // (owner's decision, 2026-10-25).
                | "containers"
                // Settings is one tab, always open: a + beside it could
                // only open a second of the same thing (CR-0029).
                | "settings"
        )
    )
}

/// Whether an input event still reaches the window while a native file
/// dialog is up: everything but clicks, the wheel and the keyboard.
fn dialog_lets_through(event: &egui::Event) -> bool {
    !matches!(
        event,
        egui::Event::Key { .. }
            | egui::Event::Text(_)
            | egui::Event::Paste(_)
            | egui::Event::Copy
            | egui::Event::Cut
            | egui::Event::Ime(_)
            | egui::Event::PointerButton { .. }
            | egui::Event::MouseWheel { .. }
            | egui::Event::Touch { .. }
    )
}

/// Write an egui image as PNG.
fn save_png(img: &egui::ColorImage, path: &std::path::Path) -> Result<(), String> {
    let [w, h] = img.size;
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, img.as_raw().to_vec())
        .ok_or_else(|| "image buffer size mismatch".to_string())?;
    buf.save(path).map_err(|e| e.to_string())
}

/// How often a thumbnail of the active tab is taken. A screenshot is not
/// free, and a dashboard is read, not watched.
const THUMB_EVERY: f64 = 3.0;
/// How wide a thumbnail is kept. Enough to recognise a pane, small enough
/// that a dozen of them cost nothing.
const THUMB_WIDTH: usize = 320;

/// A tab's thumbnail for Home: the work pane cut out of a screenshot of
/// the window, shrunk to [`THUMB_WIDTH`] and encoded as a PNG.
fn thumbnail_png(shot: &egui::ColorImage, rect: egui::Rect, ppp: f32) -> Option<Vec<u8>> {
    let cropped = crop_pixels(shot, rect, ppp)?;
    let small = shrink(&cropped, THUMB_WIDTH)?;
    let [w, h] = small.size;
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, small.as_raw().to_vec())?;
    let mut png = Vec::new();
    image::DynamicImage::ImageRgba8(buf)
        .write_to(&mut std::io::Cursor::new(&mut png), image::ImageFormat::Png)
        .ok()?;
    Some(png)
}

/// Cut a rectangle of points out of a captured image, clamped to what the
/// image actually holds.
///
/// `ColorImage::region` converts points to pixels with its own rounding
/// and then indexes without checking, so a rectangle that reaches the edge
/// can run a row past the buffer and panic - which it did, the first time
/// a thumbnail was taken (`range end index ... out of range`). Doing the
/// conversion here means the bounds are checked before anything is read.
fn crop_pixels(img: &egui::ColorImage, rect: egui::Rect, ppp: f32) -> Option<egui::ColorImage> {
    let [w, h] = img.size;
    let px = |v: f32| (v * ppp).round().max(0.0) as usize;
    let x0 = px(rect.min.x).min(w);
    let y0 = px(rect.min.y).min(h);
    let x1 = px(rect.max.x).min(w);
    let y1 = px(rect.max.y).min(h);
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let (cw, ch) = (x1 - x0, y1 - y0);
    let mut out = Vec::with_capacity(cw * ch);
    for y in y0..y1 {
        let row = y * w;
        out.extend_from_slice(&img.pixels[row + x0..row + x1]);
    }
    Some(egui::ColorImage {
        size: [cw, ch],
        pixels: out,
        source_size: egui::Vec2::new(cw as f32, ch as f32),
    })
}

/// Shrink an image to `width`, keeping its shape. `None` when there is
/// nothing to shrink.
fn shrink(img: &egui::ColorImage, width: usize) -> Option<egui::ColorImage> {
    let [w, h] = img.size;
    if w == 0 || h == 0 {
        return None;
    }
    if w <= width {
        return Some(img.clone());
    }
    let height = (h * width / w).max(1);
    let buf = image::RgbaImage::from_raw(w as u32, h as u32, img.as_raw().to_vec())?;
    let small = image::imageops::resize(
        &buf,
        width as u32,
        height as u32,
        image::imageops::FilterType::Triangle,
    );
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [width, height],
        small.as_raw(),
    ))
}

const RAIL_WIDTH: f32 = 56.0;
const RAIL_WIDTH_LABELS: f32 = 78.0;
/// Window height taken by everything above and below the rail when the tab
/// strip has two rows: title bar, two strip rows, environment bar, a tool
/// toolbar and the status bar. The rail sizes its entries for this case.
const RAIL_CHROME_WORST: f32 = 227.0;

/// Tool ids in rail order: the saved order first (ids it names that still
/// exist), then every other tool in its default order. Home and Settings
/// are placed by the rail itself, so they are left out here.
/// How many tabs one connection may occupy in a tool.
///
/// SSH is the exception the owner asked for: a host often wants more than
/// one shell — a build running in one, a log followed in another — so it
/// gets up to three, each its own session. Everywhere else a second tab on
/// the same connection is a duplicate nobody asked for, and clicking the
/// connection again should land on the tab that is already there.
/// Leave, whatever a driver is doing.
///
/// The close path is: save the layout, drop the tools (`App::on_exit`),
/// leave the event loop, exit the process. Each step is quick in
/// principle, and each one calls into libraries that can block - a
/// WebView2 teardown, a child that will not die, a `Drop` that waits on
/// a process. A desktop application that needs Task Manager to close is
/// broken however good the reason, so this is the floor: once a close
/// has been asked for, the process is gone within a few seconds
/// whatever is holding it up.
///
/// Armed once. By the time it fires the layout and window state are on
/// disk, so nothing is lost but the last lines of the log.
///
/// It assumes a requested close always happens: nothing here answers
/// `close_requested` with `ViewportCommand::CancelClose`. **If a veto is
/// ever added** - an unsaved-changes dialog that keeps the window open -
/// this must be armed where the close is confirmed instead, or it will
/// shut the window a few seconds after the user said no.
fn arm_shutdown_watchdog() {
    use std::sync::atomic::{AtomicBool, Ordering};
    static ARMED: AtomicBool = AtomicBool::new(false);
    if ARMED.swap(true, Ordering::SeqCst) {
        return;
    }
    std::thread::Builder::new()
        .name("hs-shutdown".into())
        .spawn(|| {
            std::thread::sleep(Duration::from_secs(5));
            tracing::warn!("shutdown is taking too long; leaving now");
            std::process::exit(0);
        })
        .ok();
}

/// A thumbnail on its way: the tab it is of, its picture's address, and
/// the PNG to come.
type ThumbWork = (u64, String, hs_core::runtime::Offload<Option<Vec<u8>>>);

/// How long the app waits for its own files to be written where it must
/// have them on disk before going on. Under the shutdown watchdog's five
/// seconds, so a disk that never answers still cannot keep the app open.
const SAVE_WAIT: Duration = Duration::from_secs(4);

/// How long a built palette list is shown before it is built again.
const PALETTE_REBUILD: Duration = Duration::from_secs(1);

/// Whether the palette's list has to be built on this frame: it has not
/// been, the palette changed mode, or the list is a second old.
///
/// It was built on every frame the palette was open - every command, tab,
/// environment, workspace and connection, and each tab's Quick Open items,
/// for which the Editor copies up to 10,000 file entries a project
/// (BUG-0093). Nothing in it changes between two frames of typing; what
/// does change while the palette is open (a file index that finishes)
/// shows within the second.
pub(crate) fn palette_list_is_stale(
    built: Option<(PaletteMode, Instant)>,
    mode: PaletteMode,
    now: Instant,
) -> bool {
    match built {
        None => true,
        Some((was, at)) => was != mode || now.saturating_duration_since(at) >= PALETTE_REBUILD,
    }
}

pub(crate) fn tabs_per_connection(factory_id: &str) -> usize {
    match group_of(factory_id) {
        "ssh" => 3,
        _ => 1,
    }
}

/// The rail entry `step` places after `current`, round the ends. With no
/// current entry, or one the rail does not show (a hidden activity opened
/// from the palette), forward starts at the top and back at the bottom.
pub(crate) fn next_on_rail<'a>(
    rail: &[&'a str],
    current: Option<&str>,
    step: i32,
) -> Option<&'a str> {
    let n = rail.len() as i32;
    if n == 0 {
        return None;
    }
    let idx = match current.and_then(|c| rail.iter().position(|id| *id == c)) {
        Some(at) => (at as i32 + step).rem_euclid(n),
        None if step < 0 => n - 1,
        None => 0,
    };
    Some(rail[idx as usize])
}

pub(crate) fn rail_order<'a>(defaults: &[&'a str], saved: &[String]) -> Vec<&'a str> {
    let mut out: Vec<&str> = saved
        .iter()
        .filter_map(|id| defaults.iter().copied().find(|d| *d == id))
        .filter(|id| !is_mandatory(id))
        .collect();
    for d in defaults {
        if !is_mandatory(d) && !out.contains(d) {
            out.push(d);
        }
    }
    out
}

/// The status bar's line for the work under way: "Loading: <job>", with
/// its percentage when the job reports one and the count of the others
/// running beside it. A title is a user's data and can be any length; the
/// bar is one line, so it is cut at 60 characters.
fn loading_text(i18n: &hs_core::i18n::I18n, running: &hs_core::jobs::Running) -> String {
    const MOST: usize = 60;
    let mut title: String = running.title.chars().take(MOST).collect();
    if running.title.chars().count() > MOST {
        title.push('…');
    }
    let mut out = match running.percent {
        Some(percent) => i18n.t_args(
            "status-loading-percent",
            &[("title", &title), ("percent", &percent.to_string())],
        ),
        None => i18n.t_args("status-loading", &[("title", &title)]),
    };
    if running.others > 0 {
        out.push_str("  ");
        out.push_str(&i18n.t_args("status-loading-more", &[("n", &running.others.to_string())]));
    }
    out
}

/// One rail entry: a 24 px icon, optionally with the tool's name under it.
/// What `save_layout` would write for the tabs, hashed: the probe for
/// tool state that changed without a strip change.
fn layout_fingerprint(layout: &hs_core::workspace::Layout) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    serde_json::to_string(&layout.tabs)
        .unwrap_or_default()
        .hash(&mut h);
    layout.active.hash(&mut h);
    h.finish()
}

/// How far the ring around an activity icon reaches, in points. Enough
/// to separate a coloured glyph from the panel behind it without
/// closing up the glyph's own detail at 18 px (owner's requirement,
/// 2026-10-26).
pub(crate) const ICON_OUTLINE_WIDTH: f32 = 1.5;

/// The top bar's margin above and below its row.
const TOP_BAR_MARGIN_Y: i8 = 8;

/// The top bar's height: its row is the 38 px icon buttons (size 20 and
/// `icon_button`'s padding), with [`TOP_BAR_MARGIN_Y`] above and below.
/// It was 46 with 8 above and 4 below, which left the row's bottom on the
/// bar's rule once the pickers were a field's height (owner, 2026-11-10).
const TOP_BAR_HEIGHT: f32 = 38.0 + 2.0 * TOP_BAR_MARGIN_Y as f32;

/// Breathing room on each side of the separators fencing the Workspace
/// and Environment pickers, and between the two pairs.
const SWITCHER_GAP: f32 = 8.0;

/// Size of the "Workspace" and "Environment" labels. egui's body text is
/// 12.5 here; a point over it with `strong()` reads as a heading for the
/// pair without making the toolbar taller.
const SWITCHER_LABEL_SIZE: f32 = 13.5;

/// Each activity's own colour in the rail, so the column reads at a
/// glance rather than as a row of same-coloured glyphs. Muted while
/// inactive, full while active or hovered.
pub(crate) fn activity_colour(id: &str) -> egui::Color32 {
    match id {
        "home" => egui::Color32::from_rgb(0xa7, 0x8b, 0xfa),
        "editor" => egui::Color32::from_rgb(0x60, 0xa5, 0xfa),
        // Git's own orange; nothing else in the rail is this warm.
        "git" => egui::Color32::from_rgb(0xf0, 0x88, 0x3e),
        "terminal" => egui::Color32::from_rgb(0x4a, 0xde, 0x80),
        "ssh" => egui::Color32::from_rgb(0x2d, 0xd4, 0xbf),
        "s3" => egui::Color32::from_rgb(0xfb, 0x92, 0x3c),
        "db" => egui::Color32::from_rgb(0x38, 0xbd, 0xf8),
        "redis" => egui::Color32::from_rgb(0xf8, 0x71, 0x71),
        "nosql" => egui::Color32::from_rgb(0x34, 0xd3, 0x99),
        "logs" => egui::Color32::from_rgb(0xa3, 0xe6, 0x35),
        "api" => tool_api::ACTIVITY_COLOUR,
        "browser" => tool_browser::ACTIVITY_COLOUR,
        "graphics" => egui::Color32::from_rgb(0xf4, 0x72, 0xb6),
        "devtools" => egui::Color32::from_rgb(0xc0, 0x84, 0xfc),
        // Docker's blue, which is what a container reads as everywhere
        // else; distinct from the editor's and the database's blues.
        "containers" => egui::Color32::from_rgb(0x81, 0x9a, 0xff),
        "scratchpad" => egui::Color32::from_rgb(0xfa, 0xcc, 0x15),
        // RabbitMQ's orange, a shade apart from Git's and S3's.
        "queue" => egui::Color32::from_rgb(0xff, 0x7a, 0x45),
        // A build that passed.
        "automation" => egui::Color32::from_rgb(0x4a, 0xde, 0x80),
        // Jira's blue.
        "tracker" => egui::Color32::from_rgb(0x4c, 0x9a, 0xff),
        // Metabase's blue, a shade deeper than the tracker's.
        "analytics" => egui::Color32::from_rgb(0x50, 0x9e, 0xe3),
        // Apache Hop's blue, deeper than Analytics'.
        "etl" => egui::Color32::from_rgb(0x2f, 0x6f, 0xb7),
        // Mailpit's green.
        "email" => egui::Color32::from_rgb(0x00, 0xb7, 0x86),
        "settings" => egui::Color32::from_rgb(0x9c, 0xa3, 0xaf),
        _ => egui::Color32::from_rgb(0x9c, 0xa3, 0xaf),
    }
}

#[allow(clippy::too_many_arguments)] // one call site per rail entry
fn rail_item(
    ui: &mut egui::Ui,
    theme: &Theme,
    id: &str,
    icon: &str,
    label: &str,
    active: bool,
    coloured: bool,
    outlined: bool,
    label_h: Option<f32>,
) -> egui::Response {
    let size = match label_h {
        Some(h) => egui::vec2(RAIL_WIDTH_LABELS - 8.0, h),
        None => egui::vec2(RAIL_WIDTH - 12.0, RAIL_WIDTH - 12.0),
    };
    let (rect, r) = ui.allocate_exact_size(size, egui::Sense::click());
    let fill = if active {
        theme.accent.linear_multiply(0.30)
    } else if r.hovered() {
        theme.surface_hover
    } else {
        egui::Color32::TRANSPARENT
    };
    if fill != egui::Color32::TRANSPARENT {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(6), fill);
    }
    // Plain by default: the icon takes the theme's text colour and only the
    // active or hovered entry is at full strength. Coloured is the per-
    // activity hue (Settings → Appearance → Sidebar).
    let col = match (coloured, active || r.hovered()) {
        (true, true) => activity_colour(id),
        (true, false) => activity_colour(id).gamma_multiply(0.72),
        (false, true) => theme.text,
        (false, false) => theme.text_muted,
    };
    // Only a **coloured** icon gets the ring. A plain one is already the
    // theme's text colour, so a contrasting outline would sit lighter
    // than the glyph in dark mode and read as a glow around a blob
    // rather than as an edge.
    let outline = if coloured && outlined {
        theme.icon_outline()
    } else {
        egui::Color32::TRANSPARENT
    };
    let Some(h) = label_h else {
        hs_ui::icons::outlined_text(
            ui.painter(),
            rect.center(),
            egui::Align2::CENTER_CENTER,
            icon,
            egui::FontId::proportional(24.0),
            col,
            outline,
            ICON_OUTLINE_WIDTH,
        );
        r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
        return r.on_hover_cursor(egui::CursorIcon::PointingHand);
    };
    // Icon size and position follow the entry height (50 / 44 / 40 px);
    // the label sits just under the icon's glyph box.
    let (icon_size, icon_y) = if h < 44.0 {
        (18.0, 14.0)
    } else if h < 50.0 {
        (20.0, 15.0)
    } else {
        (22.0, 17.0)
    };
    hs_ui::icons::outlined_text(
        ui.painter(),
        egui::pos2(rect.center().x, rect.top() + icon_y),
        egui::Align2::CENTER_CENTER,
        icon,
        egui::FontId::proportional(icon_size),
        col,
        outline,
        ICON_OUTLINE_WIDTH,
    );
    let galley = ui.painter().layout(
        label.to_string(),
        egui::FontId::proportional(10.0),
        if active { theme.text } else { theme.text_muted },
        size.x - 4.0,
    );
    let text_rect = egui::Align2::CENTER_TOP.anchor_size(
        egui::pos2(rect.center().x, rect.top() + icon_y + icon_size * 0.5 + 2.0),
        galley.size(),
    );
    ui.painter().galley(text_rect.min, galley, theme.text);
    r.widget_info(|| egui::WidgetInfo::selected(egui::WidgetType::Button, true, active, label));
    r.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// The Home tab among `tabs` (id, factory): the tab in front at start
/// and after every change of workspace, with every activity's tabs
/// restored behind it (owner, 2026-12-25) (CR-0120, CR-0121).
fn home_of<'a>(mut tabs: impl Iterator<Item = (u64, &'a str)>) -> Option<u64> {
    tabs.find(|(_, factory)| *factory == "home")
        .map(|(id, _)| id)
}

/// Put a saved layout's active environment and tabs back, in that order
/// (BUG-0108): a restored tab's factory connects, and a profile with no
/// environment of its own takes its guards and its `{{variables}}` from
/// the active one. Restoring the tabs first connected them under the
/// workspace's default environment, inside the saved one's red frame.
fn restore_saved(
    tabs: &mut TabSpace,
    layout: &hs_core::workspace::Layout,
    factories: &[Box<dyn ToolFactory>],
    services: &Services,
    restore_tabs: bool,
) {
    if let Some(env) = &layout.active_environment {
        services.environments.write().active = Some(env.clone());
    }
    if restore_tabs {
        let map: HashMap<String, &dyn ToolFactory> = factories
            .iter()
            .map(|f| (f.descriptor().id.to_string(), f.as_ref()))
            .collect();
        tabs.restore(layout, &map, services);
    }
}

/// Whether a tab showing the saved item `shown` goes when `deleted` is
/// deleted: the item itself, or one under it (`deleted` then `/`), so a
/// deleted API collection takes its requests' tabs and not a collection
/// whose id merely starts the same way (BUG-0139).
fn shows_saved_item(shown: &str, deleted: &str) -> bool {
    shown
        .strip_prefix(deleted)
        .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

/// What a snip takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Snip {
    /// The tab's pane as it looks.
    Tab,
    /// The whole window.
    Window,
    /// The work pane of an inner tab: the pane, with the other open
    /// tabs left out of its row (FEAT-0198).
    Pane,
}

/// Whether the inner tabs draw the tab in front alone this frame: Snip
/// Work Pane is taking the picture, which is that tab and its work
/// without the other open tabs, maximized or not (FEAT-0198). Snip This
/// Tab and Snip the Window show the row as it looks.
fn snip_solo(snip: Option<Snip>) -> bool {
    snip == Some(Snip::Pane)
}

/// What Maximize Tab does (FEAT-0198): an inner tab takes the window only
/// where the tab in front shows inner tabs, and the window is given back
/// from anywhere. `None` when there is nothing to maximize.
fn toggled_maximize(maximized: bool, inner_tabs: bool) -> Option<bool> {
    match (maximized, inner_tabs) {
        (true, _) => Some(false),
        (false, true) => Some(true),
        (false, false) => None,
    }
}

/// Whether Home shows its first-run guide unasked (FEAT-0261): a
/// workspace with no connection in it, until the guide is hidden.
fn guide_due(s: &Services) -> bool {
    !s.settings.read().general.guide_hidden && s.connections.read().all().is_empty()
}

/// The hosts not saved yet. A connection's file is named by its name's
/// slug, so a host whose slug an SSH connection (or an earlier host of
/// the same file) already has is left out: `web`, `WEB` and `web.` would
/// all write one file.
fn new_ssh_hosts(
    connections: &hs_core::connections::Connections,
    hosts: Vec<hs_ssh::openssh::Host>,
) -> Vec<hs_ssh::openssh::Host> {
    let mut taken: std::collections::HashSet<String> = connections
        .all()
        .iter()
        .filter(|c| c.kind == "ssh")
        .map(|c| hs_core::storage::slug(&c.name))
        .collect();
    hosts
        .into_iter()
        .filter(|h| taken.insert(hs_core::storage::slug(&h.alias)))
        .collect()
}

/// An imported host as a connection profile, named by its alias.
fn ssh_profile(host: &hs_ssh::openssh::Host) -> hs_core::connections::ConnectionProfile {
    let mut profile = hs_core::connections::ConnectionProfile {
        name: host.alias.clone(),
        kind: "ssh".into(),
        ..Default::default()
    };
    host.fields.write_into(&mut profile.fields);
    profile
}

/// The DBeaver connections not saved yet: one whose name's slug a
/// database connection (or an earlier one of the file) already has is
/// left out, as for SSH hosts.
fn new_db_connections(
    connections: &hs_core::connections::Connections,
    found: Vec<tool_db::dbeaver::Found>,
) -> Vec<tool_db::dbeaver::Found> {
    let mut taken: std::collections::HashSet<String> = connections
        .all()
        .iter()
        .filter(|c| c.kind == "db")
        .map(|c| hs_core::storage::slug(&c.name))
        .collect();
    found
        .into_iter()
        .filter(|f| taken.insert(hs_core::storage::slug(&f.name)))
        .collect()
}

/// An imported DBeaver connection as a profile, in DBeaver's folder.
fn db_profile(found: &tool_db::dbeaver::Found) -> hs_core::connections::ConnectionProfile {
    let mut profile = hs_core::connections::ConnectionProfile {
        name: found.name.clone(),
        kind: "db".into(),
        folder: found.folder.clone(),
        ..Default::default()
    };
    found.fields.write_into(&mut profile.fields);
    profile
}

#[cfg(test)]
mod guide_tests {
    use std::sync::Arc;

    use hs_core::paths::DataDir;
    use hs_core::runtime::NoopWaker;
    use hs_core::secrets::KdfParams;

    use super::{guide_due, new_ssh_hosts, ssh_profile};

    const CONFIG: &str = "Host web\n  HostName web.example.com\n  User deploy\n  Port 2200\n  IdentityFile ~/.ssh/id_web\n\nHost db\n  ProxyJump web\n";

    /// FEAT-0261: the guide shows unasked for a workspace with no
    /// connection, and never again once it was hidden or one exists.
    #[test]
    fn the_guide_is_due_for_an_empty_workspace_and_not_shown_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        assert!(guide_due(s), "an empty workspace");

        // Hidden: it stays hidden through a restart, empty or not.
        s.settings.write().general.guide_hidden = true;
        s.save_settings().unwrap();
        assert!(!guide_due(s));
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let again =
            crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        assert!(again.services.settings.read().general.guide_hidden);
        assert!(!guide_due(&again.services), "not shown twice");

        // Not hidden, but no longer empty.
        s.settings.write().general.guide_hidden = false;
        let hosts = hs_ssh::openssh::parse(CONFIG);
        s.connections
            .write()
            .upsert(ssh_profile(&hosts[0]))
            .unwrap();
        assert!(!guide_due(s));
    }

    /// An imported host is an SSH connection with what the config said,
    /// no password, and is not offered a second time; a file with no
    /// hosts offers nothing.
    #[test]
    fn imported_hosts_become_connections_once() {
        let tmp = tempfile::tempdir().unwrap();
        let mut conns = hs_core::connections::Connections::load(tmp.path());
        assert!(new_ssh_hosts(&conns, hs_ssh::openssh::parse("# empty\n")).is_empty());

        let hosts = hs_ssh::openssh::parse(CONFIG);
        let fresh = new_ssh_hosts(&conns, hosts.clone());
        assert_eq!(fresh.len(), 2);
        for h in &fresh {
            conns.upsert(ssh_profile(h)).unwrap();
        }
        let web = conns.all().iter().find(|c| c.name == "web").unwrap();
        assert_eq!(web.kind, "ssh");
        let f = hs_ssh::SshFields::from_table(&web.fields);
        assert_eq!(
            (f.host.as_str(), f.user.as_str(), f.port, f.auth.as_str()),
            ("web.example.com", "deploy", 2200, "key")
        );
        assert_eq!(f.key_path, "~/.ssh/id_web");
        assert!(f.password.is_empty() && web.secret_refs().is_empty());
        let db = conns.all().iter().find(|c| c.name == "db").unwrap();
        assert_eq!(hs_ssh::SshFields::from_table(&db.fields).auth, "agent");

        // The same file again: every host is saved, whatever its case.
        let mut shouted = hosts;
        shouted[0].alias = "WEB".into();
        assert!(new_ssh_hosts(&conns, shouted).is_empty());
        // Two names that would be one file: the first is taken.
        let twins = hs_ssh::openssh::parse("Host app.1 app-1 app_1\n");
        let fresh = new_ssh_hosts(&conns, twins);
        assert_eq!(fresh.len(), 1);
        assert_eq!(fresh[0].alias, "app.1");
    }

    /// FEAT-0264: a DBeaver connection becomes a database connection in
    /// its folder, without a password; one already saved is left alone,
    /// and so is a second of the same name in the file.
    #[test]
    fn a_dbeaver_connection_already_saved_is_left_alone() {
        use super::{db_profile, new_db_connections};

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let file = r#"{"connections": {
          "a": {"provider": "postgresql", "driver": "postgres-jdbc", "name": "Shop", "folder": "Dev",
                "configuration": {"host": "db.example.com", "port": "5433", "database": "shop", "user": "app"}},
          "b": {"provider": "mysql", "driver": "mysql8", "name": "Blog",
                "configuration": {"host": "localhost", "database": "blog"}},
          "c": {"provider": "mysql", "driver": "mysql8", "name": "blog",
                "configuration": {"host": "other", "database": "blog"}}
        }}"#;
        let read = tool_db::dbeaver::parse(file).unwrap();
        let fresh = new_db_connections(&s.connections.read(), read.connections.clone());
        assert_eq!(fresh.len(), 2, "two of one name write one file");
        for f in &fresh {
            s.connections.write().upsert(db_profile(f)).unwrap();
        }
        let saved = s.connections.read().all().to_vec();
        let shop = saved.iter().find(|c| c.name == "Shop").unwrap();
        assert_eq!((shop.kind.as_str(), shop.folder.as_str()), ("db", "Dev"));
        let fields = tool_db::profile::DbFields::from_table(&shop.fields);
        assert_eq!(fields.host, "db.example.com");
        assert_eq!((fields.port, fields.user.as_str()), (5433, "app"));
        assert_eq!(fields.password, "");
        assert!(shop.secret_refs().is_empty());

        // The same file again: nothing is new.
        assert!(new_db_connections(&s.connections.read(), read.connections).is_empty());
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Snip, loading_text, logo_bytes, next_on_rail, notification_popup_should_close, rail_order,
        shows_saved_item, snip_solo, toggled_maximize,
    };

    /// FEAT-0198: Snip Work Pane hides the other tabs; Snip This Tab
    /// and a snip of the window do not, and nothing is hidden while no
    /// picture is being taken.
    #[test]
    fn only_snip_work_pane_hides_the_other_tabs() {
        assert!(snip_solo(Some(Snip::Pane)));
        assert!(!snip_solo(Some(Snip::Tab)));
        assert!(!snip_solo(Some(Snip::Window)));
        assert!(!snip_solo(None));
    }

    /// FEAT-0198: only an inner tab is maximized - a main tab of an
    /// activity without inner tabs is not - and Restore always works.
    #[test]
    fn only_an_inner_tab_is_maximized_and_restore_always_works() {
        assert_eq!(toggled_maximize(false, true), Some(true));
        assert_eq!(toggled_maximize(false, false), None);
        assert_eq!(toggled_maximize(true, true), Some(false));
        assert_eq!(toggled_maximize(true, false), Some(false));
    }

    /// FEAT-0198: a maximized inner tab leaves the window's own chrome
    /// out. Each of these panels is shown only when nothing is maximized.
    #[test]
    fn a_maximized_tab_hides_the_shells_own_panels() {
        let src = include_str!("app.rs");
        let frame = region(
            src,
            "hs_ui::tabs::set_maximized(ctx, maximized);",
            "fn top_bar(",
        );
        for panel in [
            "hs-tabs",
            "hs-banner",
            "hs-rail",
            "hs-toolbar",
            "hs-status",
            "hs-dock",
        ] {
            let at = frame
                .find(&format!("(\"{panel}\")"))
                .unwrap_or_else(|| panic!("{panel} is drawn in the frame"));
            let before = &frame[..at];
            let guard = before.rfind("if ").map(|i| &before[i..]).unwrap_or("");
            assert!(
                guard.contains("!maximized"),
                "{panel} is left out while a tab is maximized: {guard}"
            );
        }
    }

    /// The text of `src` from `from` up to the next `to`.
    fn region<'a>(src: &'a str, from: &str, to: &str) -> &'a str {
        let start = src.find(from).expect(from);
        &src[start..start + src[start..].find(to).expect(to)]
    }

    /// BUG-0166: what a file dialog answers in the shell and in Settings
    /// (an environment imported or exported, settings exported or
    /// imported, a snip saved, a logo or a repository icon copied) is
    /// read, written or copied on the blocking pool, never in the frame.
    #[test]
    fn the_shell_reads_and_writes_no_picked_file_in_the_frame() {
        let app = include_str!("app.rs");
        for (from, to) in [
            ("fn take_file_answer(", "fn take_file_work("),
            ("fn export_settings_to(", "fn import_settings("),
        ] {
            let body = region(app, from, to);
            for call in [
                "let result = std::fs::read_to_string(&path)",
                "match std::fs::write(",
                "match save_png(",
                "match hs_core::portable::write(",
                "hs_core::portable::read(path)",
            ] {
                assert!(!body.contains(call), "{from} runs {call} in the frame");
            }
            assert!(body.contains(".offload(move ||"), "{from} uses the pool");
        }
        let create = region(app, "fn create_workspace(", "fn delete_workspace(");
        assert!(
            create.contains("source.as_ref(), None)"),
            "a new workspace's logo is not copied in the frame"
        );
        let settings = include_str!("settings_ui.rs");
        for at in [
            "\"settings-workspace-logo\",",
            "\"settings-git-repo-icon\",",
        ] {
            let body = region(settings, at, "}),\n");
            assert!(
                !body.contains("match hs_core::workspace::set_workspace_icon(")
                    && !body.contains("match s.git_repos.read().set_icon("),
                "{at} copies in the frame"
            );
            assert!(
                body.contains("SettingsEffect::FileCopied(")
                    && body.contains("s.runtime.offload(move ||"),
                "{at} copies on the pool"
            );
        }
    }

    /// BUG-0139: a deleted item closes its own tabs and those under it,
    /// never a neighbour that only shares the start of its key.
    #[test]
    fn a_deleted_saved_item_closes_its_tabs_and_those_under_it() {
        assert!(shows_saved_item("api://c1", "api://c1"));
        assert!(shows_saved_item("api://c1/r7", "api://c1"));
        assert!(!shows_saved_item("api://c12/r7", "api://c1"));
        assert!(!shows_saved_item("api://c1", "api://c1/r7"));
    }
    use std::time::{Duration, Instant};

    /// CR-0120, CR-0121: the app starts on Home, and a workspace comes
    /// in front on Home, whatever tab was in front when it was left.
    #[test]
    fn home_is_the_tab_in_front_at_start_and_after_a_workspace_change() {
        let tabs = [(4, "editor"), (1, "home"), (2, "settings"), (9, "db")];
        assert_eq!(super::home_of(tabs.into_iter()), Some(1));
        assert_eq!(super::home_of([(4, "editor")].into_iter()), None);
    }

    /// BUG-0108: a restored tab's factory connects, so the saved active
    /// environment is set before any factory runs.
    #[test]
    fn the_active_environment_is_known_before_a_restored_tab_is_made() {
        use hs_core::tool::{Tool, ToolDescriptor, ToolFactory};
        use std::sync::{Arc, Mutex};

        /// Devtools' factory, noting the active environment it was run under.
        struct Probe {
            inner: tool_devtools::DevtoolsFactory,
            seen: Arc<Mutex<Vec<Option<String>>>>,
        }
        impl ToolFactory for Probe {
            fn descriptor(&self) -> &ToolDescriptor {
                self.inner.descriptor()
            }
            fn create(
                &self,
                services: &hs_core::Services,
                restore: Option<serde_json::Value>,
            ) -> Box<dyn Tool> {
                self.seen
                    .lock()
                    .unwrap()
                    .push(services.environments.read().active.clone());
                self.inner.create(services, restore)
            }
        }

        let tmp = std::env::temp_dir().join(format!("hs-restore-{}", hs_core::new_id()));
        let paths = hs_core::paths::DataDir::resolve(Some(&tmp)).unwrap();
        let boot = crate::bootstrap::services(
            paths,
            Arc::new(hs_core::runtime::NoopWaker),
            hs_core::secrets::KdfParams::FAST,
        )
        .unwrap();
        let s = &boot.services;
        let seen = Arc::new(Mutex::new(Vec::new()));
        let factories: Vec<Box<dyn ToolFactory>> = vec![Box::new(Probe {
            inner: tool_devtools::DevtoolsFactory,
            seen: seen.clone(),
        })];
        let layout = hs_core::workspace::Layout {
            tabs: vec![hs_core::workspace::LayoutTab {
                id: 7,
                tool: "devtools".into(),
                ..Default::default()
            }],
            active: Some(7),
            active_environment: Some("env-prod".into()),
            ..Default::default()
        };
        let mut tabs = crate::tabspace::TabSpace::new();
        super::restore_saved(&mut tabs, &layout, &factories, s, true);
        let seen = seen.lock().unwrap();
        assert!(!seen.is_empty(), "the tab was restored");
        for active in seen.iter() {
            assert_eq!(active.as_deref(), Some("env-prod"));
        }
        // With Restore Tabs off the environment is still the saved one.
        s.environments.write().active = None;
        let mut none = crate::tabspace::TabSpace::new();
        super::restore_saved(&mut none, &layout, &factories, s, false);
        assert_eq!(s.environments.read().active.as_deref(), Some("env-prod"));
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn the_add_tab_button_is_hidden_only_where_a_tab_is_not_a_document() {
        use super::shows_new_tab;
        // A tab here is a connection, a shell or the workspace's browser,
        // opened from the sidebar.
        for g in [
            "terminal",
            "ssh",
            "db",
            "nosql",
            "redis",
            "s3",
            "browser",
            "home",
            "devtools",
            "logs",
            "containers",
            "queue",
            "automation",
            "tracker",
            "analytics",
            "etl",
            "email",
            // Settings is one tab, always open, so a + beside it could
            // only open a second of the same thing (owner's report,
            // CR-0029). It used to keep the button.
            "settings",
        ] {
            assert!(
                !shows_new_tab(Some(g)),
                "{g} should hide the add-tab button"
            );
        }
        // A tab here is a document somebody makes.
        for g in ["editor", "api", "graphics", "scratchpad"] {
            assert!(shows_new_tab(Some(g)), "{g} should keep the add-tab button");
        }
    }

    /// BUG-0080: the title bar asked for the workspace logo on every
    /// frame, and every frame read the file. It is read once, looked at
    /// again a second later, and read again only when it changed.
    #[test]
    fn a_logo_is_read_once_and_again_only_when_it_changes() {
        let dir = tempfile::tempdir().expect("a folder");
        let file = dir.path().join("icon.png");
        std::fs::write(&file, b"first picture").expect("write");
        let start = Instant::now();
        let (uri, bytes) = logo_bytes(&file, start).expect("a logo");
        assert_eq!(&*bytes, b"first picture");
        // Within the second nothing on disk is consulted: the file can
        // even be gone and the logo is still drawn.
        std::fs::remove_file(&file).expect("remove");
        let again = logo_bytes(&file, start + Duration::from_millis(500)).expect("still drawn");
        assert_eq!(again.0, uri);
        // After it, the disk is asked: gone means no logo.
        assert!(logo_bytes(&file, start + Duration::from_secs(2)).is_none());
        // A new picture gets a new uri, so egui does not show the old one.
        std::fs::write(&file, b"a second, longer picture").expect("write");
        let (new_uri, new_bytes) =
            logo_bytes(&file, start + Duration::from_secs(4)).expect("the new logo");
        assert_ne!(new_uri, uri);
        assert_eq!(&*new_bytes, b"a second, longer picture");
    }

    /// BUG-0093: the palette's list is built when it opens, when its mode
    /// changes and once a second while it stays open - not on a frame in
    /// between.
    #[test]
    fn the_palette_list_is_built_on_opening_and_once_a_second() {
        use super::palette_list_is_stale as stale;
        use hs_ui::palette::PaletteMode::{Commands, QuickOpen};
        let t0 = Instant::now();
        assert!(stale(None, QuickOpen, t0), "nothing built yet");
        let built = Some((QuickOpen, t0));
        for ms in [0, 16, 400, 999] {
            assert!(!stale(built, QuickOpen, t0 + Duration::from_millis(ms)));
        }
        assert!(stale(built, QuickOpen, t0 + Duration::from_millis(1000)));
        assert!(stale(built, Commands, t0), "the other mode is another list");
    }

    #[test]
    fn the_status_bar_says_what_is_loading_and_how_far() {
        let i18n = hs_core::i18n::I18n::load("en");
        let job = |title: &str, percent, others| hs_core::jobs::Running {
            title: title.into(),
            percent,
            others,
        };
        assert_eq!(
            loading_text(&i18n, &job("Reading the project", Some(42), 0)),
            "Loading: Reading the project · 42%"
        );
        assert_eq!(
            loading_text(&i18n, &job("Reading the project", None, 0)),
            "Loading: Reading the project"
        );
        assert_eq!(
            loading_text(&i18n, &job("Listing", Some(100), 2)),
            "Loading: Listing · 100%  +2 more"
        );
        // A long title is cut, not left to push the bar's right side out.
        let long = loading_text(&i18n, &job(&"x".repeat(200), None, 0));
        assert!(long.ends_with('…') && long.chars().count() < 80, "{long}");
    }

    #[test]
    fn the_activity_keys_walk_the_rail_round_both_ends() {
        let rail = ["home", "editor", "ssh", "settings"];
        assert_eq!(next_on_rail(&rail, Some("home"), 1), Some("editor"));
        assert_eq!(next_on_rail(&rail, Some("settings"), 1), Some("home"));
        assert_eq!(next_on_rail(&rail, Some("home"), -1), Some("settings"));
        assert_eq!(next_on_rail(&rail, Some("ssh"), -1), Some("editor"));
        // An activity the rail does not show, or none: start at an end.
        assert_eq!(next_on_rail(&rail, Some("hidden"), 1), Some("home"));
        assert_eq!(next_on_rail(&rail, Some("hidden"), -1), Some("settings"));
        assert_eq!(next_on_rail(&rail, None, 1), Some("home"));
        assert_eq!(next_on_rail(&[], Some("home"), 1), None);
    }

    #[test]
    fn rail_order_keeps_saved_order_then_defaults_and_skips_mandatory() {
        let defaults = ["home", "editor", "terminal", "ssh", "settings"];
        let saved = vec!["ssh".to_string(), "gone".to_string(), "home".to_string()];
        assert_eq!(
            rail_order(&defaults, &saved),
            vec!["ssh", "editor", "terminal"]
        );
        assert_eq!(
            rail_order(&defaults, &[]),
            vec!["editor", "terminal", "ssh"]
        );
    }

    #[test]
    fn notification_popup_ignores_its_opening_click_but_dismisses_outside_clicks() {
        assert!(!notification_popup_should_close(true, true));
        assert!(notification_popup_should_close(false, true));
        assert!(!notification_popup_should_close(false, false));
    }
}
