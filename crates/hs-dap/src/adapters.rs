//! Which adapter debugs what, how it is started, and where launch
//! configurations come from: `.hyperstack/debug.json` (Zed's shape:
//! `label`, `adapter`, `request`, `program`, `build`, …),
//! `.vscode/launch.json` (`name`, `type`, …) and ones generated for Cargo,
//! Python and Go projects. Nothing is bundled: [`on_path`] says whether an
//! adapter is installed and the spec says how to get it.

use std::path::{Path, PathBuf};

use serde_json::{Map, Value, json};

/// How the client reaches the adapter process.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Transport {
    /// Messages on the process's stdin/stdout.
    Stdio,
    /// The adapter listens on a TCP port given as `{port}` in its arguments.
    Tcp,
}

/// A debug adapter the editor knows how to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdapterSpec {
    /// Name used in `debug.json` and the UI.
    pub id: &'static str,
    /// `launch.json` `type` values that mean this adapter.
    pub vscode_types: &'static [&'static str],
    /// Editor language names it serves (`hs_editor::languages::Language::name`).
    pub languages: &'static [&'static str],
    pub command: &'static str,
    pub args: &'static [&'static str],
    pub transport: Transport,
    pub install: &'static str,
    /// A command that installs it on every platform HyperStack runs on,
    /// empty when installation is platform-specific.
    pub install_command: &'static str,
    /// The download or documentation page.
    pub install_url: &'static str,
}

pub const ADAPTERS: &[AdapterSpec] = &[
    AdapterSpec {
        id: "codelldb",
        vscode_types: &["lldb", "codelldb"],
        languages: &["Rust", "C", "C++", "Swift"],
        command: "codelldb",
        args: &["--port", "{port}"],
        transport: Transport::Tcp,
        // The release is a .vsix, which is a zip, not an installer: unzip it
        // (Windows hands a double-clicked .vsix to the Visual Studio VSIX
        // installer, which refuses it) and put extension/adapter on PATH.
        install: "Download the .vsix from the releases page, unzip it, and put extension/adapter on PATH",
        install_command: "",
        install_url: "https://github.com/vadimcn/codelldb/releases",
    },
    AdapterSpec {
        id: "lldb-dap",
        vscode_types: &["lldb-dap"],
        languages: &["Rust", "C", "C++", "Swift"],
        command: "lldb-dap",
        args: &[],
        transport: Transport::Stdio,
        install: "LLVM (winget install LLVM.LLVM / apt install lldb)",
        install_command: "",
        install_url: "https://lldb.llvm.org/resources/lldbdap.html",
    },
    AdapterSpec {
        id: "gdb",
        vscode_types: &["gdb"],
        languages: &["Rust", "C", "C++", "Go"],
        command: "gdb",
        args: &["-i", "dap"],
        transport: Transport::Stdio,
        install: "GDB 14 or newer",
        install_command: "",
        install_url: "https://sourceware.org/gdb/",
    },
    AdapterSpec {
        id: "debugpy",
        vscode_types: &["python", "debugpy"],
        languages: &["Python"],
        command: "python",
        args: &["-m", "debugpy.adapter"],
        transport: Transport::Stdio,
        install: "pip install debugpy",
        install_command: "pip install debugpy",
        install_url: "https://github.com/microsoft/debugpy",
    },
    AdapterSpec {
        id: "delve",
        vscode_types: &["go", "delve"],
        languages: &["Go"],
        command: "dlv",
        args: &["dap", "--listen", "127.0.0.1:{port}"],
        transport: Transport::Tcp,
        install: "go install github.com/go-delve/delve/cmd/dlv@latest",
        install_command: "go install github.com/go-delve/delve/cmd/dlv@latest",
        install_url: "https://github.com/go-delve/delve",
    },
    AdapterSpec {
        id: "js-debug",
        vscode_types: &["pwa-node", "node", "pwa-chrome", "node-terminal"],
        languages: &["JavaScript", "TypeScript"],
        // VS Code's own JavaScript debugger, which ships a standalone DAP
        // server: dapDebugServer.js takes the port to listen on. The path
        // belongs to wherever the release was unpacked, so the argument is
        // the one a user normally replaces.
        command: "node",
        args: &["dapDebugServer.js", "{port}"],
        transport: Transport::Tcp,
        install: "Download js-debug-dap from the releases page, unpack it, and point the arguments at its src/dapDebugServer.js",
        install_command: "",
        install_url: "https://github.com/microsoft/vscode-js-debug/releases",
    },
    AdapterSpec {
        // Microsoft's Java debugger is not a program of its own: it is a
        // plugin (an OSGi bundle) the Java language server loads, and the
        // server then runs the debug server and names its port. So this
        // entry starts nothing; it gives Java its id, its `launch.json`
        // type and its install line, and the editor connects to the port
        // the language server answers with (FEAT-0193).
        id: "java-debug",
        vscode_types: &["java"],
        languages: &["Java"],
        command: "java",
        args: &[],
        transport: Transport::Tcp,
        install: "Put com.microsoft.java.debug.plugin-<version>.jar (Maven Central) in a folder named bundles beside the Java language server's bin folder, then open the project again",
        install_command: "",
        install_url: "https://repo1.maven.org/maven2/com/microsoft/java/com.microsoft.java.debug.plugin/",
    },
    AdapterSpec {
        id: "netcoredbg",
        vscode_types: &["coreclr", "netcoredbg"],
        languages: &["C#"],
        command: "netcoredbg",
        args: &["--interpreter=vscode"],
        transport: Transport::Stdio,
        install: "github.com/Samsung/netcoredbg/releases",
        install_command: "",
        install_url: "https://github.com/Samsung/netcoredbg/releases",
    },
];

