//! The canvas (docs/tools/etl.md §4.3.3): a pipeline's or a workflow's
//! graph drawn where its designer put it. `hs-diagram` has no egui painter
//! (§8.2), so the painting, the hit-testing, pan, zoom and the keyboard are
//! here. The file is read, converted and laid out in a Job, once per change
//! of its bytes; a frame only paints the cached `Drawing` (§7).

use std::path::Path;
use std::sync::Arc;

use egui::{Align2, Color32, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2, pos2, vec2};
use hs_core::Services;
use hs_core::jobs::JobHandle;
use hs_core::loglevel::Level;
use hs_diagram::Point;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use super::Words;
use super::picture::{self, Picture};
use crate::graph::{self, Drawing, Edge, FlowGraph, LABEL_FONT, NOTE_PAD, Style};
use crate::hopfile::Kind;
use crate::search::{self, Problem};

/// How far the wheel and the pinch can take the zoom.
const ZOOM: std::ops::RangeInclusive<f32> = 0.05..=4.0;
/// Fit never enlarges: a three-node pipeline is drawn at its own size,
/// not blown up to the pane.
const FIT_MAX: f32 = 1.0;
/// Around the drawing when it is fitted.
const FIT_MARGIN: f32 = 16.0;
/// How near the pointer must be to a hop to be on it, in screen pixels.
const EDGE_REACH: f32 = 5.0;
/// Text smaller than this on screen is not drawn: it is not read.
const MIN_TEXT: f32 = 5.0;

/// A file's graph with everything a frame needs, made once in the Job.
pub(crate) struct Built {
    pub graph: FlowGraph,
    pub drawing: Drawing,
    /// Each node's picture, in the nodes' order.
    pub pictures: Vec<Picture>,
    /// The file's size and when it changed, for its facts (§4.7).
    pub size: u64,
    pub modified: Option<std::time::SystemTime>,
    /// The fingerprint of the bytes this was built from: what a view
    /// keyed on the file's content compares.
    pub print: u64,
}

impl Built {
    fn new(kind: Kind, graph: FlowGraph) -> Built {
        Built {
            drawing: Drawing::of(&graph),
            pictures: graph
                .nodes
                .iter()
                .map(|n| picture::of(kind, &n.kind))
                .collect(),
            graph,
            size: 0,
            modified: None,
            print: 0,
        }
    }
}

/// What the bytes were read under: their fingerprint, and the node limit
/// in force. A changed limit reads the file again like changed bytes.
type Print = (u64, usize);

/// What the Job answers.
enum Answer {
    /// The same bytes under the same limit as the graph on screen.
    Unchanged,
    Built(Print, Box<Built>),
    TooMany(Print, usize),
}

/// The Job's answer, with the number of the request it answers.
type Inbox = Arc<Mutex<Option<(u64, Result<Answer, Problem>)>>>;

#[derive(Default)]
enum Shown {
    #[default]
    Reading,
    Ready(Box<Built>),
    /// More nodes than Settings → ETL → Most Nodes Drawn: how many, and
    /// the limit the file was read under.
    TooMany(usize, usize),
    Failed(Problem),
}

/// Zoom, pan and where the keyboard is. Reset when the file changes.
#[derive(Default)]
struct View {
    /// `0.0` is fit: the whole drawing in the pane, re-fitted as the pane
    /// is resized, until the user zooms or pans.
    zoom: f32,
    pan: Vec2,
    /// The node the arrow keys are on.
    cursor: Option<usize>,
    /// The selection as last drawn, and its place among the nodes: looked
    /// up when it changes, not per frame.
    seen: Option<String>,
    selected: Option<usize>,
    /// The zoom the canvas was last drawn at, for the status line, which
    /// is laid out before the canvas it sits under.
    drawn_zoom: f32,
}

/// The canvas of one tab: the picked file's graph and the view on it.
#[derive(Default)]
pub(crate) struct Canvas {
    /// The file this is the canvas of, from the project's folder.
    path: Option<String>,
    shown: Shown,
    print: Option<Print>,
    /// Bumped by every request; an older Job's answer is dropped.
    request: u64,
    inbox: Inbox,
    job: Option<JobHandle>,
    view: View,
}

