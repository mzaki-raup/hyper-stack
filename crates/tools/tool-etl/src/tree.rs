//! The project tree's model (docs/tools/etl.md §4.2): Pipelines and
//! Workflows as two sections with the project's folders beneath, folders
//! first and then items, each by name (CR-0038); Metadata with a child per
//! kind; Variables as a leaf. Built once per walk; the rows on screen are
//! worked out when the filter or what is open changes, never per frame.

use std::collections::{BTreeMap, HashSet};

use serde::{Deserialize, Serialize};

use crate::hopfile::Kind;
use crate::project::Walk;

/// What a row is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Item {
    Pipelines,
    Workflows,
    Metadata,
    Folder,
    File(Kind),
    MetadataKind,
    Variables,
    Tables,
}

/// What picking a row shows on the page: a file by its path from the
/// project's folder, a metadata kind by its folder's name, the variables, or
/// the tables the files use.
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Pick {
    File(String),
    Metadata(String),
    Variables,
    Tables,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Node {
    /// Stable across walks, so what was open stays open after Refresh.
    pub id: String,
    pub label: String,
    pub item: Item,
    /// Shown after the label: a section's files, a kind's entries.
    pub count: Option<usize>,
    pub children: Vec<usize>,
    pub parent: Option<usize>,
    pub pick: Option<Pick>,
}

/// One row on screen.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Row {
    pub node: usize,
    pub depth: usize,
    /// Open or closed, for a row with children; `None` for one without.
    pub open: Option<bool>,
}

/// The names the model cannot know: they come from the locale.
pub struct Labels<'a> {
    pub pipelines: String,
    pub workflows: String,
    pub metadata: String,
    pub variables: String,
    /// A metadata folder's name (`rdbms`) to what it is called.
    pub kind: &'a dyn Fn(&str) -> String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Tree {
    pub nodes: Vec<Node>,
    pub roots: Vec<usize>,
}

/// What a name sorts by: without case first, then as written.
fn by_name(name: &str) -> (String, String) {
    (name.to_lowercase(), name.to_string())
}

#[derive(Default)]
struct Dir {
    dirs: BTreeMap<(String, String), Dir>,
    files: BTreeMap<(String, String), String>,
}

impl Tree {
    pub fn build(walk: &Walk, labels: &Labels) -> Tree {
        let mut tree = Tree::default();
        for (item, id, label, files, kind) in [
            (
                Item::Pipelines,
                "p",
                &labels.pipelines,
                &walk.pipelines,
                Kind::Pipeline,
            ),
            (
                Item::Workflows,
                "w",
                &labels.workflows,
                &walk.workflows,
                Kind::Workflow,
            ),
        ] {
            let mut top = Dir::default();
            for path in files {
                let mut dir = &mut top;
                let mut parts = path.split('/').peekable();
                while let Some(part) = parts.next() {
                    if parts.peek().is_some() {
                        dir = dir.dirs.entry(by_name(part)).or_default();
                    } else {
                        dir.files.insert(by_name(part), path.clone());
                    }
                }
            }
            let section = tree.push(
                None,
                id.into(),
                label.clone(),
                item,
                Some(files.len()),
                None,
            );
            tree.roots.push(section);
            tree.fill(section, id, &top, kind);
        }
        let metadata = tree.push(
            None,
            "m".into(),
            labels.metadata.clone(),
            Item::Metadata,
            Some(walk.metadata.iter().map(|(_, n)| n).sum()),
            None,
        );
        tree.roots.push(metadata);
        let mut kinds: Vec<(String, &str, usize)> = walk
            .metadata
            .iter()
            .map(|(kind, n)| ((labels.kind)(kind), kind.as_str(), *n))
            .collect();
        kinds.sort_by_key(|(label, ..)| by_name(label));
        for (label, kind, n) in kinds {
            tree.push(
                Some(metadata),
                format!("m/{kind}"),
                label,
                Item::MetadataKind,
                Some(n),
                Some(Pick::Metadata(kind.to_string())),
            );
        }
        let variables = tree.push(
            None,
            "v".into(),
            labels.variables.clone(),
            Item::Variables,
            Some(walk.config.variables.len()),
            Some(Pick::Variables),
        );
        tree.roots.push(variables);
        tree
    }

    /// The Tables leaf (§4.6a), last: what the walk's files use.
    pub fn add_tables(&mut self, label: String, count: usize) {
        let at = self.push(
            None,
            "t".into(),
            label,
            Item::Tables,
            Some(count),
            Some(Pick::Tables),
        );
        self.roots.push(at);
    }

