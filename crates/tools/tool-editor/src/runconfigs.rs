//! The run configurations of a project: the ones its build files imply
//! and the ones the user saved (FEAT-0187, FEAT-0188).
//!
//! A multi-module build is not run as one thing. Its web module is run,
//! its API is built, and which module can run at all is written in the
//! module's own files - a Spring Boot application class, a `main`, the
//! Gradle `application` plugin. This reads that, without running the
//! build tool, and turns it into a list the toolbar's dropdown offers:
//! a Run for each module that can run and a Build for each module.
//!
//! [`facts`] reads files, so it is called on the blocking pool, never
//! from `ui`. [`generated`] only formats what was read.

use std::path::{Path, PathBuf};

use hs_core::projects::{ConfigKind, RunConfig, SavedConfig};
use hs_core::settings::Editor as EditorSettings;

use crate::modules::{Build, Model, Module};
use crate::project::{self, Kind, Project};

/// The most source files one module is searched for its entry point.
const FILE_CAP: usize = 4000;
/// A source file larger than this is not an entry point worth reading.
const SIZE_CAP: u64 = 512 * 1024;

/// The id of the configuration that runs the file in front.
pub const CURRENT_FILE: &str = "gen:file";

/// One thing the toolbar can run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// A saved configuration's own id, or `gen:<kind>:<module folder>`.
    pub id: String,
    /// A saved configuration's name; a generated one's module or file.
    pub name: String,
    pub kind: ConfigKind,
    pub cwd: PathBuf,
    pub command: String,
    pub env: Vec<(String, String)>,
    /// A web application: the address it prints opens in the Browser.
    pub web: bool,
    /// Saved by the user, not made from the build files.
    pub saved: bool,
}

/// What a module's own files say about running it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    pub spring_boot: bool,
    /// The class with the `main` method, fully qualified.
    pub main_class: Option<String>,
    /// Gradle's `application` plugin.
    pub application: bool,
}

impl Facts {
    fn runs(&self) -> bool {
        self.spring_boot || self.main_class.is_some() || self.application
    }
}

/// What every module of `model` says about running it, by its folder.
/// Reads build files and sources: blocking pool only.
pub fn facts(model: &Model) -> Vec<(PathBuf, Facts)> {
    model
        .modules()
        .into_iter()
        .map(|m| {
            let f = match model.build {
                Build::Maven => maven_facts(m),
                Build::Gradle => gradle_facts(m),
            };
            (m.dir.clone(), f)
        })
        .collect()
}

fn maven_facts(m: &Module) -> Facts {
    // A `pom` module is a parent or an aggregator: it has nothing to run.
    if m.packaging == "pom" {
        return Facts::default();
    }
    let mut out = Facts::default();
    let mut budget = FILE_CAP;
    for lang in ["java", "kotlin"] {
        let dir = m.dir.join("src").join("main").join(lang);
        if dir.is_dir() && find_entry(&dir, &mut budget, &mut out) {
            break;
        }
    }
    out
}

/// Walk `dir` for an entry point, names in order so the answer is the
/// same every time. `true` once a Spring Boot application is found,
/// which ends the search; a plain `main` is kept and the walk goes on.
fn find_entry(dir: &Path, budget: &mut usize, out: &mut Facts) -> bool {
    let Ok(read) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut entries: Vec<PathBuf> = read.filter_map(|e| e.ok().map(|e| e.path())).collect();
    entries.sort();
    for path in entries {
        if path.is_dir() {
            if find_entry(&path, budget, out) {
                return true;
            }
            continue;
        }
        let kotlin = path.extension().is_some_and(|x| x == "kt");
        if !kotlin && path.extension().is_none_or(|x| x != "java") {
            continue;
        }
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        if std::fs::metadata(&path).is_ok_and(|m| m.len() > SIZE_CAP) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&path) else {
            continue;
        };
        let boot = text.contains("@SpringBootApplication");
        let main = if kotlin {
            text.contains("fun main(")
        } else {
            text.contains("static void main(")
        };
        if !boot && !main {
            continue;
        }
        if boot || out.main_class.is_none() {
            out.main_class = class_name(&path, &text, kotlin && !boot);
        }
        if boot {
            out.spring_boot = true;
            return true;
        }
    }
    false
}

/// `package.Class` for a source file; a Kotlin file's top-level `main`
/// lives in `<File>Kt`.
fn class_name(path: &Path, text: &str, file_class: bool) -> Option<String> {
    let stem = path.file_stem()?.to_string_lossy().to_string();
    let class = if file_class {
        format!("{stem}Kt")
    } else {
        stem
    };
    let package = text.lines().find_map(|l| {
        let l = l.trim();
        let rest = l.strip_prefix("package ")?;
        Some(rest.trim().trim_end_matches(';').trim().to_string())
    });
    Some(match package {
        Some(p) if !p.is_empty() => format!("{p}.{class}"),
        _ => class,
    })
}

