//! The workspace's **project list**: the folders the Editor activity
//! offers, in the order the user put them in.
//!
//! This is a list of *references*, never a copy and never an owner: an
//! entry points at a folder that exists on disk for its own reasons.
//! [`Projects::remove`] therefore drops the entry and nothing else - the
//! folder, its files and its repository are left exactly as they were
//! (owner's requirement, 2026-10-26). Nothing in this module deletes a
//! directory, and nothing in it should ever learn how.
//!
//! One `projects.toml` holds the whole list rather than a file per entry:
//! the order is the point, and a single array keeps it in one place. (A
//! file per profile is right for connections, whose names make the file
//! names - and whose file names, when hand-written, have bitten us.)

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::storage;

pub const SCHEMA: u32 = 1;

/// One saved project: a name, the folder it refers to, and what we have
/// worked out about it.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(default)]
pub struct ProjectEntry {
    pub id: String,
    /// What the list shows. Seeded from the folder's own name, then the
    /// user's to change.
    pub name: String,
    pub root: PathBuf,
    /// The detected language id (`rust`, `java`, …) - cached so a list of
    /// twenty projects draws without touching the disk twenty times.
    /// Empty until a detection has run; `detect_language` refreshes it.
    pub language: String,
    /// Where this entry sits in the list. Written by dragging a row.
    pub order: i32,
    /// The identity commits from this project should carry. Applied to
    /// the repository's own config when saved, so it never leaks between
    /// projects the way a global `user.email` does.
    pub git_name: String,
    pub git_email: String,
    /// How Run starts this project: its environment, the profiles it
    /// runs under, and what to hand the build tool (owner's requirement,
    /// 2026-10-29).
    pub run: RunConfig,
    /// The environment this entry belongs to, for a list that ties its
    /// entries to one (the ETL activity's Hop projects, docs/tools/etl.md
    /// §5). The Editor's and Git's lists leave it unset, and unset is not
    /// written.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<String>,
    /// The run configurations the user saved for this project, in the
    /// order the Editor's dropdown lists them (FEAT-0188).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub configs: Vec<SavedConfig>,
    /// The id of the configuration the Editor's toolbar runs: a saved
    /// one's, or a generated one's (`gen:run:web`). Empty is the first.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub config: String,
    /// The ids of the configurations made from the build files, in the
    /// order the user dragged them into (FEAT-0196); one that is not
    /// named here follows the ones that are, in the build's own order.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub config_order: Vec<String>,
    /// The names of the debug configurations made from the build files,
    /// in the order the user dragged them into (FEAT-0197).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub debug_order: Vec<String>,
}

/// Whether a configuration runs the program, builds it or debugs it; it
/// decides the mark it wears and whether a web application's address is
/// watched for. A saved configuration is a Run or a Build; a Debug is
/// made from the project's files (FEAT-0193).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ConfigKind {
    #[default]
    Run,
    Build,
    Debug,
}

/// A run configuration the user saved: a command, where it runs and what
/// it runs with (FEAT-0188).
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct SavedConfig {
    pub id: String,
    pub name: String,
    pub kind: ConfigKind,
    /// The folder the command runs in, relative to the project's; empty
    /// is the project's own.
    pub folder: String,
    /// The whole command line, as it is typed in the terminal.
    pub command: String,
    /// `KEY=VALUE`, one per line, set in the process the command starts.
    pub env: String,
    /// Maven or Gradle `-P` profiles, comma-separated, put on a `mvn` or
    /// `gradle` command (FEAT-0189).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub build_profiles: String,
    /// `SPRING_PROFILES_ACTIVE`, comma-separated.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub spring_profiles: String,
    /// JVM flags for the program, through `JAVA_TOOL_OPTIONS`.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub jvm_args: String,
    /// `-DskipTests` on a `mvn` command, `-x test` on a `gradle` one.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub skip_tests: bool,
}

