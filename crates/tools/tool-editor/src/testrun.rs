//! Running a test from the editor (docs/tools/editor.md §18.10, FEAT-0254):
//! the command a test needs, the run itself, and what its runner reports.
//! Rust and Java. The view is `testview`.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::sync::mpsc;
use std::time::{Duration, Instant, SystemTime};

use parking_lot::Mutex;

use crate::modules::{Build, Model};

/// The most lines of a run's output that are kept, the last ones.
const MAX_LINES: usize = 20_000;
/// A longer line of output is cut.
const MAX_LINE: usize = 4_000;
/// A larger report is not read.
const MAX_REPORT: u64 = 32 * 1024 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Passed,
    Failed,
    Skipped,
}

/// One test, as its runner reported it.
#[derive(Debug, Clone, PartialEq)]
pub struct Case {
    /// The module or class it is in; empty at the top of a crate.
    pub group: String,
    pub name: String,
    pub status: Status,
    pub secs: Option<f64>,
    /// Where it failed: a file as the runner names it, and a 1-based line.
    pub at: Option<(String, u32)>,
    /// What it wrote, and why it failed.
    pub output: String,
}

impl Case {
    /// The name the editor's own mark of it has ([`hs_editor::TestMark`]),
    /// in a Rust file whose module is `module`, or in a Java one.
    pub fn is_mark(&self, module: &str, mark: &str) -> bool {
        if let Some((class, method)) = mark.split_once('#') {
            return self.group == class && self.method() == method;
        }
        let full = join(module, mark);
        full.rsplit_once("::").unwrap_or(("", &full)) == (&self.group, &self.name)
    }

    /// A Java test's method: a parameterized one is reported as `adds(int)[1]`.
    fn method(&self) -> &str {
        self.name
            .split(['(', '[', '{'])
            .next()
            .unwrap_or_default()
            .trim()
    }
}

fn join(module: &str, name: &str) -> String {
    match (module, name) {
        ("", n) => n.to_string(),
        (m, "") => m.to_string(),
        (m, n) => format!("{m}::{n}"),
    }
}

/// What is to be run.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The test, or the group, as the panel names it.
    pub title: String,
    pub program: String,
    pub args: Vec<String>,
    pub dir: PathBuf,
    pub env: Vec<(String, String)>,
    pub reports: Reports,
}

/// Where the result is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Reports {
    /// In what Cargo prints.
    Cargo,
    /// In the JUnit XML files written into this folder.
    Junit(PathBuf),
}

impl Plan {
    /// The command as one would type it.
    pub fn command(&self) -> String {
        let mut out = self.program.clone();
        for a in &self.args {
            out.push(' ');
            if a.contains(' ') {
                out.push_str(&format!("\"{a}\""));
            } else {
                out.push_str(a);
            }
        }
        out
    }
}

/// A Rust file's place in its package: the folder of its `Cargo.toml`, its
/// module, and which of the package's targets it belongs to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RustPlace {
    pub package: PathBuf,
    pub module: String,
    target: Vec<String>,
}

/// Reads the disk: once per file, not per frame.
pub fn rust_place(file: &Path) -> Option<RustPlace> {
    let package = file
        .ancestors()
        .skip(1)
        .find(|d| d.join("Cargo.toml").is_file())?;
    let rest = file.strip_prefix(package).ok()?.with_extension("");
    let parts: Vec<String> = rest
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    let parts: Vec<&str> = parts.iter().map(String::as_str).collect();
    let mut target = Vec::new();
    let module: &[&str] = match parts.as_slice() {
        // Each file of `tests` is a program of its own, as is a folder with
        // a `main.rs`; the same for `src/bin`, `examples` and `benches`.
        [kind @ ("tests" | "examples" | "benches"), name, inner @ ..] => {
            let flag = match *kind {
                "tests" => "--test",
                "examples" => "--example",
                _ => "--bench",
            };
            target.extend([flag.to_string(), name.to_string()]);
            inner
        }
        ["src", "bin", name, inner @ ..] => {
            target.extend(["--bin".to_string(), name.to_string()]);
            inner
        }
        ["src", inner @ ..] => {
            let has = |f: &str| package.join("src").join(f).is_file();
            if inner != ["main"] && has("lib.rs") {
                target.push("--lib".into());
            }
            if inner != ["lib"] && has("main.rs") {
                target.push("--bins".into());
            }
            inner
        }
        _ => &[],
    };
    let module = match module {
        [before @ .., "mod" | "main" | "lib"] => before,
        all => all,
    };
    Some(RustPlace {
        package: package.to_path_buf(),
        module: module.join("::"),
        target,
    })
}

