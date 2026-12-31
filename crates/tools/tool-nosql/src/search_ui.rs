//! The Search tab's screen (docs/tools/elk.md §6): what an
//! `elasticsearch` connection opens in the NoSQL activity - the browse
//! column of indices, aliases and data streams, the Overview, and for a
//! picked index or pattern the Search, Mappings, Aliases and Lifecycle
//! views. The model, the reads and the row builders are `crate::search`.
//!
//! The tab reads: no control here indexes, deletes or changes a setting.
//!
//! Nothing is built in the frame that the frame before already had: the
//! rows of every table and tree are laid out when a read lands
//! ([`SearchTab::refresh`]) and drawn from there.

use std::sync::Arc;

use hs_core::Services;
use hs_core::elastic::{ElasticConfig, Health, Hit, Info};
use hs_core::tool::{CommandDescriptor, Printable, ToolHeader};
use hs_editor::buffer::Buffer;
use hs_editor::cursor::Cursors;
use hs_editor::languages;
use hs_editor::view::{EditorTheme, EditorView};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use hs_ui::tree::TreeIcon;
use serde_json::Value;

use crate::flatten;
use crate::runner::Load;
use crate::search::{
    self, Answer, BodyError, HitView, KibanaSetup, NoNext, OutlineRow, RunState, SavedRow,
    SearchState, Session, Sub,
};
use hs_core::elastic::kibana::{Dashboards, Saved, SavedKind};

/// How wide the browse column starts, and the narrowest it is dragged:
/// its Refresh button and Show Hidden are whole at the minimum.
const BROWSE_WIDTH: f32 = 250.0;
const BROWSE_MIN: f32 = 200.0;

/// How tall the body's editor is.
const BODY_HEIGHT: f32 = 170.0;

/// The least height a table is given above the line under it: its header
/// and three rows.
fn table_min_height() -> f32 {
    hs_ui::table::header_height() + 3.0 * hs_ui::table::row_height()
}

/// How wide the quick bar's Size is: five digits and the drag value's air.
const SIZE_WIDTH: f32 = 64.0;

/// The palette's commands for the toolbar's views.
const VIEW_COMMANDS: [(&str, Sub); 5] = [
    ("nosql.search.view.overview", Sub::Overview),
    ("nosql.search.view.search", Sub::Search),
    ("nosql.search.view.mappings", Sub::Mappings),
    ("nosql.search.view.aliases", Sub::Aliases),
    ("nosql.search.view.lifecycle", Sub::Lifecycle),
];

/// The palette's commands for the ways the hits are shown.
const HIT_VIEW_COMMANDS: [(&str, HitView); 4] = [
    ("nosql.search.hits.table", HitView::Table),
    ("nosql.search.hits.tree", HitView::Tree),
    ("nosql.search.hits.json", HitView::Json),
    ("nosql.search.hits.aggregations", HitView::Aggregations),
];

/// The slots' stamps a layout was made from.
struct Stamps {
    version: u64,
    cluster: u64,
    answer: u64,
    saved: u64,
}

/// Which parts of the tab are to be laid out again.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Changes {
    /// The browse column, the Overview and the target's choices: the
    /// cluster's lists, Show Hidden, the filter, or the theme's health
    /// colours (which the dots are painted in) changed.
    cluster: bool,
    target: bool,
    answer: bool,
    saved: bool,
}

/// What changed since `d` was laid out; `None` when nothing did. Each
/// part is laid out again only when its own input changed: a search's
/// answer does not rebuild the cluster's lists, nor the other way round.
fn changes(
    d: &Derived,
    stamps: &Stamps,
    state: &SearchState,
    committed: &str,
    dots: [egui::Color32; 4],
) -> Option<Changes> {
    let same_inputs = d.show_hidden == state.show_hidden
        && d.filter == state.filter
        && d.target == committed
        && d.dot_colours == dots;
    if d.built && d.version == stamps.version && same_inputs {
        return None;
    }
    let target = !d.built || d.target != committed;
    Some(Changes {
        cluster: !d.built
            || d.cluster_version != stamps.cluster
            || d.show_hidden != state.show_hidden
            || d.filter != state.filter
            || d.dot_colours != dots,
        target,
        answer: !d.built || d.answer_version != stamps.answer,
        saved: !d.built || d.saved_version != stamps.saved || d.filter != state.filter || target,
    })
}

/// The narrowest the view column is left beside the hit's preview: the
/// quick bar's label and its field at their least on one row, with the
/// pane's margins; the preview cannot be dragged or opened wider than
/// leaves it this much.
const VIEW_MIN_WIDTH: f32 = form::FIELD_MIN_WIDTH + 100.0;

/// How wide the hit's preview starts, and its narrowest.
const PREVIEW_WIDTH: f32 = 420.0;
const PREVIEW_MIN: f32 = 280.0;

/// The view and, when `preview` is on, the picked hit's column to its
/// right. The view is drawn in a central panel of its own: laid out in
/// the width the split leaves it and clipped to it, so nothing of it is
/// drawn over the preview (ui.md: columns never draw over each other).
/// The preview's column rect, where there is one.
fn hit_split(
    ui: &mut egui::Ui,
    preview: bool,
    draw_preview: impl FnOnce(&mut egui::Ui),
    draw_view: impl FnOnce(&mut egui::Ui),
) -> Option<egui::Rect> {
    let mut preview_rect = None;
    if preview {
        let room = ui.available_width();
        let widest = (room - VIEW_MIN_WIDTH).max(PREVIEW_MIN);
        preview_rect = Some(
            egui::Panel::right(ui.id().with("nosql-search-hit-column"))
                .resizable(true)
                .default_size(PREVIEW_WIDTH.min(widest))
                .size_range(PREVIEW_MIN..=widest.min(900.0))
                .show(ui, draw_preview)
                .response
                .rect,
        );
    }
    egui::CentralPanel::default()
        .frame(egui::Frame::NONE)
        .show(ui, |ui| form::pane(ui, draw_view));
    preview_rect
}

/// A row of a field's height whose buttons and labels are never squeezed:
/// laid out whole (`TextWrapMode::Extend`), and what does not fit goes to
/// the next row (ui.md: "Columns never draw over each other").
fn whole_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        add(ui)
    })
    .inner
}

/// The quick bar's words, read from the locale by the caller.
struct QuickWords {
    label: String,
    hint: String,
    size: String,
    run: String,
    run_tip: String,
}

/// What the quick bar did: whether its Search was asked for, and where
/// its button is (for the layout test).
struct QuickBar {
    run: bool,
    button: egui::Rect,
}

/// The quick bar: its label, the Lucene line, the Size and Search.
fn quick_bar(
    ui: &mut egui::Ui,
    theme: &Theme,
    words: &QuickWords,
    quick: &mut String,
    size: &mut u32,
) -> QuickBar {
    let mut out = QuickBar {
        run: false,
        button: egui::Rect::NOTHING,
    };
    whole_row(ui, |ui| {
        ui.label(&words.label);
        let button = form::button_width(ui, ph::LIGHTNING, &words.run);
        let size_label = ui
            .painter()
            .layout_no_wrap(
                words.size.clone(),
                egui::TextStyle::Body.resolve(ui.style()),
                theme.text,
            )
            .size()
            .x;
        // The field leaves the Size, its label and the button their
        // room, with the row's spacing between the four. Where the row
        // cannot hold the field at its least beside them, the field takes
        // the row and they go to the next one, whole - never a field
        // pushed past the column's edge and a button squeezed after it.
        let spacing = 3.0 * ui.spacing().item_spacing.x;
        // What is left of this row after the label: in a wrapping row
        // `available_width` is the whole row's, label and all (on screen,
        // 2026-12-04: the row ran 41 px past its column, the Search
        // button under the preview).
        let available = ui.available_size_before_wrap().x;
        let left = available - button - size_label - SIZE_WIDTH - spacing;
        let width = if left >= form::FIELD_MIN_WIDTH {
            left.min(form::FIELD_MAX_WIDTH)
        } else {
            available.min(form::FIELD_MAX_WIDTH)
        };
        let r = ui.add(
            form::line_edit(quick)
                .hint_text(&words.hint)
                .desired_width(width)
                .font(egui::TextStyle::Monospace),
        );

        if r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
            out.run = true;
        }
        ui.label(&words.size);
        ui.add_sized(
            [SIZE_WIDTH, form::field_height(ui)],
            hs_ui::scroll::Wheel(
                egui::DragValue::new(size).range(1..=search::MAX_RESULT_WINDOW as u32),
            ),
        );
        let b = form::button(ui, theme, ph::LIGHTNING, &words.run).tip(&words.run_tip);

        out.button = b.rect;
        if b.clicked() {
            out.run = true;
        }
    });
    out
}

/// Why Load More reads no further: the most hits a search holds.
fn more_cap(s: &Services) -> String {
    s.i18n.t_args(
        "nosql-search-more-cap",
        &[("n", &search::grouped(search::MAX_HELD_HITS as u64))],
    )
}

fn view_command_key(view: Sub) -> &'static str {
    match view {
        Sub::Overview => "nosql-search-cmd-view-overview",
        Sub::Search => "nosql-search-cmd-view-search",
        Sub::Mappings => "nosql-search-cmd-view-mappings",
        Sub::Aliases => "nosql-search-cmd-view-aliases",
        Sub::Lifecycle => "nosql-search-cmd-view-lifecycle",
    }
}

fn hit_view_command_key(view: HitView) -> &'static str {
    match view {
        HitView::Table => "nosql-search-cmd-hits-table",
        HitView::Tree => "nosql-search-cmd-hits-tree",
        HitView::Json => "nosql-search-cmd-hits-json",
        HitView::Aggregations => "nosql-search-cmd-hits-aggregations",
    }
}

/// The colour a health wears: the theme's success, warning and error for
/// green, yellow and red, and the muted text colour for none.
pub fn health_colour(theme: &Theme, health: &str) -> egui::Color32 {
    // The one mapping, shared with the dashboard's cards.
    crate::health::tone_colour(theme, crate::health::tone_of(health))
}

/// The picture a saved object of Kibana's leads its row with: its kind's
/// Material picture where those are on (CR-0068) - a dashboard as a view,
/// a saved search as a saved query, a data view as a dataset - else its
/// glyph.
fn saved_icon(material: bool, kind: SavedKind) -> TreeIcon {
    let (item, glyph) = match kind {
        SavedKind::Dashboard => ("view", ph::GAUGE),
        SavedKind::Search => ("saved-query", ph::LIST_MAGNIFYING_GLASS),
        SavedKind::DataView => ("dataset", ph::DATABASE),
    };
    hs_ui::fileicons::item_icon(material, item, glyph)
}

