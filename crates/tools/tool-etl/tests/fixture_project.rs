//! The walk, the search index and the tree together, over a part of Apache
//! Hop's own samples project (`tests/fixtures/README.md`): what a tab does
//! when it opens a project, without the screen.

use std::collections::HashSet;
use std::path::PathBuf;

use tool_etl::graph::{self, Drawing, FlowGraph, Read, Style};
use tool_etl::hopfile::Kind;
use tool_etl::project::{absolute, walk};
use tool_etl::search::Index;
use tool_etl::tree::{Labels, Pick, Row, Tree};

fn samples() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/samples")
}

fn tree_of(w: &tool_etl::project::Walk) -> Tree {
    let kind = |folder: &str| folder.to_string();
    Tree::build(
        w,
        &Labels {
            pipelines: "Pipelines".into(),
            workflows: "Workflows".into(),
            metadata: "Metadata".into(),
            variables: "Variables".into(),
            kind: &kind,
        },
    )
}

fn labels(tree: &Tree, rows: &[Row]) -> Vec<String> {
    rows.iter()
        .map(|r| format!("{}{}", "  ".repeat(r.depth), tree.nodes[r.node].label))
        .collect()
}

#[test]
fn hops_samples_are_walked_and_every_file_has_its_outline() {
    let root = samples();
    let w = walk(&root, &|| false).expect("walks");
    assert!(w.config.found, "project-config.json is read");
    assert_eq!(w.config.metadata_folder, root.join("metadata"));
    assert_eq!(
        w.pipelines,
        [
            "transforms/abort-basic.hpl",
            "workflows/parallel/sample-pipeline.hpl"
        ]
    );
    assert_eq!(
        w.workflows,
        [
            "actions/abort.hwf",
            "workflows/parallel/parallel-workflow.hwf"
        ]
    );
    assert_eq!(
        w.metadata,
        [
            ("pipeline-run-configuration".to_string(), 1),
            ("workflow-run-configuration".to_string(), 1),
        ]
    );

    let index = Index::build(&root, &w, 16, &|| false, &|_, _| {}).expect("indexes");
    for file in index.files() {
        assert!(file.problem.is_none(), "{}: {:?}", file.path, file.problem);
        assert!(!file.outline.nodes.is_empty(), "{}", file.path);
    }
    let pipeline = index.get("transforms/abort-basic.hpl").expect("the file");
    assert_eq!(pipeline.kind, Kind::Pipeline);
    assert_eq!(
        pipeline
            .outline
            .nodes
            .iter()
            .map(|n| (n.name.as_str(), n.kind.as_str()))
            .collect::<Vec<_>>(),
        [
            ("Test Data", "DataGrid"),
            ("id = 4?", "FilterRows"),
            ("Abort", "Abort")
        ],
        "a field's own <name> and <type> are not a transform's"
    );
    assert_eq!(pipeline.outline.hops, 2);
    let workflow = index.get("actions/abort.hwf").expect("the file");
    assert_eq!(workflow.kind, Kind::Workflow);
    assert_eq!(
        workflow
            .outline
            .nodes
            .iter()
            .map(|n| n.name.as_str())
            .collect::<Vec<_>>(),
        ["Start", "project-config.json exists?", "Continue", "Abort"]
    );
    assert_eq!(workflow.outline.nodes[1].kind, "FILE_EXISTS");
    assert_eq!(workflow.outline.hops, 3);
}

#[test]
fn search_finds_a_sample_by_its_name_and_by_a_transform_or_an_action_in_it() {
    let root = samples();
    let w = walk(&root, &|| false).expect("walks");
    let index = Index::build(&root, &w, 16, &|| false, &|_, _| {}).expect("indexes");
    let found = |q: &str| {
        index
            .search(q, 100)
            .0
            .iter()
            .map(|h| {
                let f = &index.files()[h.file];
                (
                    f.path.clone(),
                    h.node.map(|n| f.outline.nodes[n].name.clone()),
                )
            })
            .collect::<Vec<_>>()
    };
    assert_eq!(
        found("abort"),
        [
            ("transforms/abort-basic.hpl".to_string(), None),
            ("actions/abort.hwf".to_string(), None),
            (
                "transforms/abort-basic.hpl".to_string(),
                Some("Abort".to_string())
            ),
            ("actions/abort.hwf".to_string(), Some("Abort".to_string())),
        ],
        "the files by name, then the transform and the action"
    );
    assert_eq!(
        found("write to log"),
        [
            (
                "workflows/parallel/parallel-workflow.hwf".to_string(),
                Some("Write to log 1".to_string())
            ),
            (
                "workflows/parallel/parallel-workflow.hwf".to_string(),
                Some("Write to log 2".to_string())
            ),
        ]
    );
    // A field's name inside a transform is not found: only nodes are.
    assert!(found("desc").is_empty());
}