/// How to run `mark` of a Rust file, or all of the file without one.
pub fn cargo_plan(place: &RustPlace, mark: Option<&hs_editor::TestMark>) -> Plan {
    let name = join(&place.module, mark.map_or("", |m| &m.name));
    let mut args: Vec<String> = vec!["test".into()];
    args.extend(place.target.iter().cloned());
    args.push("--no-fail-fast".into());
    match mark {
        Some(m) if !m.group => {
            args.extend([name.clone(), "--".into(), "--exact".into()]);
        }
        _ if name.is_empty() => {}
        // With the colons, so `cart` does not run `cartoon` too.
        _ => args.push(format!("{name}::")),
    }
    Plan {
        title: if name.is_empty() {
            place
                .package
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default()
        } else {
            name
        },
        program: "cargo".into(),
        args,
        dir: place.package.clone(),
        env: vec![("CARGO_TERM_COLOR".into(), "never".into())],
        reports: Reports::Cargo,
    }
}

/// How to run a test or a class of a Java file: `name` is `com.shop.CartTest`
/// or `com.shop.CartTest#adds`. `tool` is the wrapper or the build tool's
/// command, `profiles` the project's build profiles.
pub fn java_plan(
    model: &Model,
    file: &Path,
    name: &str,
    tool: &str,
    profiles: &str,
) -> Option<Plan> {
    let root = &model.root.dir;
    let module = model
        .modules()
        .into_iter()
        .filter(|m| file.starts_with(&m.dir))
        .max_by_key(|m| m.dir.components().count())?;
    let is_root = module.dir == *root;
    let profiles = profiles.split(',').map(str::trim).filter(|p| !p.is_empty());
    let mut args: Vec<String> = Vec::new();
    let reports = match model.build {
        Build::Maven => {
            args.extend(["-B".into(), "test".into(), format!("-Dtest={name}")]);
            if !is_root {
                // With the modules it needs, where no test has that name.
                let path = module.dir.strip_prefix(root).ok()?;
                let path = path.to_string_lossy().replace('\\', "/");
                args.extend(["-pl".into(), path, "-am".into()]);
                args.push("-DfailIfNoTests=false".into());
                args.push("-Dsurefire.failIfNoSpecifiedTests=false".into());
            }
            let profiles: Vec<&str> = profiles.collect();
            if !profiles.is_empty() {
                args.push(format!("-P{}", profiles.join(",")));
            }
            module.dir.join("target/surefire-reports")
        }
        Build::Gradle => {
            let path = if is_root { "" } else { &module.name };
            // `cleanTest`, or a test that has passed is not run again.
            args.extend([format!("{path}:cleanTest"), format!("{path}:test")]);
            args.extend([
                "--tests".into(),
                name.replace('#', "."),
                "--console=plain".into(),
            ]);
            args.extend(profiles.map(|p| format!("-P{p}")));
            module.dir.join("build/test-results/test")
        }
    };
    Some(Plan {
        title: name.to_string(),
        program: tool.trim_matches('"').to_string(),
        args,
        dir: root.clone(),
        env: Vec::new(),
        reports: Reports::Junit(reports),
    })
}