pub fn spec(id: &str) -> Option<&'static AdapterSpec> {
    ADAPTERS.iter().find(|a| {
        a.id.eq_ignore_ascii_case(id) || a.vscode_types.iter().any(|t| t.eq_ignore_ascii_case(id))
    })
}

/// Adapters that serve a language, in preference order.
pub fn for_language(language: &str) -> Vec<&'static AdapterSpec> {
    ADAPTERS
        .iter()
        .filter(|a| a.languages.contains(&language))
        .collect()
}

/// A user's change to one adapter's command (Settings → Editor → Debug
/// Adapters): an empty command keeps the default.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Override {
    pub id: String,
    pub command: String,
    pub args: Vec<String>,
    pub enabled: bool,
}

/// An adapter as it would be started: the command resolved on `PATH`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub spec: &'static AdapterSpec,
    pub command: String,
    pub args: Vec<String>,
    pub path: Option<PathBuf>,
}

pub fn resolve(id: &str, overrides: &[Override]) -> Option<Resolved> {
    let spec = spec(id)?;
    let ov = overrides.iter().find(|o| o.id == spec.id);
    if ov.is_some_and(|o| !o.enabled) {
        return None;
    }
    let (command, args) = match ov {
        Some(o) if !o.command.trim().is_empty() => (o.command.trim().to_string(), o.args.clone()),
        _ => (
            spec.command.to_string(),
            spec.args.iter().map(|a| a.to_string()).collect(),
        ),
    };
    let path = on_path(&command);
    Some(Resolved {
        spec,
        command,
        args,
        path,
    })
}

/// Where `command` is on `PATH` (with `PATHEXT` on Windows); a path with
/// directories is checked as it is.
pub fn on_path(command: &str) -> Option<PathBuf> {
    let command = command.trim();
    if command.is_empty() {
        return None;
    }
    let direct = Path::new(command);
    if direct.components().count() > 1 || direct.is_absolute() {
        return candidates(direct).into_iter().find(|p| p.is_file());
    }
    // The PATH as it is now, not only as it was when the process started:
    // a server installed a minute ago should be found (hs_core::env_path).
    let path = hs_core::env_path::current();
    for dir in std::env::split_paths(&path) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for c in candidates(&dir.join(command)) {
            if c.is_file() {
                return Some(c);
            }
        }
    }
    None
}

fn candidates(p: &Path) -> Vec<PathBuf> {
    // Windows resolves an extensionless command through PATHEXT, and a file
    // with no extension is not executable there: jdtls ships bin/jdtls (a
    // Python script) beside bin/jdtls.bat, and picking the former gets
    // "%1 is not a valid Win32 application" from CreateProcess. So the
    // shims come first, and the bare name is not a candidate at all.
    if cfg!(windows) && p.extension().is_none() {
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        return exts
            .split(';')
            .filter(|e| !e.is_empty())
            .map(|ext| {
                let mut s = p.as_os_str().to_os_string();
                s.push(ext.to_ascii_lowercase());
                PathBuf::from(s)
            })
            .collect();
    }
    vec![p.to_path_buf()]
}

// ---- launch configurations ---------------------------------------------------

