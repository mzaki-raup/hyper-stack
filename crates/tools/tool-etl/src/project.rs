//! The project model (docs/tools/etl.md §4.1, §5): the activity's own list
//! of Hop projects, a project's `project-config.json`, and the walk over its
//! folder. A project is a folder and nothing else: there is no server and no
//! credential in phase 1, and nothing here writes inside the project.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};

use hs_core::Services;
use hs_core::projects::Projects;
use parking_lot::{Mutex, RwLock};
use serde_json::Value;

/// The activity's own project list, beside the workspace's other files. It
/// is deliberately not `Services.projects`, which the Editor and Git read
/// (§5): a Hop project appears nowhere but here.
pub const LIST_FILE: &str = "etl-projects.toml";

/// The topic of the event published when the list changes, so an open tab
/// follows an edit or a delete made in the sidebar or in Settings → ETL.
pub const CHANGED: &str = "etl.projects.changed";

/// Tell every open tab the list changed.
pub fn notify_changed(s: &Services) {
    s.events.publish(hs_core::events::Event::Custom {
        topic: CHANGED.into(),
        payload: String::new(),
    });
}

/// The most files one walk lists; a project with more says so.
pub const MAX_FILES: usize = 50_000;

/// Folders a walk never enters: version control, build output, caches.
const SKIP_DIRS: &[&str] = &[".git", ".svn", ".hg", "node_modules", "target", ".idea"];

type Shared = Arc<RwLock<Projects>>;

/// The list as loaded for one workspace folder, so the sidebar, the
/// dashboard, every tab and Settings → ETL read and write one copy.
static LIST: LazyLock<Mutex<Option<(PathBuf, Shared)>>> = LazyLock::new(Default::default);

/// The workspace's ETL project list, loaded on first use and again after
/// the workspace changes.
pub fn list(s: &Services) -> Shared {
    let root = s.workspace.read().root().to_path_buf();
    let mut held = LIST.lock();
    if let Some((at, list)) = held.as_ref()
        && *at == root
    {
        return list.clone();
    }
    let list = Arc::new(RwLock::new(Projects::load(&root.join(LIST_FILE))));
    *held = Some((root, list.clone()));
    list
}

/// One variable of `project-config.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Variable {
    pub name: String,
    pub value: String,
    pub description: String,
    /// The value was in Hop's encoded password form: it was dropped in
    /// parsing and `value` is empty (docs/tools/etl.md §6).
    pub withheld: bool,
}

/// What `project-config.json` says, with its folders resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProjectConfig {
    /// Whether the project has a `project-config.json` at all. Without one
    /// the folder is still opened and `metadata/` is assumed (§4.1).
    pub found: bool,
    pub metadata_folder: PathBuf,
    pub unit_tests_folder: PathBuf,
    pub datasets_folder: PathBuf,
    pub enforce_execution_in_home: bool,
    pub variables: Vec<Variable>,
}

/// `${PROJECT_HOME}` replaced by the project's folder; a relative path is
/// taken from that folder too.
fn resolve(root: &Path, value: &str) -> PathBuf {
    let home = root.to_string_lossy();
    let text = value.replace("${PROJECT_HOME}", &home);
    // Rebuilt from its parts, so Hop's `/` after a Windows folder is shown
    // with the folder's own separator, not a mix of the two.
    let path: PathBuf = Path::new(text.trim()).components().collect();
    if path.as_os_str().is_empty() {
        root.to_path_buf()
    } else if path.is_absolute() {
        path
    } else {
        root.join(path)
    }
}

impl ProjectConfig {
    /// What is assumed for a folder with no `project-config.json`.
    pub fn assumed(root: &Path) -> ProjectConfig {
        ProjectConfig {
            found: false,
            metadata_folder: root.join("metadata"),
            unit_tests_folder: root.to_path_buf(),
            datasets_folder: root.join("datasets"),
            enforce_execution_in_home: false,
            variables: Vec::new(),
        }
    }