/// A run and what is known of it so far.
#[derive(Default)]
pub struct Run {
    pub lines: Vec<String>,
    pub cases: Vec<Case>,
    pub done: Option<Result<(), Failure>>,
    pub took: Duration,
    /// Counts the changes, for what is laid out from them.
    pub version: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    NotFound(String),
    Broken(String),
    /// It ended without a single test: it did not compile, or there is none
    /// of that name.
    NoTests,
    Stopped,
}

/// Run `plan` and keep `state` up to date. Blocks: not for the UI thread.
pub fn run(plan: &Plan, state: &Arc<Mutex<Run>>, stopped: impl Fn() -> bool, wake: impl Fn()) {
    let start = Instant::now();
    let result = go(plan, state, stopped, &wake);
    {
        let mut st = state.lock();
        st.took = start.elapsed();
        st.done = Some(result);
        st.version += 1;
    }
    wake();
}

fn go(
    plan: &Plan,
    state: &Arc<Mutex<Run>>,
    stopped: impl Fn() -> bool,
    wake: &impl Fn(),
) -> Result<(), Failure> {
    // A wrapper is beside the build file, whatever this process's folder is.
    let own = plan.dir.join(&plan.program);
    let program = if own.is_file() {
        own
    } else {
        hs_lsp::registry::on_path(&plan.program)
            .ok_or_else(|| Failure::NotFound(plan.program.clone()))?
    };
    let began = SystemTime::now();
    let broken = |e: std::io::Error| Failure::Broken(e.to_string());
    let mut child = hs_core::paths::background_command(program)
        .args(&plan.args)
        .current_dir(&plan.dir)
        .envs(plan.env.iter().map(|(k, v)| (k, v)))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(broken)?;
    let (tx, rx) = mpsc::sync_channel::<String>(1_000);
    let pipes: [Box<dyn std::io::Read + Send>; 2] = [
        Box::new(child.stdout.take().expect("piped")),
        Box::new(child.stderr.take().expect("piped")),
    ];
    for pipe in pipes {
        let tx = tx.clone();
        std::thread::spawn(move || lines_of(pipe, |line| tx.send(line).is_ok()));
    }
    drop(tx);
    let mut ended: Option<Instant> = None;
    loop {
        match rx.recv_timeout(Duration::from_millis(50)) {
            Ok(line) => {
                let mut st = state.lock();
                st.lines.push(line);
                st.lines.extend(rx.try_iter().take(2_000));
                if st.lines.len() > MAX_LINES + MAX_LINES / 10 {
                    let cut = st.lines.len() - MAX_LINES;
                    st.lines.drain(..cut);
                }
                st.version += 1;
                drop(st);
                wake();
            }
            Err(mpsc::RecvTimeoutError::Timeout) => {}
            Err(mpsc::RecvTimeoutError::Disconnected) => {
                std::thread::sleep(Duration::from_millis(10));
            }
        }
        if stopped() {
            hs_core::paths::kill_tree(child);
            return Err(Failure::Stopped);
        }
        // What it left running (Gradle's daemon) may hold the pipes open.
        match ended {
            Some(at) if at.elapsed() > Duration::from_millis(500) => break,
            Some(_) => {}
            None if child.try_wait().map_err(broken)?.is_some() => ended = Some(Instant::now()),
            None => {}
        }
    }
    let cases = match &plan.reports {
        Reports::Cargo => from_cargo(&state.lock().lines),
        Reports::Junit(dir) => junit_reports(dir, began),
    };
    let none = cases.is_empty();
    state.lock().cases = cases;
    if none { Err(Failure::NoTests) } else { Ok(()) }
}