/// A command run before the adapter launches (`cargo build`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildStep {
    pub command: String,
    pub args: Vec<String>,
    pub cwd: PathBuf,
}

/// One entry of the debug picker.
#[derive(Debug, Clone, PartialEq)]
pub struct LaunchConfig {
    pub label: String,
    pub adapter: String,
    /// `launch` or `attach`.
    pub request: String,
    /// Everything the adapter receives as the request's arguments.
    pub arguments: Map<String, Value>,
    pub build: Option<BuildStep>,
    pub cwd: PathBuf,
    /// Where it came from, for the picker.
    pub origin: Origin,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// `.hyperstack/debug.json`.
    Project,
    /// `.vscode/launch.json`.
    VsCode,
    /// Made up from the project's build files.
    Generated,
}

/// Every configuration for a project root and the active file.
pub fn configs(root: &Path, file: Option<&Path>) -> Vec<LaunchConfig> {
    let mut out = Vec::new();
    out.extend(read_project_file(root, file));
    out.extend(read_vscode_file(root, file));
    out.extend(generated(root, file));
    out
}

/// Zed-shaped `.hyperstack/debug.json`: an array of objects with `label`,
/// `adapter`, `request` (default `launch`), optional `build` (`{command,
/// args}`) and `cwd`; everything else goes to the adapter as is.
pub fn read_project_file(root: &Path, file: Option<&Path>) -> Vec<LaunchConfig> {
    let path = root.join(".hyperstack").join("debug.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&strip_comments(&text)) else {
        tracing::warn!("{} is not valid JSON", path.display());
        return Vec::new();
    };
    let Some(items) = v.as_array() else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let label = obj.get("label")?.as_str()?.to_string();
            let adapter = obj.get("adapter")?.as_str()?.to_string();
            let mut arguments = Map::new();
            let mut build = None;
            let mut cwd = root.to_path_buf();
            for (k, val) in obj {
                let val = substitute(val, root, file);
                match k.as_str() {
                    "label" | "adapter" | "tcp_connection" => {}
                    "build" => build = build_step(&val, root),
                    "cwd" => {
                        if let Some(c) = val.as_str() {
                            cwd = PathBuf::from(c);
                            arguments.insert(k.clone(), val.clone());
                        }
                    }
                    _ => {
                        arguments.insert(k.clone(), val);
                    }
                }
            }
            let request = arguments
                .get("request")
                .and_then(Value::as_str)
                .unwrap_or("launch")
                .to_string();
            arguments.insert("request".into(), Value::String(request.clone()));
            Some(LaunchConfig {
                label,
                adapter,
                request,
                arguments,
                build,
                cwd,
                origin: Origin::Project,
            })
        })
        .collect()
}

/// A configuration of `.hyperstack/debug.json` as the editor's form
/// changes it (FEAT-0197): the fields the form has, as the file writes
/// them (`${workspaceFolder}` and all), and everything else of the entry
/// (a build step, environment, an adapter's own settings) kept in `rest`
/// as it is.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OwnConfig {
    pub label: String,
    pub adapter: String,
    /// `launch` or `attach`.
    pub request: String,
    /// The program to start; a Java configuration's main class.
    pub program: String,
    /// The program's arguments, separated by spaces.
    pub args: String,
    pub cwd: String,
    pub rest: Map<String, Value>,
}

/// The key a configuration's program is written under: a Java session
/// is given a main class, every other adapter a program.
fn program_key(adapter: &str) -> &'static str {
    if adapter == "java-debug" {
        "mainClass"
    } else {
        "program"
    }
}

/// An entry of `debug.json` as [`OwnConfig`]; `None` for one without a
/// label, which the picker does not list either.
pub fn own_from(entry: &Value) -> Option<OwnConfig> {
    let obj = entry.as_object()?;
    let text = |k: &str| obj.get(k).and_then(Value::as_str).unwrap_or_default();
    let label = obj.get("label")?.as_str()?.to_string();
    let adapter = text("adapter").to_string();
    let key = program_key(&adapter);
    let args = match obj.get("args") {
        Some(Value::Array(a)) => a
            .iter()
            .filter_map(Value::as_str)
            .collect::<Vec<_>>()
            .join(" "),
        Some(Value::String(a)) => a.clone(),
        _ => String::new(),
    };
    let rest = obj
        .iter()
        .filter(|(k, _)| {
            !matches!(k.as_str(), "label" | "adapter" | "request" | "args" | "cwd") && *k != key
        })
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    Some(OwnConfig {
        label,
        request: obj
            .get("request")
            .and_then(Value::as_str)
            .unwrap_or("launch")
            .to_string(),
        program: text(key).to_string(),
        args,
        cwd: text("cwd").to_string(),
        adapter,
        rest,
    })
}

