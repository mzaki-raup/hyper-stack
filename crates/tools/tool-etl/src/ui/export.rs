//! Export SVG (docs/tools/etl.md §4.3.3): the canvas's own geometry as an
//! `hs-diagram` scene, written by `hs_diagram::export::svg`, so the file
//! has every square, name, hop and note where the screen has it. The file
//! is drawn for a white page whatever the app's theme, and a node is its
//! square in its class's colour: the scene has no pictures to carry.

use egui::Color32;
use hs_diagram::model::{NodeKind, Style as Ink};
use hs_diagram::{Point, Prim, Scene, Size};
use hs_ui::theme::Theme;

use super::canvas::{Built, edge_colour};
use crate::graph::{LABEL_FONT, Style};

/// Around the drawing, on the page.
const MARGIN: f32 = 24.0;

fn hex(c: Color32) -> String {
    format!("#{:02x}{:02x}{:02x}", c.r(), c.g(), c.b())
}

/// `c` at `share` over white: a square's fill under its border.
fn tint(c: Color32, share: f32) -> Color32 {
    let mix = |v: u8| (255.0 - (255.0 - f32::from(v)) * share).round() as u8;
    Color32::from_rgb(mix(c.r()), mix(c.g()), mix(c.b()))
}

fn small() -> Ink {
    Ink {
        font_size: Some(LABEL_FONT),
        ..Default::default()
    }
}

/// The drawing as a scene: notes under hops under nodes, as on screen.
/// `kind_colour` is the colour of a node with no picture of its own.
pub(crate) fn scene(built: &Built, kind_colour: Color32) -> Scene {
    let theme = Theme::light();
    let (graph, drawing) = (&built.graph, &built.drawing);
    let bounds = drawing.bounds;
    let mut scene = Scene::new(Size::new(bounds.w + MARGIN * 2.0, bounds.h + MARGIN * 2.0));
    for (rect, note) in drawing.notes.iter().zip(&graph.notes) {
        scene.push(Prim::Shape {
            rect: *rect,
            kind: NodeKind::Note,
            label: note.text.clone(),
            style: small(),
        });
    }
    for (i, (edge, line)) in graph.edges.iter().zip(&drawing.edges).enumerate() {
        if line.len() < 2 {
            continue;
        }
        scene.push(Prim::Line {
            points: line.clone(),
            dashed: !edge.enabled,
            dotted: false,
            arrow_start: false,
            arrow_end: true,
            style: Ink {
                // A plain hop keeps the writer's own grey.
                stroke: (edge.style != Style::Plain).then(|| hex(edge_colour(&theme, edge.style))),
                ..Default::default()
            },
            edge_id: Some(i.to_string()),
        });
        if !edge.label.is_empty() {
            let (a, b) = (line[line.len() / 2 - 1], line[line.len() / 2]);
            scene.push(Prim::Text {
                at: Point {
                    x: (a.x + b.x) / 2.0,
                    y: (a.y + b.y) / 2.0,
                },
                label: edge.label.clone(),
                boxed: true,
                style: small(),
                edge_id: Some(i.to_string()),
            });
        }
    }
    for (i, node) in graph.nodes.iter().enumerate() {
        let colour = built.pictures[i].colour(kind_colour);
        scene.push(Prim::Shape {
            rect: drawing.nodes[i],
            kind: NodeKind::Process,
            label: String::new(),
            style: Ink {
                fill: Some(hex(tint(colour, 0.16))),
                stroke: Some(hex(colour)),
                radius: Some(6.0),
                ..Default::default()
            },
        });
        scene.push(Prim::Text {
            at: drawing.labels[i].center(),
            label: node.name.clone(),
            boxed: false,
            style: small(),
            edge_id: None,
        });
    }
    scene.translate(MARGIN - bounds.x, MARGIN - bounds.y);
    scene
}