/// Read a file for the canvas. Blocking: it runs inside the Job.
fn load(
    path: &Path,
    kind: Kind,
    max_mb: u32,
    max_nodes: usize,
    known: Option<Print>,
    cancelled: &dyn Fn() -> bool,
) -> Result<Answer, Problem> {
    let stopped = || Err(Problem::Unreadable("Cancelled".into()));
    if cancelled() {
        return stopped();
    }
    let text = search::read_text(path, max_mb)?;
    let print = (graph::fingerprint(text.as_bytes()), max_nodes);
    if known == Some(print) {
        return Ok(Answer::Unchanged);
    }
    if cancelled() {
        return stopped();
    }
    Ok(
        match graph::read(kind, &text, max_nodes).map_err(Problem::Malformed)? {
            graph::Read::TooMany(n) => Answer::TooMany(print, n),
            graph::Read::Graph(graph) => {
                let mut built = Built::new(kind, graph);
                built.print = print.0;
                if let Ok(meta) = std::fs::metadata(path) {
                    built.size = meta.len();
                    built.modified = meta.modified().ok();
                }
                Answer::Built(print, Box::new(built))
            }
        },
    )
}

impl Canvas {
    /// Read `path` for the canvas, as a Job (§7). Called when a file is
    /// picked and after every walk: a file whose bytes did not change
    /// keeps its graph and its view.
    pub fn request(&mut self, s: &Services, root: &Path, path: &str, kind: Kind) {
        self.stop();
        if self.path.as_deref() != Some(path) {
            self.path = Some(path.to_string());
            self.shown = Shown::Reading;
            self.print = None;
            self.view = View::default();
        }
        self.request += 1;
        let (no, inbox, known) = (self.request, self.inbox.clone(), self.print);
        let full = crate::project::absolute(root, path);
        let (max_mb, max_nodes) = {
            let settings = s.settings.read();
            (settings.etl.max_file_mb, settings.etl.max_nodes as usize)
        };
        let handle = s.jobs.spawn(
            format!("Reading {}", search::file_name(path)),
            "etl",
            move |h| async move {
                let token = h.cancel_token();
                let read = tokio::task::spawn_blocking(move || {
                    load(&full, kind, max_mb, max_nodes, known, &|| {
                        token.is_cancelled()
                    })
                })
                .await
                .unwrap_or_else(|e| {
                    Err(Problem::Unreadable(format!(
                        "the reader stopped unexpectedly: {e}"
                    )))
                });
                let outcome = read.as_ref().map(|_| ()).map_err(Problem::to_string);
                super::deliver(&inbox, no, read);
                outcome
            },
        );
        self.job = Some(handle);
    }

    /// The pick is no file: nothing to draw, and nothing left reading.
    pub fn clear(&mut self) {
        self.stop();
        self.request += 1;
        self.path = None;
        self.shown = Shown::Reading;
        self.print = None;
        self.view = View::default();
    }

    /// Stop a read that is still running: its tab closed, or another file
    /// was picked.
    pub fn stop(&mut self) {
        if let Some(job) = self.job.take() {
            job.cancel_token().cancel();
        }
    }

    /// Take what the Job delivered since the last frame.
    fn drain(&mut self) {
        let Some((no, answer)) = self.inbox.lock().take() else {
            return;
        };
        if no != self.request {
            return;
        }
        self.job = None;
        match answer {
            Ok(Answer::Unchanged) => {}
            Ok(Answer::Built(print, built)) => {
                // Changed bytes are another drawing: fit it again.
                self.view = View::default();
                self.print = Some(print);
                self.shown = Shown::Ready(built);
            }
            Ok(Answer::TooMany(print, n)) => {
                self.print = Some(print);
                self.shown = Shown::TooMany(n, print.1);
            }
            Err(problem) => {
                self.print = None;
                self.shown = Shown::Failed(problem);
            }
        }
    }

    /// The graph on screen, for Export SVG and the file's facts.
    pub fn built(&self) -> Option<&Built> {
        match &self.shown {
            Shown::Ready(built) => Some(built),
            _ => None,
        }
    }

    /// Whether there is a drawing to fit or export.
    pub fn drawn(&self) -> bool {
        self.built().is_some_and(|b| !is_empty(b))
    }

    /// Back to the whole drawing in the pane (`Home`, `etl.fit`).
    pub fn fit(&mut self) {
        self.view.zoom = 0.0;
        self.view.pan = Vec2::ZERO;
    }

