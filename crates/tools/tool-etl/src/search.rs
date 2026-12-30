//! The search index (docs/tools/etl.md §4.2, §7): every pipeline and
//! workflow of a project with its outline, read once per walk and never per
//! keystroke. Search runs over the file names and the transform and action
//! names inside them.

use std::collections::HashMap;
use std::path::Path;

use crate::hopfile::{self, Kind, Outline};
use crate::lineage::{self, Lineage, Uses};
use crate::project::{Variable, Walk};

/// Why a file has no outline. The file is still listed and still found by
/// its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Larger than Settings → ETL → Largest File Parsed, in megabytes.
    TooLarge(u32),
    Unreadable(String),
    Malformed(String),
}

/// For a Job's own line; a page says it in the user's language.
impl std::fmt::Display for Problem {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Problem::TooLarge(mb) => write!(f, "larger than {mb} MB"),
            Problem::Unreadable(e) | Problem::Malformed(e) => f.write_str(e),
        }
    }
}

/// One file of the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Indexed {
    /// The path from the project's folder, `/` between its parts.
    pub path: String,
    pub kind: Kind,
    pub outline: Outline,
    pub problem: Option<Problem>,
    /// Lower-cased once, so a search allocates nothing per file.
    name_lc: String,
    nodes_lc: Vec<String>,
}

impl Indexed {
    fn new(path: String, kind: Kind, read: Result<Outline, Problem>) -> Indexed {
        let (outline, problem) = match read {
            Ok(o) => (o, None),
            Err(p) => (Outline::default(), Some(p)),
        };
        Indexed {
            name_lc: file_name(&path).to_lowercase(),
            nodes_lc: outline
                .nodes
                .iter()
                .map(|n| n.name.to_lowercase())
                .collect(),
            path,
            kind,
            outline,
            problem,
        }
    }
}

/// The last part of a `/`-separated path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// The folder part of a `/`-separated path; empty for a file at the top.
pub fn folder(path: &str) -> &str {
    path.rsplit_once('/').map(|(f, _)| f).unwrap_or_default()
}

/// One search result: a file, and the transform or action in it that
/// matched when it was not the file's own name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Hit {
    pub file: usize,
    pub node: Option<usize>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Index {
    files: Vec<Indexed>,
    by_path: HashMap<String, usize>,
    lineage: Lineage,
}

impl Index {
    fn from_files(files: Vec<Indexed>, lineage: Lineage) -> Index {
        let by_path = files
            .iter()
            .enumerate()
            .map(|(i, f)| (f.path.clone(), i))
            .collect();
        Index {
            files,
            by_path,
            lineage,
        }
    }

    /// Read every file the walk listed. `cancelled` is asked before each
    /// file and `progress` told after it (done, of). A file larger than
    /// `max_mb` megabytes is listed but not read. Blocking: it runs off
    /// the UI thread, inside the walk's Job.
    pub fn build(
        root: &Path,
        walk: &Walk,
        max_mb: u32,
        cancelled: &dyn Fn() -> bool,
        progress: &dyn Fn(usize, usize),
    ) -> Result<Index, String> {
        let total = walk.pipelines.len() + walk.workflows.len();
        let variables = lineage::open(&walk.config.variables);
        let mut uses = Vec::with_capacity(total);
        let mut files = Vec::with_capacity(total);
        let all = walk
            .pipelines
            .iter()
            .map(|p| (p, Kind::Pipeline))
            .chain(walk.workflows.iter().map(|p| (p, Kind::Workflow)));
        for (done, (path, kind)) in all.enumerate() {
            if cancelled() {
                return Err("Cancelled".into());
            }
            let got = read(
                &crate::project::absolute(root, path),
                kind,
                max_mb,
                &variables,
            );
            let (outline, used) = match got {
                Ok((outline, used)) => (Ok(outline), Some(used)),
                Err(p) => (Err(p), None),
            };
            uses.push((path.clone(), used));
            files.push(Indexed::new(path.clone(), kind, outline));
            progress(done + 1, total);
        }
        Ok(Index::from_files(files, Lineage::of(uses.into_iter())))
    }

    /// Which transforms and actions use each table (§4.6a).
    pub fn lineage(&self) -> &Lineage {
        &self.lineage
    }

    pub fn files(&self) -> &[Indexed] {
        &self.files
    }

    /// The file at this path from the project's folder.
    pub fn get(&self, path: &str) -> Option<&Indexed> {
        self.by_path.get(path).map(|&i| &self.files[i])
    }

    /// The files whose name holds `query`, then the transforms and actions
    /// whose name does, without case, each in the index's order and at most
    /// `limit` in all. The flag says there were more.
    pub fn search(&self, query: &str, limit: usize) -> (Vec<Hit>, bool) {
        let q = query.trim().to_lowercase();
        if q.is_empty() {
            return (Vec::new(), false);
        }
        let by_name = self
            .files
            .iter()
            .enumerate()
            .filter(|(_, f)| f.name_lc.contains(&q))
            .map(|(file, _)| Hit { file, node: None });
        let by_node = self.files.iter().enumerate().flat_map(|(file, f)| {
            let q = &q;
            f.nodes_lc
                .iter()
                .enumerate()
                .filter(move |(_, n)| n.contains(q.as_str()))
                .map(move |(node, _)| Hit {
                    file,
                    node: Some(node),
                })
        });
        let mut hits: Vec<Hit> = by_name.chain(by_node).take(limit + 1).collect();
        let more = hits.len() > limit;
        hits.truncate(limit);
        (hits, more)
    }
}