pub(crate) fn svg(built: &Built, kind_colour: Color32) -> String {
    hs_diagram::export::svg(&scene(built, kind_colour), Some("#ffffff"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hopfile::Kind;
    use crate::ui::canvas::tests::built;

    const WORKFLOW: &str = "<workflow><actions>\
        <action><name>Start</name><type>SPECIAL</type><xloc>80</xloc><yloc>256</yloc></action>\
        <action><name>Exists &amp; ready?</name><type>FILE_EXISTS</type><xloc>272</xloc><yloc>256</yloc></action>\
        <action><name>Go</name><type>WRITE_TO_LOG</type><xloc>512</xloc><yloc>256</yloc></action>\
        <action><name>Stop</name><type>ABORT</type><xloc>272</xloc><yloc>400</yloc></action>\
        </actions><hops>\
        <hop><from>Start</from><to>Exists &amp; ready?</to><evaluation>Y</evaluation><unconditional>Y</unconditional><enabled>Y</enabled></hop>\
        <hop><from>Exists &amp; ready?</from><to>Go</to><evaluation>Y</evaluation><unconditional>N</unconditional><enabled>Y</enabled></hop>\
        <hop><from>Exists &amp; ready?</from><to>Stop</to><evaluation>N</evaluation><unconditional>N</unconditional><enabled>N</enabled></hop>\
        </hops><notepads><notepad><note>Stops when the file is missing.</note>\
        <xloc>80</xloc><yloc>32</yloc><width>300</width><height>40</height></notepad></notepads></workflow>";

    #[test]
    fn the_scene_has_every_node_hop_and_note_inside_its_page() {
        let b = built(Kind::Workflow, WORKFLOW);
        let scene = scene(&b, Color32::GRAY);
        let shapes = scene
            .prims
            .iter()
            .filter(|p| matches!(p, Prim::Shape { .. }))
            .count();
        let lines = scene
            .prims
            .iter()
            .filter(|p| matches!(p, Prim::Line { .. }))
            .count();
        // Four squares and the note; three hops.
        assert_eq!((shapes, lines), (5, 3));
        let rects: Vec<hs_diagram::Rect> = scene
            .prims
            .iter()
            .filter_map(|p| match p {
                Prim::Shape { rect, .. } => Some(*rect),
                _ => None,
            })
            .collect();
        for r in &rects {
            assert!(r.x >= MARGIN && r.y >= MARGIN, "{r:?}");
            assert!(r.right() <= scene.size.w - MARGIN && r.bottom() <= scene.size.h - MARGIN);
        }
        // The leftmost and the topmost shape sit at the margin: the note,
        // which starts where the first square does and above them all.
        let left = rects.iter().map(|r| r.x).fold(f32::INFINITY, f32::min);
        let top = rects.iter().map(|r| r.y).fold(f32::INFINITY, f32::min);
        assert_eq!((left, top), (MARGIN, MARGIN));
    }

    #[test]
    fn the_svg_names_the_nodes_and_tells_the_hops_apart() {
        let b = built(Kind::Workflow, WORKFLOW);
        let svg = svg(&b, Color32::GRAY);
        assert!(svg.starts_with("<svg "));
        for name in ["Start", "Exists &amp; ready?", "Go", "Stop"] {
            assert!(svg.contains(name), "{name}");
        }
        assert!(svg.contains("Stops when the file is missing."));
        assert_eq!(svg.matches("<polyline").count(), 3);
        // The disabled hop is dashed, and only it.
        let dashed = svg
            .lines()
            .filter(|l| l.starts_with("<polyline") && l.contains("stroke-dasharray"))
            .count();
        assert_eq!(dashed, 1);
        // The success and the failure path wear the light theme's colours.
        let theme = Theme::light();
        assert!(svg.contains(&hex(edge_colour(&theme, Style::Success))));
        assert!(svg.contains(&hex(edge_colour(&theme, Style::Failure))));
    }

    #[test]
    fn a_hops_label_and_waypoints_reach_the_file() {
        let mut b = built(Kind::Workflow, WORKFLOW);
        b.graph.edges[0].label = "always".into();
        b.graph.edges[0].via = vec![Point { x: 180.0, y: 200.0 }];
        b.drawing = crate::graph::Drawing::of(&b.graph);
        let svg = svg(&b, Color32::GRAY);
        assert!(svg.contains(">always<"));
        let scene = scene(&b, Color32::GRAY);
        let through = scene.prims.iter().any(|p| match p {
            Prim::Line { points, .. } => points.len() == 3,
            _ => false,
        });
        assert!(through, "the hop goes through its waypoint");
    }

    #[test]
    fn a_tint_is_the_colour_thinned_over_white() {
        assert_eq!(tint(Color32::BLACK, 0.0), Color32::WHITE);
        assert_eq!(tint(Color32::BLACK, 1.0), Color32::BLACK);
        assert_eq!(hex(Color32::from_rgb(0x3b, 0x82, 0xf6)), "#3b82f6");
    }
}