/// How a project is run, beyond "the command its build tool implies".
///
/// A Spring Boot service is rarely run bare: it wants a profile, a
/// handful of environment variables, and more often than not `-DskipTests`
/// and a JVM flag or two. Those used to need a terminal of one's own;
/// they live with the project now, and Run applies them.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq, Eq, Hash)]
#[serde(default)]
pub struct RunConfig {
    /// `KEY=VALUE`, one per line, set in the process Run starts.
    pub env: String,
    /// `SPRING_PROFILES_ACTIVE`, comma-separated. Applies to any
    /// launcher - Maven, Gradle, a plain `java -jar` - because it is an
    /// environment variable rather than a flag.
    pub spring_profiles: String,
    /// Maven `-P` / Gradle `-P` profiles, comma-separated.
    pub build_profiles: String,
    /// The goal or task to run instead of the one the project implies
    /// (`spring-boot:run`, `exec:java`, `bootRun`, `run`). Empty keeps
    /// the default.
    pub goal: String,
    /// Anything else to put on the command line, verbatim.
    pub args: String,
    /// JVM flags for the application, through `JAVA_TOOL_OPTIONS` - the
    /// one place every Java launcher reads them from.
    pub jvm_args: String,
    /// `-DskipTests` on Maven, `-x test` on Gradle.
    pub skip_tests: bool,
}

impl RunConfig {
    /// The environment Run sets: the `KEY=VALUE` lines, then the Spring
    /// profiles and the JVM flags under the names the launchers read.
    /// A later line overrides an earlier one with the same key.
    pub fn environment(&self) -> Vec<(String, String)> {
        let mut out: Vec<(String, String)> = Vec::new();
        let mut put = |k: String, v: String| {
            if let Some(e) = out.iter_mut().find(|(ek, _)| *ek == k) {
                e.1 = v;
            } else {
                out.push((k, v));
            }
        };
        for line in self.env.lines() {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                continue;
            }
            if let Some((k, v)) = line.split_once('=') {
                let k = k.trim();
                if !k.is_empty() {
                    put(k.to_string(), v.trim().trim_matches('"').to_string());
                }
            }
        }
        if !self.spring_profiles.trim().is_empty() {
            put(
                "SPRING_PROFILES_ACTIVE".into(),
                self.spring_profiles.trim().to_string(),
            );
        }
        if !self.jvm_args.trim().is_empty() {
            put("JAVA_TOOL_OPTIONS".into(), self.jvm_args.trim().to_string());
        }
        out
    }

    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

impl Default for ProjectEntry {
    fn default() -> Self {
        Self {
            id: crate::new_id(),
            name: String::new(),
            root: PathBuf::new(),
            language: String::new(),
            order: 0,
            git_name: String::new(),
            git_email: String::new(),
            run: RunConfig::default(),
            environment: None,
            configs: Vec::new(),
            config: String::new(),
            config_order: Vec::new(),
            debug_order: Vec::new(),
        }
    }
}

impl ProjectEntry {
    /// A new entry for `root`, named after the folder and with its
    /// language detected.
    pub fn for_root(root: impl Into<PathBuf>) -> Self {
        let root = root.into();
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_else(|| root.to_string_lossy().to_string());
        let language = detect_language(&root).to_string();
        Self {
            name,
            root,
            language,
            ..Self::default()
        }
    }

    /// The name to show, falling back to the folder when it is blank so a
    /// row is never nameless.
    pub fn label(&self) -> String {
        if self.name.trim().is_empty() {
            self.root
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_else(|| self.root.to_string_lossy().to_string())
        } else {
            self.name.clone()
        }
    }
}

/// The file on disk: a schema and an array of entries.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
struct File {
    schema: u32,
    project: Vec<ProjectEntry>,
}

impl Default for File {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            project: Vec::new(),
        }
    }
}

#[derive(Debug, Default, Clone)]
pub struct Projects {
    path: PathBuf,
    items: Vec<ProjectEntry>,
}