    /// Draw the canvas in what is left of `ui`, with its states. `words`
    /// gives the strings, and `selected` is the node selected in this
    /// file, by name; the answer is the node the user selected this frame.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        words: Words,
        theme: &Theme,
        kind: Kind,
        kind_colour: Color32,
        selected: Option<&str>,
    ) -> Option<String> {
        self.drain();
        let Canvas { shown, view, .. } = self;
        match shown {
            Shown::Reading => {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(words("etl-canvas-reading", &[]));
                });
                None
            }
            Shown::Failed(problem) => {
                form::note(
                    ui,
                    theme,
                    ph::WARNING,
                    &super::page::problem_text(words, problem),
                );
                None
            }
            Shown::TooMany(n, limit) => {
                form::note(
                    ui,
                    theme,
                    ph::WARNING,
                    &words(
                        "etl-canvas-too-many",
                        &[("n", &n.to_string()), ("limit", &limit.to_string())],
                    ),
                );
                None
            }
            Shown::Ready(built) if is_empty(built) => {
                let key = match kind {
                    Kind::Pipeline => "etl-no-transforms",
                    Kind::Workflow => "etl-no-actions",
                };
                form::note(ui, theme, ph::LIGHTBULB, &words(key, &[]));
                None
            }
            Shown::Ready(built) => paint(ui, words, theme, built, view, kind_colour, selected),
        }
    }
}

fn is_empty(built: &Built) -> bool {
    built.graph.nodes.is_empty() && built.graph.notes.is_empty()
}

/// The zoom at which `bounds` fits a pane of `size` with its margin:
/// never enlarged, and never under the least zoom.
fn fit_zoom(size: Vec2, bounds: &hs_diagram::Rect) -> f32 {
    let across = (size.x - FIT_MARGIN * 2.0) / bounds.w.max(1.0);
    let down = (size.y - FIT_MARGIN * 2.0) / bounds.h.max(1.0);
    across.min(down).clamp(*ZOOM.start(), FIT_MAX)
}

/// Where the drawing's own origin lands on screen: the drawing's middle on
/// the pane's middle, moved by `pan`.
fn origin(pane: Rect, bounds: &hs_diagram::Rect, zoom: f32, pan: Vec2) -> Pos2 {
    let middle = bounds.center();
    pane.center() - vec2(middle.x, middle.y) * zoom + pan
}

/// The colour of a hop (§4.3.3): the success and failure paths in the
/// theme's own and the shared log-level colours (CR-0077), an error hop
/// apart from both. Export SVG asks with the light theme.
pub(super) fn edge_colour(theme: &Theme, style: Style) -> Color32 {
    match style {
        Style::Plain => theme.text_muted,
        Style::Success => theme.success,
        Style::Failure => hs_ui::loglevel::colour(theme, Level::Error),
        Style::Error => hs_ui::loglevel::colour(theme, Level::Warn),
    }
}

/// The distance from `p` to the segment `a`-`b`.
fn distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let along = b - a;
    let len2 = along.length_sq();
    if len2 == 0.0 {
        return p.distance(a);
    }
    let t = ((p - a).dot(along) / len2).clamp(0.0, 1.0);
    p.distance(a + along * t)
}

/// What a hop's tooltip says: its two ends, then how it is followed.
fn edge_tip(words: Words, graph: &FlowGraph, edge: &Edge) -> String {
    let mut tip = format!(
        "{} → {}",
        graph.nodes[edge.from].name, graph.nodes[edge.to].name
    );
    let mut line = |text: String| {
        tip.push('\n');
        tip.push_str(&text);
    };
    match (&edge.flags, edge.style) {
        (Some(flags), _) if !flags.expected => {
            let unset = words("etl-hop-flag-unset", &[]);
            line(words(
                "etl-hop-unexpected",
                &[
                    ("evaluation", flags.evaluation.as_deref().unwrap_or(&unset)),
                    (
                        "unconditional",
                        flags.unconditional.as_deref().unwrap_or(&unset),
                    ),
                ],
            ));
        }
        (Some(_), Style::Success) => line(words("etl-hop-success", &[])),
        (Some(_), Style::Failure) => line(words("etl-hop-failure", &[])),
        (Some(_), _) => line(words("etl-hop-unconditional", &[])),
        (None, Style::Error) => line(words("etl-hop-error", &[])),
        (None, _) => {}
    }
    if !edge.enabled {
        line(words("etl-hop-disabled", &[]));
    }
    tip
}

