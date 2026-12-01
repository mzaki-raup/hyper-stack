//! Hop's design files (docs/tools/etl.md §4.3): the file kind, and a file's
//! outline - the names and types of its transforms or actions and how many
//! hops join them - which is what the tree, the item page and Search read.
//! The whole graph, with positions and hop styles, comes with the canvas
//! (FEAT-0140).

use serde::{Deserialize, Serialize};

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

/// The text of `parent`'s own child element `tag`, trimmed. Only a direct
/// child counts: a transform's fields carry `<name>` and `<type>` of their
/// own further down.
fn child_text(parent: roxmltree::Node, tag: &str) -> String {
    parent
        .children()
        .find(|c| c.has_tag_name(tag))
        .and_then(|c| c.text())
        .unwrap_or_default()
        .trim()
        .to_string()
}

/// Read a file's outline. An unknown element is ignored and an unknown
/// type is kept (§8.3); a node with no name is left out, as nothing can
/// point at it. A file that is not XML, or not of its kind, is an error
/// that carries the line.
pub fn outline(kind: Kind, text: &str) -> Result<Outline, String> {
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}'))
        .map_err(|e| e.to_string())?;
    let root = doc.root_element();
    let (root_tag, node_tag, hops_tag) = match kind {
        Kind::Pipeline => ("pipeline", "transform", "order"),
        Kind::Workflow => ("workflow", "action", "hops"),
    };
    if !root.has_tag_name(root_tag) {
        return Err(format!(
            "the root element is <{}>, not <{root_tag}>",
            root.tag_name().name()
        ));
    }
    // A pipeline's transforms sit under the root; a workflow's actions
    // under its <actions>.
    let holder = match kind {
        Kind::Pipeline => Some(root),
        Kind::Workflow => root.children().find(|c| c.has_tag_name("actions")),
    };
    let nodes = holder
        .map(|h| {
            h.children()
                .filter(|c| c.has_tag_name(node_tag))
                .map(|c| Node {
                    name: child_text(c, "name"),
                    kind: child_text(c, "type"),
                })
                .filter(|n| !n.name.is_empty())
                .collect()
        })
        .unwrap_or_default();
    let hops = root
        .children()
        .find(|c| c.has_tag_name(hops_tag))
        .map(|h| h.children().filter(|c| c.has_tag_name("hop")).count())
        .unwrap_or(0);
    Ok(Outline { nodes, hops })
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