impl Projects {
    /// Read `<workspace>/projects.toml`. A missing or unreadable file is
    /// an empty list, not an error: a workspace that has never had a
    /// project is the ordinary case.
    pub fn load(path: &Path) -> Self {
        let mut items = match storage::read_toml::<File>(path) {
            Ok(f) if f.schema <= SCHEMA => f.project,
            Ok(f) => {
                tracing::warn!(
                    "projects.toml is schema {} and this build knows {SCHEMA}; ignoring it",
                    f.schema
                );
                Vec::new()
            }
            Err(_) => Vec::new(),
        };
        // An entry with no cached language gets one now: a list written
        // by an older build, or by hand, would otherwise draw plain
        // folders for ever. Only the blanks are detected, so this is a
        // few `stat`s on the first open and nothing afterwards; Save in
        // Settings re-detects a project whose manifest has changed.
        for p in &mut items {
            if p.language.is_empty() {
                p.language = detect_language(&p.root).to_string();
            }
        }
        items.sort_by_key(|p| (p.order, p.name.to_lowercase()));
        Self {
            path: path.to_path_buf(),
            items,
        }
    }

    pub fn all(&self) -> &[ProjectEntry] {
        &self.items
    }

    pub fn is_empty(&self) -> bool {
        self.items.is_empty()
    }

    pub fn by_id(&self, id: &str) -> Option<&ProjectEntry> {
        self.items.iter().find(|p| p.id == id)
    }

    /// The entry whose folder this is. Compared on the normalised path, so
    /// `C:\p` and `C:\p\` are the same project.
    pub fn by_root(&self, root: &Path) -> Option<&ProjectEntry> {
        let want = normalise(root);
        self.items.iter().find(|p| normalise(&p.root) == want)
    }

    /// Add or replace an entry, then write the list.
    pub fn upsert(&mut self, mut entry: ProjectEntry) -> storage::Result<()> {
        if entry.order == 0 {
            entry.order = self.items.iter().map(|p| p.order).max().unwrap_or(0) + 1;
        }
        self.items.retain(|p| p.id != entry.id);
        self.items.push(entry);
        self.items.sort_by_key(|p| (p.order, p.name.to_lowercase()));
        self.save()
    }

    /// Register `root` as a project named `name`, unless a project for
    /// that folder is already listed. `true` when an entry was added. A
    /// repository saved in Settings -> Git becomes an Editor project this
    /// way (FEAT-0093), without renaming one the user already has.
    pub fn add_root(&mut self, root: &Path, name: &str) -> storage::Result<bool> {
        if self.by_root(root).is_some() {
            return Ok(false);
        }
        let mut entry = ProjectEntry::for_root(root);
        if !name.trim().is_empty() {
            entry.name = name.to_string();
        }
        self.upsert(entry)?;
        Ok(true)
    }

    /// Drop an entry from the list.
    ///
    /// **This never touches the folder it points at.** The project list
    /// holds references; removing one is the list forgetting a folder, not
    /// the folder going away (owner's requirement, 2026-10-26).
    pub fn remove(&mut self, id: &str) -> storage::Result<()> {
        self.items.retain(|p| p.id != id);
        self.save()
    }

    /// Move row `from` to boundary `to`, renumber, and write.
    pub fn reorder(&mut self, from: usize, to: usize) -> storage::Result<()> {
        if from >= self.items.len() || from == to {
            return Ok(());
        }
        let entry = self.items.remove(from);
        let to = to.min(self.items.len() + 1);
        let to = if to > from { to - 1 } else { to };
        self.items.insert(to.min(self.items.len()), entry);
        for (i, p) in self.items.iter_mut().enumerate() {
            p.order = i as i32 + 1;
        }
        self.save()
    }

    fn save(&self) -> storage::Result<()> {
        storage::write_toml(
            &self.path,
            &File {
                schema: SCHEMA,
                project: self.items.clone(),
            },
        )
    }
}