fn gradle_facts(m: &Module) -> Facts {
    let text = ["build.gradle", "build.gradle.kts"]
        .iter()
        .find_map(|n| std::fs::read_to_string(m.dir.join(n)).ok())
        .unwrap_or_default();
    Facts {
        spring_boot: text.contains("org.springframework.boot"),
        main_class: None,
        application: text.lines().map(str::trim).any(|l| {
            l == "application"
                || l.contains("id 'application'")
                || l.contains("id \"application\"")
                || l.contains("id(\"application\")")
                || l.contains("plugin: 'application'")
                || l.contains("plugin: \"application\"")
        }),
    }
}

/// A module's folder below the build's root, with `/` between its parts;
/// empty for the root itself.
fn rel(model: &Model, module: &Module) -> String {
    module
        .dir
        .strip_prefix(&model.root.dir)
        .unwrap_or(&module.dir)
        .to_string_lossy()
        .replace('\\', "/")
}

fn quoted(arg: &str) -> String {
    if arg.contains(' ') {
        format!("\"{arg}\"")
    } else {
        arg.to_string()
    }
}

/// The configurations `project`'s build files imply, Runs before Builds.
///
/// A project with one module has its own Run and Build (§14). A build
/// with modules has a Build for the whole of it, a Run for every module
/// that can run and a Build for every module, each started from the
/// build's root.
pub fn generated(
    root: &Path,
    project: &Project,
    model: Option<&Model>,
    facts: &[(PathBuf, Facts)],
    settings: &EditorSettings,
    run: &RunConfig,
) -> Vec<Config> {
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let whole = |kind: ConfigKind, name: &str| Config {
        id: match kind {
            ConfigKind::Run => "gen:run:".into(),
            ConfigKind::Build => "gen:build:".into(),
        },
        name: name.to_string(),
        kind,
        cwd: root.to_path_buf(),
        command: match kind {
            ConfigKind::Run => project::run_command_with(project, settings, run),
            ConfigKind::Build => project::build_command(project, settings),
        },
        env: match kind {
            ConfigKind::Run => run.environment(),
            ConfigKind::Build => Vec::new(),
        },
        web: kind == ConfigKind::Run && project.web,
        saved: false,
    };
    let Some(model) = model.filter(|m| !m.root.children.is_empty()) else {
        return vec![
            whole(ConfigKind::Run, &name),
            whole(ConfigKind::Build, &name),
        ];
    };
    let tool = project::tool(project, settings);
    let fact = |m: &Module| facts.iter().find(|(d, _)| *d == m.dir).map(|(_, f)| f);
    let mut runs = Vec::new();
    let mut builds = vec![whole(ConfigKind::Build, &model.root.name)];
    for m in model.modules() {
        let rel = rel(model, m);
        let is_root = rel.is_empty();
        if let Some(f) = fact(m).filter(|f| f.runs()) {
            let base = match model.build {
                Build::Maven => {
                    let pom = if is_root {
                        String::new()
                    } else {
                        format!(" -f {}", quoted(&format!("{rel}/pom.xml")))
                    };
                    match &f.main_class {
                        _ if f.spring_boot => format!("{tool}{pom} spring-boot:run"),
                        Some(class) => {
                            format!("{tool} -q{pom} compile exec:java -Dexec.mainClass={class}")
                        }
                        None => format!("{tool} -q{pom} compile exec:java"),
                    }
                }
                Build::Gradle => {
                    let task = if f.spring_boot { "bootRun" } else { "run" };
                    if is_root {
                        format!("{tool} {task}")
                    } else {
                        format!("{tool} {}:{task}", m.name)
                    }
                }
            };
            let kind = match model.build {
                Build::Maven => Kind::Maven,
                Build::Gradle => Kind::Gradle,
            };
            runs.push(Config {
                id: format!("gen:run:{rel}"),
                name: m.name.clone(),
                kind: ConfigKind::Run,
                cwd: model.root.dir.clone(),
                command: project::with_run_settings(kind, base, run),
                env: run.environment(),
                web: f.spring_boot,
                saved: false,
            });
        }
        if !is_root {
            builds.push(Config {
                id: format!("gen:build:{rel}"),
                name: m.name.clone(),
                kind: ConfigKind::Build,
                cwd: model.root.dir.clone(),
                command: match model.build {
                    // The module and what it needs from its siblings.
                    Build::Maven => {
                        format!("{tool} -pl {} -am package -DskipTests", quoted(&rel))
                    }
                    Build::Gradle => format!("{tool} {}:build -x test", m.name),
                },
                env: Vec::new(),
                web: false,
                saved: false,
            });
        }
    }
    runs.extend(builds);
    runs
}

