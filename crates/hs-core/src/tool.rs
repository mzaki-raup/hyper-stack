//! The `Tool` trait every tool crate implements (ADR-004) and the context the
//! shell hands it each frame.

use std::borrow::Cow;

use crate::events::Event;
use crate::services::Services;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ToolCategory {
    Code,
    Data,
    Network,
    Infra,
    Utilities,
}

impl ToolCategory {
    pub fn all() -> [ToolCategory; 5] {
        [
            Self::Code,
            Self::Data,
            Self::Network,
            Self::Infra,
            Self::Utilities,
        ]
    }
    pub fn label_key(self) -> &'static str {
        match self {
            Self::Code => "category-code",
            Self::Data => "category-data",
            Self::Network => "category-network",
            Self::Infra => "category-infra",
            Self::Utilities => "category-utilities",
        }
    }
}

/// What a tool can be handed through `Tool::open`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Accept {
    LocalFile,
    RemoteFile,
    Text,
    Connection,
}

#[derive(Debug, Clone)]
pub struct ToolDescriptor {
    /// Stable id used in layout files and the palette: "editor", "db", "scratchpad".
    pub id: &'static str,
    /// Fluent key for the display name.
    pub title_key: &'static str,
    /// Phosphor glyph.
    pub icon: &'static str,
    pub category: ToolCategory,
    pub accepts: &'static [Accept],
}

#[derive(Debug, Clone)]
pub struct CommandDescriptor {
    pub id: String,
    pub title: String,
    pub shortcut_action: Option<String>,
}

/// The `mime` of an [`OpenRequest::Text`] the Graphics tool answers. Its
/// body is a JSON object naming what to open - `{"new": "diagram"}`,
/// `{"open_diagram": <document>}`, … - so another tool can hand over a
/// diagram it built without depending on `tool-graphics`.
pub const GRAPHICS_MIME: &str = "application/x-hyperstack-graphics";

/// The `mime` of an [`OpenRequest::Text`] whose body is an [`HttpRequest`]
/// as JSON: a request a page made, for the API client (FEAT-0257).
pub const HTTP_REQUEST_MIME: &str = "application/x-hyperstack-http-request";

/// An HTTP request as it was sent. No `Debug`: its headers can hold a token.
#[derive(Clone, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct HttpRequest {
    pub method: String,
    pub url: String,
    pub headers: Vec<(String, String)>,
    pub body: Option<String>,
}

/// A request to open something in a tool (cross-tool integration).
#[derive(Debug, Clone, PartialEq)]
pub enum OpenRequest {
    File {
        uri: String,
        line: Option<u32>,
    },
    Text {
        mime: String,
        body: String,
    },
    Connection {
        id: String,
    },
    Terminal {
        cwd: Option<String>,
        host: Option<String>,
        profile: Option<String>,
        /// Typed into the new shell once it runs (the editor's Run).
        command: Option<String>,
    },
    /// A web address for the browser tool (Shift+click on a link elsewhere).
    Url {
        url: String,
    },
    /// A query for the Database tool: the text for an editor, and the saved
    /// connection to run it on when one is known (Analytics' Open in
    /// Database). Never carries a credential.
    Sql {
        connection: Option<String>,
        sql: String,
    },
}

/// What a note is about (docs/tools/scratchpad.md, FEAT-0242). Kept with the
/// workspace's notes, so it holds names and addresses only.
#[derive(Debug, Clone, Default, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct NoteSubject {
    /// Its address, which its tool opens as an [`OpenRequest::File`].
    pub uri: String,
    pub title: String,
    /// The connection it belongs to: a deleted one takes the link along.
    pub connection: Option<String>,
    /// The workspace file that holds it, relative to the workspace.
    pub file: Option<String>,
}

