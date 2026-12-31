//! Hop's design files (docs/tools/etl.md §4.3): the file kind, and a file's
//! outline - the names and types of its transforms or actions and how many
//! hops join them - which is what the tree, the item page and Search read.
//! The whole file, with positions, hops and notes, is read by `pipeline`
//! and `workflow` for the canvas (`crate::graph`).

pub mod pipeline;
pub mod workflow;

use serde::{Deserialize, Serialize};

use crate::fields::{self, Fields};

/// A pipeline (`.hpl`) or a workflow (`.hwf`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Pipeline,
    Workflow,
}

impl Kind {
    /// The kind a file's extension says it is, whatever its case.
    pub fn of(path: &str) -> Option<Kind> {
        let ext = path.rsplit_once('.')?.1;
        if ext.eq_ignore_ascii_case("hpl") {
            Some(Kind::Pipeline)
        } else if ext.eq_ignore_ascii_case("hwf") {
            Some(Kind::Workflow)
        } else {
            None
        }
    }
}

/// One transform of a pipeline or one action of a workflow: its name and
/// its Hop type (`FilterRows`, `FILE_EXISTS`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Node {
    pub name: String,
    pub kind: String,
}

/// What a file holds, without its drawing.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Outline {
    pub nodes: Vec<Node>,
    pub hops: usize,
}

/// A transform or an action as its file has it: its name, its Hop type,
/// and where the designer put it - `None` when the file does not say.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Placed {
    pub name: String,
    pub kind: String,
    pub at: Option<(f32, f32)>,
    pub description: String,
    /// The type's own fields, read generically (§4.4), with the secret
    /// rules applied while they are read (§6).
    pub fields: Fields,
}

/// A notepad: its text and where it sits. A size the file does not give
/// is zero, and the drawing works one out from the text.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Note {
    pub text: String,
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

/// `parent`'s own child element `tag`.
fn child<'a, 'i>(parent: roxmltree::Node<'a, 'i>, tag: &str) -> Option<roxmltree::Node<'a, 'i>> {
    parent.children().find(|c| c.has_tag_name(tag))
}

/// The text of `parent`'s own child element `tag`, trimmed. Only a direct
/// child counts: a transform's fields carry `<name>` and `<type>` of their
/// own further down.
fn child_text(parent: roxmltree::Node, tag: &str) -> String {
    child(parent, tag)
        .and_then(|c| c.text())
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// The text of `parent`'s child `tag` as it is written, or `None` when the
/// element is missing or empty.
fn child_raw(parent: roxmltree::Node, tag: &str) -> Option<String> {
    let text = child_text(parent, tag);
    (!text.is_empty()).then_some(text)
}

fn child_number(parent: roxmltree::Node, tag: &str) -> Option<f32> {
    child_text(parent, tag)
        .parse::<f32>()
        .ok()
        .filter(|n| n.is_finite())
}

/// `<xloc>` and `<yloc>` under `holder`, when both are there and numbers.
fn location(holder: roxmltree::Node) -> Option<(f32, f32)> {
    Some((child_number(holder, "xloc")?, child_number(holder, "yloc")?))
}

/// A hop or an error handler is on unless its flag says `N`: a missing
/// flag is Hop's default, which is on.
fn is_on(parent: roxmltree::Node, tag: &str) -> bool {
    !child_text(parent, tag).eq_ignore_ascii_case("N")
}

/// The file's `<notepads>`. Older files spell the height `heigth`.
fn notes(root: roxmltree::Node) -> Vec<Note> {
    child(root, "notepads")
        .into_iter()
        .flat_map(|holder| holder.children())
        .filter(|c| c.has_tag_name("notepad"))
        .filter_map(|n| {
            let text = child_text(n, "note");
            // A note with no place of its own is still read: at the origin.
            let (x, y) = location(n).unwrap_or((0.0, 0.0));
            (!text.is_empty()).then(|| Note {
                text,
                x,
                y,
                w: child_number(n, "width").unwrap_or(0.0),
                h: child_number(n, "height")
                    .or_else(|| child_number(n, "heigth"))
                    .unwrap_or(0.0),
            })
        })
        .collect()
}

/// Parse `text` and hand its root element to `read`, after checking that
/// the root is `<root_tag>`. A file that is not XML, or not of its kind,
/// is an error that carries the line.
fn with_root<T>(
    text: &str,
    root_tag: &str,
    read: impl FnOnce(roxmltree::Node) -> T,
) -> Result<T, String> {
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}'))
        // A parser's message can quote the file: no encoded password in it (§6).
        .map_err(|e| crate::secrets::redact(&e.to_string()))?;
    let root = doc.root_element();
    if !root.has_tag_name(root_tag) {
        return Err(format!(
            "the root element is <{}>, not <{root_tag}>",
            root.tag_name().name()
        ));
    }
    Ok(read(root))
}

/// The transforms of a pipeline (under its root) or the actions of a
/// workflow (under its `<actions>`), in the file's order.
fn node_elements<'a, 'i>(
    kind: Kind,
    root: roxmltree::Node<'a, 'i>,
) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    let (holder, tag) = match kind {
        Kind::Pipeline => (Some(root), "transform"),
        Kind::Workflow => (child(root, "actions"), "action"),
    };
    holder
        .into_iter()
        .flat_map(|h| h.children())
        .filter(move |c| c.has_tag_name(tag))
}

/// The `<hop>` elements under `root`'s `<holder>`.
fn hop_elements<'a, 'i>(
    root: roxmltree::Node<'a, 'i>,
    holder: &str,
) -> impl Iterator<Item = roxmltree::Node<'a, 'i>> {
    child(root, holder)
        .into_iter()
        .flat_map(|h| h.children())
        .filter(|c| c.has_tag_name("hop"))
}