/// A saved configuration as the toolbar runs it.
pub fn from_saved(root: &Path, project: Option<&Project>, saved: &SavedConfig) -> Config {
    let folder = saved.folder.trim();
    Config {
        id: saved.id.clone(),
        name: saved.name.clone(),
        kind: saved.kind,
        cwd: if folder.is_empty() {
            root.to_path_buf()
        } else {
            root.join(folder)
        },
        command: saved.command.trim().to_string(),
        env: RunConfig {
            env: saved.env.clone(),
            ..Default::default()
        }
        .environment(),
        web: saved.kind == ConfigKind::Run && project.is_some_and(|p| p.web),
        saved: true,
    }
}

/// A saved configuration that starts as a copy of `from`, for the user
/// to change; `name` is what the list shows it as.
pub fn copy_of(root: &Path, from: Option<&Config>, name: String) -> SavedConfig {
    let Some(from) = from else {
        return SavedConfig {
            id: hs_core::new_id(),
            name,
            ..Default::default()
        };
    };
    SavedConfig {
        id: hs_core::new_id(),
        name,
        kind: from.kind,
        folder: from
            .cwd
            .strip_prefix(root)
            .unwrap_or(Path::new(""))
            .to_string_lossy()
            .replace('\\', "/"),
        command: from.command.clone(),
        env: from
            .env
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("\n"),
    }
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
            "<project><artifactId>{artifact}</artifactId><packaging>{packaging}</packaging>\
             <modules>{modules}</modules></project>"
        )
    }

    fn maven() -> Project {
        Project {
            kind: Kind::Maven,
            spring_boot: false,
            web: false,
            wrapper: None,
        }
    }

    fn lines(configs: &[Config]) -> Vec<String> {
        configs
            .iter()
            .map(|c| format!("{:?} {} | {}", c.kind, c.name, c.command))
            .collect()
    }

    /// A shop: a parent, a library, a Spring Boot web module, a batch
    /// module with a plain `main`, and a module of the web one.
    fn shop(root: &Path) {
        write(
            &root.join("pom.xml"),
            &pom("shop-parent", "pom", &["api", "web", "batch"]),
        );
        write(&root.join("api/pom.xml"), &pom("shop-api", "jar", &[]));
        write(
            &root.join("api/src/main/java/shop/api/Price.java"),
            "package shop.api;\npublic class Price {}\n",
        );
        write(&root.join("web/pom.xml"), &pom("shop-web", "jar", &[]));
        write(
            &root.join("web/src/main/java/shop/web/Tool.java"),
            "package shop.web;\nclass Tool { public static void main(String[] a) {} }\n",
        );
        write(
            &root.join("web/src/main/java/shop/web/WebApp.java"),
            "package shop.web;\n@SpringBootApplication\npublic class WebApp {\n  \
             public static void main(String[] a) {}\n}\n",
        );
        write(&root.join("batch/pom.xml"), &pom("shop-batch", "jar", &[]));
        write(
            &root.join("batch/src/main/java/shop/batch/Nightly.java"),
            "package shop.batch;\npublic class Nightly {\n  \
             public static void main(String[] args) {}\n}\n",
        );
    }

    /// Each module of a Maven build gets a Build, and a Run when its own
    /// sources have an entry point: Spring Boot's goal for an application
    /// class, `exec:java` with the class named for a plain `main`. A
    /// library and the parent get no Run.
    #[test]
    fn a_maven_build_gets_a_run_per_runnable_module_and_a_build_per_module() {
        let tmp = tempfile::tempdir().unwrap();
        shop(tmp.path());
        let model = crate::modules::read(tmp.path()).unwrap();
        let facts = facts(&model);
        let got = generated(
            tmp.path(),
            &maven(),
            Some(&model),
            &facts,
            &EditorSettings::default(),
            &RunConfig::default(),
        );
        assert_eq!(
            lines(&got),
            [
                "Run shop-web | mvn -f web/pom.xml spring-boot:run",
                "Run shop-batch | mvn -q -f batch/pom.xml compile exec:java \
                 -Dexec.mainClass=shop.batch.Nightly",
                "Build shop-parent | mvn package -DskipTests",
                "Build shop-api | mvn -pl api -am package -DskipTests",
                "Build shop-web | mvn -pl web -am package -DskipTests",
                "Build shop-batch | mvn -pl batch -am package -DskipTests",
            ]
        );
        assert!(got[0].web, "a Spring Boot module is a web application");
        assert!(got.iter().all(|c| c.cwd == tmp.path() && !c.saved));
        let ids: Vec<&str> = got.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids[0], "gen:run:web");
        assert_eq!(ids[2], "gen:build:");
        assert_eq!(ids[3], "gen:build:api");
    }

    /// The project's run settings reach a module's Run as they reach the
    /// project's own: profiles, skip-tests, arguments and environment.
    #[test]
    fn a_modules_run_carries_the_projects_run_settings() {
        let tmp = tempfile::tempdir().unwrap();
        shop(tmp.path());
        let model = crate::modules::read(tmp.path()).unwrap();
        let facts = facts(&model);
        let run = RunConfig {
            build_profiles: "dev".into(),
            args: "-Dserver.port=9090".into(),
            spring_profiles: "local".into(),
            ..Default::default()
        };
        let got = generated(
            tmp.path(),
            &maven(),
            Some(&model),
            &facts,
            &EditorSettings::default(),
            &run,
        );
        assert_eq!(
            got[0].command,
            "mvn -f web/pom.xml spring-boot:run -Pdev -Dserver.port=9090"
        );
        assert_eq!(
            got[0].env,
            [("SPRING_PROFILES_ACTIVE".to_string(), "local".to_string())]
        );
        assert!(got[2].env.is_empty(), "a build takes no run environment");
    }

    /// A project that is one module keeps the Run and Build it always
    /// had (§14), under the folder's name.
    #[test]
    fn a_single_module_project_keeps_its_own_run_and_build() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("solo");
        write(&root.join("pom.xml"), &pom("solo", "jar", &[]));
        let model = crate::modules::read(&root).unwrap();
        let got = generated(
            &root,
            &maven(),
            Some(&model),
            &facts(&model),
            &EditorSettings::default(),
            &RunConfig::default(),
        );
        assert_eq!(
            lines(&got),
            [
                "Run solo | mvn -q compile exec:java",
                "Build solo | mvn package -DskipTests",
            ]
        );
    }

    /// A Gradle build: `bootRun` for a Spring Boot project, `run` for
    /// one with the application plugin, by the project's path.
    #[test]
    fn a_gradle_build_runs_its_projects_by_path() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(
            &root.join("settings.gradle"),
            "include 'api', 'web', 'cli'\n",
        );
        write(
            &root.join("api/build.gradle"),
            "plugins { id 'java-library' }",
        );
        write(
            &root.join("web/build.gradle"),
            "plugins { id 'org.springframework.boot' version '3.3.0' }",
        );
        write(
            &root.join("cli/build.gradle.kts"),
            "plugins {\n    application\n}\n",
        );
        let model = crate::modules::read(root).unwrap();
        let project = Project {
            kind: Kind::Gradle,
            ..maven()
        };
        let got = generated(
            root,
            &project,
            Some(&model),
            &facts(&model),
            &EditorSettings::default(),
            &RunConfig::default(),
        );
        let name = model.root.name.clone();
        assert_eq!(
            lines(&got),
            [
                "Run :web | gradle :web:bootRun".to_string(),
                "Run :cli | gradle :cli:run".to_string(),
                format!("Build {name} | gradle build -x test"),
                "Build :api | gradle :api:build -x test".to_string(),
                "Build :web | gradle :web:build -x test".to_string(),
                "Build :cli | gradle :cli:build -x test".to_string(),
            ]
        );
    }

    /// A saved configuration runs its command in its folder with its
    /// variables, and a copy of a generated one starts with the same.
    #[test]
    fn a_saved_configuration_runs_in_its_folder_and_a_copy_starts_the_same() {
        let root = Path::new("/work/shop");
        let saved = SavedConfig {
            id: "c1".into(),
            name: "Web on 9090".into(),
            kind: ConfigKind::Run,
            folder: "web".into(),
            command: "  mvn spring-boot:run  ".into(),
            env: "PORT=9090\n# note\nMODE=dev".into(),
        };
        let c = from_saved(root, None, &saved);
        assert_eq!(c.cwd, root.join("web"));
        assert_eq!(c.command, "mvn spring-boot:run");
        assert_eq!(c.env.len(), 2);
        assert!(c.saved && !c.web);
        let copy = copy_of(root, Some(&c), "Web on 9090 (Copy)".into());
        assert_eq!(copy.folder, "web");
        assert_eq!(copy.command, "mvn spring-boot:run");
        assert_eq!(copy.env, "PORT=9090\nMODE=dev");
        assert_ne!(copy.id, saved.id);
        assert_eq!(copy_of(root, None, "New".into()).command, "");
    }
}