/// The lines of a pipe as text, without colour codes, until `keep` is false.
fn lines_of(pipe: impl std::io::Read, mut keep: impl FnMut(String) -> bool) {
    use std::io::{BufRead, Read};
    let mut pipe = std::io::BufReader::new(pipe);
    let mut line = Vec::new();
    loop {
        line.clear();
        // Bounded: a program can write a gigabyte without a line break.
        match pipe.by_ref().take(64 * 1024).read_until(b'\n', &mut line) {
            Ok(0) | Err(_) => return,
            Ok(_) => {}
        }
        let text = String::from_utf8_lossy(&line);
        let text = plain(text.trim_end_matches(['\r', '\n']));
        if !keep(text) {
            return;
        }
    }
}

fn plain(line: &str) -> String {
    let mut out = String::with_capacity(line.len().min(MAX_LINE));
    let mut chars = line.chars().peekable();
    let mut n = 0;
    while let Some(c) = chars.next() {
        if c == '\u{1b}' && chars.peek() == Some(&'[') {
            chars.next();
            for c in chars.by_ref() {
                if c.is_ascii_alphabetic() {
                    break;
                }
            }
        } else if c == '\t' || !c.is_control() {
            if n == MAX_LINE {
                out.push('\u{2026}');
                break;
            }
            n += 1;
            out.push(c);
        }
    }
    out
}

/// What `cargo test` printed: a line per test, and after them what each
/// failed one wrote.
fn from_cargo(lines: &[String]) -> Vec<Case> {
    let mut cases: Vec<Case> = Vec::new();
    // The failed test whose output is being read.
    let mut writing: Option<usize> = None;
    // A target's own tests begin here: two can have a test of one name.
    let mut target = 0;
    for line in lines {
        if line.starts_with("running ") && line.contains(" test") {
            target = cases.len();
            writing = None;
            continue;
        }
        if let Some(name) = line
            .strip_prefix("---- ")
            .and_then(|l| l.strip_suffix(" stdout ----"))
        {
            writing = cases[target..]
                .iter()
                .position(|c| join(&c.group, &c.name) == name)
                .map(|i| i + target);
            continue;
        }
        if line == "failures:" || line.starts_with("test result: ") {
            writing = None;
            continue;
        }
        if let Some(c) = writing.and_then(|i| cases.get_mut(i)) {
            if c.at.is_none() {
                c.at = panicked_at(line);
            }
            c.output.push_str(line);
            c.output.push('\n');
            continue;
        }
        if let Some((name, said)) = line
            .strip_prefix("test ")
            .and_then(|l| l.split_once(" ... "))
        {
            let status = match said.split([',', ' ']).next() {
                Some("ok") => Status::Passed,
                Some("ignored") => Status::Skipped,
                Some("FAILED") => Status::Failed,
                // What the test itself wrote before the word: only a test
                // that says so failed, and that is in the list below.
                _ => continue,
            };
            // `tests::boom - should panic`
            let name = name.split(" - ").next().unwrap_or(name);
            let (group, name) = name.rsplit_once("::").unwrap_or(("", name));
            cases.push(Case {
                group: group.into(),
                name: name.into(),
                status,
                secs: None,
                at: None,
                output: String::new(),
            });
        }
    }
    for c in &mut cases {
        c.output.truncate(c.output.trim_end().len());
    }
    cases
}

/// The place in `thread 'x' (12) panicked at src/lib.rs:10:5:`.
fn panicked_at(line: &str) -> Option<(String, u32)> {
    let place = line.split_once(" panicked at ")?.1.trim_end_matches(':');
    let (place, _column) = place.rsplit_once(':')?;
    let (file, line) = place.rsplit_once(':')?;
    Some((file.to_string(), line.parse().ok()?))
}

/// The JUnit reports in `dir` that were written since `began`.
fn junit_reports(dir: &Path, began: SystemTime) -> Vec<Case> {
    // Some file systems keep whole seconds, two at a time.
    let since = began - Duration::from_secs(2);
    let mut files: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            name.starts_with("TEST-") && name.ends_with(".xml")
        })
        .filter(|e| {
            e.metadata()
                .is_ok_and(|m| m.len() <= MAX_REPORT && m.modified().is_ok_and(|t| t >= since))
        })
        .map(|e| e.path())
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|f| std::fs::read_to_string(f).ok())
        .flat_map(|text| from_junit(&text))
        .collect()
}