    fn push(
        &mut self,
        parent: Option<usize>,
        id: String,
        label: String,
        item: Item,
        count: Option<usize>,
        pick: Option<Pick>,
    ) -> usize {
        let at = self.nodes.len();
        self.nodes.push(Node {
            id,
            label,
            item,
            count,
            children: Vec::new(),
            parent,
            pick,
        });
        if let Some(p) = parent {
            self.nodes[p].children.push(at);
        }
        at
    }

    /// Folders first, then files, each already in name order.
    fn fill(&mut self, parent: usize, id: &str, dir: &Dir, kind: Kind) {
        for ((_, name), sub) in &dir.dirs {
            let sub_id = format!("{id}/{name}");
            let at = self.push(
                Some(parent),
                sub_id.clone(),
                name.clone(),
                Item::Folder,
                None,
                None,
            );
            self.fill(at, &sub_id, sub, kind);
        }
        for ((_, name), path) in &dir.files {
            self.push(
                Some(parent),
                format!("{id}/{name}"),
                name.clone(),
                Item::File(kind),
                None,
                Some(Pick::File(path.clone())),
            );
        }
    }

    /// The sections open at first: the top level, so the folders show.
    pub fn open_at_first(&self) -> HashSet<String> {
        self.roots
            .iter()
            .map(|&r| self.nodes[r].id.clone())
            .collect()
    }

    /// The rows to draw. With no filter, a row's children show when its id
    /// is in `open`. With one, only the leaves whose name holds it (without
    /// case) show, under their folders, all of them open.
    pub fn rows(&self, open: &HashSet<String>, filter: &str) -> Vec<Row> {
        let filter = filter.trim().to_lowercase();
        let keep = (!filter.is_empty()).then(|| self.kept(&filter));
        let mut rows = Vec::new();
        for &root in &self.roots {
            self.rows_under(root, 0, open, keep.as_deref(), &mut rows);
        }
        rows
    }

    fn rows_under(
        &self,
        at: usize,
        depth: usize,
        open: &HashSet<String>,
        keep: Option<&[bool]>,
        rows: &mut Vec<Row>,
    ) {
        if keep.is_some_and(|k| !k[at]) {
            return;
        }
        let node = &self.nodes[at];
        let is_open = keep.is_some() || open.contains(&node.id);
        rows.push(Row {
            node: at,
            depth,
            open: (!node.children.is_empty()).then_some(is_open),
        });
        if is_open {
            for &child in &node.children {
                self.rows_under(child, depth + 1, open, keep, rows);
            }
        }
    }

    /// Which nodes a filter keeps: a matching leaf, and every folder above
    /// one. A child always comes after its parent, so one pass from the end
    /// carries a match upwards.
    fn kept(&self, filter: &str) -> Vec<bool> {
        let mut keep = vec![false; self.nodes.len()];
        for at in (0..self.nodes.len()).rev() {
            let node = &self.nodes[at];
            if node.pick.is_some() && node.label.to_lowercase().contains(filter) {
                keep[at] = true;
            }
            if keep[at]
                && let Some(p) = node.parent
            {
                keep[p] = true;
            }
        }
        keep
    }

    /// The node a pick belongs to.
    pub fn find(&self, pick: &Pick) -> Option<usize> {
        self.nodes
            .iter()
            .position(|n| n.pick.as_ref() == Some(pick))
    }

