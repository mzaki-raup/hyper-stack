//! The modules of a multi-module build, read from its build files.
//!
//! A Maven project is rarely one `pom.xml`: the root names its modules,
//! which name theirs, and each module has source folders of its own. The
//! same goes for a Gradle build and the projects its `settings.gradle`
//! includes. This reads that shape without running the build tool, so the
//! project tree can say which folder is a module and which holds sources,
//! and the build window can run a goal in one module (FEAT-0184).
//!
//! It reads files, so it is called on the blocking pool, never from `ui`.

use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

/// The most modules one build is read for; a build with more shows these.
const MODULE_CAP: usize = 500;
/// How deep modules of modules are followed.
const DEPTH_CAP: usize = 12;

/// Which build tool the modules belong to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Build {
    Maven,
    Gradle,
}

/// One module: a folder with a build file of its own.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Module {
    pub dir: PathBuf,
    /// Maven's `artifactId`, or Gradle's project path (`:api:core`); the
    /// folder's name when the build file names none.
    pub name: String,
    /// Maven's `packaging` (`jar` when it names none); empty for Gradle.
    pub packaging: String,
    pub children: Vec<Module>,
}

/// What a folder inside a module holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RootKind {
    Source,
    Test,
    Resources,
    TestResources,
    /// Build output: `target`, `build`.
    Excluded,
}

/// What the project tree says about one folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Mark {
    /// A module, with its name when that differs from the folder's.
    Module(Option<String>),
    Root(RootKind),
    /// A project in a folder of its own, by its language's id (FEAT-0230).
    Project(&'static str),
}

/// A build and its modules, the root first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Model {
    pub build: Build,
    pub root: Module,
}

impl Model {
    /// Every module, parents before their children.
    pub fn modules(&self) -> Vec<&Module> {
        fn walk<'a>(m: &'a Module, out: &mut Vec<&'a Module>) {
            out.push(m);
            for c in &m.children {
                walk(c, out);
            }
        }
        let mut out = Vec::new();
        walk(&self.root, &mut out);
        out
    }

    /// The marks of the project tree: each module folder and each source
    /// folder that exists, by path.
    pub fn marks(&self) -> Vec<(PathBuf, Mark)> {
        let mut out = Vec::new();
        for m in self.modules() {
            let folder = m.dir.file_name().map(|n| n.to_string_lossy().to_string());
            let named = (folder.as_deref() != Some(m.name.as_str())).then(|| m.name.clone());
            out.push((m.dir.clone(), Mark::Module(named)));
            for (dir, kind) in source_roots(&m.dir, self.build) {
                out.push((dir, Mark::Root(kind)));
            }
        }
        out
    }
}

/// The build at `root` and its modules, or `None` for a folder that is
/// neither a Maven nor a Gradle build.
pub fn read(root: &Path) -> Option<Model> {
    if root.join("pom.xml").is_file() {
        let mut seen = HashSet::new();
        let mut budget = MODULE_CAP;
        let root = maven_module(root, &mut seen, &mut budget, 0)?;
        return Some(Model {
            build: Build::Maven,
            root,
        });
    }
    let settings = ["settings.gradle", "settings.gradle.kts"]
        .iter()
        .map(|n| root.join(n))
        .find(|p| p.is_file());
    let has_build = root.join("build.gradle").is_file() || root.join("build.gradle.kts").is_file();
    if settings.is_none() && !has_build {
        return None;
    }
    let text = settings
        .and_then(|p| std::fs::read_to_string(p).ok())
        .unwrap_or_default();
    let mut children: Vec<Module> = gradle_includes(&text)
        .into_iter()
        .filter_map(|project| {
            let dir = join_clean(root, &project.trim_start_matches(':').replace(':', "/"));
            dir.is_dir().then(|| Module {
                dir,
                name: project,
                packaging: String::new(),
                children: Vec::new(),
            })
        })
        .take(MODULE_CAP)
        .collect();
    children.dedup_by(|a, b| a.dir == b.dir);
    Some(Model {
        build: Build::Gradle,
        root: Module {
            dir: root.to_path_buf(),
            name: folder_name(root),
            packaging: String::new(),
            children,
        },
    })
}

fn folder_name(dir: &Path) -> String {
    dir.file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| dir.to_string_lossy().to_string())
}