/// Compare paths without caring about a trailing separator or the
/// `\\?\` prefix `canonicalize` adds on Windows.
///
/// Public because the shell compares a tab's open file against a project
/// root with it, and two different spellings of one path are how "close
/// the tabs of this project" quietly misses half of them.
pub fn normalise(p: &Path) -> String {
    let s = p.to_string_lossy().replace('\\', "/");
    let s = s.strip_prefix("//?/").unwrap_or(&s).to_string();
    s.trim_end_matches('/').to_lowercase()
}

/// Every language the app knows by name, as `(id, display name)`.
///
/// The ids are what [`detect_language`] returns and what
/// `hs_ui::icons::language_icon` draws; the names are what a person
/// picks from. The list is here rather than in the Editor because the
/// Settings form and the Editor both read it, and a project whose
/// language was chosen by hand must mean the same thing in both.
///
/// Ordered as a reader would look for them: the compiled languages, the
/// scripted ones, then the markup and configuration formats.
pub const LANGUAGES: &[(&str, &str)] = &[
    ("rust", "Rust"),
    ("go", "Go"),
    ("c", "C"),
    ("cpp", "C++"),
    ("csharp", "C#"),
    ("java", "Java"),
    ("kotlin", "Kotlin"),
    ("scala", "Scala"),
    ("swift", "Swift"),
    ("zig", "Zig"),
    ("haskell", "Haskell"),
    ("elixir", "Elixir"),
    ("dart", "Dart"),
    ("python", "Python"),
    ("ruby", "Ruby"),
    ("php", "PHP"),
    ("perl", "Perl"),
    ("lua", "Lua"),
    ("javascript", "JavaScript"),
    ("typescript", "TypeScript"),
    ("node", "Node.js"),
    ("shell", "Shell"),
    ("terraform", "Terraform"),
    ("html", "HTML"),
    ("css", "CSS"),
    ("markdown", "Markdown"),
];

/// The display name for a language id, or `""` when it is not one of
/// [`LANGUAGES`] - an empty answer is better than inventing a name.
pub fn language_name(id: &str) -> &'static str {
    // Not a language to pick for a file, so not in the list: a folder is
    // found to be an Apache Hop project, never chosen as one (FEAT-0176).
    if id == "hop" {
        return "Apache Hop";
    }
    LANGUAGES
        .iter()
        .find(|(k, _)| *k == id)
        .map(|(_, n)| *n)
        .unwrap_or("")
}

/// The build manifests [`detect_language`] knows by name, in its order.
const MANIFESTS: &[(&str, &str)] = &[
    ("Cargo.toml", "rust"),
    ("go.mod", "go"),
    ("pom.xml", "java"),
    ("build.gradle", "java"),
    ("build.gradle.kts", "kotlin"),
    // A Gradle build whose root only names its projects.
    ("settings.gradle", "java"),
    ("settings.gradle.kts", "kotlin"),
    ("pubspec.yaml", "dart"),
    ("mix.exs", "elixir"),
    ("composer.json", "php"),
    ("Gemfile", "ruby"),
    ("pyproject.toml", "python"),
    ("requirements.txt", "python"),
    ("setup.py", "python"),
    ("build.zig", "zig"),
    ("stack.yaml", "haskell"),
    ("cabal.project", "haskell"),
    ("build.sbt", "scala"),
    ("CMakeLists.txt", "cpp"),
];