    /// Open every folder above `at`, so its row shows.
    pub fn reveal(&self, at: usize, open: &mut HashSet<String>) {
        let mut up = self.nodes[at].parent;
        while let Some(p) = up {
            open.insert(self.nodes[p].id.clone());
            up = self.nodes[p].parent;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::{ProjectConfig, Variable};
    use std::path::Path;

    fn walk() -> Walk {
        let mut config = ProjectConfig::assumed(Path::new("/p"));
        config.variables = vec![Variable::default(), Variable::default()];
        Walk {
            config,
            config_error: None,
            pipelines: [
                "build-marts.hpl",
                "Alpha.hpl",
                "staging/load-orders.hpl",
                "staging/Load-customers.hpl",
                "staging/deep/z.hpl",
                "archive/old.hpl",
            ]
            .map(String::from)
            .to_vec(),
            workflows: vec!["nightly.hwf".into()],
            metadata: vec![
                ("unit-test".into(), 6),
                ("rdbms".into(), 4),
                ("dataset".into(), 0),
            ],
            truncated: false,
        }
    }

    fn tree() -> Tree {
        let kind = |k: &str| match k {
            "rdbms" => "Connections".to_string(),
            "unit-test" => "Unit Tests".to_string(),
            other => other.to_string(),
        };
        Tree::build(
            &walk(),
            &Labels {
                pipelines: "Pipelines".into(),
                workflows: "Workflows".into(),
                metadata: "Metadata".into(),
                variables: "Variables".into(),
                kind: &kind,
            },
        )
    }

    /// Each row as its depth and label, with `+`/`-` for closed and open.
    fn shown(tree: &Tree, rows: &[Row]) -> Vec<String> {
        rows.iter()
            .map(|r| {
                let n = &tree.nodes[r.node];
                let mark = match r.open {
                    Some(true) => "- ",
                    Some(false) => "+ ",
                    None => "",
                };
                format!("{}{mark}{}", "  ".repeat(r.depth), n.label)
            })
            .collect()
    }

    #[test]
    fn folders_come_first_and_then_items_each_by_name() {
        let t = tree();
        let mut open = t.open_at_first();
        open.insert("p/staging".into());
        assert_eq!(
            shown(&t, &t.rows(&open, "")),
            [
                "- Pipelines",
                "  + archive",
                "  - staging",
                "    + deep",
                "    Load-customers.hpl",
                "    load-orders.hpl",
                "  Alpha.hpl",
                "  build-marts.hpl",
                "- Workflows",
                "  nightly.hwf",
                "- Metadata",
                "  Connections",
                "  dataset",
                "  Unit Tests",
                "Variables",
            ],
            "folders before files, names without case, metadata by what it is called"
        );
    }

    #[test]
    fn sections_and_kinds_carry_their_counts_and_leaves_their_pick() {
        let t = tree();
        let node = |label: &str| t.nodes.iter().find(|n| n.label == label).expect(label);
        assert_eq!(node("Pipelines").count, Some(6));
        assert_eq!(node("Workflows").count, Some(1));
        assert_eq!(node("Metadata").count, Some(10));
        assert_eq!(node("Connections").count, Some(4));
        assert_eq!(node("Variables").count, Some(2));
        assert_eq!(node("staging").count, None);
        assert_eq!(
            node("Load-customers.hpl").pick,
            Some(Pick::File("staging/Load-customers.hpl".into()))
        );
        assert_eq!(
            node("Connections").pick,
            Some(Pick::Metadata("rdbms".into()))
        );
        assert_eq!(node("Variables").pick, Some(Pick::Variables));
        assert_eq!(node("staging").pick, None);
        assert_eq!(node("nightly.hwf").item, Item::File(Kind::Workflow));
    }

    #[test]
    fn a_closed_section_hides_its_rows() {
        let t = tree();
        let rows = t.rows(&HashSet::new(), "");
        assert_eq!(
            shown(&t, &rows),
            ["+ Pipelines", "+ Workflows", "+ Metadata", "Variables"]
        );
    }

    #[test]
    fn the_filter_keeps_matching_leaves_under_their_open_folders() {
        let t = tree();
        // Nothing is open, and the filter opens what it needs.
        assert_eq!(
            shown(&t, &t.rows(&HashSet::new(), " LOAD ")),
            [
                "- Pipelines",
                "  - staging",
                "    Load-customers.hpl",
                "    load-orders.hpl",
            ],
            "without case; a folder is kept for its files, not for its own name"
        );
        assert_eq!(
            shown(&t, &t.rows(&HashSet::new(), "unit")),
            ["- Metadata", "  Unit Tests"]
        );
        assert_eq!(shown(&t, &t.rows(&HashSet::new(), "variab")), ["Variables"]);
        assert!(t.rows(&t.open_at_first(), "staging").is_empty());
        assert!(t.rows(&t.open_at_first(), "no such file").is_empty());
    }

    #[test]
    fn a_pick_is_found_and_revealed() {
        let t = tree();
        let at = t
            .find(&Pick::File("staging/deep/z.hpl".into()))
            .expect("the file");
        let mut open = HashSet::new();
        t.reveal(at, &mut open);
        let rows = t.rows(&open, "");
        assert!(rows.iter().any(|r| r.node == at), "its row shows");
        assert!(t.find(&Pick::File("gone.hpl".into())).is_none());
    }

    #[test]
    fn an_empty_project_still_has_its_sections() {
        let mut w = walk();
        w.pipelines.clear();
        w.workflows.clear();
        w.metadata.clear();
        let kind = |k: &str| k.to_string();
        let t = Tree::build(
            &w,
            &Labels {
                pipelines: "Pipelines".into(),
                workflows: "Workflows".into(),
                metadata: "Metadata".into(),
                variables: "Variables".into(),
                kind: &kind,
            },
        );
        assert_eq!(
            shown(&t, &t.rows(&t.open_at_first(), "")),
            ["Pipelines", "Workflows", "Metadata", "Variables"],
            "no caret on a section with nothing under it"
        );
    }
}