#[test]
fn the_samples_tree_reveals_a_deep_file_and_a_filter_narrows_it() {
    let root = samples();
    let w = walk(&root, &|| false).expect("walks");
    let tree = tree_of(&w);
    let mut open: HashSet<String> = tree.open_at_first();
    // A pick deep in the tree is revealed by opening what is above it.
    let deep = tree
        .find(&Pick::File("workflows/parallel/sample-pipeline.hpl".into()))
        .expect("the file");
    tree.reveal(deep, &mut open);
    assert_eq!(
        labels(&tree, &tree.rows(&open, "")),
        [
            "Pipelines",
            "  transforms",
            "  workflows",
            "    parallel",
            "      sample-pipeline.hpl",
            "Workflows",
            "  actions",
            "  workflows",
            "Metadata",
            "  pipeline-run-configuration",
            "  workflow-run-configuration",
            "Variables",
        ]
    );
    assert_eq!(
        labels(&tree, &tree.rows(&HashSet::new(), "parallel")),
        [
            "Workflows",
            "  workflows",
            "    parallel",
            "      parallel-workflow.hwf"
        ],
        "the folder named parallel is not a match; the file is"
    );
}

/// A sample's graph, read as the canvas reads it.
fn graph_of(path: &str) -> FlowGraph {
    let kind = Kind::of(path).expect("a pipeline or a workflow");
    let text = std::fs::read_to_string(absolute(&samples(), path)).expect("reads");
    match graph::read(kind, &text, 2000).expect("parses") {
        Read::Graph(g) => g,
        Read::TooMany(n) => panic!("{path}: {n} nodes"),
    }
}

#[test]
fn every_sample_reads_into_a_graph_drawn_where_its_designer_put_it() {
    let root = samples();
    let w = walk(&root, &|| false).expect("walks");
    let index = Index::build(&root, &w, 16, &|| false, &|_, _| {}).expect("indexes");
    for file in index.files() {
        let g = graph_of(&file.path);
        // The canvas and the list under it name the same nodes.
        assert_eq!(
            g.nodes.iter().map(|n| &n.name).collect::<Vec<_>>(),
            file.outline
                .nodes
                .iter()
                .map(|n| &n.name)
                .collect::<Vec<_>>(),
            "{}",
            file.path
        );
        assert_eq!(g.edges.len(), file.outline.hops, "{}", file.path);
        assert_eq!(g.dropped_hops, 0, "{}", file.path);
        assert!(!g.computed, "{}: Hop's files carry their places", file.path);
        let d = Drawing::of(&g);
        assert!(d.edges.iter().all(|line| line.len() >= 2), "{}", file.path);
        assert!(d.bounds.w > 0.0 && d.bounds.h > 0.0, "{}", file.path);
    }
}

#[test]
fn the_abort_samples_are_drawn_as_hop_draws_them() {
    // The pipeline: three transforms in a row at the file's coordinates.
    let p = graph_of("transforms/abort-basic.hpl");
    let places: Vec<(&str, f32, f32)> = p
        .nodes
        .iter()
        .map(|n| (n.name.as_str(), n.x, n.y))
        .collect();
    assert_eq!(
        places,
        [
            ("Test Data", 160.0, 176.0),
            ("id = 4?", 304.0, 176.0),
            ("Abort", 432.0, 176.0)
        ]
    );
    assert!(p.edges.iter().all(|e| e.style == Style::Plain && e.enabled));
    assert_eq!(p.notes.len(), 1);
    assert!(p.notes[0].text.starts_with("Aborts this pipeline"));
    // The old spelling of the height is read.
    assert_eq!((p.notes[0].w, p.notes[0].h), (388.0, 27.0));

    // The workflow: Start goes on unconditionally, the check has a success
    // path and a failure path.
    let w = graph_of("actions/abort.hwf");
    let hop = |from: &str, to: &str| {
        w.edges
            .iter()
            .find(|e| w.nodes[e.from].name == from && w.nodes[e.to].name == to)
            .expect("the hop")
    };
    assert_eq!(
        hop("Start", "project-config.json exists?").style,
        Style::Plain
    );
    assert_eq!(
        hop("project-config.json exists?", "Continue").style,
        Style::Success
    );
    assert_eq!(
        hop("project-config.json exists?", "Abort").style,
        Style::Failure
    );
    assert!(
        w.edges
            .iter()
            .all(|e| e.flags.as_ref().is_some_and(|f| f.expected))
    );
    assert_eq!((w.nodes[3].x, w.nodes[3].y), (272.0, 400.0));
    assert_eq!(w.notes.len(), 1);
}