/// Rows of one height in a scrolling column, of which only those on
/// screen are drawn: the space of every row is taken, so the column
/// scrolls as if all were there (review of 2026-12-04: a cluster of a
/// thousand indices drew a thousand rows a frame). Used where a column
/// mixes these rows with headings and sentences of other heights, which
/// `ScrollArea::show_rows` cannot.
fn culled_rows(ui: &mut egui::Ui, n: usize, mut draw: impl FnMut(&mut egui::Ui, usize)) {
    if n == 0 {
        return;
    }
    let gap = ui.spacing().item_spacing.y;
    let step = form::list_row_height() + gap;
    let width = ui.available_width();
    let (rect, _) = ui.allocate_exact_size(
        egui::vec2(width, n as f32 * step - gap),
        egui::Sense::hover(),
    );
    let clip = ui.clip_rect();
    let first = ((clip.top() - rect.top()) / step).floor().max(0.0) as usize;
    let last = (((clip.bottom() - rect.top()) / step).ceil().max(0.0) as usize).min(n);
    for i in first..last {
        let row = egui::Rect::from_min_size(
            rect.min + egui::vec2(0.0, i as f32 * step),
            egui::vec2(width, form::list_row_height()),
        );
        ui.scope_builder(egui::UiBuilder::new().max_rect(row), |ui| draw(ui, i));
    }
}

/// The Fluent key of a saved object's kind.
fn saved_kind_key(kind: SavedKind) -> &'static str {
    match kind {
        SavedKind::Dashboard => "nosql-kibana-kind-dashboard",
        SavedKind::Search => "nosql-kibana-kind-search",
        SavedKind::DataView => "nosql-kibana-kind-data-view",
    }
}

/// A JSON text in the editor engine: the search body, or something to
/// read (a hit, the hits, a mapping).
struct JsonPane {
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
}

impl JsonPane {
    fn new(s: &Services, salt: &str, read_only: bool) -> Self {
        let st = s.settings.read();
        let dark = Theme::from_settings(&st.appearance).dark;
        let mut view = EditorView::new(
            egui::Id::new((salt, hs_core::new_id())),
            languages::by_extension("json"),
            dark,
            st.editor.font_size,
        );
        view.right_click_copy_paste = st.editor.right_click_copy_paste;
        view.read_only = read_only;
        JsonPane {
            buf: Buffer::from_text(""),
            cursors: Cursors::default(),
            view,
        }
    }

    fn set(&mut self, text: &str) {
        self.buf = Buffer::from_text(text);
        self.cursors = Cursors::default();
    }

    fn text(&self) -> String {
        self.buf.text()
    }

    /// Draw it; whether the text was edited.
    fn show(&mut self, ui: &mut egui::Ui, theme: &Theme) -> bool {
        let ed = EditorTheme::for_theme(theme);
        self.view
            .show(ui, &mut self.buf, &mut self.cursors, &ed)
            .changed
    }
}

/// The words `header()` and `commands()` need: both run with no services
/// at hand, so they are read from the locale when the tab connects.
struct Words {
    server: String,
    version: String,
    cluster: String,
    health: String,
    commands: Vec<CommandDescriptor>,
}

impl Words {
    fn read(s: &Services) -> Words {
        let c = |id: &str, key: &str, shortcut: Option<&str>| CommandDescriptor {
            id: id.into(),
            title: s.t(key),
            shortcut_action: shortcut.map(str::to_string),
        };
        Words {
            server: s.t("nosql-search-fact-server"),
            version: s.t("nosql-search-fact-version"),
            cluster: s.t("nosql-search-fact-cluster"),
            health: s.t("nosql-search-fact-health"),
            commands: vec![
                c("nosql.db_column", "nosql-search-cmd-column", None),
                c("nosql.run", "nosql-search-cmd-run", Some("run")),
                c("nosql.search.more", "nosql-search-cmd-more", None),
                c("nosql.search.cancel", "nosql-search-cmd-cancel", None),
                c("nosql.refresh", "nosql-search-cmd-refresh", None),
                c("nosql.reconnect", "nosql-search-cmd-reconnect", None),
                c("nosql.ai", "nosql-search-cmd-ai", None),
                c("nosql.kibana", "nosql-search-cmd-kibana", None),
                c("nosql.search.quick", "nosql-search-cmd-quick", None),
                c(
                    "nosql.search.show_hidden",
                    "nosql-search-cmd-show-hidden",
                    None,
                ),
                c("nosql.search.close_hit", "nosql-search-cmd-close-hit", None),
                c(
                    "nosql.search.mapping.fields",
                    "nosql-search-cmd-mapping-fields",
                    None,
                ),
                c(
                    "nosql.search.mapping.json",
                    "nosql-search-cmd-mapping-json",
                    None,
                ),
            ]
            .into_iter()
            .chain(
                VIEW_COMMANDS
                    .iter()
                    .map(|(id, view)| c(id, view_command_key(*view), None)),
            )
            .chain(
                HIT_VIEW_COMMANDS
                    .iter()
                    .map(|(id, view)| c(id, hit_view_command_key(*view), None)),
            )
            .collect(),
        }
    }
}

/// Whether a read is on its way, failed or there, without what it read.
fn state_of<T>(load: &Load<T>) -> Load<()> {
    match load {
        Load::Idle => Load::Idle,
        Load::Loading => Load::Loading,
        Load::Ready(_) => Load::Ready(()),
        Load::Failed(e) => Load::Failed(e.clone()),
    }
}

/// Everything the views draw, laid out from the session's slots when one
/// of them changed - never in the frame.
#[derive(Default)]
struct Derived {
    /// The slots' version this was laid out from, each part's own stamp,
    /// and the inputs of the tab's own that it depends on - the theme's
    /// health colours among them, which the dots are painted in.
    version: u64,
    cluster_version: u64,
    answer_version: u64,
    saved_version: u64,
    dot_colours: [egui::Color32; 4],
    show_hidden: bool,
    filter: String,
    target: String,
    built: bool,

    info: Option<Info>,
    health: Option<Health>,
    /// The cluster's indices, aliases and data streams: how each read
    /// stands, and the rows of the browse column.
    indices: Load<()>,
    aliases: Load<()>,
    streams: Load<()>,
    browse_indices: Vec<(String, TreeIcon)>,
    browse_aliases: Vec<String>,
    browse_streams: Vec<(String, TreeIcon)>,
    /// What the target field offers: the open indices, the aliases and
    /// the data streams.
    names: Vec<String>,
    /// The Overview: its rows, and each row's health for the colour.
    overview_rows: Vec<Vec<String>>,
    overview_health: Vec<String>,
    overview_note: String,

    mapping: Load<()>,
    mapping_value: Option<Arc<Value>>,
    field_specs: Vec<ColumnSpec>,
    field_rows: Vec<Vec<String>>,
    field_names: Vec<String>,

    alias_rows: Vec<Vec<String>>,

    lifecycle: Load<()>,
    /// The server has no lifecycle management for the target.
    lifecycle_none: bool,
    lifecycle_rows: Vec<Vec<String>>,

    run: RunState,
    answer: Option<Arc<Answer>>,
    hit_specs: Vec<ColumnSpec>,
    /// The hits' table and tree, built a page at a time: `pages_done` of
    /// the answer's pages are in them.
    hit_table: search::HitTable,
    pages_done: usize,
    hit_tree: Vec<OutlineRow>,
    aggregations: Vec<OutlineRow>,
    /// The status line, and what the answer lacks (shards that did not
    /// answer, a search that timed out).
    status: String,
    warnings: Vec<String>,

    /// Kibana's saved objects (docs/tools/elk.md §7): what the section
    /// says in place of its rows, the rows, and what was read - kept for
    /// Open in Kibana to find the target's data view in.
    saved_state: SavedState,
    saved_rows: Vec<SavedRow>,
    /// Each row's tooltip: its kind, or why it has no address.
    saved_tips: Vec<String>,
    saved: Option<Arc<Saved>>,
    /// Open in Kibana: whether it acts, and its tooltip.
    kibana_can: bool,
    kibana_tip: String,
}

/// What the Saved Objects section shows in place of rows, or that it
/// shows its rows.
#[derive(Debug, Clone, Default, PartialEq)]
enum SavedState {
    /// The connection names no Kibana URL.
    #[default]
    NoUrl,
    /// A sentence: a Kibana URL that cannot be used, or a refusal.
    Failed(String),
    Loading,
    /// OpenSearch Dashboards answered.
    OpenSearch,
    /// The rows, and how many Kibana has when it has more.
    Rows {
        more_of: Option<(usize, u64)>,
    },
}

pub(crate) struct SearchTab {
    session: Arc<Session>,
    words: Words,
    body: JsonPane,
    /// The picked hit, beside the list.
    hit: JsonPane,
    /// The JSON view of the hits, built when that view is shown: the
    /// search it is of (its first page) and how many of its pages it
    /// holds, and the text of their hits - a next page's hits are added
    /// to it, the held ones are not laid out again.
    hits_json: JsonPane,
    hits_json_of: Option<(Arc<[Hit]>, usize)>,
    hits_json_text: String,
    /// The mapping's raw JSON, and the mapping it was laid out for.
    mapping_json: JsonPane,
    mapping_json_of: Option<Arc<Value>>,
    mapping_raw: bool,
    overview: TableState,
    hits: TableState,
    fields: TableState,
    aliases: TableState,
    lifecycle: TableState,
    picked: Option<usize>,
    /// The target the Mappings, Aliases and Lifecycle views are about:
    /// the field's text once it is no longer being typed, so a read is
    /// not sent for every letter.
    committed: String,
    job: Option<hs_core::jobs::JobId>,
    /// Why Run, the quick bar or Load More sent nothing.
    refusal: Option<String>,
    derived: Derived,
    /// An address to open in the Browser activity - Discover, or a saved
    /// object - for the tool, which holds the context that opens it; or
    /// why none could be built.
    open_url: Option<Result<String, String>>,
    /// The profile the tab is of, for its Kibana URL.
    conn_id: String,
}

impl Drop for SearchTab {
    fn drop(&mut self) {
        // The tab moved on: what is still on its way is dropped.
        self.session.stop();
    }
}