/// [`OwnConfig`] as the entry `debug.json` keeps: an empty field is left
/// out, and what the form does not show follows as it was.
pub fn own_to(c: &OwnConfig) -> Value {
    let mut obj = Map::new();
    obj.insert("label".into(), c.label.trim().into());
    obj.insert("adapter".into(), c.adapter.trim().into());
    obj.insert("request".into(), c.request.as_str().into());
    if !c.program.trim().is_empty() {
        obj.insert(program_key(&c.adapter).into(), c.program.trim().into());
    }
    let args: Vec<Value> = c.args.split_whitespace().map(Value::from).collect();
    if !args.is_empty() {
        obj.insert("args".into(), Value::Array(args));
    }
    if !c.cwd.trim().is_empty() {
        obj.insert("cwd".into(), c.cwd.trim().into());
    }
    for (k, v) in &c.rest {
        obj.insert(k.clone(), v.clone());
    }
    Value::Object(obj)
}

/// A configuration the picker lists - one made from the build files -
/// as one of the user's own to change (FEAT-0197).
pub fn own_of(launch: &LaunchConfig, label: String) -> OwnConfig {
    let mut entry = launch.arguments.clone();
    entry.insert("label".into(), label.into());
    entry.insert("adapter".into(), launch.adapter.as_str().into());
    entry.insert("request".into(), launch.request.as_str().into());
    // The folder it starts in: a module's, which a Java session without
    // a main class is searched in.
    if !entry.contains_key("cwd") && !launch.cwd.as_os_str().is_empty() {
        entry.insert(
            "cwd".into(),
            launch.cwd.to_string_lossy().into_owned().into(),
        );
    }
    if let Some(b) = &launch.build {
        entry.insert(
            "build".into(),
            serde_json::json!({ "command": b.command, "args": b.args }),
        );
    }
    own_from(&Value::Object(entry)).unwrap_or_default()
}

/// The user's own configurations of `root`, as its `debug.json` writes
/// them. An entry without a label is not one of them.
pub fn own_configs(root: &Path) -> Vec<OwnConfig> {
    let path = root.join(".hyperstack").join("debug.json");
    let Ok(text) = std::fs::read_to_string(path) else {
        return Vec::new();
    };
    serde_json::from_str::<Value>(&strip_comments(&text))
        .ok()
        .and_then(|v| {
            v.as_array()
                .map(|a| a.iter().filter_map(own_from).collect())
        })
        .unwrap_or_default()
}

/// Write `configs` as `root`'s `debug.json`, in their order. Comments
/// the file had are not kept: JSON has none to write back.
pub fn write_own(root: &Path, configs: &[OwnConfig]) -> std::io::Result<()> {
    let dir = root.join(".hyperstack");
    std::fs::create_dir_all(&dir)?;
    let entries: Vec<Value> = configs.iter().map(own_to).collect();
    let mut text = serde_json::to_string_pretty(&entries).map_err(std::io::Error::other)?;
    text.push('\n');
    std::fs::write(dir.join("debug.json"), text)
}

/// VS Code's `.vscode/launch.json`: `configurations` with `name`, `type`
/// (mapped to an adapter), `request` and adapter fields.
pub fn read_vscode_file(root: &Path, file: Option<&Path>) -> Vec<LaunchConfig> {
    let path = root.join(".vscode").join("launch.json");
    let Ok(text) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(v) = serde_json::from_str::<Value>(&strip_comments(&text)) else {
        tracing::warn!("{} is not valid JSON", path.display());
        return Vec::new();
    };
    let Some(items) = v.get("configurations").and_then(Value::as_array) else {
        return Vec::new();
    };
    items
        .iter()
        .filter_map(|item| {
            let obj = item.as_object()?;
            let label = obj.get("name")?.as_str()?.to_string();
            let kind = obj.get("type")?.as_str()?;
            let adapter = spec(kind)?.id.to_string();
            let mut arguments = Map::new();
            let mut cwd = root.to_path_buf();
            for (k, val) in obj {
                let val = substitute(val, root, file);
                match k.as_str() {
                    "name"
                    | "type"
                    | "preLaunchTask"
                    | "postDebugTask"
                    | "presentation"
                    | "internalConsoleOptions" => {}
                    "cwd" => {
                        if let Some(c) = val.as_str() {
                            cwd = PathBuf::from(c);
                        }
                        arguments.insert(k.clone(), val);
                    }
                    _ => {
                        arguments.insert(k.clone(), val);
                    }
                }
            }
            let request = arguments
                .get("request")
                .and_then(Value::as_str)
                .unwrap_or("launch")
                .to_string();
            Some(LaunchConfig {
                label,
                adapter,
                request,
                arguments,
                build: None,
                cwd,
                origin: Origin::VsCode,
            })
        })
        .collect()
}