/// `dir/rel` with `.` and `..` resolved by name, not on disk, so the path
/// compares equal to the one the project tree built.
fn join_clean(dir: &Path, rel: &str) -> PathBuf {
    let mut out = dir.to_path_buf();
    for c in Path::new(rel).components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

/// The module in `dir` and, through its `<modules>`, those under it.
fn maven_module(
    dir: &Path,
    seen: &mut HashSet<PathBuf>,
    budget: &mut usize,
    depth: usize,
) -> Option<Module> {
    if *budget == 0 || depth > DEPTH_CAP || !seen.insert(dir.to_path_buf()) {
        return None;
    }
    let text = std::fs::read_to_string(dir.join("pom.xml")).ok()?;
    *budget -= 1;
    let pom = parse_pom(&text);
    let children = pom
        .modules
        .iter()
        .filter_map(|m| {
            // A module is a folder, or the path of a POM in one.
            let target = join_clean(dir, m.trim());
            let child = if target.extension().is_some_and(|x| x == "xml") {
                target.parent()?.to_path_buf()
            } else {
                target
            };
            maven_module(&child, seen, budget, depth + 1)
        })
        .collect();
    Some(Module {
        dir: dir.to_path_buf(),
        name: pom.artifact_id.unwrap_or_else(|| folder_name(dir)),
        packaging: pom.packaging.unwrap_or_else(|| "jar".into()),
        children,
    })
}

/// What this reads from a POM.
#[derive(Debug, Default, PartialEq, Eq)]
struct Pom {
    artifact_id: Option<String>,
    packaging: Option<String>,
    /// `<modules>` (Maven 4: `<subprojects>`) of the project and of every
    /// profile: a module a profile adds is still a module of the build.
    modules: Vec<String>,
}

fn parse_pom(text: &str) -> Pom {
    let Ok(doc) = roxmltree::Document::parse(text) else {
        return Pom::default();
    };
    let project = doc.root_element();
    let child_text = |node: roxmltree::Node, name: &str| -> Option<String> {
        node.children()
            .find(|c| c.is_element() && c.tag_name().name() == name)
            .and_then(|c| c.text())
            .map(|t| t.trim().to_string())
            .filter(|t| !t.is_empty())
    };
    let mut modules = Vec::new();
    let mut collect = |node: roxmltree::Node| {
        for list in node
            .children()
            .filter(|c| c.is_element() && matches!(c.tag_name().name(), "modules" | "subprojects"))
        {
            for m in list.children().filter(|c| c.is_element()) {
                if let Some(t) = m.text().map(str::trim).filter(|t| !t.is_empty())
                    && !modules.iter().any(|x| x == t)
                {
                    modules.push(t.to_string());
                }
            }
        }
    };
    collect(project);
    for profiles in project
        .children()
        .filter(|c| c.is_element() && c.tag_name().name() == "profiles")
    {
        for profile in profiles.children().filter(|c| c.is_element()) {
            collect(profile);
        }
    }
    Pom {
        artifact_id: child_text(project, "artifactId"),
        packaging: child_text(project, "packaging"),
        modules,
    }
}

/// The ids of the profiles a POM declares, in the file's order.
pub fn profile_ids(pom: &str) -> Vec<String> {
    let Ok(doc) = roxmltree::Document::parse(pom) else {
        return Vec::new();
    };
    let named = |n: &roxmltree::Node, name: &str| n.is_element() && n.tag_name().name() == name;
    doc.root_element()
        .children()
        .filter(|c| named(c, "profiles"))
        .flat_map(|list| list.children().filter(|c| named(c, "profile")))
        .filter_map(|profile| {
            profile
                .children()
                .find(|c| named(c, "id"))
                .and_then(|id| id.text())
                .map(|t| t.trim().to_string())
                .filter(|t| !t.is_empty())
        })
        .collect()
}

/// The project paths a `settings.gradle` includes: `include 'a', ':b:c'`
/// and `include("a")`, comments left out. `includeBuild` is another build,
/// not a project of this one.
fn gradle_includes(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for line in text.lines() {
        let line = line.split("//").next().unwrap_or("").trim();
        let Some(rest) = line.strip_prefix("include") else {
            continue;
        };
        if !rest.starts_with([' ', '(', '\t', '\'', '"']) {
            continue;
        }
        let mut quote: Option<char> = None;
        let mut current = String::new();
        for ch in rest.chars() {
            match quote {
                Some(q) if ch == q => {
                    let project = format!(":{}", current.trim_start_matches(':'));
                    if project.len() > 1 && !out.contains(&project) {
                        out.push(project);
                    }
                    current.clear();
                    quote = None;
                }
                Some(_) => current.push(ch),
                None if ch == '\'' || ch == '"' => quote = Some(ch),
                None => {}
            }
        }
    }
    out
}

/// The source folders of a module that exist on disk, in the build's
/// standard layout.
pub fn source_roots(module: &Path, build: Build) -> Vec<(PathBuf, RootKind)> {
    const LANGS: [&str; 4] = ["java", "kotlin", "groovy", "scala"];
    let mut out = Vec::new();
    let mut add = |rel: &str, kind: RootKind| {
        let dir = join_clean(module, rel);
        if dir.is_dir() {
            out.push((dir, kind));
        }
    };
    for lang in LANGS {
        add(&format!("src/main/{lang}"), RootKind::Source);
        add(&format!("src/test/{lang}"), RootKind::Test);
    }
    add("src/main/resources", RootKind::Resources);
    add("src/test/resources", RootKind::TestResources);
    add(
        match build {
            Build::Maven => "target",
            Build::Gradle => "build",
        },
        RootKind::Excluded,
    );
    out
}

/// Maven's lifecycle phases, as its tool window lists them.
pub const MAVEN_PHASES: [&str; 9] = [
    "clean", "validate", "compile", "test", "package", "verify", "install", "site", "deploy",
];

/// The Gradle tasks every Java build has.
pub const GRADLE_TASKS: [&str; 5] = ["clean", "assemble", "build", "check", "test"];

/// The goals the build window offers for a module of `build`.
pub fn goals(build: Build) -> &'static [&'static str] {
    match build {
        Build::Maven => &MAVEN_PHASES,
        Build::Gradle => &GRADLE_TASKS,
    }
}

