//! `FlowGraph` (docs/tools/etl.md §4.3): what a pipeline and a workflow
//! both reduce to, and the geometry drawn from it. Each file kind converts
//! into the graph, so neither parser knows the renderer and the renderer
//! knows neither parser. Nothing here touches egui: the canvas and the SVG
//! export both draw `Drawing`, so the screen and the file agree.

use std::collections::HashMap;
use std::hash::{Hash, Hasher};

use hs_diagram::model::EdgeRoute;
use hs_diagram::{DiagramDoc, DiagramKind, Point, Prim, Rect, Size};

use crate::fields::Fields;
use crate::hopfile::pipeline::{self, Pipeline};
use crate::hopfile::workflow::{self, Workflow};
use crate::hopfile::{Kind, Note, Placed};

/// The side of a node's square. Hop's own icons are this size, and a
/// file's coordinates are the square's top-left corner.
pub const ICON: f32 = 32.0;
/// A node's name under its square, and a notepad's text.
pub const LABEL_FONT: f32 = 12.0;
/// Between the square and the name under it.
pub const LABEL_GAP: f32 = 4.0;
/// Between a notepad's edge and its text.
pub const NOTE_PAD: f32 = 8.0;
/// A line of `LABEL_FONT` text, as the SVG writer spaces it.
const LINE: f32 = LABEL_FONT * 1.25;
/// The width of an average character at `LABEL_FONT`, measured against the
/// app's own font on screen: wide enough that a name's box holds it, not
/// so wide that a note's box is half empty.
const CHAR: f32 = LABEL_FONT * 0.47;

/// How a hop is drawn (§4.3.3). Whether it is on is apart from this: any
/// of the four can be dashed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Style {
    /// A pipeline's hop, or a workflow's unconditional one.
    Plain,
    /// A workflow hop followed when its action succeeded.
    Success,
    /// A workflow hop followed when its action failed.
    Failure,
    /// A pipeline hop that carries its source's error rows.
    Error,
}

/// A workflow hop's two flags exactly as its file wrote them. The mapping
/// to a style is read from Hop's samples, not from a documented table, so
/// the raw flags stay on the edge: the drawing can be corrected without
/// reading the file again, and a combination outside the table is said.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Flags {
    pub evaluation: Option<String>,
    pub unconditional: Option<String>,
    /// The two flags are a row of the table of §4.3.2.
    pub expected: bool,
}

/// The style a workflow hop's flags draw as, and whether they are a row
/// of the table: unconditional `Y` is plain whatever the evaluation; `N`
/// with evaluation `Y` is the success path and with `N` the failure path.
/// Anything else is drawn plain and is not expected.
pub fn hop_style(evaluation: Option<&str>, unconditional: Option<&str>) -> (Style, bool) {
    let is = |flag: Option<&str>, value: &str| flag.is_some_and(|f| f.eq_ignore_ascii_case(value));
    if is(unconditional, "Y") {
        (Style::Plain, true)
    } else if is(unconditional, "N") && is(evaluation, "Y") {
        (Style::Success, true)
    } else if is(unconditional, "N") && is(evaluation, "N") {
        (Style::Failure, true)
    } else {
        (Style::Plain, false)
    }
}

/// A transform or an action. Hop names a node once: the name is its id
/// (hops point at it) and its label. `x`, `y` is the square's top-left.
#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    pub name: String,
    /// The Hop type as written (`FilterRows`, `FILE_EXISTS`), known or not.
    pub kind: String,
    pub x: f32,
    pub y: f32,
    pub description: String,
    /// The type's own fields (§4.4).
    pub fields: Fields,
}

/// A hop between two nodes, by their place in `FlowGraph::nodes`.
#[derive(Debug, Clone, PartialEq)]
pub struct Edge {
    pub from: usize,
    pub to: usize,
    /// Waypoints between the two ends. Hop's files have none; the drawing
    /// goes through any that are given.
    pub via: Vec<Point>,
    /// Text at the hop's middle. Hop's files have none.
    pub label: String,
    pub style: Style,
    pub enabled: bool,
    /// A workflow hop's flags; `None` for a pipeline's.
    pub flags: Option<Flags>,
}

