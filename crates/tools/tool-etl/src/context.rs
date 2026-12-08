//! What the AI assistant is told (docs/tools/etl.md §4.7): the project,
//! the file on screen with its nodes' names and types, and the selected
//! node's fields - never a masked value and never an encoded password (§6).

use crate::fields::Value;
use crate::graph::{FlowGraph, Node};
use crate::hopfile::Kind;

/// The most nodes named and fields given; a larger file is cut and says so.
const MAX_NODES: usize = 200;
const MAX_FIELDS: usize = 80;
/// The most characters of one field's value.
const MAX_VALUE: usize = 300;

/// The assistant's context. `file` is the one on screen (its path from
/// the project, its kind and its graph) and `selected` its selected node.
pub fn assistant(
    project: &str,
    counts: Option<(usize, usize)>,
    file: Option<(&str, Kind, &FlowGraph)>,
    selected: Option<&Node>,
) -> String {
    let mut out = format!("Apache Hop project: {project}");
    if let Some((pipelines, workflows)) = counts {
        out.push_str(&format!(", {pipelines} pipelines, {workflows} workflows"));
    }
    if let Some((path, kind, graph)) = file {
        let (what, nodes) = match kind {
            Kind::Pipeline => ("Pipeline", "Transforms"),
            Kind::Workflow => ("Workflow", "Actions"),
        };
        out.push_str(&format!("\n{what}: {path}\n{nodes} (name: type):"));
        for node in graph.nodes.iter().take(MAX_NODES) {
            out.push_str(&format!("\n- {}: {}", node.name, node.kind));
        }
        if graph.nodes.len() > MAX_NODES {
            out.push_str(&format!("\n- and {} more", graph.nodes.len() - MAX_NODES));
        }
    }
    if let Some(node) = selected {
        out.push_str(&format!("\nSelected: {} ({})", node.name, node.kind));
        if !node.description.is_empty() {
            out.push_str(&format!("\nDescription: {}", node.description));
        }
        // A secret's value and a withheld one are left out, with their keys.
        let shown = node.fields.list.iter().filter_map(|f| match &f.value {
            Value::Text(text) if !f.secret => Some((f.key.as_str(), text.as_str())),
            _ => None,
        });
        for (key, text) in shown.take(MAX_FIELDS) {
            let cut: String = text.chars().take(MAX_VALUE).collect();
            out.push_str(&format!("\n  {key} = {cut}"));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::graph::{self, Read};

    #[test]
    fn the_context_names_the_nodes_and_gives_no_secret() {
        let text = r#"<pipeline>
  <transform><name>Read</name><type>TableInput</type>
    <connection>warehouse</connection>
    <sql>SELECT id FROM customers</sql>
    <api_token>plain-token-value</api_token>
    <password>Encrypted 2be98afc86aa7f2e4cb79ce10df81abdc</password>
    <GUI><xloc>10</xloc><yloc>10</yloc></GUI></transform>
  <transform><name>Write</name><type>TableOutput</type><GUI><xloc>90</xloc><yloc>10</yloc></GUI></transform>
</pipeline>"#;
        let Ok(Read::Graph(g)) = graph::read(Kind::Pipeline, text, 100) else {
            panic!("a graph");
        };
        let c = assistant(
            "Sales ETL",
            Some((3, 1)),
            Some(("staging/load.hpl", Kind::Pipeline, &g)),
            g.nodes.first(),
        );
        assert!(c.contains("Sales ETL, 3 pipelines, 1 workflows"), "{c}");
        assert!(
            c.contains("- Read: TableInput") && c.contains("- Write: TableOutput"),
            "{c}"
        );
        assert!(c.contains("sql = SELECT id FROM customers"), "{c}");
        assert!(
            !c.contains("plain-token-value"),
            "a masked value is left out: {c}"
        );
        assert!(!c.contains("api_token"), "{c}");
        assert!(!c.contains("2be98afc") && !c.contains("Encrypted"), "{c}");
        // With nothing on screen, the project alone.
        assert_eq!(
            assistant("Sales ETL", None, None, None),
            "Apache Hop project: Sales ETL"
        );
    }
}
