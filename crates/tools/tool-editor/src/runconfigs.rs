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
use hs_dap::adapters::LaunchConfig;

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
    /// The entry point is a Kotlin file. It runs through the build
    /// tool, but the Java language server does not compile Kotlin, so
    /// it has no Debug (BUG-0181).
    pub kotlin: bool,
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

impl Found {
    /// Add what another build's files name.
    pub fn add(&mut self, other: Found) {
        for (list, more) in [
            (&mut self.build_profiles, other.build_profiles),
            (&mut self.spring_profiles, other.spring_profiles),
        ] {
            list.extend(more);
            list.sort();
            list.dedup();
        }
    }
}

/// The profiles a build's own files name, for the fields that take them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Found {
    /// The `<profile>` ids of the build's POMs.
    pub build_profiles: Vec<String>,
    /// The `application-<profile>` files among the modules' resources.
    pub spring_profiles: Vec<String>,
}

/// The profiles `model`'s files name. Reads the POMs and lists the
/// resource folders: blocking pool only.
pub fn found(model: &Model) -> Found {
    let mut out = Found::default();
    let add = |list: &mut Vec<String>, name: String| {
        if !list.contains(&name) {
            list.push(name);
        }
    };
    for m in model.modules() {
        if model.build == Build::Maven
            && let Ok(pom) = std::fs::read_to_string(m.dir.join("pom.xml"))
        {
            for id in crate::modules::profile_ids(&pom) {
                add(&mut out.build_profiles, id);
            }
        }
        let resources = m.dir.join("src").join("main").join("resources");
        for dir in [resources.clone(), resources.join("config")] {
            let Ok(entries) = std::fs::read_dir(dir) else {
                continue;
            };
            for e in entries.flatten() {
                if let Some(profile) = spring_profile(&e.file_name().to_string_lossy()) {
                    add(&mut out.spring_profiles, profile);
                }
            }
        }
    }
    out.build_profiles.sort();
    out.spring_profiles.sort();
    out
}

/// A Maven or Gradle build in a folder below the project's (FEAT-0230):
/// what its own folder says, as if it had been opened by itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubBuild {
    pub dir: PathBuf,
    pub project: Project,
    pub model: Model,
    pub facts: Vec<(PathBuf, Facts)>,
}

impl SubBuild {
    /// The folder's path below `root`, with `/` between its parts.
    pub fn rel(&self, root: &Path) -> String {
        self.dir
            .strip_prefix(root)
            .unwrap_or(&self.dir)
            .to_string_lossy()
            .replace('\\', "/")
    }
}

/// The Maven and Gradle builds among the projects found below a folder,
/// leaving out the modules of the folder's own build `own`. Reads build
/// files and sources: blocking pool only.
pub fn sub_builds(subs: &[hs_core::projects::SubProject], own: Option<&Model>) -> Vec<SubBuild> {
    let is_module = |dir: &Path| own.is_some_and(|m| m.modules().iter().any(|x| x.dir == dir));
    subs.iter()
        .filter(|s| !is_module(&s.dir))
        .filter_map(|s| {
            let project =
                project::detect(&s.dir).filter(|p| matches!(p.kind, Kind::Maven | Kind::Gradle))?;
            let model = crate::modules::read(&s.dir)?;
            Some(SubBuild {
                dir: s.dir.clone(),
                project,
                facts: facts(&model),
                model,
            })
        })
        .collect()
}

/// The name a configuration of `sub` has in the lists of the project at
/// `root`: a build of one module is its folder; a module keeps its name,
/// with the build's folder after it when there are `several` builds.
fn sub_name(root: &Path, sub: &SubBuild, several: bool, name: &str) -> String {
    if sub.model.root.children.is_empty() {
        sub.rel(root)
    } else if several {
        format!("{name} ({})", sub.rel(root))
    } else {
        name.to_string()
    }
}