impl SearchTab {
    /// A tab for a resolved profile. The client is built by the first
    /// read, on the runtime; nothing here touches the network or a file.
    pub fn new(s: &Services, config: ElasticConfig, state: &mut SearchState) -> SearchTab {
        if state.target.trim().is_empty() {
            // The profile's Default Index Pattern is what Search starts on.
            state.target = config.index_pattern.clone();
        }
        let mut body = JsonPane::new(s, "hs-nosql-search-body", false);
        body.set(&state.body);
        let tab = SearchTab {
            session: Session::new(config),
            words: Words::read(s),
            body,
            hit: JsonPane::new(s, "hs-nosql-search-hit", true),
            hits_json: JsonPane::new(s, "hs-nosql-search-hits", true),
            hits_json_of: None,
            hits_json_text: String::new(),
            mapping_json: JsonPane::new(s, "hs-nosql-search-mapping", true),
            mapping_json_of: None,
            mapping_raw: false,
            overview: TableState::default(),
            hits: TableState::default(),
            fields: TableState::default(),
            aliases: TableState::default(),
            lifecycle: TableState::default(),
            picked: None,
            committed: state.target.trim().to_string(),
            job: None,
            refusal: None,
            derived: Derived::default(),
            open_url: None,
            conn_id: String::new(),
        };
        tab.load_cluster(s);
        tab
    }

    /// Kibana beside the cluster, once the tool resolved the connection's
    /// Kibana URL: its saved objects are read, on the runtime.
    pub fn set_kibana(&mut self, s: &Services, conn_id: &str) {
        self.conn_id = conn_id.to_string();
        let setup = crate::ui::kibana_setup(s, conn_id, self.session.config());
        self.session.set_kibana(setup);
        self.load_saved(s);
    }

    fn load_saved(&self, s: &Services) {
        if let Some(generation) = self.session.saved_loading() {
            let session = self.session.clone();
            s.runtime
                .spawn(async move { session.load_saved(generation).await });
        }
    }

    /// The address the tab asked to open in the Browser, once - or why
    /// none could be built, for the tool to say in a toast.
    pub fn take_url(&mut self) -> Option<Result<String, String>> {
        self.open_url.take()
    }

    /// Open Discover on the target, with the body's query (docs/tools/elk.md
    /// §7): only an address is built here, from what was read already.
    pub fn open_kibana(&mut self, s: &Services) {
        if !self.derived.kibana_can {
            // The palette's command says what the disabled button's
            // tooltip says, rather than nothing.
            self.open_url = Some(Err(self.derived.kibana_tip.clone()));
            return;
        }
        let KibanaSetup::Ready(cfg) = self.session.kibana() else {
            return;
        };
        let address = match search::parse_body(&self.body.text()) {
            Ok(body) => search::discover_address(
                &cfg.url,
                self.derived.saved.as_deref(),
                &self.committed,
                &body,
            ),
            Err(BodyError::NotObject) => Err(s.t("nosql-search-body-not-object")),
            Err(BodyError::NotJson(e)) => {
                Err(s.i18n.t_args("nosql-search-bad-body", &[("error", &e)]))
            }
        };
        self.open_url = Some(address.map_err(|e| {
            s.i18n.t_args(
                "nosql-kibana-failed",
                &[("error", &hs_core::fmt::sentence(&e))],
            )
        }));
    }

    fn load_cluster(&self, s: &Services) {
        let generation = self.session.cluster_loading();
        let session = self.session.clone();
        s.runtime
            .spawn(async move { session.load_cluster(generation).await });
    }

    /// Read the cluster again: its indices, aliases and data streams, and
    /// the mapping and lifecycle the views are showing.
    pub fn reload(&mut self, s: &Services) {
        self.session.forget_target();
        self.load_cluster(s);
        // The Kibana URL is read again too: one added in Settings since
        // the tab connected is used from here on.
        let conn_id = self.conn_id.clone();
        self.set_kibana(s, &conn_id);
    }

    /// The product's name with its version, once the cluster said.
    fn product(&self) -> String {
        self.derived
            .info
            .as_ref()
            .map(|i| format!("{} {}", i.product.name(), i.version))
            .unwrap_or_default()
    }

    pub fn subtitle(&self, name: &str) -> String {
        match &self.derived.info {
            Some(info) => format!("{} · {name}", info.product.name()),
            None => name.to_string(),
        }
    }

    /// The header band: the Elasticsearch mark, and the product's name,
    /// its version, the cluster's name and its health as facts.
    pub fn header(&self, name: &str) -> ToolHeader {
        let (product, version, cluster) = match &self.derived.info {
            Some(i) => (
                i.product.name().to_string(),
                i.version.clone(),
                i.cluster.clone(),
            ),
            None => Default::default(),
        };
        let health = self
            .derived
            .health
            .as_ref()
            .map(|h| search::capitalised(&h.status))
            .unwrap_or_default();
        hs_ui::icons::conn_icon("elasticsearch", "")
            .header(name)
            .fact(self.words.server.clone(), product)
            .fact(self.words.version.clone(), version)
            .fact(self.words.cluster.clone(), cluster)
            .fact(self.words.health.clone(), health)
    }

    pub fn commands(&self) -> Vec<CommandDescriptor> {
        self.words.commands.clone()
    }

    /// Run one of the tab's own commands; whether it was one.
    pub fn run_command(&mut self, id: &str, s: &Services, state: &mut SearchState) -> bool {
        match id {
            // Ctrl+Enter arrives as the shortcut's own action.
            "run" | "nosql.run" => self.run(s, state),
            "nosql.search.more" => self.load_more(s),
            "nosql.search.cancel" => self.cancel(s),
            "nosql.refresh" => self.reload(s),
            "nosql.kibana" => self.open_kibana(s),
            "nosql.search.quick" => self.quick_search(s, state),
            "nosql.search.show_hidden" => state.show_hidden = !state.show_hidden,
            "nosql.search.close_hit" => self.picked = None,
            "nosql.search.mapping.fields" => self.mapping_raw = false,
            "nosql.search.mapping.json" => self.mapping_raw = true,
            other => {
                if let Some(view) = VIEW_COMMANDS
                    .iter()
                    .find(|(c, _)| *c == other)
                    .map(|(_, v)| *v)
                {
                    state.view = view;
                } else if let Some(hits) = HIT_VIEW_COMMANDS
                    .iter()
                    .find(|(c, _)| *c == other)
                    .map(|(_, v)| *v)
                {
                    state.view = Sub::Search;
                    state.hits = hits;
                } else {
                    return false;
                }
            }
        }
        true
    }

    /// The quick bar's Search: write the body for its line and run it.
    fn quick_search(&mut self, s: &Services, state: &mut SearchState) {
        match search::quick_body(&state.quick, state.size) {
            Ok(body) => {
                self.set_body(&body, state);
                self.run(s, state);
            }
            Err(e) => {
                self.refusal = Some(s.i18n.t_args("nosql-search-bad-quick", &[("error", &e)]));
            }
        }
    }

    /// What the AI Assistant is told: the product, the target, the
    /// mapping's field names and the body on screen. Never a hit.
    pub fn assistant_context(&self, name: &str, state: &SearchState) -> String {
        search::assistant_context(
            name,
            &self.product(),
            &state.target,
            &self.derived.field_names,
            &state.body,
        )
    }

    /// Put a body in the editor: one the assistant wrote, or the quick
    /// bar's.
    pub fn set_body(&mut self, text: &str, state: &mut SearchState) {
        let text = hs_core::fmt::pretty_json(text).unwrap_or_else(|| text.to_string());
        self.body.set(&text);
        state.body = text;
    }

    /// The hits on screen as a printable table.
    pub fn printable(&self, name: &str) -> Option<Printable> {
        let answer = self.derived.answer.as_ref()?;
        if self.derived.hit_table.rows.is_empty() {
            return None;
        }
        let columns: Vec<String> = self
            .derived
            .hit_specs
            .iter()
            .map(|c| c.name.clone())
            .collect();
        Some(Printable {
            title: answer.index.clone(),
            subtitle: self.subtitle(name),
            html: hs_core::html::table(&columns, &self.derived.hit_table.rows),
        })
    }

    /// Send the body in the editor to the target's `_search`, as a job
    /// that can be cancelled.
    pub fn run(&mut self, s: &Services, state: &mut SearchState) {
        self.refusal = None;
        let target = state.target.trim().to_string();
        if target.is_empty() {
            self.refusal = Some(s.t("nosql-search-pick-target"));
            return;
        }
        self.committed.clone_from(&target);
        let body = match search::parse_body(&self.body.text()) {
            Ok(body) => body,
            Err(BodyError::NotObject) => {
                self.refusal = Some(s.t("nosql-search-body-not-object"));
                return;
            }
            Err(BodyError::NotJson(e)) => {
                self.refusal = Some(s.i18n.t_args("nosql-search-bad-body", &[("error", &e)]));
                return;
            }
        };
        self.picked = None;
        self.start(s, target, body, false);
    }

    fn start(&mut self, s: &Services, index: String, body: Value, next_page: bool) {
        if let Some(id) = self.job.take() {
            s.jobs.cancel(id);
        }
        let title = s.i18n.t_args("nosql-search-job", &[("index", &index)]);
        self.job = Some(search::spawn_search(
            &s.jobs,
            title,
            s.t("nosql-search-job-cancelled"),
            self.session.clone(),
            index,
            body,
            next_page,
        ));
    }

    /// Give the running search up: its request is dropped, and the hits
    /// already on screen stay.
    pub fn cancel(&mut self, s: &Services) {
        if let Some(id) = self.job.take() {
            s.jobs.cancel(id);
        }
        if self.session.read(|slots| slots.run == RunState::Running) {
            self.session.end_run();
        }
    }

    /// Read the next page and add it to the hits on screen.
    pub fn load_more(&mut self, s: &Services) {
        self.refusal = None;
        let (running, answer) = self
            .session
            .read(|slots| (slots.run == RunState::Running, slots.answer.clone()));
        let Some(answer) = answer else {
            return;
        };
        if answer.at_cap() {
            self.refusal = Some(more_cap(s));
            return;
        }
        if running || !answer.has_more() {
            return;
        }
        let last_sort = answer
            .last_hit()
            .map(|h| h.sort.clone())
            .unwrap_or_default();
        match search::next_body(&answer.body, answer.len(), &last_sort) {
            Ok(body) => self.start(s, answer.index.clone(), body, true),
            Err(NoNext::Window) => self.refusal = Some(s.t("nosql-search-more-window")),
            Err(NoNext::Held) => self.refusal = Some(more_cap(s)),
        }
    }