impl Edge {
    fn new(style: Style, enabled: bool, flags: Option<Flags>) -> Edge {
        Edge {
            from: 0,
            to: 0,
            via: Vec::new(),
            label: String::new(),
            style,
            enabled,
            flags,
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct FlowGraph {
    pub nodes: Vec<Node>,
    pub edges: Vec<Edge>,
    pub notes: Vec<Note>,
    /// Hops left out: one that names a node the file does not have, or
    /// that joins a node to itself (§8.3).
    pub dropped_hops: usize,
    /// A node had no place in the file, so every place was worked out.
    pub computed: bool,
}

impl From<Pipeline> for FlowGraph {
    fn from(p: Pipeline) -> FlowGraph {
        let hops = p.hops.into_iter().map(|h| {
            let style = if h.error { Style::Error } else { Style::Plain };
            (h.from, h.to, Edge::new(style, h.enabled, None))
        });
        build(p.transforms, hops, p.notes)
    }
}

impl From<Workflow> for FlowGraph {
    fn from(w: Workflow) -> FlowGraph {
        let hops = w.hops.into_iter().map(|h| {
            let (style, expected) = hop_style(h.evaluation.as_deref(), h.unconditional.as_deref());
            let flags = Flags {
                evaluation: h.evaluation,
                unconditional: h.unconditional,
                expected,
            };
            (h.from, h.to, Edge::new(style, h.enabled, Some(flags)))
        });
        build(w.actions, hops, w.notes)
    }
}

fn build(
    placed: Vec<Placed>,
    hops: impl Iterator<Item = (String, String, Edge)>,
    notes: Vec<Note>,
) -> FlowGraph {
    // A name used twice (a hand-edited file) means its first node.
    let mut by_name: HashMap<&str, usize> = HashMap::with_capacity(placed.len());
    for (i, node) in placed.iter().enumerate() {
        by_name.entry(node.name.as_str()).or_insert(i);
    }
    let mut edges = Vec::new();
    let mut dropped_hops = 0;
    for (from, to, mut edge) in hops {
        match (by_name.get(from.as_str()), by_name.get(to.as_str())) {
            (Some(&a), Some(&b)) if a != b => {
                edge.from = a;
                edge.to = b;
                edges.push(edge);
            }
            _ => dropped_hops += 1,
        }
    }
    let computed = placed.iter().any(|n| n.at.is_none());
    let places: Vec<(f32, f32)> = if computed {
        computed_places(&placed, &edges)
    } else {
        placed.iter().filter_map(|n| n.at).collect()
    };
    FlowGraph {
        nodes: placed
            .into_iter()
            .zip(places)
            .map(|(n, (x, y))| Node {
                name: n.name,
                kind: n.kind,
                x,
                y,
                description: n.description,
                fields: n.fields,
            })
            .collect(),
        edges,
        notes,
        dropped_hops,
        computed,
    }
}

/// Places for a file that does not give them all: `hs-diagram`'s ranked
/// flow layout over the whole graph. The layout ranks downwards; a
/// pipeline reads from left to right and its pane is wide, so the two
/// axes are swapped - a rank is a column - and each square is centred
/// where the layout put its node's box.
fn computed_places(placed: &[Placed], edges: &[Edge]) -> Vec<(f32, f32)> {
    let mut doc = DiagramDoc::new(DiagramKind::Flow, "");
    doc.show_title = false;
    // No labels: the boxes are then all the layout's least size, so the
    // columns and the rows are evenly apart whatever the names.
    doc.nodes = (0..placed.len())
        .map(|i| hs_diagram::Node {
            id: i.to_string(),
            ..Default::default()
        })
        .collect();
    doc.edges = edges
        .iter()
        .enumerate()
        .map(|(i, e)| hs_diagram::Edge {
            id: i.to_string(),
            from: e.from.to_string(),
            to: e.to.to_string(),
            ..Default::default()
        })
        .collect();
    // One shape per node, in the nodes' order.
    hs_diagram::layout_approx(&doc)
        .prims
        .iter()
        .filter_map(|prim| match prim {
            Prim::Shape { rect, .. } => Some((rect.y, rect.center().x - ICON / 2.0)),
            _ => None,
        })
        .collect()
}

/// What reading a file for the canvas gave.
#[derive(Debug, Clone, PartialEq)]
pub enum Read {
    Graph(FlowGraph),
    /// More transforms or actions than Settings → ETL → Most Nodes Drawn:
    /// how many. Nothing was laid out.
    TooMany(usize),
}

/// Read a pipeline's or a workflow's text into its graph. A file that is
/// not XML or not of its kind is an error that carries the line.
pub fn read(kind: Kind, text: &str, max_nodes: usize) -> Result<Read, String> {
    let too_many = |n: usize| (n > max_nodes).then_some(Read::TooMany(n));
    Ok(match kind {
        Kind::Pipeline => {
            let p = pipeline::parse(text)?;
            too_many(p.transforms.len()).unwrap_or_else(|| Read::Graph(p.into()))
        }
        Kind::Workflow => {
            let w = workflow::parse(text)?;
            too_many(w.actions.len()).unwrap_or_else(|| Read::Graph(w.into()))
        }
    })
}

/// What a file's graph is cached on (§7): unchanged bytes keep the graph
/// and the view that is on screen.
pub fn fingerprint(bytes: &[u8]) -> u64 {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    bytes.hash(&mut hasher);
    hasher.finish()
}

/// The size of `text` at `LABEL_FONT`, its own lines kept. Approximate
/// and deterministic, as `hs-diagram`'s own measure is: the geometry must
/// not depend on a window's fonts.
fn measure(text: &str) -> Size {
    let (mut longest, mut lines) = (0, 0);
    for line in text.lines() {
        longest = longest.max(line.chars().count());
        lines += 1;
    }
    Size::new(longest as f32 * CHAR, lines.max(1) as f32 * LINE)
}

/// A graph's geometry, worked out once when its file is read and never
/// inside a frame (§7): what the canvas paints and what Export SVG writes.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Drawing {
    /// Each node's square, in the nodes' order.
    pub nodes: Vec<Rect>,
    /// Where each node's name goes: centred under its square, one line.
    pub labels: Vec<Rect>,
    /// Each edge's line from square to square, in the edges' order. Fewer
    /// than two points is nothing to draw.
    pub edges: Vec<Vec<Point>>,
    /// Each notepad's box, in the notes' order: the file's own size,
    /// grown where the text needs more room in this font. A note's lines
    /// are its designer's; Hop does not wrap them and neither does this.
    pub notes: Vec<Rect>,
    /// Everything above, with the names under the squares.
    pub bounds: Rect,
    /// The nodes in reading order: by row, then left to right. Nodes
    /// within a square's height of each other are one row.
    pub order: Vec<usize>,
}

impl Drawing {
    pub fn of(graph: &FlowGraph) -> Drawing {
        let nodes: Vec<Rect> = graph
            .nodes
            .iter()
            .map(|n| Rect::new(n.x, n.y, ICON, ICON))
            .collect();
        let edges: Vec<Vec<Point>> = graph
            .edges
            .iter()
            .map(|e| {
                hs_diagram::route::route(nodes[e.from], nodes[e.to], EdgeRoute::Straight, &e.via)
            })
            .collect();
        let notes: Vec<Rect> = graph
            .notes
            .iter()
            .map(|note| {
                let size = measure(&note.text);
                let w = note.w.max(size.w + NOTE_PAD * 2.0);
                let h = note.h.max(size.h + NOTE_PAD * 2.0);
                Rect::new(note.x, note.y, w, h)
            })
            .collect();
        let labels: Vec<Rect> = nodes
            .iter()
            .zip(&graph.nodes)
            .map(|(rect, node)| label_rect(rect, &node.name))
            .collect();
        let mut parts = nodes
            .iter()
            .chain(&labels)
            .copied()
            .chain(notes.iter().copied())
            .chain(
                edges
                    .iter()
                    .flatten()
                    .map(|p| Rect::new(p.x, p.y, 0.0, 0.0)),
            );
        let first = parts.next().unwrap_or(Rect::new(0.0, 0.0, 0.0, 0.0));
        let bounds = parts.fold(first, |all, r| all.union(&r));
        let mut order: Vec<usize> = (0..nodes.len()).collect();
        let row = |r: &Rect| (r.y / ICON).round();
        order.sort_by(|&a, &b| {
            (row(&nodes[a]), nodes[a].x)
                .partial_cmp(&(row(&nodes[b]), nodes[b].x))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        Drawing {
            nodes,
            labels,
            edges,
            notes,
            bounds,
            order,
        }
    }

    /// The node after `from` in reading order, or before it; from nothing,
    /// the first or the last. `None` in a graph with no nodes.
    pub fn step(&self, from: Option<usize>, forward: bool) -> Option<usize> {
        let at = from.and_then(|node| self.order.iter().position(|&n| n == node));
        let next = match (at, forward) {
            (Some(i), true) => (i + 1).min(self.order.len().saturating_sub(1)),
            (Some(i), false) => i.saturating_sub(1),
            (None, true) => 0,
            (None, false) => self.order.len().saturating_sub(1),
        };
        self.order.get(next).copied()
    }
}

fn label_rect(node: &Rect, name: &str) -> Rect {
    let size = measure(name);
    Rect::new(
        node.center().x - size.w / 2.0,
        node.bottom() + LABEL_GAP,
        size.w,
        size.h,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    fn graph(kind: Kind, text: &str) -> FlowGraph {
        match read(kind, text, 2000).expect("reads") {
            Read::Graph(g) => g,
            Read::TooMany(n) => panic!("too many nodes: {n}"),
        }
    }

    const PIPELINE: &str = "<pipeline>\
        <order>\
          <hop><from>Read</from><to>Filter</to><enabled>Y</enabled></hop>\
          <hop><from>Filter</from><to>Write</to><enabled>N</enabled></hop>\
          <hop><from>Write</from><to>Rejects</to><enabled>Y</enabled></hop>\
          <hop><from>Filter</from><to>Nowhere</to><enabled>Y</enabled></hop>\
          <hop><from>Read</from><to>Read</to><enabled>Y</enabled></hop>\
        </order>\
        <transform><name>Read</name><type>TableInput</type><GUI><xloc>160</xloc><yloc>176</yloc></GUI></transform>\
        <transform><name>Filter</name><type>FilterRows</type><GUI><xloc>304</xloc><yloc>176</yloc></GUI></transform>\
        <transform><name>Write</name><type>TableOutput</type><GUI><xloc>448</xloc><yloc>176</yloc></GUI></transform>\
        <transform><name>Rejects</name><type>NotInvented</type><GUI><xloc>448</xloc><yloc>320</yloc></GUI></transform>\
        <transform_error_handling><error><source_transform>Write</source_transform>\
          <target_transform>Rejects</target_transform><is_enabled>Y</is_enabled></error></transform_error_handling>\
        <notepads><notepad><note>Loads the customers</note><xloc>160</xloc><yloc>96</yloc>\
          <width>200</width><height>30</height></notepad></notepads>\
        </pipeline>";

    #[test]
    fn a_pipeline_becomes_nodes_at_their_places_and_edges_between_them() {
        let g = graph(Kind::Pipeline, PIPELINE);
        let names: Vec<&str> = g.nodes.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, ["Read", "Filter", "Write", "Rejects"]);
        assert_eq!((g.nodes[1].x, g.nodes[1].y), (304.0, 176.0));
        assert!(!g.computed);
        let ends: Vec<(usize, usize)> = g.edges.iter().map(|e| (e.from, e.to)).collect();
        assert_eq!(ends, [(0, 1), (1, 2), (2, 3)]);
        assert_eq!(g.notes.len(), 1);
        // A pipeline's hop has no workflow flags.
        assert!(g.edges.iter().all(|e| e.flags.is_none()));
    }

    #[test]
    fn a_disabled_hop_and_an_error_hop_are_told_apart() {
        let g = graph(Kind::Pipeline, PIPELINE);
        assert_eq!((g.edges[0].style, g.edges[0].enabled), (Style::Plain, true));
        assert_eq!(
            (g.edges[1].style, g.edges[1].enabled),
            (Style::Plain, false)
        );
        assert_eq!((g.edges[2].style, g.edges[2].enabled), (Style::Error, true));
    }

    #[test]
    fn a_hop_to_a_missing_transform_is_dropped_and_counted() {
        let g = graph(Kind::Pipeline, PIPELINE);
        // The hop to "Nowhere", and the one from Read to itself.
        assert_eq!(g.dropped_hops, 2);
        assert_eq!(g.edges.len(), 3);
    }

    #[test]
    fn an_unknown_type_survives() {
        let g = graph(Kind::Pipeline, PIPELINE);
        assert_eq!(g.nodes[3].kind, "NotInvented");
    }

    #[test]
    fn every_combination_of_a_workflow_hops_flags_has_its_style() {
        let y = Some("Y");
        let n = Some("N");
        // The table of §4.3.2.
        assert_eq!(hop_style(y, y), (Style::Plain, true));
        assert_eq!(hop_style(n, y), (Style::Plain, true));
        assert_eq!(hop_style(None, y), (Style::Plain, true));
        assert_eq!(hop_style(y, n), (Style::Success, true));
        assert_eq!(hop_style(n, n), (Style::Failure, true));
        // Outside it: drawn plain, and said.
        assert_eq!(hop_style(None, n), (Style::Plain, false));
        assert_eq!(hop_style(y, None), (Style::Plain, false));
        assert_eq!(hop_style(None, None), (Style::Plain, false));
        assert_eq!(hop_style(Some("maybe"), n), (Style::Plain, false));
        assert_eq!(hop_style(y, Some("X")), (Style::Plain, false));
        // Hop writes capitals; a hand-edited file may not.
        assert_eq!(hop_style(Some("y"), Some("n")), (Style::Success, true));
    }

    #[test]
    fn a_workflow_becomes_a_graph_with_the_raw_flags_kept() {
        let g = graph(
            Kind::Workflow,
            "<workflow><actions>\
             <action><name>Start</name><type>SPECIAL</type><xloc>80</xloc><yloc>256</yloc></action>\
             <action><name>Check</name><type>FILE_EXISTS</type><xloc>272</xloc><yloc>256</yloc></action>\
             <action><name>Go</name><type>WRITE_TO_LOG</type><xloc>512</xloc><yloc>256</yloc></action>\
             <action><name>Stop</name><type>ABORT</type><xloc>272</xloc><yloc>400</yloc></action>\
             </actions><hops>\
             <hop><from>Start</from><to>Check</to><evaluation>Y</evaluation><unconditional>Y</unconditional><enabled>Y</enabled></hop>\
             <hop><from>Check</from><to>Go</to><evaluation>Y</evaluation><unconditional>N</unconditional><enabled>Y</enabled></hop>\
             <hop><from>Check</from><to>Stop</to><evaluation>N</evaluation><unconditional>N</unconditional><enabled>N</enabled></hop>\
             <hop><from>Start</from><to>Stop</to><evaluation>N</evaluation></hop>\
             </hops></workflow>",
        );
        assert_eq!(g.nodes.len(), 4);
        assert_eq!((g.nodes[3].x, g.nodes[3].y), (272.0, 400.0));
        let styles: Vec<(Style, bool)> = g.edges.iter().map(|e| (e.style, e.enabled)).collect();
        assert_eq!(
            styles,
            [
                (Style::Plain, true),
                (Style::Success, true),
                (Style::Failure, false),
                (Style::Plain, true),
            ]
        );
        let flags = g.edges[3].flags.as_ref().expect("a workflow hop's flags");
        assert_eq!(flags.evaluation.as_deref(), Some("N"));
        assert_eq!(flags.unconditional, None);
        assert!(!flags.expected);
        assert!(g.edges[1].flags.as_ref().is_some_and(|f| f.expected));
    }

    #[test]
    fn a_file_with_a_place_missing_is_laid_out_whole() {
        let g = graph(
            Kind::Pipeline,
            "<pipeline><order>\
             <hop><from>A</from><to>B</to></hop><hop><from>B</from><to>C</to></hop>\
             </order>\
             <transform><name>A</name><type>DataGrid</type><GUI><xloc>10</xloc><yloc>10</yloc></GUI></transform>\
             <transform><name>B</name><type>Dummy</type></transform>\
             <transform><name>C</name><type>Dummy</type><GUI><xloc>10</xloc><yloc>10</yloc></GUI></transform>\
             </pipeline>",
        );
        assert!(g.computed);
        assert_eq!(g.nodes.len(), 3);
        // Every node has a place of its own, and the flow runs from left
        // to right on one row.
        for (i, a) in g.nodes.iter().enumerate() {
            for b in &g.nodes[i + 1..] {
                assert!((a.x, a.y) != (b.x, b.y), "{} and {}", a.name, b.name);
            }
        }
        assert!(g.nodes[0].x < g.nodes[1].x && g.nodes[1].x < g.nodes[2].x);
        assert!(g.nodes[0].y == g.nodes[1].y && g.nodes[1].y == g.nodes[2].y);
        // Far enough apart for the squares and a name under each.
        assert!(g.nodes[1].x - g.nodes[0].x >= ICON * 3.0);
    }

    #[test]
    fn more_nodes_than_the_limit_are_counted_and_not_laid_out() {
        assert_eq!(
            read(Kind::Pipeline, PIPELINE, 3).expect("reads"),
            Read::TooMany(4)
        );
        assert!(matches!(
            read(Kind::Pipeline, PIPELINE, 4).expect("reads"),
            Read::Graph(_)
        ));
        assert!(read(Kind::Workflow, PIPELINE, 4).is_err());
    }

    #[test]
    fn the_fingerprint_follows_the_bytes() {
        assert_eq!(fingerprint(b"<pipeline/>"), fingerprint(b"<pipeline/>"));
        assert_ne!(fingerprint(b"<pipeline/>"), fingerprint(b"<pipeline />"));
    }

    #[test]
    fn the_drawing_joins_squares_at_their_edges() {
        let g = graph(Kind::Pipeline, PIPELINE);
        let d = Drawing::of(&g);
        assert_eq!(d.nodes[0], Rect::new(160.0, 176.0, ICON, ICON));
        // Read to Filter: out of Read's right side, into Filter's left,
        // on the squares' middle line.
        let line = &d.edges[0];
        assert_eq!(line.first().map(|p| (p.x, p.y)), Some((192.0, 192.0)));
        assert_eq!(line.last().map(|p| (p.x, p.y)), Some((304.0, 192.0)));
        // Write to Rejects, below it: bottom to top.
        let down = &d.edges[2];
        assert_eq!(down.first().map(|p| (p.x, p.y)), Some((464.0, 208.0)));
        assert_eq!(down.last().map(|p| (p.x, p.y)), Some((464.0, 320.0)));
    }

    #[test]
    fn the_bounds_hold_the_squares_their_names_and_the_notes() {
        let g = graph(Kind::Pipeline, PIPELINE);
        let d = Drawing::of(&g);
        for (rect, label) in d.nodes.iter().zip(&d.labels) {
            for r in [*rect, *label] {
                assert!(d.bounds.x <= r.x && r.right() <= d.bounds.right());
                assert!(d.bounds.y <= r.y && r.bottom() <= d.bounds.bottom());
            }
        }
        let note = &d.notes[0];
        assert_eq!((note.x, note.y, note.w), (160.0, 96.0, 200.0));
        assert!(note.h >= 30.0);
        assert!(d.bounds.y <= note.y);
        // The name is centred under its square.
        let label = d.labels[0];
        assert_eq!(label.center().x, d.nodes[0].center().x);
        assert_eq!(label.y, d.nodes[0].bottom() + LABEL_GAP);
    }

    #[test]
    fn a_note_grows_to_hold_its_text() {
        let g = FlowGraph {
            notes: vec![Note {
                text: "one line that is much longer than the box the file gave it".into(),
                x: 0.0,
                y: 0.0,
                w: 120.0,
                h: 20.0,
            }],
            ..Default::default()
        };
        let d = Drawing::of(&g);
        let rect = &d.notes[0];
        // Its one line is kept as one line, and the box is widened for it.
        assert!(rect.w > 120.0);
        assert!(rect.h > 20.0);
        assert_eq!(d.bounds, *rect);
        // Two lines are twice as tall as one.
        assert_eq!(measure("a\nb").h, measure("a").h * 2.0);
        assert_eq!(measure("abcd").w, measure("ab\ncd").w * 2.0);
    }

    #[test]
    fn reading_order_is_by_row_then_left_to_right() {
        let g = graph(Kind::Pipeline, PIPELINE);
        let d = Drawing::of(&g);
        // Read, Filter and Write on one row, Rejects under Write.
        assert_eq!(d.order, [0, 1, 2, 3]);
        assert_eq!(d.step(None, true), Some(0));
        assert_eq!(d.step(None, false), Some(3));
        assert_eq!(d.step(Some(1), true), Some(2));
        assert_eq!(d.step(Some(1), false), Some(0));
        // The ends hold.
        assert_eq!(d.step(Some(3), true), Some(3));
        assert_eq!(d.step(Some(0), false), Some(0));
        assert_eq!(Drawing::default().step(None, true), None);
    }

    #[test]
    fn nodes_a_few_pixels_off_a_row_still_read_as_that_row() {
        let node = |name: &str, x: f32, y: f32| Node {
            name: name.into(),
            kind: String::new(),
            x,
            y,
            description: String::new(),
            fields: Fields::default(),
        };
        let g = FlowGraph {
            // Placed by hand, off Hop's grid: b sits four pixels higher.
            nodes: vec![
                node("c", 400.0, 180.0),
                node("a", 100.0, 180.0),
                node("b", 250.0, 176.0),
            ],
            ..Default::default()
        };
        assert_eq!(Drawing::of(&g).order, [1, 2, 0]);
    }

    #[test]
    fn an_edge_goes_through_its_waypoints() {
        let mut g = graph(Kind::Pipeline, PIPELINE);
        g.edges[0].via = vec![Point { x: 250.0, y: 120.0 }];
        let d = Drawing::of(&g);
        assert!(d.edges[0].iter().any(|p| (p.x, p.y) == (250.0, 120.0)));
        assert_eq!(d.edges[0].len(), 3);
    }
}