/// Configurations made from what the project is: a Cargo package (build,
/// then debug its binary), the open Python file, a Go module.
pub fn generated(root: &Path, file: Option<&Path>) -> Vec<LaunchConfig> {
    let mut out = Vec::new();
    let cargo = root.join("Cargo.toml");
    if cargo.is_file()
        && let Some(name) = cargo_package_name(&cargo)
    {
        let exe = if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.clone()
        };
        let program = root.join("target").join("debug").join(exe);
        let adapter = ["codelldb", "lldb-dap", "gdb"]
            .into_iter()
            .find(|a| spec(a).is_some_and(|s| on_path(s.command).is_some()))
            .unwrap_or("codelldb");
        let mut arguments = Map::new();
        arguments.insert("request".into(), json!("launch"));
        arguments.insert("program".into(), json!(program.to_string_lossy()));
        arguments.insert("cwd".into(), json!(root.to_string_lossy()));
        arguments.insert("sourceLanguages".into(), json!(["rust"]));
        out.push(LaunchConfig {
            label: format!("Debug {name} (cargo build)"),
            adapter: adapter.into(),
            request: "launch".into(),
            arguments,
            build: Some(BuildStep {
                command: "cargo".into(),
                args: vec!["build".into()],
                cwd: root.to_path_buf(),
            }),
            cwd: root.to_path_buf(),
            origin: Origin::Generated,
        });
    }
    out.extend(file.and_then(|f| generated_for_file(root, f)));
    if root.join("go.mod").is_file() {
        let mut arguments = Map::new();
        arguments.insert("request".into(), json!("launch"));
        arguments.insert("mode".into(), json!("debug"));
        arguments.insert("program".into(), json!(root.to_string_lossy()));
        arguments.insert("cwd".into(), json!(root.to_string_lossy()));
        out.push(LaunchConfig {
            label: "Debug Go module (delve)".into(),
            adapter: "delve".into(),
            request: "launch".into(),
            arguments,
            build: None,
            cwd: root.to_path_buf(),
            origin: Origin::Generated,
        });
    }
    out
}

/// The configuration made for the file in front alone: a Python file is
/// debugged as it is. Reads nothing from disk.
pub fn generated_for_file(root: &Path, file: &Path) -> Option<LaunchConfig> {
    if file.extension().is_none_or(|e| e != "py") {
        return None;
    }
    let mut arguments = Map::new();
    arguments.insert("request".into(), json!("launch"));
    arguments.insert("program".into(), json!(file.to_string_lossy()));
    arguments.insert("cwd".into(), json!(root.to_string_lossy()));
    arguments.insert("console".into(), json!("internalConsole"));
    arguments.insert("justMyCode".into(), json!(true));
    Some(LaunchConfig {
        label: format!(
            "Debug {} (debugpy)",
            file.file_name()
                .map(|n| n.to_string_lossy())
                .unwrap_or_default()
        ),
        adapter: "debugpy".into(),
        request: "launch".into(),
        arguments,
        build: None,
        cwd: root.to_path_buf(),
        origin: Origin::Generated,
    })
}

/// The arguments the adapter gets, with the console kept inside the
/// editor (no `runInTerminal`) unless the configuration says otherwise.
pub fn launch_arguments(config: &LaunchConfig) -> Value {
    let mut args = config.arguments.clone();
    match config.adapter.as_str() {
        "debugpy" => {
            args.entry("console")
                .or_insert_with(|| json!("internalConsole"));
        }
        "codelldb" => {
            args.entry("terminal").or_insert_with(|| json!("console"));
        }
        "delve" | "java-debug" => {
            args.entry("console")
                .or_insert_with(|| json!("internalConsole"));
        }
        _ => {}
    }
    Value::Object(args)
}