    /// Lay out what the views draw, when a read landed or one of the
    /// tab's own inputs changed since the last frame.
    fn refresh(&mut self, s: &Services, theme: &Theme, state: &SearchState) {
        let (version, cluster_version, answer_version, saved_version) =
            self.session.read(|slots| {
                (
                    slots.version,
                    slots.cluster_version,
                    slots.answer_version,
                    slots.saved_version,
                )
            });
        let dots = [theme.success, theme.warning, theme.error, theme.text_muted];
        let stamps = Stamps {
            version,
            cluster: cluster_version,
            answer: answer_version,
            saved: saved_version,
        };
        let Some(Changes {
            cluster: cluster_changed,
            target: target_changed,
            answer: answer_changed,
            saved: saved_changed,
        }) = changes(&self.derived, &stamps, state, &self.committed, dots)
        else {
            return;
        };
        // One look under the lock, for what changed; everything is laid
        // out after it.
        let (info, health, indices, aliases, streams, mapping, lifecycle, run, answer) =
            self.session.read(|slots| {
                let lists = cluster_changed || target_changed;
                (
                    slots.info.clone(),
                    slots.health.clone(),
                    if lists {
                        slots.indices.clone()
                    } else {
                        Load::Idle
                    },
                    if lists {
                        slots.aliases.clone()
                    } else {
                        Load::Idle
                    },
                    if lists {
                        slots.streams.clone()
                    } else {
                        Load::Idle
                    },
                    slots.mapping.clone(),
                    slots.lifecycle.clone(),
                    slots.run.clone(),
                    slots.answer.clone(),
                )
            });
        let (yes, no) = (s.t("yes"), s.t("no"));
        let d = &mut self.derived;
        d.built = true;
        d.version = version;
        d.cluster_version = cluster_version;
        d.answer_version = answer_version;
        d.saved_version = saved_version;
        d.dot_colours = dots;
        d.show_hidden = state.show_hidden;
        d.filter.clone_from(&state.filter);
        d.target.clone_from(&self.committed);
        d.info = info.ready().cloned();
        d.health = health.ready().cloned();

        if cluster_changed {
            d.indices = state_of(&indices);
            d.aliases = state_of(&aliases);
            d.streams = state_of(&streams);
            let all_indices = indices.ready().map(Vec::as_slice).unwrap_or_default();
            let all_aliases = aliases.ready().map(Vec::as_slice).unwrap_or_default();
            let all_streams = streams.ready().map(Vec::as_slice).unwrap_or_default();
            let dot = |health: &str| {
                TreeIcon::Image(hs_ui::icons::dot_image(health_colour(theme, health)))
            };
            d.browse_indices = search::shown_indices(all_indices, state.show_hidden, &state.filter)
                .into_iter()
                .map(|i| (i.name.clone(), dot(&i.health)))
                .collect();
            d.browse_aliases = search::shown_aliases(all_aliases, state.show_hidden, &state.filter);
            d.browse_streams = search::shown_streams(all_streams, state.show_hidden, &state.filter)
                .into_iter()
                .map(|st| (st.name.clone(), dot(&st.health)))
                .collect();
            // The Overview has a filter of its own; it shares Show Hidden.
            let overview = search::shown_indices(all_indices, state.show_hidden, "");
            let (open, closed) = (s.t("nosql-search-open"), s.t("nosql-search-closed"));
            d.overview_rows = overview
                .iter()
                .map(|i| search::index_row(i, (&open, &closed)))
                .collect();
            d.overview_health = overview.iter().map(|i| i.health.clone()).collect();
            d.overview_note = s.i18n.t_args(
                "nosql-search-overview-note",
                &[("n", &overview.len().to_string())],
            );
            let mut names: Vec<String> = all_indices
                .iter()
                .filter(|i| !i.hidden() && i.status == "open")
                .map(|i| i.name.clone())
                .chain(search::shown_aliases(all_aliases, false, ""))
                .chain(
                    all_streams
                        .iter()
                        .filter(|st| !st.name.starts_with('.'))
                        .map(|st| st.name.clone()),
                )
                .collect();
            names.sort();
            names.dedup();
            d.names = names;
        }

        // The aliases of the target; every alias while none is picked.
        if cluster_changed || target_changed {
            let all_aliases = aliases.ready().map(Vec::as_slice).unwrap_or_default();
            d.alias_rows = if self.committed.is_empty() {
                all_aliases
                    .iter()
                    .map(|a| search::alias_row(a, &yes, &no))
                    .collect()
            } else {
                search::aliases_of(all_aliases, &self.committed)
                    .into_iter()
                    .map(|a| search::alias_row(a, &yes, &no))
                    .collect()
            };
        }

        // The mapping, laid out when it is another one than last time.
        let mapping_is_targets = mapping.0 == self.committed;
        d.mapping = if mapping_is_targets {
            state_of(&mapping.1)
        } else {
            Load::Idle
        };
        let mapping_value = mapping.1.ready().filter(|_| mapping_is_targets).cloned();
        let same_mapping = match (&d.mapping_value, &mapping_value) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if !same_mapping {
            let fields = mapping_value
                .as_deref()
                .map(search::field_rows)
                .unwrap_or_default();
            let several = fields
                .first()
                .is_some_and(|first| fields.iter().any(|f| f.index != first.index));
            let mut specs = Vec::with_capacity(5);
            if several {
                specs.push(ColumnSpec::new(s.t("nosql-search-col-index"), 200.0));
            }
            specs.extend([
                ColumnSpec::new(s.t("nosql-search-col-field"), 260.0),
                ColumnSpec::new(s.t("nosql-search-col-type"), 140.0),
                ColumnSpec::new(s.t("nosql-search-col-analyzer"), 140.0),
                ColumnSpec::new(s.t("nosql-search-col-options"), 300.0),
            ]);
            d.field_specs = specs;
            d.field_names = fields.iter().map(|f| f.path.clone()).collect();
            d.field_names.sort();
            d.field_names.dedup();
            d.field_rows = fields
                .into_iter()
                .map(|f| {
                    let mut row = Vec::with_capacity(5);
                    if several {
                        row.push(f.index);
                    }
                    row.extend([f.path, f.ty, f.analyzer, f.options]);
                    row
                })
                .collect();
            d.mapping_value = mapping_value;
            self.fields = TableState::default();
        }

        let lifecycle_is_targets = lifecycle.0 == self.committed;
        d.lifecycle = if lifecycle_is_targets {
            state_of(&lifecycle.1)
        } else {
            Load::Idle
        };
        d.lifecycle_none = false;
        d.lifecycle_rows.clear();
        if lifecycle_is_targets && let Some(explained) = lifecycle.1.ready() {
            match explained {
                None => d.lifecycle_none = true,
                Some(v) => {
                    let product = d.info.as_ref().map(|i| i.product).unwrap_or_default();
                    d.lifecycle_rows = search::lifecycle_rows(product, v)
                        .iter()
                        .map(|r| search::lifecycle_row(r, &yes, &no))
                        .collect();
                }
            }
        }

        // The hits, laid out when the answer is another one - and for a
        // next page, only that page.
        d.run = run;
        let same_answer = match (&d.answer, &answer) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        if answer_changed && !same_answer {
            // A next page shares the pages held - the same first page -
            // and keeps the sort and the picked hit; anything else, the
            // same body run again included, starts the table over.
            let next_page = match (&d.answer, &answer) {
                (Some(old), Some(new)) => search::continues(old, new),
                _ => false,
            };
            if !next_page {
                self.hits = TableState::default();
                self.picked = None;
                d.hit_table = search::HitTable::default();
                d.hit_tree.clear();
                d.pages_done = 0;
            }
            match &answer {
                Some(a) => {
                    let mut held = d.hit_table.rows.len();
                    for page in &a.pages[d.pages_done.min(a.pages.len())..] {
                        if d.hit_table.push(page) {
                            // `_index` went in before other columns: a sort
                            // held by column number would point elsewhere.
                            self.hits = TableState::default();
                        }
                        search::push_hits_outline(&mut d.hit_tree, page, held);
                        held += page.len();
                    }
                    d.pages_done = a.pages.len();
                    d.hit_specs = d
                        .hit_table
                        .columns
                        .iter()
                        .enumerate()
                        .map(|(i, c)| {
                            let spec =
                                ColumnSpec::new(c.clone(), if i == 0 { 200.0 } else { 160.0 });
                            if c == "_score" { spec.numeric() } else { spec }
                        })
                        .collect();
                    if !next_page {
                        d.aggregations = search::outline_of(&a.aggregations);
                    }
                    let shown = search::grouped(a.len() as u64);
                    let total = search::grouped(a.total);
                    let ms = a.took_ms.to_string();
                    d.status = if a.total_is_lower_bound {
                        s.i18n.t_args(
                            "nosql-search-status-lower",
                            &[("shown", &shown), ("total", &total), ("ms", &ms)],
                        )
                    } else if a.total == 0 && !a.is_empty() {
                        s.i18n.t_args(
                            "nosql-search-status-untracked",
                            &[("shown", &shown), ("ms", &ms)],
                        )
                    } else {
                        s.i18n.t_args(
                            "nosql-search-status",
                            &[("shown", &shown), ("total", &total), ("ms", &ms)],
                        )
                    };
                    d.warnings.clear();
                    if a.failed_shards > 0 {
                        let (failed, shards) = (a.failed_shards.to_string(), a.shards.to_string());
                        d.warnings.push(match a.shard_failure.as_deref() {
                            Some(reason) if !reason.trim().is_empty() => s.i18n.t_args(
                                "nosql-search-partial",
                                &[("failed", &failed), ("shards", &shards), ("reason", reason)],
                            ),
                            _ => s.i18n.t_args(
                                "nosql-search-partial-bare",
                                &[("failed", &failed), ("shards", &shards)],
                            ),
                        });
                    }
                    if a.timed_out {
                        d.warnings.push(s.t("nosql-search-timed-out"));
                    }
                }
                None => {
                    d.hit_specs.clear();
                    d.hit_table = search::HitTable::default();
                    d.pages_done = 0;
                    d.hit_tree.clear();
                    d.aggregations.clear();
                    d.status.clear();
                    d.warnings.clear();
                }
            }
            d.answer = answer;
        }

        // Kibana's saved objects and Open in Kibana (docs/tools/elk.md §7).
        if !saved_changed {
            return;
        }
        let setup = self.session.kibana();
        let saved = self.session.read(|slots| slots.saved.clone());
        let d = &mut self.derived;
        d.saved = saved.ready().cloned();
        d.saved_state = match (&setup, &saved) {
            (KibanaSetup::NoUrl, _) => SavedState::NoUrl,
            (KibanaSetup::Unusable(e), _) => SavedState::Failed(e.clone()),
            (KibanaSetup::Ready(_), Load::Idle | Load::Loading) => SavedState::Loading,
            (KibanaSetup::Ready(_), Load::Failed(e)) => SavedState::Failed(e.clone()),
            (KibanaSetup::Ready(_), Load::Ready(found))
                if found.product == Dashboards::OpenSearch =>
            {
                SavedState::OpenSearch
            }
            (KibanaSetup::Ready(_), Load::Ready(found)) => SavedState::Rows {
                more_of: (found.total > found.objects.len() as u64)
                    .then_some((found.objects.len(), found.total)),
            },
        };
        d.saved_rows = match (&setup, &d.saved_state, &d.saved) {
            (KibanaSetup::Ready(cfg), SavedState::Rows { .. }, Some(found)) => {
                search::saved_rows(found, &cfg.url, &state.filter)
            }
            _ => Vec::new(),
        };
        d.saved_tips = d
            .saved_rows
            .iter()
            .map(|row| match &row.url {
                Ok(_) => s.i18n.t_args(
                    "nosql-kibana-row-tip",
                    &[("kind", &s.t(saved_kind_key(row.kind)))],
                ),
                Err(e) => hs_core::fmt::sentence(e),
            })
            .collect();
        let (can, key, args) = search::kibana_button(&setup, &saved, &self.committed);
        let args: Vec<(&str, &str)> = args.iter().map(|(k, v)| (*k, v.as_str())).collect();
        d.kibana_can = can;
        d.kibana_tip = s.i18n.t_args(key, &args);
    }