    /// Parse the file's text. An unknown key is ignored; a missing one
    /// takes what [`ProjectConfig::assumed`] would.
    pub fn parse(root: &Path, text: &str) -> Result<ProjectConfig, String> {
        let v: Value = serde_json::from_str(text.trim_start_matches('\u{feff}')).map_err(|e| {
            crate::secrets::redact(&format!("project-config.json is not valid JSON: {e}"))
        })?;
        let assumed = ProjectConfig::assumed(root);
        let folder = |key: &str, fallback: &Path| match v.get(key).and_then(Value::as_str) {
            Some(t) if !t.trim().is_empty() => resolve(root, t),
            _ => fallback.to_path_buf(),
        };
        let variables = v
            .pointer("/config/variables")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(|x| {
                        let text = |k: &str| {
                            x.get(k)
                                .and_then(Value::as_str)
                                .unwrap_or_default()
                                .to_string()
                        };
                        let name = text("name");
                        let value = text("value");
                        let withheld = crate::secrets::holds_encoded(&value);
                        (!name.is_empty()).then(|| Variable {
                            name,
                            value: if withheld { String::new() } else { value },
                            description: crate::secrets::redact(&text("description")),
                            withheld,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Ok(ProjectConfig {
            found: true,
            metadata_folder: folder("metadataBaseFolder", &assumed.metadata_folder),
            unit_tests_folder: folder("unitTestsBasePath", &assumed.unit_tests_folder),
            datasets_folder: folder("dataSetsCsvFolder", &assumed.datasets_folder),
            enforce_execution_in_home: v
                .get("enforcingExecutionInHome")
                .and_then(Value::as_bool)
                .unwrap_or(false),
            variables,
        })
    }
}

/// What one walk of a project found.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Walk {
    pub config: ProjectConfig,
    /// Why `project-config.json` could not be read, when it is there but
    /// broken; the folder is opened all the same.
    pub config_error: Option<String>,
    /// Pipelines (`.hpl`) and workflows (`.hwf`), each a path from the
    /// project's folder with `/` between its parts, sorted.
    pub pipelines: Vec<String>,
    pub workflows: Vec<String>,
    /// The metadata kinds (the folders under the metadata folder) with how
    /// many `.json` entries each holds, by name.
    pub metadata: Vec<(String, usize)>,
    /// The walk stopped at [`MAX_FILES`].
    pub truncated: bool,
}

/// A path from `root` with `/` between its parts.
fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .components()
        .map(|c| c.as_os_str().to_string_lossy())
        .collect::<Vec<_>>()
        .join("/")
}

/// A file of the project as a path of this machine: `path` is the walk's,
/// with `/` between its parts, and joining it whole would leave those `/`
/// after a Windows folder's `\`.
pub fn absolute(root: &Path, path: &str) -> PathBuf {
    let mut full = root.to_path_buf();
    full.extend(path.split('/'));
    full
}

/// Walk the project at `root`. `cancelled` is asked before every folder: a
/// cancelled walk stops there and says so, rather than finishing unseen.
/// Reads only; blocking, so it runs off the UI thread.
pub fn walk(root: &Path, cancelled: &dyn Fn() -> bool) -> Result<Walk, String> {
    if !root.is_dir() {
        return Err(format!(
            "The folder {} does not exist or cannot be read.",
            root.display()
        ));
    }
    let (config, config_error) = match std::fs::read_to_string(root.join("project-config.json")) {
        Ok(text) => match ProjectConfig::parse(root, &text) {
            Ok(c) => (c, None),
            Err(e) => (ProjectConfig::assumed(root), Some(e)),
        },
        Err(_) => (ProjectConfig::assumed(root), None),
    };
    let mut pipelines = Vec::new();
    let mut workflows = Vec::new();
    let mut truncated = false;
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        if cancelled() {
            return Err("Cancelled".into());
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().to_string();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIP_DIRS.contains(&name.as_str()) {
                    pending.push(path);
                }
                continue;
            }
            match path.extension().and_then(|e| e.to_str()) {
                Some(e) if e.eq_ignore_ascii_case("hpl") => pipelines.push(relative(root, &path)),
                Some(e) if e.eq_ignore_ascii_case("hwf") => workflows.push(relative(root, &path)),
                _ => continue,
            }
            if pipelines.len() + workflows.len() >= MAX_FILES {
                truncated = true;
                break;
            }
        }
        if truncated {
            break;
        }
    }
    pipelines.sort_by_key(|p| p.to_lowercase());
    workflows.sort_by_key(|p| p.to_lowercase());
    Ok(Walk {
        metadata: metadata_kinds(&config.metadata_folder),
        config,
        config_error,
        pipelines,
        workflows,
        truncated,
    })
}