/// Something dragged onto a tab: from the system's file manager, or from
/// another tool (docs/04, FEAT-0222, FEAT-0223).
#[derive(Debug, Clone, PartialEq)]
pub enum DragItem {
    /// Files and folders of this machine.
    Files(Vec<std::path::PathBuf>),
    /// A file only the tool it is dragged from can read; `id` is that
    /// tool's own name for it, handed back to its [`Tool::drag_open`].
    Remote { id: String },
    /// A value or rows of a result.
    Text { body: String, json: bool },
}

/// A file-like item a tool contributes to Ctrl+P. `id` is handed back to the
/// tool as `OpenRequest::File { uri: id }` when chosen.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct QuickOpenItem {
    pub id: String,
    pub title: String,
    pub subtitle: String,
}

/// A piece of text a tool can offer to be read aloud (Accessibility → Read
/// Aloud): the editor's selection, the terminal screen, a table cell, the
/// assistant's last answer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Speakable {
    pub label: String,
    pub text: String,
}

impl Speakable {
    pub fn new(label: impl Into<String>, text: impl Into<String>) -> Self {
        Self {
            label: label.into(),
            text: text.into(),
        }
    }
}

/// What a tool hands the shell for Print… (docs/04 §11): a title, a
/// subtitle (connection, path, environment) and an HTML body built with
/// `crate::html`. The shell wraps it in a page and opens it in the browser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Printable {
    pub title: String,
    pub subtitle: String,
    pub html: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CloseDecision {
    Close,
    /// The shell shows a "discard changes?" dialog first.
    AskUnsavedChanges,
}

/// Requests a tool queues for the shell to execute after its `ui` returns.
#[derive(Debug, Clone)]
pub enum Action {
    OpenTool {
        factory_id: String,
        request: Option<OpenRequest>,
    },
    /// Like `OpenTool`, but always in a new tab (no routing to a tab that
    /// already shows or would take the item).
    OpenToolNewTab {
        factory_id: String,
        request: Option<OpenRequest>,
    },
    FocusTab {
        tab_id: u64,
    },
    CloseSelf,
    /// A saved item was deleted: close every tab whose
    /// [`Tool::saved_item`] is `item`, or lies under it (`item` followed
    /// by `/`, so a deleted collection takes its requests' tabs). Any
    /// tab, not only the active one (BUG-0139).
    CloseTabsShowing {
        item: String,
    },
    Toast {
        level: ToastLevel,
        text: String,
    },
    /// A saved item was deleted and can be put back (FEAT-0262): a
    /// toast with Undo, which runs `command` in a tab of the activity
    /// `factory_id` - any of its tabs, since the one that deleted the
    /// item may have closed with it.
    ToastUndo {
        text: String,
        factory_id: String,
        command: String,
    },
    SetStatus {
        text: String,
    },
    SetTitle {
        text: String,
    },
    RunCommand {
        id: String,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastLevel {
    Info,
    Success,
    Warning,
    Error,
}

/// Per-frame context: services, the tab's id, the active environment and the
/// action queue.
/// What a tab is looking at: the band above the toolbar.
///
/// `facts` are drawn in order as `Label : value`, each between rules. A
/// fact whose value is empty is left out entirely - a terminal with no
/// profile shows no "Profile :" gap - and a fact with an empty *label*
/// is drawn as its value alone, which is what a path or a method wants.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ToolHeader {
    /// The glyph that leads the band: the language, engine, OS or kind.
    pub icon: String,
    /// A picture drawn in place of `icon`: a connection kind's product
    /// logo, as an egui image URI (CR-0036).
    pub icon_uri: Option<String>,
    /// `#RRGGBB` for `icon` instead of the accent: a product's colour.
    pub icon_hex: Option<String>,
    /// Draw `icon` in the text colour: a product whose logo is black.
    pub icon_plain: bool,
    /// The name of the thing - the project, note, connection or file.
    pub name: String,
    pub facts: Vec<(String, String)>,
    /// Facts that carry their own colour.
    ///
    /// Almost everything in the band is one muted colour, which is what
    /// makes thirteen activities look like one app. The exception is a
    /// value whose colour *is* information - an HTTP method, where GET
    /// being green and DELETE red is the same language the sidebar
    /// already speaks (owner's requirement, 2026-10-27). Held as hex
    /// rather than a `Color32` so `hs-core` need not know about egui.
    pub colours: Vec<FactTint>,
}

/// A file time as the header band shows it: local, to the minute.
///
/// Seconds are noise in a header - what matters is "this morning" or
/// "last Tuesday" - and an unknown time is a dash rather than an
/// invented one.
pub fn stamp(t: Option<std::time::SystemTime>) -> String {
    match t {
        Some(t) => chrono::DateTime::<chrono::Local>::from(t)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => "—".to_string(),
    }
}

/// A colour over part of a fact's value.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FactTint {
    /// Which fact, by index into `ToolHeader::facts`.
    pub at: usize,
    /// `#RRGGBB`.
    pub hex: String,
    /// How many **characters** of the value the colour covers. The rest
    /// is drawn in the band's ordinary text colour, which is what lets
    /// `GET /users` colour the method and leave the request's own name
    /// plainly readable (owner's requirement, 2026-10-27).
    pub prefix: usize,
}