/// Every named transform or action of the file, in its order, each with
/// its place: under `<GUI>` in a pipeline, on the action itself in a
/// workflow. A node with no name is left out, as in the outline: nothing
/// can point at it.
fn placed_nodes(kind: Kind, root: roxmltree::Node) -> Vec<Placed> {
    node_elements(kind, root)
        .map(|n| Placed {
            name: child_text(n, "name"),
            kind: child_text(n, "type"),
            at: match kind {
                Kind::Pipeline => child(n, "GUI").and_then(location),
                Kind::Workflow => location(n),
            },
            description: crate::secrets::redact(&child_text(n, "description")),
            // What the header and the canvas already show is left out.
            fields: fields::from_xml(
                n,
                match kind {
                    Kind::Pipeline => &["name", "type", "description", "GUI"],
                    Kind::Workflow => &["name", "type", "description", "xloc", "yloc"],
                },
            ),
        })
        .filter(|n| !n.name.is_empty())
        .collect()
}

/// Read a file's outline. An unknown element is ignored and an unknown
/// type is kept (§8.3); a node with no name is left out, as nothing can
/// point at it. A file that is not XML, or not of its kind, is an error
/// that carries the line.
pub fn outline(kind: Kind, text: &str) -> Result<Outline, String> {
    outline_and_uses(kind, text, &[]).map(|(outline, _)| outline)
}

/// The outline, and the tables the file's transforms or actions use, in
/// one reading (§4.6a).
pub fn outline_and_uses(
    kind: Kind,
    text: &str,
    variables: &[crate::project::Variable],
) -> Result<(Outline, crate::lineage::Uses), String> {
    let (root_tag, hops_tag) = match kind {
        Kind::Pipeline => ("pipeline", "order"),
        Kind::Workflow => ("workflow", "hops"),
    };
    with_root(text, root_tag, |root| {
        let mut uses = crate::lineage::Uses::default();
        for n in node_elements(kind, root) {
            crate::lineage::read(kind, n, variables, &mut uses);
        }
        let outline = Outline {
            nodes: node_elements(kind, root)
                .map(|c| Node {
                    name: child_text(c, "name"),
                    kind: child_text(c, "type"),
                })
                .filter(|n| !n.name.is_empty())
                .collect(),
            hops: hop_elements(root, hops_tag).count(),
        };
        (outline, uses)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_kind_is_read_from_the_extension() {
        assert_eq!(Kind::of("staging/load.hpl"), Some(Kind::Pipeline));
        assert_eq!(Kind::of("Nightly.HWF"), Some(Kind::Workflow));
        assert_eq!(Kind::of("notes.txt"), None);
        assert_eq!(Kind::of("hpl"), None);
    }

    #[test]
    fn a_pipelines_outline_is_its_own_transforms_and_hops() {
        let text = r#"<?xml version="1.0" encoding="UTF-8"?>
<!-- a licence header -->
<pipeline>
  <info><name>load</name></info>
  <order>
    <hop><from>Test Data</from><to>id = 4?</to><enabled>Y</enabled></hop>
    <hop><from>id = 4?</from><to>Abort</to><enabled>N</enabled></hop>
  </order>
  <transform>
    <name>Test Data</name>
    <type>DataGrid</type>
    <fields><field><name>id</name><type>Integer</type></field></fields>
    <GUI><xloc>160</xloc><yloc>96</yloc></GUI>
  </transform>
  <transform><name>id = 4?</name><type>FilterRows</type></transform>
  <transform><name> Abort </name><type>SomethingNew</type><future/></transform>
  <transform><type>Nameless</type></transform>
</pipeline>"#;
        let o = outline(Kind::Pipeline, text).expect("parses");
        let names: Vec<_> = o
            .nodes
            .iter()
            .map(|n| (n.name.as_str(), n.kind.as_str()))
            .collect();
        assert_eq!(
            names,
            [
                ("Test Data", "DataGrid"),
                ("id = 4?", "FilterRows"),
                ("Abort", "SomethingNew")
            ],
            "a field's own <name> is not a transform; an unknown type is kept; a nameless one left out"
        );
        assert_eq!(o.hops, 2);
    }

    #[test]
    fn a_workflows_outline_is_its_actions_and_hops() {
        let text = r#"<workflow>
  <name>nightly</name>
  <actions>
    <action><name>Start</name><type>SPECIAL</type><xloc>80</xloc></action>
    <action><filename>${PROJECT_HOME}/x</filename><name>x exists?</name><type>FILE_EXISTS</type></action>
  </actions>
  <hops>
    <hop><from>Start</from><to>x exists?</to><unconditional>Y</unconditional></hop>
  </hops>
</workflow>"#;
        let o = outline(Kind::Workflow, text).expect("parses");
        assert_eq!(o.nodes.len(), 2);
        assert_eq!(o.nodes[1].name, "x exists?");
        assert_eq!(o.nodes[1].kind, "FILE_EXISTS");
        assert_eq!(o.hops, 1);
        // No actions and no hops is an empty workflow, not an error.
        assert_eq!(
            outline(Kind::Workflow, "<workflow/>"),
            Ok(Outline::default())
        );
    }

    #[test]
    fn a_broken_file_says_where_and_the_wrong_kind_says_so() {
        let e = outline(Kind::Pipeline, "<pipeline>\n  <transform>\n</pipeline>").expect_err("bad");
        assert!(
            e.contains("2:") || e.contains("3:"),
            "the line is said: {e}"
        );
        let e = outline(Kind::Pipeline, "<workflow/>").expect_err("wrong kind");
        assert!(e.contains("<workflow>") && e.contains("<pipeline>"), "{e}");
        assert!(outline(Kind::Workflow, "").is_err());
    }
}