    /// The toolbar's own items: the browse column's toggle first, then
    /// the views.
    pub fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
        show_column: &mut bool,
    ) {
        hs_ui::toolbar::toggle(
            ui,
            theme,
            show_column,
            ph::SIDEBAR_SIMPLE,
            &s.t("nosql-search-column"),
        )
        .tip(s.t("nosql-search-column-tip"));
        ui.separator();
        for (view, icon, key) in [
            (Sub::Overview, ph::SQUARES_FOUR, "nosql-search-tab-overview"),
            (Sub::Search, ph::MAGNIFYING_GLASS, "nosql-search-tab-search"),
            (
                Sub::Mappings,
                ph::TREE_STRUCTURE,
                "nosql-search-tab-mappings",
            ),
            (Sub::Aliases, ph::LINK, "nosql-search-tab-aliases"),
            (
                Sub::Lifecycle,
                ph::CLOCK_COUNTER_CLOCKWISE,
                "nosql-search-tab-lifecycle",
            ),
        ] {
            if hs_ui::toolbar::tab(ui, theme, state.view == view, icon, &s.t(key)).clicked() {
                state.view = view;
            }
        }
        // Drawn disabled with its reason while it cannot act (§7).
        ui.separator();
        let tip = self.derived.kibana_tip.clone();
        if hs_ui::toolbar::btn_enabled(
            ui,
            theme,
            self.derived.kibana_can,
            ph::ARROW_SQUARE_OUT,
            &s.t("nosql-open-kibana"),
        )
        .tip(tip.clone())
        .tip_disabled(tip)
        .clicked()
        {
            self.open_kibana(s);
        }
    }

    /// The tab's body: the browse column, the picked hit beside the list,
    /// and the view in front.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
        show_column: bool,
    ) {
        self.refresh(s, theme, state);
        if show_column {
            egui::Panel::left(ui.id().with("nosql-search-column"))
                .resizable(true)
                .default_size(BROWSE_WIDTH)
                .size_range(BROWSE_MIN..=480.0)
                .show(ui, |ui| self.browse(ui, theme, s, state));
        }
        // The picked hit sits in a resizable column right of the hits
        // (ui.md: picking an item shows it beside the list).
        let preview = state.view == Sub::Search && self.picked.is_some();
        // Split borrows: the preview and the view are both the tab's.
        let this = std::cell::RefCell::new(self);
        let state = std::cell::RefCell::new(state);
        hit_split(
            ui,
            preview,
            |ui| this.borrow_mut().hit_pane(ui, theme, s),
            |ui| {
                let mut this = this.borrow_mut();
                let mut state = state.borrow_mut();
                let state: &mut SearchState = &mut state;
                match state.view {
                    Sub::Overview => this.overview(ui, theme, s, state),
                    Sub::Search => this.search_view(ui, theme, s, state),
                    Sub::Mappings => this.mappings(ui, theme, s, state),
                    Sub::Aliases => this.aliases_view(ui, theme, s, state),
                    Sub::Lifecycle => this.lifecycle_view(ui, theme, s, state),
                }
            },
        );
    }

    /// A read that is on its way, on a row of its own.
    fn loading(ui: &mut egui::Ui, text: &str) {
        form::centred_row(ui, |ui| {
            ui.spinner();
            ui.label(text);
        });
    }

    /// Pick `name` as what the views are about; from the Overview that is
    /// a move to Search.
    fn pick(&mut self, name: &str, state: &mut SearchState) {
        state.target = name.to_string();
        self.committed = name.to_string();
        if state.view == Sub::Overview {
            state.view = Sub::Search;
        }
    }

    /// The browse column: Refresh, the filter and Show Hidden, then the
    /// indices with their health, the aliases and the data streams.
    fn browse(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services, state: &mut SearchState) {
        ui.add_space(form::PANE_GAP);
        if form::button(
            ui,
            theme,
            ph::ARROWS_CLOCKWISE,
            &s.t("nosql-search-refresh"),
        )
        .tip(s.t("nosql-search-refresh-tip"))
        .clicked()
        {
            self.reload(s);
        }
        ui.add_space(form::PANE_GAP);
        ui.add(
            form::line_edit(&mut state.filter)
                .hint_text(s.t("nosql-search-filter-hint"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(form::ROW_GAP);
        ui.checkbox(&mut state.show_hidden, s.t("nosql-search-show-hidden"))
            .tip(s.t("nosql-search-show-hidden-tip"));
        ui.add_space(form::PANE_GAP);
        ui.separator();
        let mut picked: Option<String> = None;
        let mut open: Option<Result<String, String>> = None;
        let filtering = !state.filter.trim().is_empty();
        // An alias is a link to its indices: the same picture in every row,
        // the kind's Material picture where those are on (CR-0068).
        let material = s.settings.read().appearance.material_icons("nosql");
        let alias_icon = hs_ui::fileicons::item_icon(material, "link", ph::LINK);
        egui::ScrollArea::vertical()
            .id_salt("nosql-search-browse")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let d = &self.derived;
                // A heading set apart from its rows: air above it and
                // before its first row.
                let section = |ui: &mut egui::Ui, key: &str, n: usize| {
                    form::subsection(ui, theme, &s.i18n.t_args(key, &[("n", &n.to_string())]));
                };
                // What a section says in place of its rows; `true` when
                // the rows are to be drawn.
                let ready =
                    |ui: &mut egui::Ui, load: &Load<()>, empty: bool, none_key: &str| match load {
                        Load::Idle | Load::Loading => {
                            Self::loading(ui, &s.t("nosql-search-loading"));
                            false
                        }
                        Load::Failed(e) => {
                            form::note(ui, theme, ph::WARNING, e);
                            false
                        }
                        Load::Ready(()) if empty => {
                            let key = if filtering {
                                "nosql-search-no-match"
                            } else {
                                none_key
                            };
                            form::hint(ui, theme, &s.t(key));
                            false
                        }
                        Load::Ready(()) => true,
                    };

                section(ui, "nosql-search-indices", d.browse_indices.len());
                if ready(
                    ui,
                    &d.indices,
                    d.browse_indices.is_empty(),
                    "nosql-search-no-indices",
                ) {
                    culled_rows(ui, d.browse_indices.len(), |ui, i| {
                        let (name, icon) = &d.browse_indices[i];
                        let selected = state.target == *name;
                        if form::list_row_icon(ui, theme, selected, icon, name, None).clicked() {
                            picked = Some(name.clone());
                        }
                    });
                }

                section(ui, "nosql-search-aliases", d.browse_aliases.len());
                if ready(
                    ui,
                    &d.aliases,
                    d.browse_aliases.is_empty(),
                    "nosql-search-no-aliases",
                ) {
                    culled_rows(ui, d.browse_aliases.len(), |ui, i| {
                        let name = &d.browse_aliases[i];
                        let selected = state.target == *name;
                        if form::list_row_icon(ui, theme, selected, &alias_icon, name, None)
                            .clicked()
                        {
                            picked = Some(name.clone());
                        }
                    });
                }

                section(ui, "nosql-search-streams", d.browse_streams.len());
                if ready(
                    ui,
                    &d.streams,
                    d.browse_streams.is_empty(),
                    "nosql-search-no-streams",
                ) {
                    culled_rows(ui, d.browse_streams.len(), |ui, i| {
                        let (name, icon) = &d.browse_streams[i];
                        let selected = state.target == *name;
                        if form::list_row_icon(ui, theme, selected, icon, name, None).clicked() {
                            picked = Some(name.clone());
                        }
                    });
                }

                // Kibana's saved objects, each opened in the Browser
                // (docs/tools/elk.md §7). A Kibana that refuses says so
                // here; the sections above are not touched by it.
                // The count once there is one to give.
                if matches!(d.saved_state, SavedState::Rows { .. }) {
                    section(ui, "nosql-kibana-saved", d.saved_rows.len());
                } else {
                    form::subsection(ui, theme, &s.t("nosql-kibana-saved-title"));
                }
                match &d.saved_state {
                    SavedState::NoUrl => form::hint(ui, theme, &s.t("nosql-kibana-section-no-url")),
                    SavedState::Failed(e) => form::note(ui, theme, ph::WARNING, e),
                    SavedState::Loading => Self::loading(ui, &s.t("nosql-kibana-reading")),
                    SavedState::OpenSearch => form::hint(ui, theme, &s.t("nosql-kibana-osd")),
                    SavedState::Rows { more_of } => {
                        if d.saved_rows.is_empty() {
                            let key = if filtering {
                                "nosql-search-no-match"
                            } else {
                                "nosql-kibana-none"
                            };
                            form::hint(ui, theme, &s.t(key));
                        }
                        culled_rows(ui, d.saved_rows.len(), |ui, i| {
                            let row = &d.saved_rows[i];
                            let icon = saved_icon(material, row.kind);
                            let r = form::list_row_icon(ui, theme, false, &icon, &row.title, None);
                            if let Some(tip) = d.saved_tips.get(i)
                                && r.tip(tip.as_str()).clicked()
                            {
                                open = Some(row.url.clone());
                            }
                        });
                        if let Some((shown, total)) = more_of {
                            ui.add_space(form::ROW_GAP);
                            form::hint(
                                ui,
                                theme,
                                &s.i18n.t_args(
                                    "nosql-kibana-more",
                                    &[
                                        ("shown", &search::grouped(*shown as u64)),
                                        ("total", &search::grouped(*total)),
                                    ],
                                ),
                            );
                        }
                    }
                }
            });
        if let Some(name) = picked {
            self.pick(&name, state);
        }
        if open.is_some() {
            self.open_url = open;
        }
    }

    /// The Overview: every index with its health, status and figures.
    fn overview(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        match &self.derived.indices {
            Load::Idle | Load::Loading => {
                Self::loading(ui, &s.t("nosql-search-loading"));
                return;
            }
            Load::Failed(e) => {
                form::note(ui, theme, ph::WARNING, e);
                ui.add_space(form::ROW_GAP);
                if form::button(ui, theme, ph::ARROW_CLOCKWISE, &s.t("nosql-retry")).clicked() {
                    self.reload(s);
                }
                return;
            }
            Load::Ready(()) => {}
        }
        let specs = [
            ColumnSpec::new(s.t("nosql-search-col-health"), 90.0),
            ColumnSpec::new(s.t("nosql-search-col-status"), 80.0),
            ColumnSpec::new(s.t("nosql-search-col-name"), 280.0),
            ColumnSpec::new(s.t("nosql-search-col-docs"), 110.0).numeric(),
            ColumnSpec::new(s.t("nosql-search-col-deleted"), 90.0).numeric(),
            ColumnSpec::new(s.t("nosql-search-col-size"), 130.0).numeric(),
            ColumnSpec::new(s.t("nosql-search-col-primaries"), 90.0).numeric(),
            ColumnSpec::new(s.t("nosql-search-col-replicas"), 90.0).numeric(),
        ];
        // The line under the table keeps its place: the table takes what
        // is left above it.
        let note_height = ui.text_style_height(&egui::TextStyle::Body) + form::ROW_GAP;
        let table_height = (ui.available_height() - note_height).max(table_min_height());
        let mut clicked: Option<usize> = None;
        ui.allocate_ui(egui::vec2(ui.available_width(), table_height), |ui| {
            let d = &self.derived;
            let table = DataTable {
                theme,
                columns: &specs,
                rows: &d.overview_rows,
                row_height: hs_ui::table::row_height(),
                show_filter: true,
                copy_row_label: &s.t("nosql-copy-row"),
                built_in_menu: true,
                row_icons: None,
                empty_hint: Some(&s.t("nosql-search-no-indices")),
            };
            let resp = table.show_coloured(ui, &mut self.overview, &|row, column| {
                (column == 0)
                    .then(|| d.overview_health.get(row))
                    .flatten()
                    .map(|h| health_colour(theme, h))
            });
            if let Some(text) = resp.copied {
                ui.ctx().copy_text(text);
            }
            clicked = resp.clicked.or(resp.double_clicked);
        });
        ui.add_space(form::ROW_GAP);
        form::hint(ui, theme, &self.derived.overview_note);
        if let Some(name) = clicked
            .and_then(|i| self.derived.overview_rows.get(i))
            .and_then(|row| row.get(2))
            .cloned()
        {
            self.pick(&name, state);
        }
    }

    /// The row that says what the view is about: an index, an alias, a
    /// data stream or a pattern - typed, or chosen from what the cluster
    /// has.
    fn target_row(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        form::centred_row(ui, |ui| {
            ui.label(s.t("nosql-search-target"));
            let r = form::pick_field(
                ui,
                theme,
                &mut state.target,
                &self.derived.names,
                &s.t("nosql-search-target-hint"),
            );
            // Typing is not a pick yet: the views read for the text once
            // the field is left, or a name is chosen from its list.
            if r.lost_focus() || (r.changed() && !r.has_focus()) {
                self.committed = state.target.trim().to_string();
            }
        });
        ui.add_space(form::ROW_GAP);
    }

    /// The Search view: the quick bar, the body, Run, and the hits.
    fn search_view(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        self.target_row(ui, theme, s, state);
        let running = self.derived.run == RunState::Running;
        let words = QuickWords {
            label: s.t("nosql-search-quick"),
            hint: s.t("nosql-search-quick-hint"),
            size: s.t("nosql-search-size"),
            run: s.t("nosql-search-quick-run"),
            run_tip: s.t("nosql-search-quick-run-tip"),
        };
        let quick_run = quick_bar(ui, theme, &words, &mut state.quick, &mut state.size).run;
        ui.add_space(form::PANE_GAP);
        form::well(ui, theme, Some(BODY_HEIGHT), |ui| {
            if self.body.show(ui, theme) {
                state.body = self.body.text();
            }
        });
        ui.add_space(form::PANE_GAP);
        let has_more = self.derived.answer.as_ref().is_some_and(|a| a.has_more());
        let at_cap = self.derived.answer.as_ref().is_some_and(|a| a.at_cap());
        let (mut run, mut cancel, mut more) = (false, false, false);
        whole_row(ui, |ui| {
            ui.spacing_mut().item_spacing.x = form::BUTTON_GAP;
            let key = s
                .shortcuts
                .read()
                .get("run")
                .map(|c| c.display())
                .unwrap_or_default();
            if form::primary_button(
                ui,
                theme,
                &format!("{} {}", ph::PLAY, s.t("nosql-search-run")),
            )
            .tip(if key.is_empty() {
                s.t("nosql-search-run-tip-no-key")
            } else {
                s.i18n.t_args("nosql-search-run-tip", &[("key", &key)])
            })
            .clicked()
            {
                run = true;
            }
            // Added to the row itself, so each can move to the next row
            // (BUG-0126); a button in a `Ui` of its own never does.
            if ui
                .add_enabled(running, |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::STOP, &s.t("nosql-search-cancel"))
                })
                .tip_disabled(s.t("nosql-search-cancel-none"))
                .clicked()
            {
                cancel = true;
            }
            if ui
                .add_enabled(has_more && !running, |ui: &mut egui::Ui| {
                    form::button(ui, theme, ph::ARROW_LINE_DOWN, &s.t("nosql-search-more"))
                })
                .tip(s.t("nosql-search-more-tip"))
                .tip_disabled(if at_cap {
                    more_cap(s)
                } else {
                    s.t("nosql-search-more-none")
                })
                .clicked()
            {
                more = true;
            }
        });
        if quick_run {
            self.quick_search(s, state);
        }
        if run {
            self.run(s, state);
        }
        if cancel {
            self.cancel(s);
        }
        if more {
            self.load_more(s);
        }
        if let Some(why) = &self.refusal {
            ui.add_space(form::PANE_GAP);
            form::note(ui, theme, ph::WARNING, why);
        }
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        self.hits_view(ui, theme, s, state);
    }

    /// The hits: the view switch with the status line, then the table,
    /// the tree, the JSON or the aggregations.
    fn hits_view(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        let running = self.derived.run == RunState::Running;
        hs_ui::toolbar::sub_strip(ui, |ui| {
            for (view, icon, key) in [
                (HitView::Table, ph::TABLE, "nosql-view-table"),
                (HitView::Tree, ph::TREE_STRUCTURE, "nosql-view-tree"),
                (HitView::Json, ph::BRACKETS_CURLY, "nosql-view-json"),
                (
                    HitView::Aggregations,
                    ph::CHART_BAR,
                    "nosql-search-view-aggregations",
                ),
            ] {
                if hs_ui::toolbar::tab(ui, theme, state.hits == view, icon, &s.t(key)).clicked() {
                    state.hits = view;
                }
            }
            if running {
                ui.spinner();
                ui.label(egui::RichText::new(s.t("nosql-search-running")).color(theme.text_muted));
            } else if !self.derived.status.is_empty() {
                ui.label(egui::RichText::new(&self.derived.status).color(theme.text_muted));
            }
        });
        ui.add_space(form::PANE_GAP);
        if let RunState::Failed(e) = &self.derived.run {
            form::note(ui, theme, ph::WARNING, e);
            ui.add_space(form::PANE_GAP);
        }
        for warning in &self.derived.warnings {
            form::note(ui, theme, ph::WARNING, warning);
            ui.add_space(form::PANE_GAP);
        }
        let Some(answer) = self.derived.answer.clone() else {
            if !running && !matches!(self.derived.run, RunState::Failed(_)) {
                form::hint(ui, theme, &s.t("nosql-search-not-run"));
            }
            return;
        };
        let mut pick: Option<usize> = None;
        match state.hits {
            HitView::Table => {
                let d = &self.derived;
                let table = DataTable {
                    theme,
                    columns: &d.hit_specs,
                    rows: &d.hit_table.rows,
                    row_height: hs_ui::table::row_height(),
                    show_filter: false,
                    copy_row_label: &s.t("nosql-copy-row"),
                    built_in_menu: true,
                    row_icons: None,
                    empty_hint: Some(&s.t("nosql-search-no-hits")),
                };
                let resp = table.show(ui, &mut self.hits);
                if let Some(text) = resp.copied {
                    ui.ctx().copy_text(text);
                }
                pick = resp.clicked.or(resp.double_clicked);
            }
            HitView::Tree => {
                if self.derived.hit_tree.is_empty() {
                    form::hint(ui, theme, &s.t("nosql-search-no-hits"));
                } else {
                    // A hit's line wears a document's picture, as its
                    // preview's header does (CR-0068).
                    let material = s.settings.read().appearance.material_icons("nosql");
                    let icon = hs_ui::fileicons::item_icon(material, "document", ph::FILE_TEXT);
                    pick = outline(
                        ui,
                        theme,
                        "nosql-search-tree",
                        &self.derived.hit_tree,
                        self.picked,
                        Some(&icon),
                    );
                }
            }
            HitView::Json => {
                if answer.is_empty() {
                    form::hint(ui, theme, &s.t("nosql-search-no-hits"));
                } else {
                    self.lay_out_hits_json(&answer);
                    form::well(ui, theme, None, |ui| {
                        self.hits_json.show(ui, theme);
                    });
                }
            }
            HitView::Aggregations => {
                if self.derived.aggregations.is_empty() {
                    form::hint(ui, theme, &s.t("nosql-search-no-aggregations"));
                } else {
                    outline(
                        ui,
                        theme,
                        "nosql-search-aggregations",
                        &self.derived.aggregations,
                        None,
                        None,
                    );
                }
            }
        }
        if let Some(i) = pick
            && let Some(hit) = answer.hit(i)
        {
            self.picked = Some(i);
            self.hit.set(&flatten::pretty(&search::hit_json(hit)));
        }
    }

    /// The JSON view's text: built when the view is shown, not with every
    /// answer, and for a next page only that page's hits are added to it.
    fn lay_out_hits_json(&mut self, answer: &Answer) {
        let Some(first) = answer.pages.first() else {
            return;
        };
        let done = match &self.hits_json_of {
            Some((of, n)) if Arc::ptr_eq(of, first) => *n,
            _ => {
                self.hits_json_text.clear();
                0
            }
        };
        if done == answer.pages.len() && self.hits_json_of.is_some() {
            return;
        }
        for hit in answer.pages[done..].iter().flat_map(|p| p.iter()) {
            if !self.hits_json_text.is_empty() {
                self.hits_json_text.push_str(",\n");
            }
            for (n, line) in flatten::pretty(&search::hit_json(hit)).lines().enumerate() {
                if n > 0 {
                    self.hits_json_text.push('\n');
                }
                self.hits_json_text.push_str("  ");
                self.hits_json_text.push_str(line);
            }
        }
        self.hits_json
            .set(&format!("[\n{}\n]", self.hits_json_text));
        self.hits_json_of = Some((first.clone(), answer.pages.len()));
    }

    /// The picked hit's JSON, in the column right of the hits: the
    /// heading, a rule, the document's id with its picture, a rule, then
    /// the JSON.
    fn hit_pane(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let Some((id, index)) = self.picked.and_then(|i| {
            self.derived
                .answer
                .as_ref()
                .and_then(|a| a.hit(i))
                .map(|h| (h.id.clone(), h.index.clone()))
        }) else {
            self.picked = None;
            return;
        };
        let mut close = false;
        ui.add_space(form::PANE_GAP);
        form::centred_row(ui, |ui| {
            ui.label(egui::RichText::new(s.t("nosql-search-hit")).strong());
            if form::button(ui, theme, ph::X, &s.t("close")).clicked() {
                close = true;
            }
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        let material = s.settings.read().appearance.material_icons("nosql");
        form::centred_row(ui, |ui| {
            let icon = hs_ui::fileicons::item_icon(material, "document", ph::FILE_TEXT);
            hs_ui::fileicons::show_icon(ui, &icon, form::MARK_SIZE, theme.accent);
            // The id gives way to the index's name, which stays whole.
            let index_width = ui
                .painter()
                .layout_no_wrap(
                    index.clone(),
                    egui::TextStyle::Body.resolve(ui.style()),
                    theme.text_muted,
                )
                .size()
                .x;
            let id_width =
                (ui.available_width() - index_width - ui.spacing().item_spacing.x).max(0.0);
            ui.allocate_ui(egui::vec2(id_width, ui.available_height()), |ui| {
                ui.add(egui::Label::new(egui::RichText::new(&id).strong()).truncate());
            });
            ui.label(egui::RichText::new(&index).color(theme.text_muted));
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        form::well(ui, theme, None, |ui| {
            self.hit.show(ui, theme);
        });
        if close {
            self.picked = None;
        }
    }

    /// What a view of the target says before there is anything to draw;
    /// `true` when the rows are to be drawn.
    fn target_ready(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        load: &Load<()>,
        loading_key: &str,
    ) -> bool {
        if self.committed.is_empty() {
            form::note(ui, theme, ph::INFO, &s.t("nosql-search-pick-target"));
            return false;
        }
        match load {
            Load::Idle | Load::Loading => {
                Self::loading(ui, &s.t(loading_key));
                false
            }
            Load::Failed(e) => {
                form::note(ui, theme, ph::WARNING, e);
                ui.add_space(form::ROW_GAP);
                if form::button(ui, theme, ph::ARROW_CLOCKWISE, &s.t("nosql-retry")).clicked() {
                    self.reload(s);
                }
                false
            }
            Load::Ready(()) => true,
        }
    }

    /// The Mappings view: the fields as a table with a filter, or the
    /// mapping's own JSON.
    fn mappings(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        self.target_row(ui, theme, s, state);
        if !self.committed.is_empty() && self.session.want_mapping(&self.committed) {
            let (session, target) = (self.session.clone(), self.committed.clone());
            s.runtime
                .spawn(async move { session.load_mapping(target).await });
        }
        hs_ui::toolbar::sub_strip(ui, |ui| {
            if hs_ui::toolbar::tab(
                ui,
                theme,
                !self.mapping_raw,
                ph::LIST_BULLETS,
                &s.t("nosql-search-mapping-fields"),
            )
            .clicked()
            {
                self.mapping_raw = false;
            }
            if hs_ui::toolbar::tab(
                ui,
                theme,
                self.mapping_raw,
                ph::BRACKETS_CURLY,
                &s.t("nosql-view-json"),
            )
            .clicked()
            {
                self.mapping_raw = true;
            }
        });
        ui.add_space(form::PANE_GAP);
        let load = self.derived.mapping.clone();
        if !self.target_ready(ui, theme, s, &load, "nosql-search-reading-mapping") {
            return;
        }
        if self.mapping_raw {
            let Some(mapping) = self.derived.mapping_value.clone() else {
                return;
            };
            let stale = self
                .mapping_json_of
                .as_ref()
                .is_none_or(|of| !Arc::ptr_eq(of, &mapping));
            if stale {
                self.mapping_json.set(&flatten::pretty(&mapping));
                self.mapping_json_of = Some(mapping);
            }
            form::well(ui, theme, None, |ui| {
                self.mapping_json.show(ui, theme);
            });
            return;
        }
        let d = &self.derived;
        let table = DataTable {
            theme,
            columns: &d.field_specs,
            rows: &d.field_rows,
            row_height: hs_ui::table::row_height(),
            show_filter: true,
            copy_row_label: &s.t("nosql-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&s.t("nosql-search-no-fields")),
        };
        if let Some(text) = table.show(ui, &mut self.fields).copied {
            ui.ctx().copy_text(text);
        }
    }

    /// The Aliases view: the aliases of the target, each with its filter,
    /// its routing and whether it is the write index.
    fn aliases_view(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        self.target_row(ui, theme, s, state);
        match &self.derived.aliases {
            Load::Idle | Load::Loading => {
                Self::loading(ui, &s.t("nosql-search-loading"));
                return;
            }
            Load::Failed(e) => {
                form::note(ui, theme, ph::WARNING, e);
                ui.add_space(form::ROW_GAP);
                if form::button(ui, theme, ph::ARROW_CLOCKWISE, &s.t("nosql-retry")).clicked() {
                    self.reload(s);
                }
                return;
            }
            Load::Ready(()) => {}
        }
        let specs = [
            ColumnSpec::new(s.t("nosql-search-col-alias"), 220.0),
            ColumnSpec::new(s.t("nosql-search-col-index"), 240.0),
            ColumnSpec::new(s.t("nosql-search-col-filter"), 80.0),
            ColumnSpec::new(s.t("nosql-search-col-routing-index"), 140.0),
            ColumnSpec::new(s.t("nosql-search-col-routing-search"), 140.0),
            ColumnSpec::new(s.t("nosql-search-col-write"), 110.0),
        ];
        let empty = if self.committed.is_empty() {
            s.t("nosql-search-no-aliases")
        } else {
            s.i18n
                .t_args("nosql-search-no-aliases-of", &[("target", &self.committed)])
        };
        let table = DataTable {
            theme,
            columns: &specs,
            rows: &self.derived.alias_rows,
            row_height: hs_ui::table::row_height(),
            show_filter: false,
            copy_row_label: &s.t("nosql-copy-row"),
            built_in_menu: true,
            row_icons: None,
            empty_hint: Some(&empty),
        };
        if let Some(text) = table.show(ui, &mut self.aliases).copied {
            ui.ctx().copy_text(text);
        }
    }

    /// The Lifecycle view: what manages each index of the target, the
    /// phase, action and step it is in, its age and a failed step's
    /// reason. It reads; a policy is changed elsewhere.
    fn lifecycle_view(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        state: &mut SearchState,
    ) {
        self.target_row(ui, theme, s, state);
        if !self.committed.is_empty() && self.session.want_lifecycle(&self.committed) {
            let (session, target) = (self.session.clone(), self.committed.clone());
            s.runtime
                .spawn(async move { session.load_lifecycle(target).await });
        }
        let load = self.derived.lifecycle.clone();
        if !self.target_ready(ui, theme, s, &load, "nosql-search-reading-lifecycle") {
            return;
        }
        if self.derived.lifecycle_none {
            form::note(
                ui,
                theme,
                ph::INFO,
                &s.i18n
                    .t_args("nosql-search-no-lifecycle", &[("target", &self.committed)]),
            );
            return;
        }
        let specs = [
            // Floors that add up to 1,040 px, inside a usual work pane
            // (ui.md: a table fits its pane); spare width is shared out.
            ColumnSpec::new(s.t("nosql-search-col-index"), 200.0),
            ColumnSpec::new(s.t("nosql-search-col-managed"), 90.0),
            ColumnSpec::new(s.t("nosql-search-col-policy"), 140.0),
            ColumnSpec::new(s.t("nosql-search-col-phase"), 90.0),
            ColumnSpec::new(s.t("nosql-search-col-action"), 120.0),
            ColumnSpec::new(s.t("nosql-search-col-step"), 140.0),
            ColumnSpec::new(s.t("nosql-search-col-age"), 80.0),
            ColumnSpec::new(s.t("nosql-search-col-error"), 180.0),
        ];
        let note_height = ui.text_style_height(&egui::TextStyle::Body) + form::ROW_GAP;
        let table_height = (ui.available_height() - note_height).max(table_min_height());
        ui.allocate_ui(egui::vec2(ui.available_width(), table_height), |ui| {
            let table = DataTable {
                theme,
                columns: &specs,
                rows: &self.derived.lifecycle_rows,
                row_height: hs_ui::table::row_height(),
                show_filter: false,
                copy_row_label: &s.t("nosql-copy-row"),
                built_in_menu: true,
                row_icons: None,
                empty_hint: Some(&s.t("nosql-search-no-lifecycle-rows")),
            };
            if let Some(text) = table.show(ui, &mut self.lifecycle).copied {
                ui.ctx().copy_text(text);
            }
        });
        ui.add_space(form::ROW_GAP);
        form::hint(ui, theme, &s.t("nosql-search-lifecycle-note"));
    }
}

/// An indented tree drawn a screenful at a time: the key muted, the value
/// in the code font. A line that stands for a hit is a button; the hit
/// clicked is returned.
fn outline(
    ui: &mut egui::Ui,
    theme: &Theme,
    salt: &str,
    rows: &[OutlineRow],
    picked: Option<usize>,
    hit_icon: Option<&TreeIcon>,
) -> Option<usize> {
    let row_height = hs_ui::table::row_height();
    let mut clicked = None;
    egui::ScrollArea::both()
        .id_salt(salt)
        .auto_shrink([false, false])
        .show_rows(ui, row_height, rows.len(), |ui, range| {
            for row in &rows[range] {
                let saved = ui.spacing().interact_size.y;
                ui.spacing_mut().interact_size.y = row_height;
                ui.horizontal(|ui| {
                    ui.set_min_height(row_height);
                    ui.add_space(hs_ui::tree::INDENT * row.depth as f32);
                    match row.hit {
                        Some(i) => {
                            if let Some(icon) = hit_icon {
                                hs_ui::fileicons::show_icon(
                                    ui,
                                    icon,
                                    form::MARK_SIZE,
                                    theme.accent,
                                );
                            }
                            let button = egui::Button::selectable(picked == Some(i), &row.key);
                            if form::add_selectable(ui, button).clicked() {
                                clicked = Some(i);
                            }
                            ui.label(egui::RichText::new(&row.value).color(theme.text_muted));
                        }
                        None => {
                            ui.label(egui::RichText::new(&row.key).color(theme.text_muted));
                            ui.label(egui::RichText::new(&row.value).monospace());
                        }
                    }
                });
                ui.spacing_mut().interact_size.y = saved;
            }
        });
    clicked
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_health_wears_the_themes_own_colour() {
        let theme = Theme::dark();
        assert_eq!(health_colour(&theme, "green"), theme.success);
        assert_eq!(health_colour(&theme, "YELLOW"), theme.warning);
        assert_eq!(health_colour(&theme, "red"), theme.error);
        // A closed index has none, and neither has a read on its way.
        assert_eq!(health_colour(&theme, ""), theme.text_muted);
        assert_eq!(health_colour(&theme, "unknown"), theme.text_muted);
    }

    #[test]
    fn a_reads_state_is_kept_without_what_it_read() {
        assert_eq!(state_of(&Load::<u8>::Idle), Load::Idle);
        assert_eq!(state_of(&Load::<u8>::Loading), Load::Loading);
        assert_eq!(state_of(&Load::Ready(7u8)), Load::Ready(()));
        assert_eq!(
            state_of(&Load::<u8>::Failed("No.".into())),
            Load::Failed("No.".into())
        );
    }

    /// Each part is laid out again when its own input changed, and only
    /// then; a switch between dark and light repaints the health dots
    /// (review of 2026-12-04: they kept the old theme's colours).
    #[test]
    fn each_part_is_laid_out_again_when_its_own_input_changed() {
        let state = SearchState::default();
        let dark = Theme::dark();
        let light = Theme::light();
        let dots = |t: &Theme| [t.success, t.warning, t.error, t.text_muted];
        let stamps = |version, cluster, answer, saved| Stamps {
            version,
            cluster,
            answer,
            saved,
        };
        let laid_out = Derived {
            built: true,
            version: 4,
            cluster_version: 2,
            answer_version: 1,
            saved_version: 1,
            dot_colours: dots(&dark),
            ..Default::default()
        };
        // Nothing changed: nothing to do.
        assert_eq!(
            changes(&laid_out, &stamps(4, 2, 1, 1), &state, "", dots(&dark)),
            None
        );
        // A search answered: the hits alone.
        assert_eq!(
            changes(&laid_out, &stamps(5, 2, 2, 1), &state, "", dots(&dark)),
            Some(Changes {
                cluster: false,
                target: false,
                answer: true,
                saved: false
            })
        );
        // The cluster's lists were read again: not the hits.
        let c = changes(&laid_out, &stamps(5, 3, 1, 1), &state, "", dots(&dark)).unwrap();
        assert!(c.cluster && !c.answer && !c.saved);
        // The theme changed, and nothing was read: the dots are painted
        // again.
        let c = changes(&laid_out, &stamps(4, 2, 1, 1), &state, "", dots(&light)).unwrap();
        assert!(c.cluster && !c.answer);
        // Another target: its aliases and the Kibana button.
        let c = changes(
            &laid_out,
            &stamps(4, 2, 1, 1),
            &state,
            "hs-logs",
            dots(&dark),
        )
        .unwrap();
        assert!(c.target && c.saved && !c.cluster);
    }

    /// The quick bar in a narrow column - the preview open beside the
    /// hits - keeps its Search button whole: as wide as its label, one
    /// field high; what does not fit goes to the next row (review on
    /// screen, 2026-12-04: the label was stacked a letter a line).
    #[test]
    fn the_quick_bar_keeps_its_button_whole_in_a_narrow_column() {
        let theme = Theme::dark();
        let words = QuickWords {
            label: "Quick".into(),
            hint: "status:paid".into(),
            size: "Size".into(),
            run: "Search".into(),
            run_tip: String::new(),
        };
        for width in [420.0, 300.0, 900.0] {
            let ctx = egui::Context::default();
            hs_ui::icons::install_fonts(&ctx);
            let mut quick = "status:paid".to_string();
            let mut size = 50u32;
            let mut seen = (egui::Rect::NOTHING, 0.0, 0.0, egui::Rect::NOTHING);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 600.0),
                )),
                ..Default::default()
            };
            // Twice: the fonts are ready on the second pass.
            for _ in 0..2 {
                let _ = ctx.run_ui(input.clone(), |ui| {
                    let bar = quick_bar(ui, &theme, &words, &mut quick, &mut size);
                    seen = (
                        bar.button,
                        form::button_width(ui, ph::LIGHTNING, "Search"),
                        form::field_height(ui),
                        ui.min_rect(),
                    );
                });
            }
            let (button, whole, height, used) = seen;
            assert!(
                button.width() >= whole - 0.5,
                "{width}: the button is {} wide, its label needs {whole}",
                button.width()
            );
            assert!(
                button.height() <= height + 0.5,
                "{width}: the button is {} high, a field {height}",
                button.height()
            );
            assert!(
                used.right() <= width + 0.5,
                "{width}: the row ran to {}",
                used.right()
            );
        }
    }

    /// The search view beside the hit's preview stays in its column: the
    /// target row, the quick bar with a long query, the body, the hits'
    /// view switch and a seven-column table all end before the preview
    /// begins (on screen, 2026-12-04: the quick bar's row ran under the
    /// preview, and everything after it with it).
    #[test]
    fn the_search_view_stays_inside_its_column_beside_the_preview() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        hs_ui::icons::install_fonts(&ctx);
        let words = QuickWords {
            label: "Quick".into(),
            hint: "status:paid".into(),
            size: "Size".into(),
            run: "Search".into(),
            run_tip: String::new(),
        };
        let mut quick =
            "status:paid AND customer:Linus AND total:>50 AND items.sku:HS-1003".to_string();
        let mut size = 50u32;
        let mut target = "hs-orders".to_string();
        let mut buf = hs_editor::buffer::Buffer::from_text(&search::default_body());
        let mut cursors = hs_editor::cursor::Cursors::default();
        let mut view = EditorView::new(
            egui::Id::new("split-body"),
            languages::by_extension("json"),
            true,
            13.0,
        );
        let cols: Vec<ColumnSpec> = (0..7)
            .map(|i| ColumnSpec::new(format!("column {i}"), if i == 0 { 200.0 } else { 160.0 }))
            .collect();
        let rows: Vec<Vec<String>> = (0..5)
            .map(|r| (0..7).map(|c| format!("row {r} cell {c}")).collect())
            .collect();
        let mut table_state = TableState::default();
        for width in [1100.0, 900.0, 1736.0] {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(width, 900.0),
                )),
                ..Default::default()
            };
            let mut rights: Vec<(&str, f32)> = Vec::new();
            let mut preview = None;
            // Twice: the fonts are ready on the second pass.
            for _ in 0..2 {
                rights.clear();
                let _ = ctx.run_ui(input.clone(), |ui| {
                    preview = hit_split(
                        ui,
                        true,
                        |ui| {
                            ui.label("Document");
                        },
                        |ui| {
                            let r = form::centred_row(ui, |ui| {
                                ui.label("Index or Pattern");
                                form::pick_field(ui, &theme, &mut target, &[], "hint")
                            });
                            rights.push(("target", r.response.rect.right()));
                            let bar = quick_bar(ui, &theme, &words, &mut quick, &mut size);
                            rights.push(("search button", bar.button.right()));
                            let ed = EditorTheme::for_theme(&theme);
                            form::well(ui, &theme, Some(BODY_HEIGHT), |ui| {
                                view.show(ui, &mut buf, &mut cursors, &ed);
                            });
                            rights.push(("body", ui.min_rect().right()));
                            hs_ui::toolbar::sub_strip(ui, |ui| {
                                for k in ["Table", "Tree", "JSON", "Aggregations"] {
                                    hs_ui::toolbar::tab(ui, &theme, false, ph::TABLE, k);
                                }
                                ui.label("33 of 33 hits · 3 ms");
                            });
                            let table = DataTable {
                                theme: &theme,
                                columns: &cols,
                                rows: &rows,
                                row_height: hs_ui::table::row_height(),
                                show_filter: false,
                                copy_row_label: "Copy",
                                built_in_menu: true,
                                row_icons: None,
                                empty_hint: None,
                            };
                            table.show(ui, &mut table_state);
                            rights.push(("everything", ui.min_rect().right()));
                        },
                    );
                });
            }
            let edge = preview.expect("the preview is open").left();
            for (what, right) in &rights {
                assert!(
                    *right <= edge + 0.5,
                    "{width}: {what} ends at {right}, the preview begins at {edge}"
                );
            }
            // The view keeps at least what its quick bar needs.
            assert!(edge >= VIEW_MIN_WIDTH - 0.5, "{width}: {edge}");
        }
    }
}
