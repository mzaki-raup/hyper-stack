//! The files opened in this workspace (docs/tools/etl.md §3.1, §6): what
//! the dashboard's Recent shows. Kept beside the project list, under the
//! data folder and never inside a Hop project; it holds a project's id and a
//! path, nothing of a file's content.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use hs_core::Services;
use parking_lot::{Mutex, RwLock};
use serde::{Deserialize, Serialize};

use crate::hopfile::Kind;

/// The list's file, beside `etl-projects.toml`.
pub const FILE: &str = "etl-recent.json";

/// The most entries kept; the oldest goes first.
pub const MAX: usize = 20;

/// One opened file: its project's id and its path from that project's
/// folder.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Recent {
    pub project: String,
    pub path: String,
    pub kind: Kind,
}

/// The list, newest first.
#[derive(Debug, Default)]
pub struct Recents {
    file: PathBuf,
    items: Vec<Recent>,
}

impl Recents {
    /// Read the list; a missing or unreadable file is an empty one.
    pub fn load(file: &Path) -> Recents {
        Recents {
            file: file.to_path_buf(),
            items: hs_core::storage::read_json(file).unwrap_or_default(),
        }
    }

    pub fn items(&self) -> &[Recent] {
        &self.items
    }

    /// Put a file first, once, and drop what no longer fits. Says whether
    /// the list changed.
    pub fn touch(&mut self, project: &str, path: &str, kind: Kind) -> bool {
        if self
            .items
            .first()
            .is_some_and(|r| r.project == project && r.path == path)
        {
            return false;
        }
        self.items
            .retain(|r| !(r.project == project && r.path == path));
        self.items.insert(
            0,
            Recent {
                project: project.to_string(),
                path: path.to_string(),
                kind,
            },
        );
        self.items.truncate(MAX);
        true
    }

    /// Take one file out. Says whether it was there.
    pub fn remove(&mut self, project: &str, path: &str) -> bool {
        let before = self.items.len();
        self.items
            .retain(|r| !(r.project == project && r.path == path));
        self.items.len() != before
    }

    /// Keep only the files of projects that `known` still names. Says
    /// whether any went.
    pub fn keep_projects(&mut self, known: &dyn Fn(&str) -> bool) -> bool {
        let before = self.items.len();
        self.items.retain(|r| known(&r.project));
        self.items.len() != before
    }

    /// Forget everything. Says whether there was anything.
    pub fn clear(&mut self) -> bool {
        let had = !self.items.is_empty();
        self.items.clear();
        had
    }

    /// Write the list as it is now. Blocking; the tests' own save.
    pub fn save(&self) -> Result<(), String> {
        write(&self.file, &self.items)
    }
}

fn write(file: &Path, items: &[Recent]) -> Result<(), String> {
    hs_core::storage::write_json(file, &items).map_err(|e| e.to_string())
}

type Shared = Arc<RwLock<Recents>>;

/// The list as loaded for one workspace folder, so the dashboard and every
/// tab read and write one copy.
static LIST: LazyLock<Mutex<Option<(PathBuf, Shared)>>> = LazyLock::new(Default::default);

/// The workspace's recent files, loaded on first use and again after the
/// workspace changes.
pub fn shared(s: &Services) -> Shared {
    let root = s.workspace.read().root().to_path_buf();
    let mut held = LIST.lock();
    if let Some((at, list)) = held.as_ref()
        && *at == root
    {
        return list.clone();
    }
    let list = Arc::new(RwLock::new(Recents::load(&root.join(FILE))));
    *held = Some((root, list.clone()));
    list
}

/// One save at a time: two writing the same temporary file at once could
/// leave neither on disk.
static SAVING: Mutex<()> = Mutex::new(());

/// Write the list off the UI thread. A save waits its turn, then copies
/// what the list holds at that moment and writes the copy, so the list's
/// lock is never held through the disk (a pick on the UI thread would wait
/// on it) and the last save to run always writes the newest list.
pub fn save(s: &Services, list: &Shared) {
    let list = list.clone();
    s.runtime.spawn_blocking(move || {
        let _turn = SAVING.lock();
        let (file, items) = {
            let held = list.read();
            (held.file.clone(), held.items.clone())
        };
        if let Err(e) = write(&file, &items) {
            tracing::warn!("ETL recent files not saved: {}", crate::secrets::redact(&e));
        }
    });
}

/// A project was deleted from the list: its files go from the stored
/// recent list with it. Called where a project is deleted, and nowhere
/// else - a project list that failed to load must not empty this one.
pub fn forget_project(s: &Services, id: &str) {
    let list = shared(s);
    let changed = list.write().keep_projects(&|project| project != id);
    if changed {
        save(s, &list);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_newest_is_first_once_and_the_list_is_bounded() {
        let dir = tempfile::tempdir().expect("tempdir");
        let mut list = Recents::load(&dir.path().join(FILE));
        assert!(list.items().is_empty(), "a missing file is an empty list");
        assert!(list.touch("p1", "a.hpl", Kind::Pipeline));
        assert!(list.touch("p1", "b.hwf", Kind::Workflow));
        assert!(list.touch("p2", "a.hpl", Kind::Pipeline));
        assert!(!list.touch("p2", "a.hpl", Kind::Pipeline), "already first");
        assert!(list.touch("p1", "a.hpl", Kind::Pipeline));
        let shown: Vec<_> = list
            .items()
            .iter()
            .map(|r| (r.project.as_str(), r.path.as_str()))
            .collect();
        assert_eq!(
            shown,
            [("p1", "a.hpl"), ("p2", "a.hpl"), ("p1", "b.hwf")],
            "the same path in two projects is two files"
        );
        for i in 0..MAX + 5 {
            list.touch("p1", &format!("f{i}.hpl"), Kind::Pipeline);
        }
        assert_eq!(list.items().len(), MAX);
        assert_eq!(list.items()[0].path, format!("f{}.hpl", MAX + 4));
    }

    #[test]
    fn the_list_round_trips_and_remove_and_clear_reach_the_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(FILE);
        let mut list = Recents::load(&file);
        list.touch("p1", "staging/a.hpl", Kind::Pipeline);
        list.touch("p1", "nightly.hwf", Kind::Workflow);
        list.touch("p2", "c.hpl", Kind::Pipeline);
        list.save().expect("saved");
        let mut back = Recents::load(&file);
        assert_eq!(back.items(), list.items());
        assert_eq!(back.items()[1].kind, Kind::Workflow);
        assert!(back.remove("p1", "nightly.hwf"));
        assert!(!back.remove("p1", "nightly.hwf"), "already gone");
        back.save().expect("saved");
        assert_eq!(Recents::load(&file).items().len(), 2);
        // A deleted project takes its files with it.
        assert!(back.keep_projects(&|id| id == "p2"));
        assert!(!back.keep_projects(&|id| id == "p2"));
        assert_eq!(back.items().len(), 1);
        assert!(back.clear());
        assert!(!back.clear(), "nothing left to clear");
        back.save().expect("saved");
        assert!(
            Recents::load(&file).items().is_empty(),
            "cleared on disk too"
        );
    }

    #[test]
    fn a_broken_file_is_an_empty_list() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(FILE);
        std::fs::write(&file, "{ not a list").expect("write");
        assert!(Recents::load(&file).items().is_empty());
    }
}