impl ToolHeader {
    pub fn new(icon: impl Into<String>, name: impl Into<String>) -> Self {
        Self {
            icon: icon.into(),
            name: name.into(),
            ..Self::default()
        }
    }

    /// Lead with a picture instead of the glyph (CR-0036).
    pub fn icon_image(mut self, uri: impl Into<String>) -> Self {
        self.icon_uri = Some(uri.into());
        self
    }

    /// Colour the glyph `#RRGGBB` rather than with the accent.
    pub fn icon_hex(mut self, hex: impl Into<String>) -> Self {
        self.icon_hex = Some(hex.into());
        self
    }

    /// Draw the glyph in the band's text colour.
    pub fn icon_plain(mut self) -> Self {
        self.icon_plain = true;
        self
    }

    /// Add a fact. An empty value is kept here and skipped when drawn,
    /// so callers need not branch.
    pub fn fact(mut self, label: impl Into<String>, value: impl Into<String>) -> Self {
        self.facts.push((label.into(), value.into()));
        self
    }

    /// A fact with no label: a path, or a method and a request name.
    pub fn plain(self, value: impl Into<String>) -> Self {
        self.fact("", value)
    }

    /// A fact whose **first word** carries a colour of its own, with the
    /// rest in the band's ordinary text colour.
    ///
    /// `prefix` and `rest` are joined with a space; only `prefix` is
    /// coloured. This is how `GET /users` reads: the method coloured
    /// because its colour means something, the request's name left
    /// plainly legible.
    pub fn tinted_prefix(
        mut self,
        label: impl Into<String>,
        prefix: impl Into<String>,
        hex: impl Into<String>,
        rest: impl Into<String>,
    ) -> Self {
        let prefix = prefix.into();
        let rest = rest.into();
        let chars = prefix.chars().count();
        let value = if rest.is_empty() {
            prefix
        } else {
            format!("{prefix} {rest}")
        };
        self = self.fact(label, value);
        self.colours.push(FactTint {
            at: self.facts.len() - 1,
            hex: hex.into(),
            prefix: chars,
        });
        self
    }
}

pub struct ToolContext<'a> {
    pub services: &'a Services,
    pub tab_id: u64,
    pub env_id: Option<&'a str>,
    pub actions: &'a mut Vec<Action>,
    /// This tab is its activity's permanent home: the first one, which
    /// shows a dashboard of what the activity has open rather than a
    /// document of its own. A tool that has nothing to say here ignores
    /// it and draws as usual. Owner's requirement, 2026-10-17.
    pub is_home: bool,
}