/// What language a folder is, from the manifest it carries.
///
/// The order matters where a repository has more than one: a Rust
/// workspace with a `package.json` for its web assets is a Rust project,
/// so the build manifests are tested before the looser signals. Returns
/// `""` when nothing is recognised, which the list draws as a plain
/// folder rather than guessing.
///
/// An Apache Hop project comes first and answers `"hop"`: its
/// `project-config.json` is told from any other file of that name by the
/// `metadataBaseFolder` key Hop writes into it (FEAT-0176).
pub fn detect_language(root: &Path) -> &'static str {
    if is_hop_project(root) {
        return "hop";
    }
    for (file, lang) in MANIFESTS {
        if root.join(file).is_file() {
            return lang;
        }
    }
    // A `package.json` is JavaScript unless a TypeScript config sits
    // beside it, which is the honest reading of a Node project.
    if root.join("package.json").is_file() {
        return if root.join("tsconfig.json").is_file() {
            "typescript"
        } else {
            "javascript"
        };
    }
    if root.join("tsconfig.json").is_file() {
        return "typescript";
    }
    // .NET names its manifest after the project, so it has to be looked
    // for by extension rather than by name.
    if let Ok(entries) = std::fs::read_dir(root) {
        for e in entries.flatten() {
            let p = e.path();
            match p.extension().and_then(|x| x.to_str()) {
                Some("csproj") | Some("sln") | Some("fsproj") => return "csharp",
                _ => {}
            }
        }
    }
    ""
}

/// A project in a folder of its own below another folder: the `java` and
/// `flutter` folders of a repository that holds both (FEAT-0230).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubProject {
    pub dir: PathBuf,
    /// As [`detect_language`] names it.
    pub language: &'static str,
}

/// How deep below the root a project is looked for.
const SUB_DEPTH: usize = 3;
/// The most folders one search looks at.
const SUB_FOLDER_CAP: usize = 1000;
/// Folders a build or a package manager writes: the manifests in them are
/// not the user's projects.
const SUB_SKIPPED: &[&str] = &[
    "node_modules",
    "target",
    "build",
    "dist",
    "out",
    "bin",
    "obj",
    "venv",
    "vendor",
    "Pods",
    "__pycache__",
];
/// The folders a Flutter or React Native project keeps its platforms'
/// build files in: part of that project, not projects beside it.
const PLATFORM_FOLDERS: &[&str] = &["android", "ios", "macos", "linux", "windows", "web"];

fn sub_skipped(name: &str) -> bool {
    name.starts_with('.') || SUB_SKIPPED.contains(&name)
}

/// The projects in the folders below `root`, the nearest first and by name
/// within a level. A folder that is a project is not searched further, so
/// what it is made of (a build's modules, a Flutter app's `android`) is
/// not listed; neither is a folder in the language `root` itself has.
///
/// Lists folders, so it is called on the blocking pool, never from `ui`.
pub fn sub_projects(root: &Path) -> Vec<SubProject> {
    let script = |l: &str| matches!(l, "javascript" | "typescript");
    let own = detect_language(root);
    let mut out = Vec::new();
    let mut looked_at = 0;
    let mut level = vec![root.to_path_buf()];
    for depth in 0..SUB_DEPTH {
        let mut next = Vec::new();
        for dir in &level {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            let mut names: Vec<String> = entries
                .flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| !sub_skipped(n))
                .filter(|n| {
                    depth > 0
                        || !(own == "dart" || script(own))
                        || !PLATFORM_FOLDERS.contains(&n.as_str())
                })
                .collect();
            names.sort_by_key(|n| n.to_lowercase());
            for name in names {
                if looked_at == SUB_FOLDER_CAP {
                    return out;
                }
                looked_at += 1;
                let child = dir.join(name);
                let language = detect_language(&child);
                if language.is_empty() {
                    next.push(child);
                } else if language != own && !(script(language) && script(own)) {
                    out.push(SubProject {
                        dir: child,
                        language,
                    });
                }
            }
        }
        level = next;
    }
    out
}

/// Whether `path`, coming or going, can change [`sub_projects`] of `root`:
/// a manifest that is not in a folder the search leaves out.
pub fn is_sub_manifest(root: &Path, path: &Path) -> bool {
    let Ok(rel) = path.strip_prefix(root) else {
        return false;
    };
    let Some(name) = rel.file_name().map(|n| n.to_string_lossy()) else {
        return false;
    };
    let known = MANIFESTS.iter().any(|(m, _)| *m == name)
        || matches!(&*name, "package.json" | "tsconfig.json")
        || [".csproj", ".fsproj", ".sln"]
            .iter()
            .any(|x| name.ends_with(x));
    known
        && rel
            .parent()
            .is_none_or(|p| p.iter().all(|c| !sub_skipped(&c.to_string_lossy())))
}