fn paint(
    ui: &mut egui::Ui,
    words: Words,
    theme: &Theme,
    built: &Built,
    view: &mut View,
    kind_colour: Color32,
    selected: Option<&str>,
) -> Option<String> {
    if built.graph.computed {
        form::hint(ui, theme, &words("etl-canvas-computed", &[]));
        ui.add_space(form::PANE_GAP);
    }
    // From the bottom up: the status line takes the rows its text needs,
    // however narrow the pane, and the canvas what is left above it - it
    // is never pushed past the pane.
    ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
        form::hint(
            ui,
            theme,
            &words(
                "etl-canvas-status",
                &[("zoom", &format!("{:.0}", view.drawn_zoom * 100.0))],
            ),
        );
        ui.add_space(form::ROW_GAP);
        pane(ui, words, theme, built, view, kind_colour, selected)
    })
    .inner
}

/// The canvas itself, in all of what is left of `ui`.
fn pane(
    ui: &mut egui::Ui,
    words: Words,
    theme: &Theme,
    built: &Built,
    view: &mut View,
    kind_colour: Color32,
    selected: Option<&str>,
) -> Option<String> {
    let (graph, drawing) = (&built.graph, &built.drawing);
    let size = ui.available_size().max(Vec2::ZERO);
    let (pane, response) = ui.allocate_exact_size(size, Sense::click_and_drag());
    response.widget_info(|| {
        egui::WidgetInfo::labeled(egui::WidgetType::Other, true, words("etl-canvas", &[]))
    });

    let fitted = view.zoom == 0.0;
    let zoom = if fitted {
        fit_zoom(pane.size(), &drawing.bounds)
    } else {
        view.zoom
    };
    let pan = if fitted { Vec2::ZERO } else { view.pan };
    if view.drawn_zoom != zoom {
        // The status line was laid out before this frame's zoom was known.
        view.drawn_zoom = zoom;
        ui.ctx().request_repaint();
    }
    let origin = origin(pane, &drawing.bounds, zoom, pan);
    let at = |p: Point| pos2(origin.x + p.x * zoom, origin.y + p.y * zoom);
    let on_screen = |r: &hs_diagram::Rect| {
        Rect::from_min_size(at(Point { x: r.x, y: r.y }), vec2(r.w * zoom, r.h * zoom))
    };

    // The selection changed (a click here, a row of the list, a search
    // result): find it once, put the keyboard on it and bring it into view.
    let mut reveal = None;
    if view.seen.as_deref() != selected {
        view.seen = selected.map(str::to_string);
        view.selected = selected.and_then(|name| graph.nodes.iter().position(|n| n.name == name));
        if view.selected.is_some() {
            view.cursor = view.selected;
            reveal = view.selected;
        }
    }

    let mut chosen = None;
    if response.clicked() || response.drag_started() {
        response.request_focus();
    }
    let focused = response.has_focus();
    if focused {
        // The arrows walk the nodes; Tab still leaves the canvas.
        ui.memory_mut(|m| {
            m.set_focus_lock_filter(
                response.id,
                egui::EventFilter {
                    tab: false,
                    horizontal_arrows: true,
                    vertical_arrows: true,
                    escape: false,
                },
            );
        });
        let key =
            |ui: &mut egui::Ui, key| ui.input_mut(|i| i.consume_key(egui::Modifiers::NONE, key));
        let forward = key(ui, egui::Key::ArrowRight) | key(ui, egui::Key::ArrowDown);
        let back = key(ui, egui::Key::ArrowLeft) | key(ui, egui::Key::ArrowUp);
        if forward || back {
            view.cursor = drawing.step(view.cursor, forward);
            reveal = view.cursor;
        }
        if key(ui, egui::Key::Enter)
            && let Some(node) = view.cursor
        {
            chosen = Some(graph.nodes[node].name.clone());
        }
        if key(ui, egui::Key::Home) {
            view.zoom = 0.0;
            view.pan = Vec2::ZERO;
        }
    }

    // Pan and zoom. What changes here is drawn from the next frame on.
    // The pointer counts only while nothing lies over the canvas: with the
    // palette or a menu open above it, the wheel is theirs.
    let pointer = response
        .contains_pointer()
        .then(|| ui.input(|i| i.pointer.hover_pos()))
        .flatten();
    let mut moved = false;
    if let Some(pivot) = pointer {
        let (factor, scroll) = ui.input(|i| (i.zoom_delta(), i.smooth_scroll_delta));
        if factor != 1.0 {
            // The point under the pointer stays where it is.
            let new = (zoom * factor).clamp(*ZOOM.start(), *ZOOM.end());
            let kept = pivot - (pivot - origin) * (new / zoom);
            view.pan = kept - self::origin(pane, &drawing.bounds, new, Vec2::ZERO);
            view.zoom = new;
            moved = true;
        } else if scroll != Vec2::ZERO {
            view.pan = pan + scroll;
            view.zoom = zoom;
            moved = true;
        }
    }
    if response.dragged() {
        view.pan = pan + response.drag_delta();
        view.zoom = zoom;
        moved = true;
    }
    // A node the keyboard or a selection went to is brought into view,
    // unless the user is moving the canvas in this very frame.
    if let Some(node) = reveal.filter(|_| !moved) {
        let rect = on_screen(&drawing.nodes[node]);
        if !pane.shrink(FIT_MARGIN).contains_rect(rect) {
            view.pan = pan + (pane.center() - rect.center());
            view.zoom = zoom;
        }
    }

    let painter = ui.painter_at(pane);
    painter.rect(
        pane,
        6.0,
        theme.field_bg(),
        Stroke::new(1.0, if focused { theme.accent } else { theme.border }),
        StrokeKind::Inside,
    );
    let font = FontId::proportional(LABEL_FONT * zoom);
    let readable = font.size >= MIN_TEXT;

    for (rect, note) in drawing.notes.iter().zip(&graph.notes) {
        let rect = on_screen(rect);
        if !rect.intersects(pane) {
            continue;
        }
        painter.rect(
            rect,
            4.0 * zoom,
            theme.surface,
            Stroke::new(1.0, theme.border),
            StrokeKind::Inside,
        );
        if readable {
            painter.text(
                rect.min + Vec2::splat(NOTE_PAD * zoom),
                Align2::LEFT_TOP,
                &note.text,
                font.clone(),
                theme.text_muted,
            );
        }
    }

    // The hop under the pointer, unless a node is: a node is on top.
    let over_node = pointer.is_some_and(|p| {
        drawing
            .nodes
            .iter()
            .zip(&drawing.labels)
            .any(|(node, label)| on_screen(node).contains(p) || on_screen(label).contains(p))
    });
    let mut hovered_edge = None;
    for (i, (edge, line)) in graph.edges.iter().zip(&drawing.edges).enumerate() {
        let (Some(first), Some(last)) = (line.first(), line.last()) else {
            continue;
        };
        // Off screen. A line with waypoints may leave its two ends' box,
        // so only a straight one is left out by it.
        let ends = Rect::from_two_pos(at(*first), at(*last)).expand(EDGE_REACH);
        if line.len() < 2 || (edge.via.is_empty() && !ends.intersects(pane)) {
            continue;
        }
        let hovered = !over_node
            && hovered_edge.is_none()
            && pointer.is_some_and(|p| {
                line.windows(2)
                    .any(|pair| distance(p, at(pair[0]), at(pair[1])) <= EDGE_REACH)
            });
        if hovered {
            hovered_edge = Some(i);
        }
        // A hovered hop says what it is in its tooltip; it is not drawn
        // thicker (`ui.md`: hover never grows anything).
        let stroke = Stroke::new(1.5, edge_colour(theme, edge.style));
        for pair in line.windows(2) {
            let segment = [at(pair[0]), at(pair[1])];
            if edge.enabled {
                painter.line_segment(segment, stroke);
            } else {
                painter.extend(egui::Shape::dashed_line(&segment, stroke, 6.0, 4.0));
            }
        }
        // The arrowhead, on the last stretch.
        let (tip, from) = (at(line[line.len() - 1]), at(line[line.len() - 2]));
        let along = (tip - from).normalized();
        let across = along.rot90();
        let head = 9.0 * zoom.clamp(0.6, 1.6);
        painter.add(egui::Shape::convex_polygon(
            vec![
                tip,
                tip - along * head + across * head * 0.45,
                tip - along * head - across * head * 0.45,
            ],
            stroke.color,
            Stroke::NONE,
        ));
        if !edge.label.is_empty() && readable {
            let middle = line.len() / 2;
            let centre = at(line[middle - 1]).lerp(at(line[middle]), 0.5);
            let galley = painter.layout_no_wrap(edge.label.clone(), font.clone(), theme.text);
            let rect = Align2::CENTER_CENTER.anchor_size(centre, galley.size());
            painter.rect_filled(rect.expand(3.0), 3.0, theme.field_bg());
            painter.galley(rect.min, galley, theme.text);
        }
    }
    if let Some(i) = hovered_edge {
        response
            .clone()
            .on_hover_text_at_pointer(edge_tip(words, graph, &graph.edges[i]));
    }

    // Each node on screen is a widget of its own, so a click, a hover and
    // a screen reader find it by its name. It takes clicks only: the
    // canvas stays one Tab stop, and a drag that starts on a node pans.
    let glyph_font = FontId::proportional(18.0 * zoom);
    for (i, node) in graph.nodes.iter().enumerate() {
        let square = on_screen(&drawing.nodes[i]);
        let label = on_screen(&drawing.labels[i]);
        let whole = square.union(label);
        if !whole.intersects(pane) {
            continue;
        }
        let r = ui.interact(
            whole.intersect(pane),
            response.id.with(("node", i)),
            Sense::CLICK,
        );
        r.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::Button,
                true,
                view.selected == Some(i),
                &node.name,
            )
        });
        if r.clicked() {
            response.request_focus();
            view.cursor = Some(i);
            chosen = Some(node.name.clone());
        }
        let colour = built.pictures[i].colour(kind_colour);
        let is_selected = view.selected == Some(i);
        // Hover and selection change the fill and the border, never the
        // square's size or its picture's (`ui.md`).
        let fill = if is_selected {
            theme.accent.gamma_multiply(0.30)
        } else if r.hovered() {
            colour.gamma_multiply(0.32)
        } else {
            colour.gamma_multiply(0.16)
        };
        let border = if is_selected {
            Stroke::new(2.0, theme.accent)
        } else {
            Stroke::new(1.2, colour)
        };
        painter.rect(square, 6.0 * zoom, fill, border, StrokeKind::Inside);
        if focused && view.cursor == Some(i) {
            painter.rect_stroke(
                square.expand(3.0),
                8.0 * zoom,
                Stroke::new(1.0, theme.text),
                StrokeKind::Outside,
            );
        }
        if glyph_font.size >= MIN_TEXT {
            painter.text(
                square.center(),
                Align2::CENTER_CENTER,
                built.pictures[i].glyph,
                glyph_font.clone(),
                colour,
            );
        }
        if readable {
            // The name sits on the canvas's own fill, so a hop that leaves
            // the square downwards passes behind it, not through it.
            painter.rect_filled(label, 2.0, theme.field_bg());
            painter.text(
                label.center_top(),
                Align2::CENTER_TOP,
                &node.name,
                font.clone(),
                theme.text,
            );
        }
        r.on_hover_ui(|ui| {
            ui.label(&node.name);
            ui.label(egui::RichText::new(&node.kind).color(theme.text_muted));
        });
    }

    chosen
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use crate::graph::Read;

    const PIPELINE: &str = "<pipeline>\
        <order><hop><from>Read</from><to>Filter</to><enabled>Y</enabled></hop>\
        <hop><from>Filter</from><to>Write</to><enabled>N</enabled></hop></order>\
        <transform><name>Read</name><type>TableInput</type><GUI><xloc>160</xloc><yloc>176</yloc></GUI></transform>\
        <transform><name>Filter</name><type>FilterRows</type><GUI><xloc>304</xloc><yloc>176</yloc></GUI></transform>\
        <transform><name>Write</name><type>NotInvented</type><GUI><xloc>448</xloc><yloc>320</yloc></GUI></transform>\
        </pipeline>";

    pub(in crate::ui) fn built(kind: Kind, text: &str) -> Built {
        match graph::read(kind, text, 2000).expect("reads") {
            Read::Graph(g) => Built::new(kind, g),
            Read::TooMany(n) => panic!("too many nodes: {n}"),
        }
    }

    #[test]
    fn a_built_graph_has_a_picture_for_every_node() {
        let b = built(Kind::Pipeline, PIPELINE);
        assert_eq!(b.pictures.len(), 3);
        assert_eq!(b.pictures[0].glyph, ph::DATABASE);
        // The unknown type is drawn, with the generic picture.
        assert_eq!((b.pictures[2].glyph, b.pictures[2].class), (ph::CUBE, None));
    }

    #[test]
    fn fit_shows_the_whole_drawing_in_a_wide_and_in_a_narrow_pane() {
        let b = built(Kind::Pipeline, PIPELINE);
        for size in [vec2(1200.0, 600.0), vec2(280.0, 200.0)] {
            let pane = Rect::from_min_size(pos2(40.0, 90.0), size);
            let zoom = fit_zoom(pane.size(), &b.drawing.bounds);
            assert!(zoom <= FIT_MAX, "fit never enlarges");
            let o = origin(pane, &b.drawing.bounds, zoom, Vec2::ZERO);
            for r in b.drawing.nodes.iter().chain(&b.drawing.labels) {
                let on = Rect::from_min_size(
                    pos2(o.x + r.x * zoom, o.y + r.y * zoom),
                    vec2(r.w * zoom, r.h * zoom),
                );
                assert!(pane.contains_rect(on), "{on:?} in {pane:?} at {zoom}");
            }
        }
        // The wide pane has room for the drawing at its own size; the
        // narrow one shrinks it.
        assert_eq!(fit_zoom(vec2(1200.0, 600.0), &b.drawing.bounds), 1.0);
        assert!(fit_zoom(vec2(280.0, 200.0), &b.drawing.bounds) < 1.0);
    }

    #[test]
    fn the_distance_to_a_hop_is_to_its_nearest_point() {
        let (a, b) = (pos2(0.0, 0.0), pos2(10.0, 0.0));
        assert_eq!(distance(pos2(5.0, 3.0), a, b), 3.0);
        // Past an end, the end is the nearest point.
        assert_eq!(distance(pos2(14.0, 3.0), a, b), 5.0);
        assert_eq!(distance(pos2(3.0, 4.0), a, a), 5.0);
    }

    #[test]
    fn a_hops_colour_tells_the_four_styles_apart() {
        for theme in [Theme::dark(), Theme::light()] {
            let all = [Style::Plain, Style::Success, Style::Failure, Style::Error];
            for (i, a) in all.iter().enumerate() {
                for b in &all[i + 1..] {
                    assert_ne!(edge_colour(&theme, *a), edge_colour(&theme, *b));
                }
            }
        }
    }

    #[test]
    fn unchanged_bytes_under_the_same_limit_are_not_built_again() {
        let dir = tempfile::tempdir().expect("tempdir");
        let path = dir.path().join("load.hpl");
        std::fs::write(&path, PIPELINE).expect("write");
        let never = || false;
        let Ok(Answer::Built(print, _)) = load(&path, Kind::Pipeline, 16, 2000, None, &never)
        else {
            panic!("the first read builds the graph");
        };
        assert!(matches!(
            load(&path, Kind::Pipeline, 16, 2000, Some(print), &never),
            Ok(Answer::Unchanged)
        ));
        // A lower limit is another reading of the same bytes.
        assert!(matches!(
            load(&path, Kind::Pipeline, 16, 2, Some(print), &never),
            Ok(Answer::TooMany(_, 3))
        ));
        std::fs::write(&path, PIPELINE.replace("Filter", "Keep")).expect("write");
        assert!(matches!(
            load(&path, Kind::Pipeline, 16, 2000, Some(print), &never),
            Ok(Answer::Built(..))
        ));
        // A file that is not a pipeline says so; one that is gone too.
        std::fs::write(&path, "<workflow/>").expect("write");
        assert!(matches!(
            load(&path, Kind::Pipeline, 16, 2000, None, &never),
            Err(Problem::Malformed(_))
        ));
        assert!(matches!(
            load(
                &dir.path().join("gone.hpl"),
                Kind::Pipeline,
                16,
                2000,
                None,
                &never
            ),
            Err(Problem::Unreadable(_))
        ));
    }

    /// What a widget test draws: a canvas, and the selection it answers.
    struct Stage {
        canvas: Canvas,
        kind: Kind,
        selected: Option<String>,
    }

    fn showing(shown: Shown) -> Canvas {
        Canvas {
            shown,
            ..Default::default()
        }
    }

    /// The canvas in a window of `size`, its strings their own keys.
    fn harness(size: Vec2, canvas: Canvas, kind: Kind) -> egui_kittest::Harness<'static, Stage> {
        egui_kittest::Harness::builder()
            .with_size(size)
            .build_ui_state(
                |ui, stage: &mut Stage| {
                    let words: Words = &|key, _| key.to_string();
                    let chosen = stage.canvas.show(
                        ui,
                        words,
                        &Theme::dark(),
                        stage.kind,
                        Color32::GRAY,
                        stage.selected.as_deref(),
                    );
                    if chosen.is_some() {
                        stage.selected = chosen;
                    }
                },
                Stage {
                    canvas,
                    kind,
                    selected: None,
                },
            )
    }

    #[test]
    fn at_two_widths_every_node_is_on_the_canvas_and_answers_the_mouse_and_the_keys() {
        use egui_kittest::kittest::Queryable;
        for size in [vec2(1100.0, 600.0), vec2(360.0, 420.0)] {
            let ready = Shown::Ready(Box::new(built(Kind::Pipeline, PIPELINE)));
            let mut h = harness(size, showing(ready), Kind::Pipeline);
            h.run();
            let pane = h.get_by_label("etl-canvas").rect();
            for name in ["Read", "Filter", "Write"] {
                let node = h.get_by_label(name).rect();
                assert!(pane.contains_rect(node), "{name} at {size:?}: {node:?}");
            }
            // The status line keeps its row under the canvas.
            assert!(h.query_by_label_contains("etl-canvas-status").is_some());
            h.get_by_label("Filter").click();
            h.run();
            assert_eq!(h.state().selected.as_deref(), Some("Filter"));
            // The click gave the canvas the keyboard: the arrows walk the
            // nodes in reading order and Enter selects the one they are on.
            h.key_press(egui::Key::ArrowRight);
            h.run();
            assert_eq!(h.state().selected.as_deref(), Some("Filter"));
            h.key_press(egui::Key::Enter);
            h.run();
            assert_eq!(h.state().selected.as_deref(), Some("Write"));
            h.key_press(egui::Key::ArrowLeft);
            h.key_press(egui::Key::ArrowLeft);
            h.run();
            h.key_press(egui::Key::Enter);
            h.run();
            assert_eq!(h.state().selected.as_deref(), Some("Read"));
        }
    }

    #[test]
    fn hovering_a_node_does_not_grow_it() {
        use egui_kittest::kittest::Queryable;
        let ready = Shown::Ready(Box::new(built(Kind::Pipeline, PIPELINE)));
        let mut h = harness(vec2(900.0, 500.0), showing(ready), Kind::Pipeline);
        h.run();
        let before = h.get_by_label("Filter").rect();
        h.get_by_label("Filter").hover();
        h.run();
        // The node is found by its role now: its tooltip says its name too,
        // with its Hop type under it.
        let node = h.get_by_role_and_label(egui::accesskit::Role::Button, "Filter");
        assert_eq!(node.rect(), before);
        assert!(h.query_by_label("FilterRows").is_some(), "the tooltip");
    }

    #[test]
    fn the_empty_the_too_many_the_error_and_the_reading_state_each_say_so() {
        use egui_kittest::kittest::Queryable;
        let empty = |kind, text| Shown::Ready(Box::new(built(kind, text)));
        let malformed = Problem::Malformed("unexpected end of stream at 3:1".into());
        let cases = [
            (
                Kind::Pipeline,
                empty(Kind::Pipeline, "<pipeline/>"),
                "etl-no-transforms",
            ),
            (
                Kind::Workflow,
                empty(Kind::Workflow, "<workflow/>"),
                "etl-no-actions",
            ),
            (
                Kind::Pipeline,
                Shown::TooMany(2500, 2000),
                "etl-canvas-too-many",
            ),
            (
                Kind::Pipeline,
                Shown::Failed(malformed),
                "etl-problem-malformed",
            ),
            (Kind::Pipeline, Shown::Reading, "etl-canvas-reading"),
        ];
        for (kind, shown, key) in cases {
            let mut h = harness(vec2(700.0, 400.0), showing(shown), kind);
            // Steps, not `run`: the reading state's spinner never settles.
            h.run_steps(3);
            assert!(h.query_by_label_contains(key).is_some(), "{key}");
            assert!(
                h.query_by_label("etl-canvas").is_none(),
                "{key}: no canvas is drawn"
            );
        }
    }
}