/// A click on a goal's row: `goal` joins `picked` (the goals picked for
/// the module `dir`) or leaves it. Picks are of one module at a time -
/// a goal of another module starts a new set - and are kept in the
/// order of `all`, the build's own, so `clean` runs before `compile`
/// whichever was clicked first.
pub fn toggle_goal(
    picked: &mut Option<(PathBuf, Vec<&'static str>)>,
    dir: &Path,
    goal: &'static str,
    all: &[&'static str],
) {
    let (at, goals) = picked.get_or_insert_with(|| (dir.to_path_buf(), Vec::new()));
    if at != dir {
        *at = dir.to_path_buf();
        goals.clear();
    }
    if goals.contains(&goal) {
        goals.retain(|g| *g != goal);
    } else {
        goals.push(goal);
        goals.sort_by_key(|g| all.iter().position(|a| a == g));
    }
    if goals.is_empty() {
        *picked = None;
    }
}

/// What the build window may add to every goal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GoalOptions {
    pub skip_tests: bool,
    pub offline: bool,
}

/// The command that runs `goals` for `module`, one after another in the
/// order given, started in the build's root folder with `tool` (the
/// wrapper, the configured command or the bare name). A Maven module
/// runs through its own POM, a Gradle project through its path.
pub fn goal_command(
    model: &Model,
    module: &Module,
    goals: &[&str],
    tool: &str,
    options: GoalOptions,
) -> String {
    let mut parts = vec![tool.to_string()];
    let is_root = module.dir == model.root.dir;
    match model.build {
        Build::Maven => {
            if !is_root {
                let pom = module
                    .dir
                    .strip_prefix(&model.root.dir)
                    .unwrap_or(&module.dir)
                    .join("pom.xml")
                    .to_string_lossy()
                    .replace('\\', "/");
                parts.push(if pom.contains(' ') {
                    format!("-f \"{pom}\"")
                } else {
                    format!("-f {pom}")
                });
            }
            parts.extend(goals.iter().map(|g| g.to_string()));
            if options.skip_tests {
                parts.push("-DskipTests".into());
            }
            if options.offline {
                parts.push("-o".into());
            }
        }
        Build::Gradle => {
            parts.extend(goals.iter().map(|goal| {
                if is_root {
                    goal.to_string()
                } else {
                    format!("{}:{goal}", module.name)
                }
            }));
            if options.skip_tests {
                parts.push("-x test".into());
            }
            if options.offline {
                parts.push("--offline".into());
            }
        }
    }
    parts.join(" ")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn pom(artifact: &str, packaging: &str, modules: &[&str]) -> String {
        let modules: String = modules
            .iter()
            .map(|m| format!("<module>{m}</module>"))
            .collect();
        format!(
            r#"<?xml version="1.0"?>
<project xmlns="http://maven.apache.org/POM/4.0.0">
  <parent><artifactId>not-this-one</artifactId></parent>
  <artifactId>{artifact}</artifactId>
  <packaging>{packaging}</packaging>
  <modules>{modules}</modules>
</project>"#
        )
    }

    /// A shop with an API, a web module holding one of its own, and a
    /// module only a profile adds.
    fn shop(root: &Path) {
        write(
            &root.join("pom.xml"),
            &pom("shop-parent", "pom", &["api", "web"]).replace(
                "</project>",
                "<profiles><profile><id>it</id><modules><module>it-tests/pom.xml</module>\
                 </modules></profile></profiles></project>",
            ),
        );
        write(&root.join("api/pom.xml"), &pom("shop-api", "jar", &[]));
        write(
            &root.join("web/pom.xml"),
            &pom("web", "pom", &["admin", "../api"]),
        );
        write(&root.join("web/admin/pom.xml"), "<project/>");
        write(&root.join("it-tests/pom.xml"), &pom("shop-it", "jar", &[]));
        std::fs::create_dir_all(root.join("api/src/main/java")).unwrap();
        std::fs::create_dir_all(root.join("api/src/test/java")).unwrap();
        std::fs::create_dir_all(root.join("api/src/main/resources")).unwrap();
        std::fs::create_dir_all(root.join("api/target")).unwrap();
    }

    #[test]
    fn a_maven_build_is_read_module_by_module() {
        let tmp = tempfile::tempdir().unwrap();
        shop(tmp.path());
        let model = read(tmp.path()).unwrap();
        assert_eq!(model.build, Build::Maven);
        assert_eq!(model.root.name, "shop-parent");
        assert_eq!(model.root.packaging, "pom");
        let names: Vec<&str> = model.modules().iter().map(|m| m.name.as_str()).collect();
        // The parent's artifactId is not the project's; a module named
        // twice (web's "../api") is read once; a POM with no artifactId
        // takes its folder's name and the default packaging.
        assert_eq!(
            names,
            ["shop-parent", "shop-api", "web", "admin", "shop-it"]
        );
        let admin = model.modules()[3];
        assert_eq!(admin.packaging, "jar");
        assert_eq!(admin.dir, tmp.path().join("web").join("admin"));
    }

    #[test]
    fn modules_that_name_each_other_end() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("pom.xml"), &pom("a", "pom", &["b"]));
        write(&tmp.path().join("b/pom.xml"), &pom("b", "pom", &[".."]));
        let model = read(tmp.path()).unwrap();
        assert_eq!(model.modules().len(), 2);
    }

    #[test]
    fn a_pom_that_is_not_xml_is_still_a_module() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("pom.xml"), "<project><modules>");
        let model = read(tmp.path()).unwrap();
        assert_eq!(model.root.name, folder_name(tmp.path()));
        assert!(model.root.children.is_empty());
    }

    #[test]
    fn the_tree_marks_modules_and_the_source_folders_that_exist() {
        let tmp = tempfile::tempdir().unwrap();
        shop(tmp.path());
        let model = read(tmp.path()).unwrap();
        let marks = model.marks();
        let mark = |rel: &str| {
            let p = join_clean(tmp.path(), rel);
            marks.iter().find(|(d, _)| *d == p).map(|(_, m)| m.clone())
        };
        // Named when the artifactId is not the folder's name.
        assert_eq!(mark("api"), Some(Mark::Module(Some("shop-api".into()))));
        assert_eq!(mark("web"), Some(Mark::Module(None)));
        assert_eq!(
            mark("api/src/main/java"),
            Some(Mark::Root(RootKind::Source))
        );
        assert_eq!(mark("api/src/test/java"), Some(Mark::Root(RootKind::Test)));
        assert_eq!(
            mark("api/src/main/resources"),
            Some(Mark::Root(RootKind::Resources))
        );
        assert_eq!(mark("api/target"), Some(Mark::Root(RootKind::Excluded)));
        // A folder that is not there is not marked.
        assert_eq!(mark("web/src/main/java"), None);
    }

    #[test]
    fn picked_goals_are_of_one_module_and_in_lifecycle_order() {
        let (a, b) = (Path::new("a"), Path::new("b"));
        let mut picked = None;
        toggle_goal(&mut picked, a, "compile", &MAVEN_PHASES);
        toggle_goal(&mut picked, a, "clean", &MAVEN_PHASES);
        assert_eq!(
            picked,
            Some((a.to_path_buf(), vec!["clean", "compile"])),
            "clean was clicked second and still runs first"
        );
        toggle_goal(&mut picked, a, "compile", &MAVEN_PHASES);
        assert_eq!(picked, Some((a.to_path_buf(), vec!["clean"])));
        toggle_goal(&mut picked, b, "install", &MAVEN_PHASES);
        assert_eq!(picked, Some((b.to_path_buf(), vec!["install"])));
        toggle_goal(&mut picked, b, "install", &MAVEN_PHASES);
        assert_eq!(picked, None);
    }

    #[test]
    fn a_goal_runs_through_the_modules_own_pom() {
        let tmp = tempfile::tempdir().unwrap();
        shop(tmp.path());
        let model = read(tmp.path()).unwrap();
        let none = GoalOptions::default();
        assert_eq!(
            goal_command(&model, &model.root, &["package"], "mvn", none),
            "mvn package"
        );
        let admin = model.modules()[3];
        assert_eq!(
            goal_command(&model, admin, &["test"], "mvnw.cmd", none),
            "mvnw.cmd -f web/admin/pom.xml test"
        );
        let both = GoalOptions {
            skip_tests: true,
            offline: true,
        };
        assert_eq!(
            goal_command(&model, &model.root, &["install"], "mvn", both),
            "mvn install -DskipTests -o"
        );
        // Several goals are one command, in the order they were given.
        assert_eq!(
            goal_command(&model, admin, &["clean", "compile"], "mvn", both),
            "mvn -f web/admin/pom.xml clean compile -DskipTests -o"
        );
    }

    #[test]
    fn a_gradle_build_lists_the_projects_it_includes() {
        let tmp = tempfile::tempdir().unwrap();
        write(
            &tmp.path().join("settings.gradle.kts"),
            "rootProject.name = \"shop\"\n\
             include(\"api\", \":web:admin\") // include(\"gone\")\n\
             include 'missing'\n\
             includeBuild(\"build-logic\")\n",
        );
        std::fs::create_dir_all(tmp.path().join("api/src/main/kotlin")).unwrap();
        std::fs::create_dir_all(tmp.path().join("web/admin")).unwrap();
        std::fs::create_dir_all(tmp.path().join("build-logic")).unwrap();
        let model = read(tmp.path()).unwrap();
        assert_eq!(model.build, Build::Gradle);
        let names: Vec<&str> = model.modules().iter().map(|m| m.name.as_str()).collect();
        // Only folders that are there; never an included build.
        assert_eq!(names[1..], [":api", ":web:admin"]);
        assert_eq!(
            source_roots(&model.root.children[0].dir, Build::Gradle),
            [(
                tmp.path()
                    .join("api")
                    .join("src")
                    .join("main")
                    .join("kotlin"),
                RootKind::Source
            )]
        );
        let options = GoalOptions {
            skip_tests: true,
            offline: false,
        };
        assert_eq!(
            goal_command(
                &model,
                &model.root.children[1],
                &["build"],
                "gradlew.bat",
                options
            ),
            "gradlew.bat :web:admin:build -x test"
        );
        assert_eq!(
            goal_command(
                &model,
                &model.root.children[1],
                &["clean", "build"],
                "gradlew.bat",
                options
            ),
            "gradlew.bat :web:admin:clean :web:admin:build -x test"
        );
        assert_eq!(
            goal_command(
                &model,
                &model.root,
                &["clean"],
                "gradle",
                GoalOptions::default()
            ),
            "gradle clean"
        );
    }

    #[test]
    fn a_folder_with_no_build_file_has_no_modules() {
        let tmp = tempfile::tempdir().unwrap();
        write(&tmp.path().join("Cargo.toml"), "[package]");
        assert!(read(tmp.path()).is_none());
    }
}