impl ToolContext<'_> {
    pub fn toast(&mut self, level: ToastLevel, text: impl Into<String>) {
        self.actions.push(Action::Toast {
            level,
            text: text.into(),
        });
    }
    /// Say an item was deleted, with Undo (see [`Action::ToastUndo`]).
    pub fn toast_undo(
        &mut self,
        text: impl Into<String>,
        factory_id: impl Into<String>,
        command: impl Into<String>,
    ) {
        self.actions.push(Action::ToastUndo {
            text: text.into(),
            factory_id: factory_id.into(),
            command: command.into(),
        });
    }
    pub fn status(&mut self, text: impl Into<String>) {
        self.actions.push(Action::SetStatus { text: text.into() });
    }
    pub fn open(&mut self, factory_id: &str, request: Option<OpenRequest>) {
        self.actions.push(Action::OpenTool {
            factory_id: factory_id.to_string(),
            request,
        });
    }
    pub fn open_new_tab(&mut self, factory_id: &str, request: Option<OpenRequest>) {
        self.actions.push(Action::OpenToolNewTab {
            factory_id: factory_id.to_string(),
            request,
        });
    }
}

pub trait Tool: Send {
    fn descriptor(&self) -> &ToolDescriptor;

    /// Tab label, may change (file name, "query #3 — staging", host name).
    fn title(&self) -> Cow<'_, str>;

    /// An image for this tool's tab, as an egui image URI, instead of the
    /// descriptor's glyph. The browser returns the page's favicon; every
    /// other tool leaves it `None`.
    fn tab_icon_uri(&self) -> Option<String> {
        None
    }

    /// A short piece drawn before the tab's title in a colour of its own —
    /// the API client's HTTP method. The title keeps the normal colour.
    fn tab_title_prefix(&self) -> Option<(String, egui::Color32)> {
        None
    }

    fn dirty(&self) -> bool {
        false
    }

    /// Project folders this tab has open. The Editor is the only tool that
    /// answers with more than an empty list; the shell publishes them through
    /// `OpenTabs` so another tool (Graphics) can offer a project save target
    /// without depending on the editor crate.
    fn project_roots(&self) -> Vec<std::path::PathBuf> {
        Vec::new()
    }