/// Whether `root` is an Apache Hop project: a `project-config.json` that
/// names Hop's metadata folder. Only the start of the file is read; Hop
/// writes a few hundred bytes.
fn is_hop_project(root: &Path) -> bool {
    use std::io::Read;
    let Ok(file) = std::fs::File::open(root.join("project-config.json")) else {
        return false;
    };
    let mut head = String::new();
    file.take(64 * 1024).read_to_string(&mut head).is_ok()
        && head.contains("\"metadataBaseFolder\"")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn put(root: &Path, file: &str) {
        let p = root.join(file);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, "").unwrap();
    }

    fn subs(root: &Path) -> Vec<String> {
        sub_projects(root)
            .iter()
            .map(|s| {
                let rel = s.dir.strip_prefix(root).unwrap().to_string_lossy();
                format!("{} {}", rel.replace('\\', "/"), s.language)
            })
            .collect()
    }

    /// FEAT-0230: the owner's repository, a Flutter and a Java folder
    /// beside each other. The Gradle files Flutter keeps in `android` are
    /// the app's, and a build's modules are the build's.
    #[test]
    fn the_projects_in_the_folders_below_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "README.md");
        put(root, "flutter/pubspec.yaml");
        put(root, "flutter/android/build.gradle");
        put(root, "java/pom.xml");
        put(root, "java/web/pom.xml");
        put(root, "services/billing/settings.gradle");
        put(root, "services/billing/api/build.gradle");
        put(root, "services/node_modules/left/package.json");
        put(root, ".cache/tool/go.mod");
        put(root, "a/b/c/go.mod");
        put(root, "a/b/d/e/Cargo.toml");
        assert_eq!(detect_language(root), "");
        assert_eq!(
            subs(root),
            [
                "flutter dart",
                "java java",
                "services/billing java",
                "a/b/c go"
            ]
        );
    }

    /// A project that is something itself lists the others beside it, not
    /// its own parts.
    #[test]
    fn a_project_lists_only_the_other_languages_below_it() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "pubspec.yaml");
        put(root, "android/build.gradle");
        put(root, "packages/ui/pubspec.yaml");
        put(root, "server/build.gradle.kts");
        assert_eq!(subs(root), ["server kotlin"]);

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        put(root, "package.json");
        put(root, "packages/web/package.json");
        put(root, "packages/web/tsconfig.json");
        put(root, "java/pom.xml");
        assert_eq!(subs(root), ["java java"]);
    }

    #[test]
    fn a_manifest_that_comes_or_goes_is_told_from_a_packages_own() {
        let root = Path::new("/work/shop");
        let is = |p: &str| is_sub_manifest(root, &root.join(p));
        assert!(is("flutter/pubspec.yaml"));
        assert!(is("java/pom.xml"));
        assert!(is("api/Api.csproj"));
        assert!(!is("web/node_modules/left/package.json"));
        assert!(!is("java/src/App.java"));
        assert!(!is_sub_manifest(root, Path::new("/work/other/pom.xml")));
    }

    fn touch(dir: &Path, name: &str) {
        std::fs::write(dir.join(name), "").unwrap();
    }

    /// A repository saved in Settings -> Git is listed once as a project,
    /// and a folder already listed keeps the name the user gave it.
    #[test]
    fn add_root_lists_a_folder_once_and_keeps_an_existing_name() {
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(&repo).unwrap();
        let mut list = Projects::load(&dir.path().join("projects.toml"));
        assert!(list.add_root(&repo, "My Repo").unwrap());
        assert_eq!(list.by_root(&repo).unwrap().name, "My Repo");
        assert!(!list.add_root(&repo, "Other").unwrap());
        assert_eq!(list.all().len(), 1);
        assert_eq!(list.by_root(&repo).unwrap().name, "My Repo");
        let back = Projects::load(&dir.path().join("projects.toml"));
        assert_eq!(back.all().len(), 1, "the entry is written to disk");
    }

    /// A project's saved run configurations and the one its toolbar runs
    /// come back from disk as they were written, and a project without
    /// any writes neither key (FEAT-0188).
    #[test]
    fn saved_run_configurations_survive_a_reload() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("projects.toml");
        let mut list = Projects::load(&file);
        let mut plain = ProjectEntry::for_root(dir.path().join("plain"));
        plain.name = "plain".into();
        list.upsert(plain).unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert!(!text.contains("configs") && !text.contains("config ="));
        let mut entry = ProjectEntry::for_root(dir.path().join("shop"));
        entry.configs.push(SavedConfig {
            id: "c1".into(),
            name: "Web on 9090".into(),
            kind: ConfigKind::Run,
            folder: "web".into(),
            command: "mvn spring-boot:run -Dserver.port=9090".into(),
            env: "SPRING_PROFILES_ACTIVE=local".into(),
            build_profiles: "dev".into(),
            skip_tests: true,
            ..Default::default()
        });
        entry.config = "c1".into();
        let root = entry.root.clone();
        list.upsert(entry.clone()).unwrap();
        let back = Projects::load(&file);
        let got = back.by_root(&root).unwrap();
        assert_eq!(got.configs, entry.configs);
        assert_eq!(got.config, "c1");
    }

    /// Every language the picker offers has to have an icon and a name,
    /// or a chosen row draws as a plain folder with a blank label - and
    /// every id detection can return has to be in the list, or the
    /// picker cannot show what was detected.
    #[test]
    fn every_offered_language_has_a_name_and_every_detected_one_is_offered() {
        for (id, name) in LANGUAGES {
            assert!(!name.is_empty(), "{id} has no name");
            assert_eq!(language_name(id), *name);
        }
        assert_eq!(language_name("nonsense"), "");
        assert_eq!(language_name(""), "");
        for detected in [
            "rust",
            "go",
            "java",
            "kotlin",
            "dart",
            "elixir",
            "php",
            "ruby",
            "python",
            "zig",
            "haskell",
            "scala",
            "cpp",
            "javascript",
            "typescript",
            "csharp",
        ] {
            assert!(
                LANGUAGES.iter().any(|(k, _)| *k == detected),
                "{detected} can be detected but cannot be picked"
            );
        }
    }

    /// The environment Run sets: lines, then the two named variables,
    /// with a later value for the same key replacing the earlier one.
    #[test]
    fn a_run_configuration_becomes_an_environment() {
        let r = RunConfig {
            env: "A=1\n# note\nB = \"two words\"\nA=3\n".into(),
            spring_profiles: "dev, local".into(),
            jvm_args: "-Xmx1g".into(),
            ..Default::default()
        };
        assert_eq!(
            r.environment(),
            vec![
                ("A".to_string(), "3".to_string()),
                ("B".to_string(), "two words".to_string()),
                (
                    "SPRING_PROFILES_ACTIVE".to_string(),
                    "dev, local".to_string()
                ),
                ("JAVA_TOOL_OPTIONS".to_string(), "-Xmx1g".to_string()),
            ]
        );
        assert!(RunConfig::default().is_default());
        // An entry written before the field existed reads back with the
        // default, not an error.
        let old: ProjectEntry = toml::from_str("id = \"x\"\nname = \"n\"\nroot = \"/p\"").unwrap();
        assert!(old.run.is_default());
    }

    #[test]
    fn a_folder_is_read_from_the_manifest_it_carries() {
        let tmp = tempfile::tempdir().unwrap();
        assert_eq!(detect_language(tmp.path()), "");
        touch(tmp.path(), "package.json");
        assert_eq!(detect_language(tmp.path()), "javascript");
        touch(tmp.path(), "tsconfig.json");
        assert_eq!(detect_language(tmp.path()), "typescript");
        // A build manifest outranks the looser Node signals: a Rust
        // workspace with web assets beside it is a Rust project.
        touch(tmp.path(), "Cargo.toml");
        assert_eq!(detect_language(tmp.path()), "rust");
    }

    /// FEAT-0176: a Hop project is known by what Hop writes into its
    /// `project-config.json`, ahead of any build manifest beside it; a
    /// file of that name from something else is not one.
    #[test]
    fn a_hop_project_is_read_from_its_project_config() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("project-config.json"), "{\"name\": \"x\"}").unwrap();
        assert_eq!(detect_language(tmp.path()), "");
        touch(tmp.path(), "pom.xml");
        assert_eq!(detect_language(tmp.path()), "java");
        std::fs::write(
            tmp.path().join("project-config.json"),
            "{
  \"metadataBaseFolder\" : \"${PROJECT_HOME}/metadata\"
}",
        )
        .unwrap();
        assert_eq!(detect_language(tmp.path()), "hop");
        assert_eq!(language_name("hop"), "Apache Hop");
    }

    #[test]
    fn removing_an_entry_leaves_the_folder_alone() {
        // The whole point of the list: it refers to folders, it does not
        // own them. If this test ever fails, something has learned to
        // delete a user's source tree.
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("my-app");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("main.rs"), "fn main() {}").unwrap();

        let mut projects = Projects::load(&tmp.path().join("projects.toml"));
        let entry = ProjectEntry::for_root(&root);
        let id = entry.id.clone();
        projects.upsert(entry).unwrap();
        assert_eq!(projects.all().len(), 1);

        projects.remove(&id).unwrap();
        assert!(projects.all().is_empty(), "the entry is gone from the list");
        assert!(root.is_dir(), "the folder is untouched");
        assert!(root.join("main.rs").is_file(), "its files are untouched");
    }

    /// A list written before the language was ever detected - or by
    /// hand - still draws the right icons.
    #[test]
    fn a_blank_language_is_worked_out_when_the_list_is_read() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("svc");
        std::fs::create_dir(&root).unwrap();
        std::fs::write(
            root.join("go.mod"),
            "module svc
",
        )
        .unwrap();
        let path = tmp.path().join("projects.toml");
        std::fs::write(
            &path,
            format!(
                "schema = 1

[[project]]
id = \"a\"
name = \"Svc\"
root = '{}'
language = \"\"
order = 1
",
                root.display()
            ),
        )
        .unwrap();
        let projects = Projects::load(&path);
        assert_eq!(projects.all()[0].language, "go");
    }

    #[test]
    fn the_list_keeps_the_order_it_was_dragged_into() {
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("projects.toml");
        let mut projects = Projects::load(&path);
        for name in ["alpha", "beta", "gamma"] {
            let mut e = ProjectEntry::for_root(tmp.path().join(name));
            e.name = name.to_string();
            projects.upsert(e).unwrap();
        }
        let names = |p: &Projects| {
            p.all()
                .iter()
                .map(|e| e.name.clone())
                .collect::<Vec<_>>()
                .join(",")
        };
        assert_eq!(names(&projects), "alpha,beta,gamma");
        projects.reorder(2, 0).unwrap();
        assert_eq!(names(&projects), "gamma,alpha,beta");
        // And it survives a reload, which is what the order is for.
        assert_eq!(names(&Projects::load(&path)), "gamma,alpha,beta");
    }

    #[test]
    fn a_folder_is_found_whatever_the_separator_or_trailing_slash() {
        let tmp = tempfile::tempdir().unwrap();
        let mut projects = Projects::load(&tmp.path().join("projects.toml"));
        let root = tmp.path().join("app");
        projects.upsert(ProjectEntry::for_root(&root)).unwrap();
        assert!(projects.by_root(&root).is_some());
        assert!(
            projects
                .by_root(&PathBuf::from(format!("{}/", root.display())))
                .is_some()
        );
    }
}