/// A file's text, unless it is larger than `max_mb` megabytes. Blocking.
pub(crate) fn read_text(path: &Path, max_mb: u32) -> Result<String, Problem> {
    let size = std::fs::metadata(path)
        .map_err(|e| Problem::Unreadable(crate::secrets::redact(&e.to_string())))?
        .len();
    if size > u64::from(max_mb) * 1024 * 1024 {
        return Err(Problem::TooLarge(max_mb));
    }
    std::fs::read_to_string(path)
        .map_err(|e| Problem::Unreadable(crate::secrets::redact(&e.to_string())))
}

fn read(
    path: &Path,
    kind: Kind,
    max_mb: u32,
    variables: &[Variable],
) -> Result<(Outline, Uses), Problem> {
    hopfile::outline_and_uses(kind, &read_text(path, max_mb)?, variables)
        .map_err(Problem::Malformed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::project::walk;

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    /// A small project: two pipelines, a workflow, a broken file.
    fn fixture() -> (tempfile::TempDir, Index) {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write(
            root,
            "staging/load-customers.hpl",
            "<pipeline><transform><name>Read Customers</name><type>TableInput</type></transform>\
             <transform><name>Filter rows</name><type>FilterRows</type></transform>\
             <order><hop><from>Read Customers</from><to>Filter rows</to></hop></order></pipeline>",
        );
        write(
            root,
            "build-marts.hpl",
            "<pipeline><transform><name>Load Marts</name><type>TableOutput</type></transform></pipeline>",
        );
        write(
            root,
            "nightly.hwf",
            "<workflow><actions><action><name>Start</name><type>SPECIAL</type></action>\
             <action><name>Load customers</name><type>PIPELINE</type></action></actions></workflow>",
        );
        write(root, "broken.hpl", "<pipeline><transform>");
        let w = walk(root, &|| false).expect("walks");
        let index = Index::build(root, &w, 16, &|| false, &|_, _| {}).expect("indexes");
        (dir, index)
    }

    #[test]
    fn the_index_holds_every_file_with_its_outline() {
        let (_dir, index) = fixture();
        let paths: Vec<_> = index.files().iter().map(|f| f.path.as_str()).collect();
        assert_eq!(
            paths,
            [
                "broken.hpl",
                "build-marts.hpl",
                "staging/load-customers.hpl",
                "nightly.hwf"
            ],
            "pipelines by name, then workflows"
        );
        let f = index.get("staging/load-customers.hpl").expect("the file");
        assert_eq!(f.kind, Kind::Pipeline);
        assert_eq!((f.outline.nodes.len(), f.outline.hops), (2, 1));
        assert!(f.problem.is_none());
        let broken = index.get("broken.hpl").expect("still listed");
        assert!(matches!(broken.problem, Some(Problem::Malformed(_))));
        assert!(broken.outline.nodes.is_empty());
        assert!(index.get("nowhere.hpl").is_none());
    }

    #[test]
    fn search_finds_file_names_first_and_then_transform_and_action_names() {
        let (_dir, index) = fixture();
        let found = |q: &str| {
            let (hits, more) = index.search(q, 50);
            assert!(!more);
            hits.iter()
                .map(|h| {
                    let f = &index.files()[h.file];
                    (
                        f.path.as_str(),
                        h.node.map(|n| f.outline.nodes[n].name.as_str()),
                    )
                })
                .collect::<Vec<_>>()
        };
        assert_eq!(
            found("CUSTOMERS"),
            [
                ("staging/load-customers.hpl", None),
                ("staging/load-customers.hpl", Some("Read Customers")),
                ("nightly.hwf", Some("Load customers")),
            ],
            "without case; the file by its name, then the nodes"
        );
        assert_eq!(
            found("filter"),
            [("staging/load-customers.hpl", Some("Filter rows"))]
        );
        // The folder is not the file's name, and a broken file is found by name.
        assert!(found("staging").is_empty());
        assert_eq!(found("broken"), [("broken.hpl", None)]);
        assert!(found("   ").is_empty() && found("no such thing").is_empty());
    }

    #[test]
    fn search_stops_at_its_limit_and_says_there_is_more() {
        let (_dir, index) = fixture();
        let (hits, more) = index.search("l", 2);
        assert_eq!(hits.len(), 2);
        assert!(more);
        let (hits, more) = index.search("l", 500);
        assert!(hits.len() > 2 && !more);
    }

    #[test]
    fn a_file_over_the_limit_is_listed_but_not_read_and_a_cancel_stops_the_build() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write(
            root,
            "big.hpl",
            "<pipeline><transform><name>Hidden</name><type>X</type></transform></pipeline>",
        );
        let w = walk(root, &|| false).expect("walks");
        let index = Index::build(root, &w, 0, &|| false, &|_, _| {}).expect("indexes");
        assert_eq!(index.files()[0].problem, Some(Problem::TooLarge(0)));
        assert!(index.search("hidden", 10).0.is_empty(), "not read");
        assert_eq!(index.search("big", 10).0.len(), 1, "still found by name");
        assert_eq!(
            Index::build(root, &w, 16, &|| true, &|_, _| {}),
            Err("Cancelled".to_string())
        );
        // Progress is told once per file.
        let told = std::cell::Cell::new((0, 0));
        Index::build(root, &w, 16, &|| false, &|done, of| told.set((done, of))).expect("indexes");
        assert_eq!(told.get(), (1, 1));
    }

    #[test]
    fn a_path_splits_into_its_folder_and_its_name() {
        assert_eq!(file_name("a/b/c.hpl"), "c.hpl");
        assert_eq!(folder("a/b/c.hpl"), "a/b");
        assert_eq!((file_name("c.hpl"), folder("c.hpl")), ("c.hpl", ""));
    }
}