/// Each folder under the metadata folder with its count of `.json` files.
fn metadata_kinds(folder: &Path) -> Vec<(String, usize)> {
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let Ok(entries) = std::fs::read_dir(folder) else {
        return Vec::new();
    };
    for entry in entries.flatten() {
        if !entry.file_type().is_ok_and(|t| t.is_dir()) {
            continue;
        }
        let count = std::fs::read_dir(entry.path())
            .map(|files| {
                files
                    .flatten()
                    .filter(|f| {
                        f.path()
                            .extension()
                            .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                    })
                    .count()
            })
            .unwrap_or(0);
        kinds.insert(entry.file_name().to_string_lossy().to_string(), count);
    }
    kinds.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_core::projects::ProjectEntry;

    fn write(root: &Path, rel: &str, text: &str) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("mkdir");
        std::fs::write(path, text).expect("write");
    }

    #[test]
    fn a_project_entry_round_trips_through_the_activitys_own_file() {
        let dir = tempfile::tempdir().expect("tempdir");
        let file = dir.path().join(LIST_FILE);
        let mut list = Projects::load(&file);
        assert!(list.is_empty(), "a missing file is an empty list");
        let mut entry = ProjectEntry::for_root(dir.path().join("sales-etl"));
        entry.name = "Sales ETL".into();
        entry.environment = Some("env-prod".into());
        let id = entry.id.clone();
        list.upsert(entry).expect("saved");
        let back = Projects::load(&file);
        let got = back.by_id(&id).expect("the entry");
        assert_eq!(got.name, "Sales ETL");
        assert_eq!(got.root, dir.path().join("sales-etl"));
        assert_eq!(got.environment.as_deref(), Some("env-prod"));
        // An entry with no environment writes none.
        let mut plain = ProjectEntry::for_root(dir.path().join("other"));
        plain.environment = None;
        let mut list = Projects::load(&file);
        list.upsert(plain).expect("saved");
        let text = std::fs::read_to_string(&file).expect("the file");
        assert_eq!(text.matches("environment").count(), 1, "{text}");
    }

    #[test]
    fn project_home_resolves_to_the_projects_folder() {
        let root = Path::new("/work/sales-etl");
        let text = r#"{
            "metadataBaseFolder": "${PROJECT_HOME}/metadata",
            "unitTestsBasePath": "${PROJECT_HOME}",
            "dataSetsCsvFolder": "${PROJECT_HOME}/datasets",
            "enforcingExecutionInHome": true,
            "parentProjectName": "base-project",
            "config": { "variables": [
                { "name": "DB_HOST", "value": "db.example.com", "description": "The warehouse" },
                { "name": "", "value": "dropped" },
                { "name": "BATCH", "value": "500" } ] } }"#;
        let c = ProjectConfig::parse(root, text).expect("parses");
        assert!(c.found && c.enforce_execution_in_home);
        assert_eq!(c.metadata_folder, root.join("metadata"));
        assert_eq!(c.unit_tests_folder, root);
        assert_eq!(c.datasets_folder, root.join("datasets"));
        // Shown with one kind of separator, whatever Hop wrote.
        let shown = c.metadata_folder.to_string_lossy().into_owned();
        let other = if std::path::MAIN_SEPARATOR == '/' {
            '\\'
        } else {
            '/'
        };
        assert!(!shown.contains(other), "{shown}");
        assert_eq!(
            c.variables
                .iter()
                .map(|v| v.name.as_str())
                .collect::<Vec<_>>(),
            ["DB_HOST", "BATCH"],
            "a nameless variable is left out"
        );
        assert_eq!(c.variables[0].description, "The warehouse");
        // A relative folder is taken from the project; a missing key is assumed.
        let rel = ProjectConfig::parse(root, r#"{ "metadataBaseFolder": "meta" }"#).unwrap();
        assert_eq!(rel.metadata_folder, root.join("meta"));
        assert_eq!(rel.datasets_folder, root.join("datasets"));
        assert!(ProjectConfig::parse(root, "{ not json").is_err());
    }

    #[test]
    fn a_files_path_is_shown_with_one_kind_of_separator() {
        let root = Path::new("work").join("sales-etl");
        let full = absolute(&root, "staging/deep/load.hpl");
        assert_eq!(full, root.join("staging").join("deep").join("load.hpl"));
        let shown = full.to_string_lossy().into_owned();
        let other = if std::path::MAIN_SEPARATOR == '/' {
            '\\'
        } else {
            '/'
        };
        assert!(!shown.contains(other), "{shown}");
        assert_eq!(absolute(&root, "top.hwf"), root.join("top.hwf"));
    }

    #[test]
    fn a_folder_with_no_project_config_is_still_opened() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write(root, "pipelines/load.hpl", "<pipeline/>");
        write(root, "metadata/rdbms/warehouse.json", "{}");
        let w = walk(root, &|| false).expect("walks");
        assert!(!w.config.found, "none found, metadata/ assumed");
        assert_eq!(w.config.metadata_folder, root.join("metadata"));
        assert!(w.config_error.is_none());
        assert_eq!(w.pipelines, ["pipelines/load.hpl"]);
        assert_eq!(w.metadata, [("rdbms".to_string(), 1)]);
    }

    #[test]
    fn a_walk_lists_pipelines_and_workflows_and_counts_the_metadata() {
        let dir = tempfile::tempdir().expect("tempdir");
        let root = dir.path();
        write(
            root,
            "project-config.json",
            r#"{ "metadataBaseFolder": "${PROJECT_HOME}/meta" }"#,
        );
        write(root, "staging/load-orders.hpl", "");
        write(root, "staging/Load-customers.HPL", "");
        write(root, "build-marts.hpl", "");
        write(root, "workflows/nightly.hwf", "");
        write(root, "notes.txt", "");
        write(root, ".git/objects/x.hpl", "");
        write(root, "target/y.hwf", "");
        write(root, "meta/rdbms/a.json", "{}");
        write(root, "meta/rdbms/b.json", "{}");
        write(root, "meta/rdbms/readme.txt", "");
        write(root, "meta/pipeline-run-configuration/local.json", "{}");
        write(root, "meta/dataset/.keep", "");
        let w = walk(root, &|| false).expect("walks");
        assert!(w.config.found);
        assert_eq!(
            w.pipelines,
            [
                "build-marts.hpl",
                "staging/Load-customers.HPL",
                "staging/load-orders.hpl"
            ],
            "by name without case; version control and build output skipped"
        );
        assert_eq!(w.workflows, ["workflows/nightly.hwf"]);
        assert_eq!(
            w.metadata,
            [
                ("dataset".to_string(), 0),
                ("pipeline-run-configuration".to_string(), 1),
                ("rdbms".to_string(), 2),
            ]
        );
        assert!(!w.truncated);
    }

    #[test]
    fn a_broken_project_config_is_said_and_the_folder_still_opens() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "project-config.json", "{ broken");
        write(dir.path(), "a.hpl", "");
        let w = walk(dir.path(), &|| false).expect("walks");
        assert!(
            w.config_error
                .as_deref()
                .is_some_and(|e| e.contains("not valid JSON"))
        );
        assert!(!w.config.found);
        assert_eq!(w.pipelines, ["a.hpl"]);
    }

    #[test]
    fn a_cancelled_walk_stops_and_a_missing_folder_is_an_error() {
        let dir = tempfile::tempdir().expect("tempdir");
        write(dir.path(), "a.hpl", "");
        assert_eq!(walk(dir.path(), &|| true), Err("Cancelled".to_string()));
        let e = walk(&dir.path().join("nowhere"), &|| false).expect_err("no folder");
        assert!(e.contains("does not exist"), "{e}");
    }
}