fn from_junit(text: &str) -> Vec<Case> {
    let Ok(doc) = roxmltree::Document::parse(text) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for t in doc.descendants().filter(|n| n.has_tag_name("testcase")) {
        let group = t.attribute("classname").unwrap_or_default().to_string();
        let child = |name: &str| t.children().find(|n| n.has_tag_name(name));
        let failed = child("failure").or_else(|| child("error"));
        let status = match (failed, child("skipped")) {
            (Some(_), _) => Status::Failed,
            (None, Some(_)) => Status::Skipped,
            (None, None) => Status::Passed,
        };
        let mut output = String::new();
        let mut at = None;
        if let Some(f) = failed {
            let trace = f.text().unwrap_or_default().trim();
            at = frame_of(trace, &group);
            if trace.is_empty() {
                output.push_str(f.attribute("message").unwrap_or_default());
            }
            output.push_str(trace);
            output.push('\n');
        }
        for part in ["system-out", "system-err"] {
            if let Some(said) = child(part).and_then(|n| n.text()) {
                output.push_str(said.trim_end());
                output.push('\n');
            }
        }
        out.push(Case {
            name: t.attribute("name").unwrap_or_default().to_string(),
            status,
            secs: t
                .attribute("time")
                .and_then(|s| s.replace(',', "").parse().ok()),
            at,
            output: output
                .lines()
                .map(|l| plain(l) + "\n")
                .collect::<String>()
                .trim()
                .into(),
            group,
        });
    }
    out
}

/// The first line of a stack trace that is in the test's own class:
/// `at com.shop.CartTest.adds(CartTest.java:21)`.
fn frame_of(trace: &str, class: &str) -> Option<(String, u32)> {
    trace.lines().find_map(|l| {
        let l = l.trim().strip_prefix("at ")?;
        // A module or a loader may stand before the class: `app//com.shop…`.
        let l = l.rsplit('/').next().unwrap_or(l);
        let rest = l.strip_prefix(class)?;
        if !rest.starts_with(['.', '$']) {
            return None;
        }
        let place = rest.split_once('(')?.1.split_once(')')?.0;
        let (file, line) = place.split_once(':')?;
        Some((file.to_string(), line.parse().ok()?))
    })
}