/// The configurations the build in a folder below `root` implies: the
/// ones it has when it is opened by itself, run in its own folder.
pub fn generated_sub(
    root: &Path,
    sub: &SubBuild,
    several: bool,
    settings: &EditorSettings,
    run: &RunConfig,
) -> Vec<Config> {
    let mut out = generated(
        &sub.dir,
        &sub.project,
        Some(&sub.model),
        &sub.facts,
        settings,
        run,
    );
    let at = sub.rel(root);
    for c in &mut out {
        c.name = sub_name(root, sub, several, &c.name);
        // `gen:run:web` of the build in `java` is `gen:run:java/web`.
        if let Some((kind, module)) = c.id.rsplit_once(':') {
            c.id = format!("{kind}:{at}/{module}").trim_end_matches('/').into();
        }
    }
    out
}

/// The Debug configurations of the build in a folder below `root`.
pub fn generated_sub_debug(root: &Path, sub: &SubBuild, several: bool) -> Vec<LaunchConfig> {
    generated_debug(
        &sub.dir,
        Some(&sub.project),
        Some(&sub.model),
        &sub.facts,
        &[],
        None,
    )
    .into_iter()
    .map(|(c, mut launch)| {
        launch.label = format!("Debug {}", sub_name(root, sub, several, &c.name));
        launch
    })
    .collect()
}

/// The profile an `application-<profile>.properties` (or `.yml`, `.yaml`)
/// file is for.
fn spring_profile(file: &str) -> Option<String> {
    let (stem, ext) = file.rsplit_once('.')?;
    if !matches!(ext, "properties" | "yml" | "yaml") {
        return None;
    }
    let profile = stem.strip_prefix("application-")?;
    (!profile.is_empty()).then(|| profile.to_string())
}