    /// Main area. Called every frame the tab is visible.
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext);

    /// Optional sidebar content. Return false when the tool has no sidebar.
    fn sidebar(&mut self, _ui: &mut egui::Ui, _cx: &mut ToolContext) -> bool {
        false
    }

    /// The narrowest the shell may let the sidebar be dragged, when the
    /// sidebar holds something that needs more than the shell's own
    /// minimum - a row of tabs that must show every icon and label whole
    /// (CR-0069). The width of the content alone: the shell adds its
    /// panel's margins. Measured while drawing, so it may lag one frame.
    /// `None` keeps the shell's minimum.
    fn sidebar_min_width(&self) -> Option<f32> {
        None
    }

    /// Whether the tab shows a row of inner tabs now - the Editor's
    /// files, the Database's queries, the Browser's pages - one of which
    /// can be maximized to the window (FEAT-0198). An activity without
    /// inner tabs keeps the default, and has no maximize.
    fn inner_tabs(&self) -> bool {
        false
    }

    /// Optional toolbar row under the environment banner.
    fn toolbar(&mut self, _ui: &mut egui::Ui, _cx: &mut ToolContext) {}

    /// Whether this tool puts anything in the toolbar.
    ///
    /// Devtools, the Browser and Settings draw none, and the shell used
    /// to reserve them an empty strip anyway - a bar of nothing above
    /// the pane (owner's report, 2026-10-26). Saying so here lets the
    /// shell leave the row out entirely.
    fn draws_toolbar(&self) -> bool {
        true
    }

    /// What this tab is looking at, for the band the shell draws above
    /// the toolbar.
    ///
    /// Returned as data rather than drawn, so every activity's band has
    /// the same spacing, rules and emphasis - these facts used to be
    /// scattered through each toolbar in whatever corner had room
    /// (owner's requirement, 2026-10-26). `None` means no band, which is
    /// right for a dashboard: it is looking at the activity, not at a
    /// thing.
    fn header(&self) -> Option<ToolHeader> {
        None
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        Vec::new()
    }

    fn run_command(&mut self, _id: &str, _cx: &mut ToolContext) -> bool {
        false
    }

    /// The file/connection this tab shows, so the shell can focus an existing
    /// tab instead of opening the same thing twice (`file://` path, `sftp://`
    /// URI, connection id, …).
    fn current_uri(&self) -> Option<String> {
        None
    }

    /// How well this tab would take a request for `uri` that no tab's
    /// `current_uri` matches; lower is better, `None` declines. The editor
    /// answers 0 for a file it has open or its own project folder, 1 + depth
    /// for a file inside its project, 200 (Other Files or an empty tab) for
    /// any other local file.
    fn uri_affinity(&self, _uri: &str) -> Option<u8> {
        None
    }

    /// The connection profile id this tab is bound to, so a request to open
    /// that connection (launcher chip, palette) focuses this tab instead of
    /// opening another one.
    fn current_connection(&self) -> Option<&str> {
        None
    }

    /// The saved item (not a connection) this tab was opened from - a
    /// saved log source, an ETL project, an API request, a note - as a
    /// key its tool also uses in [`Action::CloseTabsShowing`] when the
    /// item is deleted, so the tab goes with it (BUG-0139). `None` for a
    /// tab that shows nothing saved.
    fn saved_item(&self) -> Option<String> {
        None
    }

    /// What this tab shows that a note can be about, more precise than its
    /// connection: an issue, a saved query (FEAT-0242). `None` leaves it to
    /// [`Tool::current_connection`].
    fn note_subject(&self) -> Option<NoteSubject> {
        None
    }

    /// Make whatever a duplicate of this tab should show, and return the
    /// state to restore into the new tab. The default copies this tab's
    /// own state, which is right for a tool whose tab holds a scratch
    /// document. A tool backed by a saved document copies *that* instead:
    /// the API client writes a numbered copy of the request into the same
    /// collection, so Duplicate produces a second request rather than a
    /// second window onto the one request. Owner's requirement,
    /// 2026-10-17.
    fn duplicate_state(&mut self, _cx: &mut ToolContext) -> serde_json::Value {
        self.save_state()
    }

    /// A glyph for this tool's window tab, when the tool's own identity
    /// differs from its category's. The browser's tab is the workspace's,
    /// so it shows the workspace glyph rather than a globe when no logo is
    /// set. `None` keeps the descriptor's icon.
    fn tab_icon(&self) -> Option<&'static str> {
        None
    }

    /// What this tab, as it stands, would do with `item` let go on it, as
    /// the outline says it while it hovers ("Drop to upload to …").
    /// `None`, the default: it does not take it (docs/04, FEAT-0222,
    /// FEAT-0223).
    fn drop_hint(&self, _item: &DragItem, _services: &Services) -> Option<String> {
        None
    }

    /// Take what was dropped; called only when [`Tool::drop_hint`]
    /// answers. Never an `OpenRequest::File`: Search Everywhere and the
    /// command line send that too, and a file opened must not be a file
    /// uploaded.
    fn take_drop(&mut self, _item: DragItem, _cx: &mut ToolContext) {}

    /// Open the [`DragItem::Remote`] this tool started in the Editor, as
    /// its own Edit does: it was let go on an Editor tab.
    fn drag_open(&mut self, _id: &str, _cx: &mut ToolContext) {}

    /// Called every frame the tab is **not** in front, for what a job of
    /// it finished meanwhile and the user is waiting for elsewhere. Keep
    /// it to taking a finished result.
    fn background(&mut self, _cx: &mut ToolContext) {}

    /// A colour for the tab's glyph: the product's own, for a connection
    /// kind with no logo to draw (CR-0036). `None` keeps the strip's.
    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        None
    }

    /// The tab's title is the app's own name for what it holds (a
    /// Devtools utility), so the strip makes its tabs wide enough to show
    /// it whole rather than eliding it (owner, 2026-11-07). A title that
    /// is user data (a file, a query) keeps the default, `false`.
    fn tab_title_whole(&self) -> bool {
        false
    }

    /// A second line for this tab on its activity's dashboard: the
    /// connection it is bound to, the engine, the file. Empty by default,
    /// because a title alone is often the whole story.
    fn subtitle(&self) -> Option<String> {
        None
    }

    /// Whether this activity's home tab is a **dashboard** rather than a
    /// working tab. A dashboard never takes a connection or a document:
    /// opening one beside it is the point, since the dashboard is what
    /// lists them. The browser and Graphics say no — their first tab is
    /// permanent but is still the browser, or still an image.
    ///
    /// Without this, opening a connection filled the empty home tab and
    /// the dashboard was gone. Owner's report, 2026-10-17.
    fn home_is_dashboard(&self) -> bool {
        false
    }

    /// Whether the activity's home should be a dashboard even when a saved
    /// layout still has an older working tab marked as home. A tool that
    /// gains a dashboard (Graphics, 2026-10-19) returns true here; the
    /// restore path then clears the old flag and inserts a fresh dashboard
    /// instead of leaving the activity without one.
    fn wants_dashboard_home(&self) -> bool {
        false
    }

    /// The shell tells a tool that its tab is the activity's **home** tab
    /// as soon as that is decided, before the first frame. A dashboard's
    /// tab has to name the activity ("Devtools", not "Base64"), and
    /// `ToolContext::is_home` arrives in `ui`, which is only called for a
    /// tab that is actually drawn - so a home tab the user has not opened
    /// yet would keep a working tab's title for ever.
    /// Owner's report, 2026-10-17.
    fn set_home_tab(&mut self, _home: bool, _services: &Services) {}

    /// Whether this tab's pin belongs to the tool rather than to the
    /// shell, and what it currently is.
    ///
    /// `None` - the usual answer - leaves pinning to the shell, which
    /// keeps a flag per tab. The Scratchpad answers `Some`, because a
    /// note is pinned in its sidebar and a tab showing that note has to
    /// agree: two pins for one note were two different answers to the
    /// same question (owner's rule, CR-0041).
    fn tab_pinned(&self) -> Option<bool> {
        None
    }

    /// Whether this tab wears the open workspace's logo, when it has one.
    /// The Editor's and the API Client's home tabs are the workspace's
    /// front page, so they wear its mark rather than a generic glyph.
    /// The shell supplies the picture: only it has the frame's context
    /// to load one with (CR-0043).
    fn tab_wears_workspace_logo(&self) -> bool {
        false
    }

    /// What kind of item this tab holds, for the Material icon the rest
    /// of the activity already uses for it ("note", "query", …). The
    /// shell draws that picture on the tab when Material icons are on
    /// for the activity, so a tab and its sidebar row wear the same icon
    /// (owner's report, CR-0041). `None` keeps the tool's own glyph.
    fn tab_item_kind(&self) -> Option<&'static str> {
        None
    }

    /// Whether the tab's icon should be the pin rather than the tool's
    /// own glyph or picture. A pinned note wears the pin, in the pinned
    /// colour, so the strip says at a glance which notes are kept; an
    /// unpinned one keeps its Material icon (owner's rule, CR-0041).
    fn tab_icon_is_pin(&self) -> bool {
        false
    }

    /// Whether this tab can be closed at all. A pinned Scratchpad note
    /// cannot: pinning a note is how you say it stays, so the cross and
    /// the menu's Close both go (owner's rule, CR-0041). Close Others
    /// and Close to the Right already spare pinned tabs.
    fn tab_closable(&self) -> bool {
        true
    }

    /// Pin or unpin from the tab's own menu, for a tool that answered
    /// [`Tool::tab_pinned`]. The tool writes wherever it keeps the state
    /// and tells the other tabs - the shell does not touch its own flag.
    fn set_tab_pinned(&mut self, _pinned: bool, _services: &Services) {}

    /// Where this tab sits among the pinned ones, for a tool that owns
    /// its pins. The strip orders its pinned slots by this, so the tabs
    /// read in the order the tool's own list does (CR-0041).
    fn pin_rank(&self) -> Option<usize> {
        None
    }

    /// Whether this activity has a permanent home tab at all. The shell
    /// makes the first tab of such a tool its home: a dashboard that
    /// cannot be closed, pinned or duplicated. The editor says no, because
    /// its tabs are projects and none of them is a front page.
    /// Owner's requirement, 2026-10-17.
    fn wants_home_tab(&self) -> bool {
        false
    }

    /// Whether this tool has exactly one window tab. The browser is one
    /// per workspace: its pages are its own inner tabs, so a second window
    /// tab would be a second browser for the same project. A request to
    /// open the tool again focuses the one that exists and hands it the
    /// request. Owner's requirement, 2026-10-17.
    fn single_tab(&self) -> bool {
        false
    }

    /// Whether a second window tab of this tool is meaningful at all.
    /// False for a tool whose tab *is* the thing it holds rather than a
    /// view onto it — Graphics, where a tab is one open image, and the
    /// browser, where a tab is the workspace's browser. Duplicating those
    /// produces a second tab claiming to be the same thing. Owner's
    /// requirement, 2026-10-17.
    fn can_duplicate_tab(&self) -> bool {
        true
    }

    /// How many window tabs one connection may have. A tab bound to a
    /// connection is a view of a live session, so a second one is a second
    /// session against the same server rather than another look at the
    /// same thing — which is why Duplicate is refused for them. SSH is the
    /// exception: separate shells on one host are the normal way to work.
    ///
    /// A tool that does not implement [`Tool::current_connection`] is not
    /// connection-bound and is unaffected, so a new activity type gets the
    /// rule by implementing that one method. Owner's requirement,
    /// 2026-10-17.
    fn tabs_per_connection(&self) -> usize {
        1
    }

    /// What only the open tab knows, for the quick-open palette: a
    /// project's files. What a tool saves in the workspace is listed by
    /// [`ToolFactory::saved_items`], whether a tab is open or not.
    fn quick_open_items(&self) -> Vec<QuickOpenItem> {
        Vec::new()
    }

    /// Texts this tab can read aloud, most specific first (selection before
    /// whole file). Empty when nothing is readable.
    fn speakable(&self) -> Vec<Speakable> {
        Vec::new()
    }

    /// What Print… exports for this tab: code, a Markdown preview, a query
    /// with its result table, a console screen, a listing. `None` when the
    /// tab has nothing printable (Snip still captures it as a picture).
    fn printable(&self) -> Option<Printable> {
        None
    }

    /// Persistence for workspace restore. Must not include secrets.
    fn save_state(&self) -> serde_json::Value {
        serde_json::Value::Null
    }

    fn on_close(&mut self) -> CloseDecision {
        if self.dirty() {
            CloseDecision::AskUnsavedChanges
        } else {
            CloseDecision::Close
        }
    }

    fn open(&mut self, _item: OpenRequest, _cx: &mut ToolContext) -> bool {
        false
    }

    fn on_event(&mut self, _ev: &Event, _cx: &mut ToolContext) {}
}

pub trait ToolFactory: Send + Sync {
    fn descriptor(&self) -> &ToolDescriptor;
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool>;

    /// What reads this tool's saved items for Search Everywhere, so they
    /// are found with the tool closed (docs/04 §4, FEAT-0224). `None`, the
    /// default: it saves nothing of its own - a connection is listed by the
    /// shell. The work it returns reads files and runs off the UI thread;
    /// this call only takes what it needs from `services`.
    fn saved_items(&self, _services: &Services) -> Option<SavedReader> {
        None
    }
}

/// Reads a tool's saved items from the workspace.
pub type SavedReader = Box<dyn FnOnce() -> Vec<SavedItem> + Send>;

/// One saved thing of a tool, as Search Everywhere lists and opens it.
#[derive(Debug, Clone, PartialEq)]
pub struct SavedItem {
    pub title: String,
    pub subtitle: String,
    /// Its glyph, and a file name of its kind for the Material picture.
    pub icon: &'static str,
    pub like: &'static str,
    /// What the tool is asked to open.
    pub request: OpenRequest,
}