/// The file a failure names, as a path: Cargo's is from the workspace's
/// folder, a Java one is a name alone, that of `file`, where the test is.
pub fn place(plan: &Plan, file: &Path, named: &str) -> Option<PathBuf> {
    match plan.reports {
        Reports::Cargo => plan
            .dir
            .ancestors()
            .map(|d| d.join(named))
            .find(|p| p.is_file()),
        Reports::Junit(_) => {
            (file.file_name()?.to_string_lossy() == named).then(|| file.to_path_buf())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write(path: &Path, body: &str) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, body).unwrap();
    }

    fn mark(name: &str, group: bool) -> hs_editor::TestMark {
        hs_editor::TestMark {
            line: 0,
            name: name.into(),
            group,
        }
    }

    #[test]
    fn a_rust_files_place_names_its_module_and_target() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        for f in ["Cargo.toml", "src/lib.rs", "src/main.rs"] {
            write(&root.join(f), "");
        }
        let plan = |file: &str, name: &str, group| {
            let place = rust_place(&root.join(file)).unwrap();
            cargo_plan(&place, Some(&mark(name, group))).args.join(" ")
        };
        let tail = "--no-fail-fast";
        assert_eq!(
            plan("src/cart/mod.rs", "tests::adds", false),
            format!("test --lib --bins {tail} cart::tests::adds -- --exact")
        );
        assert_eq!(
            plan("src/lib.rs", "tests", true),
            format!("test --lib {tail} tests::")
        );
        assert_eq!(
            plan("src/main.rs", "t", false),
            format!("test --bins {tail} t -- --exact")
        );
        assert_eq!(
            plan("tests/live.rs", "t", false),
            format!("test --test live {tail} t -- --exact")
        );
        assert_eq!(
            plan("tests/live/main.rs", "t", false),
            format!("test --test live {tail} t -- --exact")
        );
        assert_eq!(
            plan("src/bin/tool.rs", "t", false),
            format!("test --bin tool {tail} t -- --exact")
        );
        let all = cargo_plan(&rust_place(&root.join("src/a/b.rs")).unwrap(), None);
        assert_eq!(all.args.last().unwrap(), "a::b::");
        assert!(rust_place(Path::new("/nowhere/x.rs")).is_none());
    }

    #[test]
    fn a_java_test_runs_in_its_module() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let pom = |inner: &str| format!("<project><artifactId>a</artifactId>{inner}</project>");
        write(
            &root.join("pom.xml"),
            &pom("<packaging>pom</packaging><modules><module>web</module></modules>"),
        );
        write(&root.join("web/pom.xml"), &pom(""));
        let model = crate::modules::read(root).unwrap();
        let file = root.join("web/src/test/java/com/shop/CartTest.java");
        let name = "com.shop.CartTest#adds";
        let p = java_plan(&model, &file, name, "mvn", "dev, ci").unwrap();
        assert_eq!(
            p.args.join(" "),
            "-B test -Dtest=com.shop.CartTest#adds -pl web -am -DfailIfNoTests=false \
             -Dsurefire.failIfNoSpecifiedTests=false -Pdev,ci"
        );
        assert_eq!(p.dir, model.root.dir);
        assert!(java_plan(&model, Path::new("/x/Y.java"), name, "mvn", "").is_none());

        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        write(&root.join("settings.gradle"), "include ':web'\n");
        write(&root.join("web/build.gradle"), "");
        let model = crate::modules::read(root).unwrap();
        let file = root.join("web/src/test/java/CartTest.java");
        let p = java_plan(&model, &file, "CartTest", "gradle", "").unwrap();
        assert_eq!(
            p.args.join(" "),
            ":web:cleanTest :web:test --tests CartTest --console=plain"
        );
    }

    #[test]
    fn cargos_output_says_what_failed_and_where() {
        let text = r"   Compiling shop v0.1.0
running 4 tests
test cart::tests::adds ... ok
test cart::tests::slow ... ignored, needs a server
test cart::tests::boom - should panic ... ok
test top ... FAILED

failures:

---- top stdout ----
hello

thread 'top' (4120) panicked at src\lib.rs:21:9:
assertion `left == right` failed
  left: 1
 right: 2

failures:
    top

test result: FAILED. 2 passed; 1 failed; 1 ignored; 0 measured; 0 filtered out

running 1 test
test top ... ok

test result: ok. 1 passed; 0 failed";
        let lines: Vec<String> = text.lines().map(str::to_string).collect();
        let c = from_cargo(&lines);
        let brief: Vec<_> = c.iter().map(|c| (c.name.as_str(), c.status)).collect();
        assert_eq!(
            brief,
            [
                ("adds", Status::Passed),
                ("slow", Status::Skipped),
                ("boom", Status::Passed),
                ("top", Status::Failed),
                ("top", Status::Passed)
            ]
        );
        assert_eq!(c[3].at, Some((r"src\lib.rs".into(), 21)));
        assert!(c[3].output.starts_with("hello\n") && c[3].output.ends_with("right: 2"));
        assert!(c[0].is_mark("cart", "tests::adds") && !c[0].is_mark("", "tests::adds"));
        assert!(c[3].is_mark("", "top"));
    }

    #[test]
    fn a_junit_report_says_what_failed_and_where() {
        let c = from_junit(
            r#"<?xml version="1.0" encoding="UTF-8"?>
<testsuite name="com.shop.CartTest" tests="4">
  <properties><property name="user.name" value="someone"/></properties>
  <testcase name="adds" classname="com.shop.CartTest" time="0.021"/>
  <testcase name="adds(int)[1]" classname="com.shop.CartTest" time="1,234.5">
    <failure message="expected: &lt;1&gt;" type="x"><![CDATA[org.opentest4j.AssertionFailedError: expected: <1>
	at org.junit.jupiter.api.Assertions.fail(Assertions.java:55)
	at com.shop.CartTestBase.help(CartTestBase.java:4)
	at com.shop.CartTest.adds(CartTest.java:21)
]]></failure>
    <system-out>said</system-out>
  </testcase>
  <testcase name="later" classname="com.shop.CartTest"><skipped message="no"/></testcase>
</testsuite>"#,
        );
        assert_eq!(c.len(), 3);
        assert_eq!((c[0].status, c[0].secs), (Status::Passed, Some(0.021)));
        assert_eq!((c[1].status, c[1].secs), (Status::Failed, Some(1234.5)));
        assert_eq!(c[1].at, Some(("CartTest.java".into(), 21)));
        assert!(c[1].output.ends_with("said"), "{}", c[1].output);
        assert_eq!(c[2].status, Status::Skipped);
        assert!(c[1].is_mark("", "com.shop.CartTest#adds"));
        assert!(!c[2].is_mark("", "com.shop.CartTest#adds"));
        assert!(from_junit("<testsuite").is_empty());
    }

    /// Cargo itself: one test of two is run, and its failure is found in
    /// the file it is in.
    #[test]
    fn one_test_of_a_cargo_project_runs_and_leads_to_its_line() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path();
        let manifest = "[package]\nname = \"shop\"\nversion = \"0.1.0\"\nedition = \"2024\"\n";
        write(
            &root.join("Cargo.toml"),
            &format!("{manifest}[workspace]\n"),
        );
        write(&root.join("src/lib.rs"), "mod cart;\n");
        let file = root.join("src/cart.rs");
        write(
            &file,
            "#[test]\nfn fine() {}\n\n#[test]\nfn off() {\n    assert_eq!(1, 2);\n}\n",
        );
        let place = rust_place(&file).unwrap();
        let mut plan = cargo_plan(&place, Some(&mark("off", false)));
        let target = root.join("target").to_string_lossy().to_string();
        plan.env.push(("CARGO_TARGET_DIR".into(), target));
        let state = Arc::new(Mutex::new(Run::default()));
        run(&plan, &state, || false, || {});
        let st = state.lock();
        assert_eq!(st.done, Some(Ok(())), "{}", st.lines.join("\n"));
        assert_eq!(st.cases.len(), 1);
        assert!(st.cases[0].is_mark("cart", "off"));
        let (named, line) = st.cases[0].at.clone().unwrap();
        assert_eq!(line, 6);
        assert_eq!(self::place(&plan, &file, &named), Some(file.clone()));
        drop(st);

        // Asked to stop, it ends at once and says so.
        let state = Arc::new(Mutex::new(Run::default()));
        run(&plan, &state, || true, || {});
        assert_eq!(state.lock().done, Some(Err(Failure::Stopped)));
        plan.program = "no-such-program-here".into();
        run(&plan, &state, || false, || {});
        assert!(matches!(state.lock().done, Some(Err(Failure::NotFound(_)))));
    }

    #[test]
    fn output_is_plain_and_bounded() {
        let mut got = Vec::new();
        let long = "x".repeat(MAX_LINE + 5);
        let text = format!("\u{1b}[31mred\u{1b}[0m\r\n{long}\nend");
        lines_of(text.as_bytes(), |l| {
            got.push(l);
            true
        });
        assert_eq!(got[0], "red");
        assert_eq!(got[1].chars().count(), MAX_LINE + 1);
        assert_eq!(got[2], "end");
    }
}