/// The text written to a new `.hyperstack/debug.json`.
pub fn template(root: &Path, file: Option<&Path>) -> String {
    let mut items: Vec<Value> = generated(root, file)
        .into_iter()
        .map(|c| {
            let mut o = Map::new();
            o.insert("label".into(), json!(c.label));
            o.insert("adapter".into(), json!(c.adapter));
            if let Some(b) = &c.build {
                o.insert(
                    "build".into(),
                    json!({"command": b.command, "args": b.args}),
                );
            }
            for (k, v) in c.arguments {
                o.insert(k, v);
            }
            Value::Object(o)
        })
        .collect();
    if items.is_empty() {
        items.push(json!({
            "label": "Debug my program",
            "adapter": "codelldb",
            "request": "launch",
            "program": "${workspaceFolder}/target/debug/my-program",
            "cwd": "${workspaceFolder}",
            "args": []
        }));
    }
    serde_json::to_string_pretty(&Value::Array(items)).unwrap_or_default()
}

fn build_step(v: &Value, root: &Path) -> Option<BuildStep> {
    let obj = v.as_object()?;
    let command = obj.get("command")?.as_str()?.to_string();
    let args = obj
        .get("args")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let cwd = obj
        .get("cwd")
        .and_then(Value::as_str)
        .map(PathBuf::from)
        .unwrap_or_else(|| root.to_path_buf());
    Some(BuildStep { command, args, cwd })
}

fn cargo_package_name(cargo_toml: &Path) -> Option<String> {
    let text = std::fs::read_to_string(cargo_toml).ok()?;
    let mut in_package = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            in_package = l == "[package]";
            continue;
        }
        if in_package
            && let Some(rest) = l.strip_prefix("name")
            && let Some(v) = rest.trim_start().strip_prefix('=')
        {
            return Some(v.trim().trim_matches('"').to_string());
        }
    }
    None
}

/// `${workspaceFolder}`, `${workspaceFolderBasename}`, `${file}`,
/// `${fileBasename}`, `${fileBasenameNoExtension}`, `${fileDirname}`,
/// `$ZED_WORKTREE_ROOT`, `$ZED_FILE`, and `~` at the start of a path.
fn substitute(v: &Value, root: &Path, file: Option<&Path>) -> Value {
    match v {
        Value::String(s) => Value::String(substitute_str(s, root, file)),
        Value::Array(a) => Value::Array(a.iter().map(|x| substitute(x, root, file)).collect()),
        Value::Object(o) => Value::Object(
            o.iter()
                .map(|(k, x)| (k.clone(), substitute(x, root, file)))
                .collect(),
        ),
        other => other.clone(),
    }
}