/// The build tool a command line starts: `mvn`, `mvnw`, `mvnd`, `gradle`
/// or `gradlew`, with or without a folder before it and `.cmd` after.
fn command_kind(command: &str) -> Option<Kind> {
    let first = command.split_whitespace().next()?.trim_matches('"');
    let name = first.rsplit(['/', '\\']).next()?.to_ascii_lowercase();
    let name = name
        .strip_suffix(".cmd")
        .or_else(|| name.strip_suffix(".bat"))
        .unwrap_or(&name);
    match name {
        "mvn" | "mvnw" | "mvnd" => Some(Kind::Maven),
        "gradle" | "gradlew" => Some(Kind::Gradle),
        _ => None,
    }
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
            out.kotlin = kotlin;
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
        kotlin: false,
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
    // Maven's exec:java has to be told the class unless the POM names it.
    let own_main = facts
        .iter()
        .find(|(d, _)| d == root)
        .and_then(|(_, f)| f.main_class.as_ref())
        .filter(|_| {
            project.kind == Kind::Maven && !project.spring_boot && run.goal.trim().is_empty()
        });
    let run_whole = || match own_main {
        Some(class) => project::with_run_settings(
            project.kind,
            format!(
                "{} -Dexec.mainClass={class}",
                project::run_command(project, settings)
            ),
            run,
        ),
        None => project::run_command_with(project, settings, run),
    };
    let whole = |kind: ConfigKind, name: &str| Config {
        id: match kind {
            ConfigKind::Run => "gen:run:".into(),
            ConfigKind::Build | ConfigKind::Debug => "gen:build:".into(),
        },
        name: name.to_string(),
        kind,
        cwd: root.to_path_buf(),
        command: match kind {
            ConfigKind::Run => run_whole(),
            ConfigKind::Build | ConfigKind::Debug => project::build_command(project, settings),
        },
        env: match kind {
            ConfigKind::Run => run.environment(),
            ConfigKind::Build | ConfigKind::Debug => Vec::new(),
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

/// What a debug configuration does, in a line: its build step, its
/// adapter and what it debugs. A generated Debug shows it where a Run
/// shows its command.
fn describe(launch: &LaunchConfig) -> String {
    let what = ["program", "mainClass"]
        .iter()
        .find_map(|k| launch.arguments.get(*k).and_then(|v| v.as_str()))
        .unwrap_or_default();
    let build = launch
        .build
        .as_ref()
        .map(|b| format!("{} {} && ", b.command, b.args.join(" ")))
        .unwrap_or_default();
    format!("{build}{} {what}", launch.adapter)
        .trim_end()
        .to_string()
}

fn debug_config(id: String, name: String, launch: LaunchConfig) -> (Config, LaunchConfig) {
    (
        Config {
            id,
            name,
            kind: ConfigKind::Debug,
            cwd: launch.cwd.clone(),
            command: describe(&launch),
            env: Vec::new(),
            web: false,
            saved: false,
        },
        launch,
    )
}

/// The Debug configurations `project`'s files imply, each with what the
/// debugger is started with (FEAT-0193). A Maven or Gradle build has one
/// for every module that can run - or one for the project when it has
/// no modules - debugged through the Java language server, which finds
/// the main class when the files did not name one; none for a module
/// whose entry point is Kotlin, which that server cannot start. Another project has
/// the debugger's own generated ones: `root_launches`, read off the UI
/// thread (a Cargo package, a Go module), and the file in front when it
/// is one that is debugged as it is. Reads nothing from disk.
pub fn generated_debug(
    root: &Path,
    project: Option<&Project>,
    model: Option<&Model>,
    facts: &[(PathBuf, Facts)],
    root_launches: &[LaunchConfig],
    file: Option<&Path>,
) -> Vec<(Config, LaunchConfig)> {
    let named = |l: &LaunchConfig| {
        l.label
            .strip_prefix("Debug ")
            .unwrap_or(&l.label)
            .to_string()
    };
    if !project.is_some_and(|p| matches!(p.kind, Kind::Maven | Kind::Gradle)) {
        return root_launches
            .iter()
            .cloned()
            .chain(file.and_then(|f| hs_dap::adapters::generated_for_file(root, f)))
            .map(|l| debug_config(format!("gen:debug:{}", l.label), named(&l), l))
            .collect();
    }
    let java = |name: &str, dir: &Path, main_class: Option<&String>| {
        let mut arguments = serde_json::Map::new();
        arguments.insert("request".into(), "launch".into());
        if let Some(class) = main_class {
            arguments.insert("mainClass".into(), class.as_str().into());
        }
        LaunchConfig {
            label: format!("Debug {name}"),
            adapter: "java-debug".into(),
            request: "launch".into(),
            arguments,
            build: None,
            cwd: dir.to_path_buf(),
            origin: hs_dap::adapters::Origin::Generated,
        }
    };
    let Some(model) = model.filter(|m| !m.root.children.is_empty()) else {
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let own = facts.iter().find(|(d, _)| d == root).map(|(_, f)| f);
        if own.is_some_and(|f| f.kotlin) {
            return Vec::new();
        }
        let class = own.and_then(|f| f.main_class.as_ref());
        let launch = java(&name, root, class);
        return vec![debug_config("gen:debug:".into(), name, launch)];
    };
    model
        .modules()
        .into_iter()
        .filter_map(|m| {
            let f = facts.iter().find(|(d, _)| *d == m.dir).map(|(_, f)| f)?;
            (f.runs() && !f.kotlin).then(|| {
                debug_config(
                    format!("gen:debug:{}", rel(model, m)),
                    m.name.clone(),
                    java(&m.name, &m.dir, f.main_class.as_ref()),
                )
            })
        })
        .collect()
}

/// Put the configurations made from the build files in the order the
/// user dragged them into (FEAT-0196): the ones `order` names first, as
/// it names them; the rest after, as the build has them.
pub fn in_order(generated: &mut [Config], order: &[String]) {
    generated.sort_by_key(|c| {
        order
            .iter()
            .position(|id| *id == c.id)
            .unwrap_or(usize::MAX)
    });
}

/// A saved configuration as the toolbar runs it.
pub fn from_saved(root: &Path, project: Option<&Project>, saved: &SavedConfig) -> Config {
    let folder = saved.folder.trim();
    let run = RunConfig {
        env: saved.env.clone(),
        spring_profiles: saved.spring_profiles.clone(),
        build_profiles: saved.build_profiles.clone(),
        jvm_args: saved.jvm_args.clone(),
        skip_tests: saved.skip_tests,
        ..Default::default()
    };
    let base = saved.command.trim().to_string();
    Config {
        id: saved.id.clone(),
        name: saved.name.clone(),
        kind: saved.kind,
        cwd: if folder.is_empty() {
            root.to_path_buf()
        } else {
            root.join(folder)
        },
        // The build profiles and skip-tests are flags of the build tool:
        // another command is run as it is written.
        command: match command_kind(&base) {
            Some(kind) => project::with_run_settings(kind, base, &run),
            None => base,
        },
        env: run.environment(),
        web: saved.kind == ConfigKind::Run && project.is_some_and(|p| p.web),
        saved: true,
    }
}

/// A saved configuration that starts as a copy of `from`, for the user
/// to change; `name` is what the list shows it as.
pub fn copy_of(root: &Path, from: Option<&Config>, name: String) -> SavedConfig {
    // A Debug has no command of its own to copy.
    let Some(from) = from.filter(|c| c.kind != ConfigKind::Debug) else {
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
        ..Default::default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const APP: &str =
        "package shop;\npublic class App {\n  public static void main(String[] a) {}\n}\n";

    /// FEAT-0230: a Java build in a folder of a repository that is no
    /// project itself has the Run, Build and Debug it has when it is
    /// opened by itself, run in its own folder.
    #[test]
    fn a_java_folder_below_has_its_run_build_and_debug() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("flutter/pubspec.yaml"), "name: app");
        write(&root.join("flutter/android/build.gradle"), "");
        write(&root.join("java/pom.xml"), &pom("shop", "jar", &[]));
        write(&root.join("java/src/main/java/shop/App.java"), APP);
        let found = hs_core::projects::sub_projects(root);
        let subs = sub_builds(&found, None);
        assert_eq!(subs.len(), 1, "Flutter is no Java build");
        let (settings, run) = (EditorSettings::default(), RunConfig::default());
        let got = generated_sub(root, &subs[0], false, &settings, &run);
        assert_eq!(
            lines(&got),
            [
                "Run java | mvn -q compile exec:java -Dexec.mainClass=shop.App",
                "Build java | mvn package -DskipTests",
            ]
        );
        assert!(got.iter().all(|c| c.cwd == root.join("java")));
        assert_eq!(got[0].id, "gen:run:java");
        assert_eq!(got[1].id, "gen:build:java");
        let debug = generated_sub_debug(root, &subs[0], false);
        assert_eq!(debug.len(), 1);
        assert_eq!(debug[0].label, "Debug java");
        assert_eq!(debug[0].adapter, "java-debug");
        assert_eq!(debug[0].arguments["mainClass"], "shop.App");
        assert_eq!(debug[0].cwd, root.join("java"));
    }

    /// Two builds below one folder: every id is its own, and a module
    /// says which build it is of.
    #[test]
    fn two_builds_below_are_told_apart() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("java/pom.xml"), &pom("shop", "pom", &["web"]));
        write(&root.join("java/web/pom.xml"), &pom("web", "jar", &[]));
        write(&root.join("java/web/src/main/java/shop/App.java"), APP);
        write(&root.join("old/settings.gradle"), "include 'web'");
        write(
            &root.join("old/web/build.gradle"),
            "plugins { id 'application' }",
        );
        let subs = sub_builds(&hs_core::projects::sub_projects(root), None);
        let (settings, run) = (EditorSettings::default(), RunConfig::default());
        let got: Vec<Config> = subs
            .iter()
            .flat_map(|b| generated_sub(root, b, true, &settings, &run))
            .collect();
        assert_eq!(
            got.iter()
                .map(|c| format!("{} {}", c.id, c.name))
                .collect::<Vec<_>>(),
            [
                "gen:run:java/web web (java)",
                "gen:build:java shop (java)",
                "gen:build:java/web web (java)",
                "gen:run:old/web :web (old)",
                "gen:build:old old (old)",
                "gen:build:old/web :web (old)",
            ]
        );
        assert!(got[0].command.starts_with("mvn -q -f web/pom.xml compile"));
        assert_eq!(got[0].cwd, root.join("java"));
        assert_eq!(got[3].command, "gradle :web:run");
        assert_eq!(got[3].cwd, root.join("old"));
    }

    /// A module of the folder's own build is not a build beside it, in
    /// whatever language its build file is written.
    #[test]
    fn a_module_of_the_builds_own_is_not_listed_twice() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("settings.gradle"), "include 'api'");
        write(&root.join("api/build.gradle.kts"), "");
        write(&root.join("tool/build.gradle.kts"), "");
        let own = crate::modules::read(root).unwrap();
        let subs = sub_builds(&hs_core::projects::sub_projects(root), Some(&own));
        assert_eq!(
            subs.iter().map(|b| b.rel(root)).collect::<Vec<_>>(),
            ["tool"]
        );
    }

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

    /// FEAT-0193: every module that can run has a Debug as well, which
    /// the Java language server starts - with the main class when the
    /// files named one; another project has the debugger's own.
    #[test]
    fn a_debug_is_made_for_what_a_run_is_made_for() {
        let tmp = tempfile::tempdir().unwrap();
        shop(tmp.path());
        let model = crate::modules::read(tmp.path()).unwrap();
        let facts = facts(&model);
        let got = generated_debug(tmp.path(), Some(&maven()), Some(&model), &facts, &[], None);
        let ids: Vec<&str> = got.iter().map(|(c, _)| c.id.as_str()).collect();
        assert_eq!(ids, ["gen:debug:web", "gen:debug:batch"]);
        assert!(
            got.iter()
                .all(|(c, l)| c.kind == ConfigKind::Debug && l.adapter == "java-debug")
        );
        let (batch, launch) = &got[1];
        assert_eq!(batch.name, "shop-batch");
        assert_eq!(batch.command, "java-debug shop.batch.Nightly");
        assert_eq!(launch.arguments["mainClass"], "shop.batch.Nightly");
        assert_eq!(launch.cwd, tmp.path().join("batch"));
        // A Debug has no command to copy into a saved configuration.
        assert_eq!(copy_of(tmp.path(), Some(batch), "x".into()).command, "");

        // BUG-0181: a module whose entry point is Kotlin runs, but the
        // Java language server cannot debug it - it has no Debug.
        write(
            &tmp.path().join("pom.xml"),
            &pom("shop-parent", "pom", &["web", "batch", "cli"]),
        );
        write(
            &tmp.path().join("cli/pom.xml"),
            &pom("shop-cli", "jar", &[]),
        );
        write(
            &tmp.path().join("cli/src/main/kotlin/shop/cli/Main.kt"),
            "package shop.cli\n\nfun main() {}\n",
        );
        let model = crate::modules::read(tmp.path()).unwrap();
        let with_kotlin = super::facts(&model);
        let cli = &with_kotlin
            .iter()
            .find(|(d, _)| d.ends_with("cli"))
            .unwrap()
            .1;
        assert_eq!(cli.main_class.as_deref(), Some("shop.cli.MainKt"));
        let got = generated_debug(
            tmp.path(),
            Some(&maven()),
            Some(&model),
            &with_kotlin,
            &[],
            None,
        );
        let ids: Vec<&str> = got.iter().map(|(c, _)| c.id.as_str()).collect();
        assert_eq!(ids, ["gen:debug:web", "gen:debug:batch"]);
        let runs = generated(
            tmp.path(),
            &maven(),
            Some(&model),
            &with_kotlin,
            &Default::default(),
            &Default::default(),
        );
        assert!(
            runs.iter().any(|c| c.id == "gen:run:cli"),
            "it still has a Run"
        );

        // A Cargo package: what the debugger generated for the folder.
        let cargo = Project {
            kind: Kind::Cargo,
            ..maven()
        };
        let launch = LaunchConfig {
            label: "Debug pricing (codelldb)".into(),
            adapter: "codelldb".into(),
            request: "launch".into(),
            arguments: Default::default(),
            build: None,
            cwd: tmp.path().to_path_buf(),
            origin: hs_dap::adapters::Origin::Generated,
        };
        let py = tmp.path().join("tool.py");
        let got = generated_debug(tmp.path(), Some(&cargo), None, &[], &[launch], Some(&py));
        let names: Vec<&str> = got.iter().map(|(c, _)| c.name.as_str()).collect();
        assert_eq!(names, ["pricing (codelldb)", "tool.py (debugpy)"]);
        assert_eq!(got[0].0.id, "gen:debug:Debug pricing (codelldb)");
        // A folder that is no project still debugs the file in front.
        let got = generated_debug(tmp.path(), None, None, &[], &[], Some(&py));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].1.adapter, "debugpy");
    }

    /// FEAT-0196: the order the user dragged the generated ones into is
    /// kept; one the order does not name follows, in the build's order.
    #[test]
    fn generated_configurations_keep_the_users_order() {
        let c = |id: &str| Config {
            id: id.into(),
            name: id.into(),
            kind: ConfigKind::Run,
            cwd: Default::default(),
            command: String::new(),
            env: Vec::new(),
            web: false,
            saved: false,
        };
        let mut list = vec![c("a"), c("b"), c("c"), c("d")];
        in_order(&mut list, &["c".into(), "gone".into(), "a".into()]);
        let ids: Vec<&str> = list.iter().map(|c| c.id.as_str()).collect();
        assert_eq!(ids, ["c", "a", "b", "d"]);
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
    /// A saved configuration's profiles: `-P` and skip-tests on a build
    /// tool's command, the Spring profiles and JVM flags in the
    /// environment of any command (FEAT-0189).
    #[test]
    fn a_saved_configuration_carries_its_profiles() {
        let root = Path::new("/p");
        let mut saved = SavedConfig {
            id: "a".into(),
            name: "Web".into(),
            command: "mvn -pl web spring-boot:run".into(),
            build_profiles: "dev, docker".into(),
            spring_profiles: "local".into(),
            jvm_args: "-Xmx1g".into(),
            skip_tests: true,
            ..Default::default()
        };
        let c = from_saved(root, None, &saved);
        assert_eq!(
            c.command,
            "mvn -pl web spring-boot:run -Pdev,docker -DskipTests"
        );
        assert!(
            c.env
                .contains(&("SPRING_PROFILES_ACTIVE".into(), "local".into()))
        );
        assert!(
            c.env
                .contains(&("JAVA_TOOL_OPTIONS".into(), "-Xmx1g".into()))
        );
        saved.command = r".\gradlew.bat :web:bootRun".into();
        assert_eq!(
            from_saved(root, None, &saved).command,
            r".\gradlew.bat :web:bootRun -Pdev -Pdocker -x test"
        );
        // Not a build tool: its flags would mean something else.
        saved.command = "java -jar web.jar".into();
        let c = from_saved(root, None, &saved);
        assert_eq!(c.command, "java -jar web.jar");
        assert!(
            c.env
                .contains(&("SPRING_PROFILES_ACTIVE".into(), "local".into()))
        );
    }

    /// The pick lists: the POMs' profile ids and the `application-*`
    /// files of the modules' resources.
    #[test]
    fn the_builds_files_name_its_profiles() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        write(
            &root.join("pom.xml"),
            "<project><artifactId>shop</artifactId><packaging>pom</packaging>\
             <modules><module>web</module></modules>\
             <profiles><profile><id>prod</id></profile><profile><id>dev</id></profile></profiles>\
             </project>",
        );
        write(
            &root.join("web/pom.xml"),
            "<project><artifactId>web</artifactId>\
             <profiles><profile><id>docker</id></profile><profile><id>dev</id></profile></profiles>\
             </project>",
        );
        let res = root.join("web/src/main/resources");
        write(&res.join("application.properties"), "");
        write(&res.join("application-local.properties"), "");
        write(&res.join("application-uat.yml"), "");
        write(&res.join("config/application-prod.yaml"), "");
        write(&res.join("application-notes.txt"), "");
        let model = crate::modules::read(root).unwrap();
        let got = found(&model);
        assert_eq!(got.build_profiles, ["dev", "docker", "prod"]);
        assert_eq!(got.spring_profiles, ["local", "prod", "uat"]);
    }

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
            ..Default::default()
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
