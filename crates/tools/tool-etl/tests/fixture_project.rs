//! The walk, the search index and the tree together, over a part of Apache
//! Hop's own samples project (`tests/fixtures/README.md`): what a tab does
//! when it opens a project, without the screen.

use std::collections::HashSet;
use std::path::PathBuf;

use tool_etl::hopfile::Kind;
use tool_etl::project::walk;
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