fn substitute_str(s: &str, root: &Path, file: Option<&Path>) -> String {
    let root_s = root.to_string_lossy().to_string();
    let base = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_s = file
        .map(|f| f.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_base = file
        .and_then(|f| f.file_name())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_stem = file
        .and_then(|f| f.file_stem())
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let file_dir = file
        .and_then(|f| f.parent())
        .map(|d| d.to_string_lossy().to_string())
        .unwrap_or_default();
    let mut out = s
        .replace("${workspaceFolderBasename}", &base)
        .replace("${workspaceFolder}", &root_s)
        .replace("${workspaceRoot}", &root_s)
        .replace("${fileBasenameNoExtension}", &file_stem)
        .replace("${fileBasename}", &file_base)
        .replace("${fileDirname}", &file_dir)
        .replace("${file}", &file_s)
        .replace("$ZED_WORKTREE_ROOT", &root_s)
        .replace("$ZED_FILE", &file_s);
    if (out.starts_with("~/") || out.starts_with("~\\"))
        && let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
    {
        out = format!("{}{}", home.to_string_lossy(), &out[1..]);
    }
    out
}

/// JSON with `//` and `/* */` comments and trailing commas (what VS Code
/// writes) reduced to plain JSON.
pub fn strip_comments(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;
    let mut in_str = false;
    while i < chars.len() {
        let c = chars[i];
        if in_str {
            out.push(c);
            if c == '\\' && i + 1 < chars.len() {
                out.push(chars[i + 1]);
                i += 2;
                continue;
            }
            if c == '"' {
                in_str = false;
            }
            i += 1;
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(c);
                i += 1;
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '/' => {
                while i < chars.len() && chars[i] != '\n' {
                    i += 1;
                }
            }
            '/' if i + 1 < chars.len() && chars[i + 1] == '*' => {
                i += 2;
                while i + 1 < chars.len() && !(chars[i] == '*' && chars[i + 1] == '/') {
                    i += 1;
                }
                i += 2;
            }
            ',' => {
                // Drop a comma that only whitespace separates from `]` or `}`.
                let mut j = i + 1;
                while j < chars.len() && chars[j].is_whitespace() {
                    j += 1;
                }
                if j < chars.len() && (chars[j] == ']' || chars[j] == '}') {
                    i += 1;
                } else {
                    out.push(c);
                    i += 1;
                }
            }
            _ => {
                out.push(c);
                i += 1;
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_root(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "hs-dap-{name}-{}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn project_file_and_vscode_file_become_configs() {
        let root = temp_root("cfg");
        std::fs::create_dir_all(root.join(".hyperstack")).unwrap();
        std::fs::write(
            root.join(".hyperstack/debug.json"),
            r#"[{"label": "App", "adapter": "codelldb", "program": "${workspaceFolder}/target/debug/app",
                 "build": {"command": "cargo", "args": ["build"]}, "args": ["--fast"]}]"#,
        )
        .unwrap();
        std::fs::create_dir_all(root.join(".vscode")).unwrap();
        std::fs::write(
            root.join(".vscode/launch.json"),
            r#"{
              // VS Code style
              "version": "0.2.0",
              "configurations": [
                {"name": "Python: file", "type": "python", "request": "launch", "program": "${file}", "console": "integratedTerminal",},
                {"name": "Unknown", "type": "cppvsdbg", "request": "launch"}
              ]
            }"#,
        )
        .unwrap();
        let file = root.join("main.py");
        let cfgs = configs(&root, Some(&file));
        // Project file, VS Code file, and the generated one for main.py.
        assert_eq!(cfgs.len(), 3, "{cfgs:?}");
        assert_eq!(cfgs[2].origin, Origin::Generated);
        let app = &cfgs[0];
        assert_eq!(
            (app.label.as_str(), app.adapter.as_str()),
            ("App", "codelldb")
        );
        assert_eq!(app.build.as_ref().unwrap().args, vec!["build"]);
        assert_eq!(
            app.arguments["program"],
            json!(format!("{}/target/debug/app", root.to_string_lossy()))
        );
        assert_eq!(app.arguments["request"], json!("launch"));
        let py = &cfgs[1];
        assert_eq!(py.adapter, "debugpy");
        assert_eq!(py.origin, Origin::VsCode);
        assert_eq!(py.arguments["program"], json!(file.to_string_lossy()));
        // The console the file asked for is kept; a missing one is internal.
        assert_eq!(launch_arguments(py)["console"], json!("integratedTerminal"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn cargo_and_python_configs_are_generated() {
        let root = temp_root("gen");
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"demo-app\"\nversion = \"0.1.0\"\n\n[dependencies]\n",
        )
        .unwrap();
        let file = root.join("tool.py");
        let cfgs = generated(&root, Some(&file));
        assert_eq!(cfgs.len(), 2);
        assert!(cfgs[0].label.contains("demo-app"));
        assert!(cfgs[0].build.is_some());
        let program = cfgs[0].arguments["program"].as_str().unwrap();
        assert!(program.ends_with(if cfg!(windows) {
            "demo-app.exe"
        } else {
            "demo-app"
        }));
        assert_eq!(cfgs[1].adapter, "debugpy");
        assert_eq!(
            launch_arguments(&cfgs[1])["console"],
            json!("internalConsole")
        );
        let text = template(&root, Some(&file));
        assert!(text.contains("\"adapter\": \"debugpy\""));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn comments_and_trailing_commas_are_stripped() {
        let text = "{\n // c\n \"a\": [1, 2,], /* x */ \"b\": \"//not\",\n}";
        let v: Value = serde_json::from_str(&strip_comments(text)).unwrap();
        assert_eq!(v["a"], json!([1, 2]));
        assert_eq!(v["b"], json!("//not"));
    }

    #[test]
    fn every_adapter_says_how_to_install_itself() {
        for spec in ADAPTERS {
            assert!(!spec.install.is_empty(), "{}: no install text", spec.id);
            assert!(
                !spec.install_command.is_empty() || !spec.install_url.is_empty(),
                "{}: neither a command nor a page to install from",
                spec.id
            );
            assert!(
                spec.install_url.is_empty() || spec.install_url.starts_with("https://"),
                "{}: install page is not https",
                spec.id
            );
        }
    }

    #[test]
    fn adapters_resolve_and_map_types() {
        assert_eq!(spec("lldb").unwrap().id, "codelldb");
        assert_eq!(spec("PYTHON").unwrap().id, "debugpy");
        // A launch.json "type": "node" (or VS Code's pwa- names) is the
        // JavaScript debugger now that it is in the table.
        assert_eq!(spec("node").unwrap().id, "js-debug");
        assert_eq!(spec("pwa-node").unwrap().id, "js-debug");
        assert!(spec("no-such-debugger").is_none());
        let off = [Override {
            id: "debugpy".into(),
            enabled: false,
            ..Default::default()
        }];
        assert!(resolve("debugpy", &off).is_none());
        let custom = [Override {
            id: "debugpy".into(),
            command: "C:/venv/Scripts/python.exe".into(),
            args: vec!["-m".into(), "debugpy.adapter".into()],
            enabled: true,
        }];
        let r = resolve("debugpy", &custom).unwrap();
        assert_eq!(r.command, "C:/venv/Scripts/python.exe");
        assert_eq!(for_language("Rust").len(), 3);
    }

    #[test]
    fn java_has_a_debug_adapter() {
        let java = for_language("Java");
        assert_eq!(java.len(), 1, "Java was not served by any adapter");
        assert_eq!(java[0].id, "java-debug");
        // A `launch.json` written by VS Code says `"type": "java"`.
        assert_eq!(spec("java").map(|a| a.id), Some("java-debug"));
    }

    #[test]
    fn no_adapter_argument_holds_an_unsubstituted_placeholder() {
        // `{port}` is the only one anything replaces. A different brace
        // token would reach the adapter verbatim and fail obscurely.
        for a in ADAPTERS {
            for arg in a.args {
                let rest = arg.replace("{port}", "");
                assert!(
                    !rest.contains('{'),
                    "{}: argument {arg:?} has a placeholder nothing substitutes",
                    a.id
                );
            }
        }
    }

    /// FEAT-0197: the form's fields are read from and written to
    /// `debug.json` as the picker reads it, in the order given, and what
    /// the form does not show is kept.
    #[test]
    fn own_configurations_are_written_as_the_picker_reads_them() {
        let dir = std::env::temp_dir().join(format!("hs-dap-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let root = dir.as_path();
        std::fs::create_dir_all(root.join(".hyperstack")).unwrap();
        std::fs::write(
            root.join(".hyperstack/debug.json"),
            r#"[
              // the app
              {"label": "App", "adapter": "codelldb", "program": "${workspaceFolder}/target/debug/app",
               "build": {"command": "cargo", "args": ["build"]}, "args": ["--fast", "-v"], "env": {"A": "1"}},
              {"label": "Nightly", "adapter": "java-debug", "mainClass": "shop.batch.Nightly"},
              {"adapter": "gdb"}
            ]"#,
        )
        .unwrap();
        let mut own = own_configs(root);
        assert_eq!(own.len(), 2, "an entry without a label is not listed");
        assert_eq!(own[0].program, "${workspaceFolder}/target/debug/app");
        assert_eq!(own[0].args, "--fast -v");
        assert_eq!(own[0].request, "launch");
        assert!(own[0].rest.contains_key("build") && own[0].rest.contains_key("env"));
        assert_eq!(own[1].program, "shop.batch.Nightly");

        own[0].args = "--slow".into();
        own.swap(0, 1);
        own.push(OwnConfig {
            label: "Attach".into(),
            adapter: "debugpy".into(),
            request: "attach".into(),
            ..OwnConfig::default()
        });
        write_own(root, &own).unwrap();
        assert_eq!(own_configs(root), own, "what is written is read back");

        let read = read_project_file(root, None);
        let labels: Vec<&str> = read.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["Nightly", "App", "Attach"]);
        assert_eq!(read[0].arguments["mainClass"], "shop.batch.Nightly");
        assert_eq!(read[1].arguments["args"], serde_json::json!(["--slow"]));
        assert!(read[1].build.is_some(), "the build step is kept");
        assert_eq!(read[2].request, "attach");

        // A generated one, copied to be changed.
        let copy = own_of(&read[1], "App (Copy)".into());
        assert_eq!(copy.label, "App (Copy)");
        assert_eq!(copy.adapter, "codelldb");
        assert_eq!(copy.args, "--slow");
        assert!(copy.rest.contains_key("build"));
        assert_eq!(
            Path::new(&copy.cwd),
            root,
            "the copy starts in the same folder"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
