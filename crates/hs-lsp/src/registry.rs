//! Which server serves which language. Nothing is bundled or downloaded:
//! the table knows the usual command for each language and how it is
//! installed, [`on_path`] says whether it is there, and the editor's
//! settings can replace the command for any language (that is how a
//! language "extension" is added: any server speaking LSP over stdio).

use std::path::{Path, PathBuf};

/// A language server the editor knows how to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServerSpec {
    /// `hs_editor::languages::Language::name`.
    pub language: &'static str,
    /// The `languageId` sent in `textDocument/didOpen`.
    pub language_id: &'static str,
    /// Short name for status lines and settings (`rust-analyzer`).
    pub id: &'static str,
    pub command: &'static str,
    pub args: &'static [&'static str],
    /// How to install it, shown in Settings when it is missing.
    pub install: &'static str,
    /// A command that installs it on every platform HyperStack runs on,
    /// empty when installation is platform-specific (then `install_url`
    /// is the only route offered).
    pub install_command: &'static str,
    /// The download or documentation page.
    pub install_url: &'static str,
}

pub const DEFAULTS: &[ServerSpec] = &[
    ServerSpec {
        language: "Rust",
        language_id: "rust",
        id: "rust-analyzer",
        command: "rust-analyzer",
        args: &[],
        install: "rustup component add rust-analyzer",
        install_command: "rustup component add rust-analyzer",
        install_url: "https://rust-analyzer.github.io",
    },
    ServerSpec {
        language: "TypeScript",
        language_id: "typescript",
        id: "typescript-language-server",
        command: "typescript-language-server",
        args: &["--stdio"],
        install: "npm install -g typescript-language-server typescript",
        install_command: "npm install -g typescript-language-server typescript",
        install_url: "https://github.com/typescript-language-server/typescript-language-server",
    },
    ServerSpec {
        language: "JavaScript",
        language_id: "javascript",
        id: "typescript-language-server",
        command: "typescript-language-server",
        args: &["--stdio"],
        install: "npm install -g typescript-language-server typescript",
        install_command: "npm install -g typescript-language-server typescript",
        install_url: "https://github.com/typescript-language-server/typescript-language-server",
    },
    ServerSpec {
        language: "Python",
        language_id: "python",
        id: "pyright",
        command: "pyright-langserver",
        args: &["--stdio"],
        install: "pip install pyright   (or: npm install -g pyright)",
        install_command: "pip install pyright",
        install_url: "https://github.com/microsoft/pyright",
    },
    ServerSpec {
        language: "Go",
        language_id: "go",
        id: "gopls",
        command: "gopls",
        args: &[],
        install: "go install golang.org/x/tools/gopls@latest",
        install_command: "go install golang.org/x/tools/gopls@latest",
        install_url: "https://pkg.go.dev/golang.org/x/tools/gopls",
    },
    ServerSpec {
        language: "C",
        language_id: "c",
        id: "clangd",
        command: "clangd",
        args: &[],
        install: "LLVM (winget install LLVM.LLVM / apt install clangd)",
        install_command: "",
        install_url: "https://clangd.llvm.org/installation",
    },
    ServerSpec {
        language: "C++",
        language_id: "cpp",
        id: "clangd",
        command: "clangd",
        args: &[],
        install: "LLVM (winget install LLVM.LLVM / apt install clangd)",
        install_command: "",
        install_url: "https://clangd.llvm.org/installation",
    },
    ServerSpec {
        language: "Java",
        language_id: "java",
        id: "jdtls",
        command: "jdtls",
        args: &[],
        // A VS Code Java extension is not a language server HyperStack can
        // talk to: the download below is the server itself, a tarball to
        // unpack, with bin/ added to PATH. On Windows the thing that starts
        // is bin/jdtls.bat, which runs the bin/jdtls Python script, so
        // Python has to be on PATH too; Java 21 or newer is the server's
        // own requirement.
        install: "Unpack the Eclipse JDT LS tarball and put its bin folder on PATH; its launcher needs Python, and the server needs Java 21+",
        install_command: "",
        install_url: "https://download.eclipse.org/jdtls/milestones/",
    },
    ServerSpec {
        language: "Kotlin",
        language_id: "kotlin",
        id: "kotlin-language-server",
        command: "kotlin-language-server",
        args: &[],
        install: "github.com/fwcd/kotlin-language-server releases",
        install_command: "",
        install_url: "https://github.com/fwcd/kotlin-language-server/releases",
    },
    ServerSpec {
        language: "C#",
        language_id: "csharp",
        id: "csharp-ls",
        command: "csharp-ls",
        args: &[],
        install: "dotnet tool install -g csharp-ls",
        install_command: "dotnet tool install -g csharp-ls",
        install_url: "https://github.com/razzmatazz/csharp-language-server",
    },
    ServerSpec {
        language: "JSON",
        language_id: "json",
        id: "vscode-json-language-server",
        command: "vscode-json-language-server",
        args: &["--stdio"],
        install: "npm install -g vscode-langservers-extracted",
        install_command: "npm install -g vscode-langservers-extracted",
        install_url: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    ServerSpec {
        language: "YAML",
        language_id: "yaml",
        id: "yaml-language-server",
        command: "yaml-language-server",
        args: &["--stdio"],
        install: "npm install -g yaml-language-server",
        install_command: "npm install -g yaml-language-server",
        install_url: "https://github.com/redhat-developer/yaml-language-server",
    },
    ServerSpec {
        language: "TOML",
        language_id: "toml",
        id: "taplo",
        command: "taplo",
        args: &["lsp", "stdio"],
        install: "cargo install taplo-cli",
        install_command: "cargo install taplo-cli --features lsp",
        install_url: "https://taplo.tamasfe.dev",
    },
    ServerSpec {
        language: "HTML",
        language_id: "html",
        id: "vscode-html-language-server",
        command: "vscode-html-language-server",
        args: &["--stdio"],
        install: "npm install -g vscode-langservers-extracted",
        install_command: "npm install -g vscode-langservers-extracted",
        install_url: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    ServerSpec {
        language: "CSS",
        language_id: "css",
        id: "vscode-css-language-server",
        command: "vscode-css-language-server",
        args: &["--stdio"],
        install: "npm install -g vscode-langservers-extracted",
        install_command: "npm install -g vscode-langservers-extracted",
        install_url: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    ServerSpec {
        language: "SCSS",
        language_id: "scss",
        id: "vscode-css-language-server",
        command: "vscode-css-language-server",
        args: &["--stdio"],
        install: "npm install -g vscode-langservers-extracted",
        install_command: "npm install -g vscode-langservers-extracted",
        install_url: "https://github.com/hrsh7th/vscode-langservers-extracted",
    },
    ServerSpec {
        language: "PHP",
        language_id: "php",
        id: "intelephense",
        command: "intelephense",
        args: &["--stdio"],
        install: "npm install -g intelephense",
        install_command: "npm install -g intelephense",
        install_url: "https://intelephense.com",
    },
    ServerSpec {
        language: "Ruby",
        language_id: "ruby",
        id: "solargraph",
        command: "solargraph",
        args: &["stdio"],
        install: "gem install solargraph",
        install_command: "gem install solargraph",
        install_url: "https://solargraph.org",
    },
    ServerSpec {
        language: "Lua",
        language_id: "lua",
        id: "lua-language-server",
        command: "lua-language-server",
        args: &[],
        install: "github.com/LuaLS/lua-language-server releases",
        install_command: "",
        install_url: "https://github.com/LuaLS/lua-language-server/releases",
    },
    ServerSpec {
        language: "Shell",
        language_id: "shellscript",
        id: "bash-language-server",
        command: "bash-language-server",
        args: &["start"],
        install: "npm install -g bash-language-server",
        install_command: "npm install -g bash-language-server",
        install_url: "https://github.com/bash-lsp/bash-language-server",
    },
    ServerSpec {
        language: "PowerShell",
        language_id: "powershell",
        id: "powershell-editor-services",
        command: "",
        args: &[],
        install: "PowerShell Editor Services: set the command in Settings → Editor → Language Servers",
        install_command: "",
        install_url: "https://github.com/PowerShell/PowerShellEditorServices",
    },
    ServerSpec {
        language: "Dockerfile",
        language_id: "dockerfile",
        id: "docker-langserver",
        command: "docker-langserver",
        args: &["--stdio"],
        install: "npm install -g dockerfile-language-server-nodejs",
        install_command: "npm install -g dockerfile-language-server-nodejs",
        install_url: "https://github.com/rcjsuen/dockerfile-language-server-nodejs",
    },
    ServerSpec {
        language: "HCL",
        language_id: "terraform",
        id: "terraform-ls",
        command: "terraform-ls",
        args: &["serve"],
        install: "github.com/hashicorp/terraform-ls releases",
        install_command: "",
        install_url: "https://github.com/hashicorp/terraform-ls/releases",
    },
    ServerSpec {
        language: "Markdown",
        language_id: "markdown",
        id: "marksman",
        command: "marksman",
        args: &["server"],
        install: "github.com/artempyanykh/marksman releases",
        install_command: "",
        install_url: "https://github.com/artempyanykh/marksman/releases",
    },
    ServerSpec {
        language: "Swift",
        language_id: "swift",
        id: "sourcekit-lsp",
        command: "sourcekit-lsp",
        args: &[],
        install: "ships with the Swift toolchain",
        install_command: "",
        install_url: "https://github.com/swiftlang/sourcekit-lsp",
    },
    ServerSpec {
        language: "Scala",
        language_id: "scala",
        id: "metals",
        command: "metals",
        args: &[],
        install: "coursier install metals",
        install_command: "coursier install metals",
        install_url: "https://scalameta.org/metals",
    },
    ServerSpec {
        language: "GraphQL",
        language_id: "graphql",
        id: "graphql-lsp",
        command: "graphql-lsp",
        args: &["server", "-m", "stream"],
        install: "npm install -g graphql-language-service-cli",
        install_command: "npm install -g graphql-language-service-cli",
        install_url: "https://github.com/graphql/graphiql/tree/main/packages/graphql-language-service-cli",
    },
    ServerSpec {
        language: "SQL",
        language_id: "sql",
        id: "sqls",
        command: "sqls",
        args: &[],
        install: "go install github.com/sqls-server/sqls@latest",
        install_command: "go install github.com/sqls-server/sqls@latest",
        install_url: "https://github.com/sqls-server/sqls",
    },
];

/// The `languageId` for an editor language name (`"rust"` for `"Rust"`;
/// the lower-cased name when the table has no entry).
pub fn language_id(language: &str) -> String {
    spec_for(language)
        .map(|s| s.language_id.to_string())
        .unwrap_or_else(|| language.to_ascii_lowercase().replace(' ', ""))
}

pub fn spec_for(language: &str) -> Option<&'static ServerSpec> {
    DEFAULTS.iter().find(|s| s.language == language)
}

/// A user's change to one language's server (Settings → Editor →
/// Language Servers): an empty command keeps the default command.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Override {
    pub language: String,
    pub command: String,
    pub args: Vec<String>,
    pub enabled: bool,
}

/// The server to start for a language after overrides, with its command
/// resolved on `PATH` (`None` when the language has no server, or the
/// user turned it off).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Resolved {
    pub language: String,
    pub language_id: String,
    pub id: String,
    pub command: String,
    pub args: Vec<String>,
    pub install: String,
    /// A command that installs the server, empty when there is none for
    /// every platform.
    pub install_command: String,
    /// The server's download or documentation page.
    pub install_url: String,
    /// Where the command was found; `None` when it is not installed.
    pub path: Option<PathBuf>,
}

pub fn resolve(language: &str, overrides: &[Override]) -> Option<Resolved> {
    let spec = spec_for(language);
    let ov = overrides.iter().find(|o| o.language == language);
    if ov.is_some_and(|o| !o.enabled) {
        return None;
    }
    let command = ov
        .map(|o| o.command.trim().to_string())
        .filter(|c| !c.is_empty())
        .or_else(|| spec.map(|s| s.command.to_string()))
        .filter(|c| !c.is_empty())?;
    let args = match ov {
        Some(o) if !o.command.trim().is_empty() => o.args.clone(),
        _ => spec
            .map(|s| s.args.iter().map(|a| a.to_string()).collect())
            .unwrap_or_default(),
    };
    let id = spec
        .map(|s| s.id.to_string())
        .unwrap_or_else(|| command.clone());
    let path = on_path(&command);
    Some(Resolved {
        language: language.to_string(),
        language_id: language_id(language),
        id,
        command,
        args,
        install: spec.map(|s| s.install.to_string()).unwrap_or_default(),
        install_command: spec
            .map(|s| s.install_command.to_string())
            .unwrap_or_default(),
        install_url: spec.map(|s| s.install_url.to_string()).unwrap_or_default(),
        path,
    })
}

/// Where `command` is on `PATH` (with `PATHEXT` on Windows, so an npm
/// `.cmd` shim counts). An absolute or relative path is checked as is.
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

/// What to start for the server found at `path`: the file itself, or
/// on Windows Python with the file for a `.py` launcher, which
/// CreateProcess cannot start (BUG-0175) - or Java itself for the Java
/// server's launcher (BUG-0176). `root` is the project the server is
/// for and `state` a folder it may write under.
pub fn launch(path: &Path, args: &[String], root: &Path, state: &Path) -> (PathBuf, Vec<String>) {
    let python = cfg!(windows)
        && path
            .extension()
            .is_some_and(|x| x.eq_ignore_ascii_case("py") || x.eq_ignore_ascii_case("pyw"));
    // Whatever the Java server's launcher is - `jdtls.py`, or the
    // `jdtls.bat` newer releases put beside it, which starts that script
    // on `JAVA_HOME`'s Java whatever the server needs (BUG-0179).
    if cfg!(windows)
        && let Some(direct) = jdtls_direct(path, args, root, state)
    {
        return direct;
    }
    if !python {
        return (path.to_path_buf(), args.to_vec());
    }
    let program = on_path("python")
        .or_else(|| on_path("py"))
        .unwrap_or_else(|| PathBuf::from("python"));
    let mut all = vec![path.to_string_lossy().to_string()];
    all.extend(args.iter().cloned());
    (program, all)
}

/// The Eclipse JDT language server started on its own jar, for a
/// `jdtls.py` with the server's `plugins` and `config_win` beside its
/// folder. The 1.9 tarball's launcher wraps its paths in single quotes
/// and runs the line through `cmd`, which hands them to Java as they
/// are, so that launcher never starts the server on Windows. Java is
/// [`jdtls_java`]'s. The install is read only: the
/// server's configuration and its workspace for `root` go under `state`.
fn jdtls_direct(
    path: &Path,
    args: &[String],
    root: &Path,
    state: &Path,
) -> Option<(PathBuf, Vec<String>)> {
    if !path
        .file_stem()
        .is_some_and(|s| s.eq_ignore_ascii_case("jdtls"))
    {
        return None;
    }
    let base = path.parent()?.parent()?;
    let shared = base.join("config_win");
    let jar = std::fs::read_dir(base.join("plugins"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .find(|p| {
            p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("org.eclipse.equinox.launcher_") && n.ends_with(".jar")
            })
        })?;
    if !shared.is_dir() {
        return None;
    }
    let java = jdtls_java(base);
    // FNV-1a of the project's path: two projects of one name do not
    // share a workspace, and the name stays the same across versions.
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for b in root.to_string_lossy().to_lowercase().bytes() {
        hash = (hash ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3);
    }
    let name = root
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_default();
    let state = state.join("jdtls");
    let mut all: Vec<String> = [
        "-Declipse.application=org.eclipse.jdt.ls.core.id1",
        "-Dosgi.bundles.defaultStartLevel=4",
        "-Declipse.product=org.eclipse.jdt.ls.core.product",
        "-Dosgi.checkConfiguration=true",
    ]
    .map(String::from)
    .to_vec();
    all.push(format!(
        "-Dosgi.sharedConfiguration.area={}",
        shared.display()
    ));
    all.extend(
        [
            "-Dosgi.sharedConfiguration.area.readOnly=true",
            "-Dosgi.configuration.cascaded=true",
            "-Xms1G",
            "--add-modules=ALL-SYSTEM",
            "--add-opens",
            "java.base/java.util=ALL-UNNAMED",
            "--add-opens",
            "java.base/java.lang=ALL-UNNAMED",
            "-jar",
        ]
        .map(String::from),
    );
    all.push(jar.to_string_lossy().to_string());
    all.push("-configuration".into());
    // A folder a version of the server: the framework caches what it
    // resolved there, and a newer server unpacked over the old one's
    // folder exits at start on the older one's cache (BUG-0179).
    let version = jar
        .file_stem()
        .map(|n| {
            n.to_string_lossy()
                .replace("org.eclipse.equinox.launcher_", "")
        })
        .unwrap_or_default();
    all.push(
        state
            .join(format!("config-{version}"))
            .to_string_lossy()
            .to_string(),
    );
    all.push("-data".into());
    all.push(
        state
            .join(format!("{name}-{hash:016x}"))
            .to_string_lossy()
            .to_string(),
    );
    all.extend(args.iter().cloned());
    Some((java, all))
}

/// The Java that runs the server installed in `base`: `JAVA_HOME`'s,
/// else the one on `PATH` - unless the server needs a newer Java than
/// that to start (JDT LS 1.64 needs 25), when it is the oldest JDK beside
/// those two that is new enough (BUG-0179). The project is still built
/// and read with `JAVA_HOME`'s JDK: this is only what the server runs on.
fn jdtls_java(base: &Path) -> PathBuf {
    let exe = |home: &Path| home.join("bin").join("java.exe");
    let home = std::env::var_os("JAVA_HOME")
        .map(PathBuf::from)
        .filter(|h| exe(h).is_file());
    let on_path = on_path("java");
    let usual = home
        .as_deref()
        .map(exe)
        .or_else(|| on_path.clone())
        .unwrap_or_else(|| PathBuf::from("java"));
    let Some(need) = jdtls_needs(base) else {
        return usual;
    };
    // `JAVA_HOME`, then the JDK of the `java` on PATH, then the JDKs in
    // the folders those two are in (`C:\Java\jdk-17`, `jdk-21`, ...).
    let mut homes: Vec<PathBuf> = home.into_iter().collect();
    homes.extend(
        on_path
            .as_deref()
            .and_then(|j| Some(j.parent()?.parent()?.to_path_buf())),
    );
    let mut beside: Vec<(u32, PathBuf)> = homes
        .iter()
        .filter_map(|h| std::fs::read_dir(h.parent()?).ok())
        .flat_map(|dir| dir.flatten().map(|e| e.path()))
        .filter(|h| exe(h).is_file())
        .filter_map(|h| Some((jdk_version(&h)?, h)))
        .collect();
    beside.sort();
    let known: Vec<(u32, PathBuf)> = homes
        .into_iter()
        .filter_map(|h| Some((jdk_version(&h)?, h)))
        .chain(beside)
        .collect();
    match pick_jdk(need, &known) {
        Some(h) => exe(h),
        None => {
            tracing::warn!("the Java language server needs Java {need}; no such JDK was found");
            usual
        }
    }
}

/// The first of `known` (version, home) that is Java `need` or newer:
/// they are given in the order of preference.
fn pick_jdk(need: u32, known: &[(u32, PathBuf)]) -> Option<&Path> {
    known
        .iter()
        .find(|(v, _)| *v >= need)
        .map(|(_, h)| h.as_path())
}

/// The Java release of the JDK in `home`, from its `release` file.
fn jdk_version(home: &Path) -> Option<u32> {
    release_version(&std::fs::read_to_string(home.join("release")).ok()?)
}

/// `25` from a `release` file's `JAVA_VERSION="25.0.1"`, `8` from
/// `"1.8.0_392"`.
fn release_version(release: &str) -> Option<u32> {
    let v = release
        .lines()
        .find_map(|l| l.strip_prefix("JAVA_VERSION="))?
        .trim()
        .trim_matches('"');
    let mut parts = v.split(['.', '_', '-', '+']).map(|p| p.parse::<u32>().ok());
    match parts.next()?? {
        1 => parts.next()?,
        major => Some(major),
    }
}

/// The Java the server installed in `base` needs to start: the newest
/// its three core bundles ask for. A handful of jars, not the whole
/// `plugins` folder, which takes a second to read.
fn jdtls_needs(base: &Path) -> Option<u32> {
    const CORE: [&str; 3] = [
        "org.eclipse.jdt.core_",
        "org.eclipse.core.resources_",
        "org.eclipse.jdt.ls.core_",
    ];
    std::fs::read_dir(base.join("plugins"))
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.ends_with(".jar") && CORE.iter().any(|c| n.starts_with(c))
            })
        })
        .filter_map(|jar| {
            use std::io::Read as _;
            let mut zip = zip::ZipArchive::new(std::fs::File::open(jar).ok()?).ok()?;
            let mut text = String::new();
            zip.by_name("META-INF/MANIFEST.MF")
                .ok()?
                .read_to_string(&mut text)
                .ok()?;
            manifest_java(&text)
        })
        .max()
}

/// The newest Java a bundle's manifest asks for: `JavaSE-25` in
/// `Bundle-RequiredExecutionEnvironment`, or `(version=25)` beside
/// `osgi.ee=JavaSE` in `Require-Capability`. A long header is folded onto
/// lines that start with a space.
fn manifest_java(manifest: &str) -> Option<u32> {
    let text = manifest.replace("\r\n ", "").replace("\n ", "");
    let number = |rest: &str| {
        let digits: String = rest
            .chars()
            .take_while(|c| c.is_ascii_digit() || *c == '.')
            .collect();
        let mut parts = digits.split('.').map(|p| p.parse::<u32>().ok());
        match parts.next()?? {
            1 => parts.next()?,
            major => Some(major),
        }
    };
    let after = |mark: &'static str| {
        text.match_indices(mark)
            .filter_map(|(i, _)| number(&text[i + mark.len()..]))
            .collect::<Vec<_>>()
    };
    after("JavaSE-")
        .into_iter()
        .chain(after("(osgi.ee=JavaSE)(version="))
        .max()
}

/// Microsoft's Java debug plugin for the Java server whose launcher is
/// `server` (`<install>/bin/jdtls`): the newest
/// `com.microsoft.java.debug.plugin-*.jar` in `<install>/bundles`. The
/// server loads it as a bundle and can then start debug sessions.
pub fn java_debug_plugin(server: &Path) -> Option<PathBuf> {
    let bundles = server.parent()?.parent()?.join("bundles");
    let mut jars: Vec<PathBuf> = std::fs::read_dir(bundles)
        .ok()?
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("com.microsoft.java.debug.plugin-") && n.ends_with(".jar")
            })
        })
        .collect();
    jars.sort();
    jars.pop()
}

fn candidates(p: &Path) -> Vec<PathBuf> {
    // Windows resolves an extensionless command through PATHEXT, and a file
    // with no extension is not executable there: jdtls ships bin/jdtls (a
    // Python script) beside bin/jdtls.bat, and picking the former gets
    // "%1 is not a valid Win32 application" from CreateProcess. So the
    // shims come first, and the bare name is not a candidate at all.
    if cfg!(windows) && p.extension().is_none() {
        // `PATHEXT` also names what Windows opens rather than runs
        // (`.JS`, `.VBS`, `.MSC`): only a program, a shim or a Python
        // launcher is a server, and the launcher last (BUG-0175).
        let exts = std::env::var("PATHEXT").unwrap_or_else(|_| ".EXE;.CMD;.BAT;.COM".into());
        let mut exts: Vec<String> = exts
            .split(';')
            .map(str::to_ascii_lowercase)
            .filter(|e| matches!(e.as_str(), ".exe" | ".com" | ".cmd" | ".bat"))
            .collect();
        exts.push(".py".into());
        return exts
            .iter()
            .map(|ext| {
                let mut s = p.as_os_str().to_os_string();
                s.push(ext);
                PathBuf::from(s)
            })
            .collect();
    }
    vec![p.to_path_buf()]
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0179: a server that needs a newer Java than `JAVA_HOME`'s is
    /// run on the first known JDK that is new enough; what a bundle and
    /// a JDK say about their Java is read as they write it.
    #[test]
    fn the_java_server_runs_on_a_jdk_it_can_start_on() {
        let known = [
            (21, PathBuf::from("jdk-21")),
            (17, PathBuf::from("jdk-17")),
            (25, PathBuf::from("jdk-25")),
        ];
        assert_eq!(pick_jdk(11, &known), Some(Path::new("jdk-21")));
        assert_eq!(pick_jdk(21, &known), Some(Path::new("jdk-21")));
        assert_eq!(pick_jdk(25, &known), Some(Path::new("jdk-25")));
        assert_eq!(pick_jdk(26, &known), None);

        assert_eq!(
            release_version("IMPLEMENTOR=\"x\"\nJAVA_VERSION=\"25.0.1\"\n"),
            Some(25)
        );
        assert_eq!(release_version("JAVA_VERSION=\"1.8.0_392\"\r\n"), Some(8));
        assert_eq!(release_version("JAVA_VERSION=\"21\""), Some(21));
        assert_eq!(release_version("OS_NAME=\"Windows\""), None);

        let old =
            "Bundle-RequiredExecutionEnvironment: JavaSE-11\r\nBundle-Localization: plugin\r\n";
        assert_eq!(manifest_java(old), Some(11));
        // Folded in the middle of the number's filter, as jars have it.
        let new =
            "Require-Capability: osgi.ee;filter:=\"(&(osgi.ee=Java\r\n SE)(version=25))\"\r\n";
        assert_eq!(manifest_java(new), Some(25));
        let osgi = "Bundle-RequiredExecutionEnvironment: JavaSE-1.8\nRequire-Capability: osgi.ee;filter:=\"(&(osgi.ee=JavaSE)(version=9))\"\n";
        assert_eq!(manifest_java(osgi), Some(9));
        assert_eq!(manifest_java("Bundle-Name: x\n"), None);
    }

    /// FEAT-0193: the debug plugin is the newest jar in `bundles` beside
    /// the server's `bin`; without the folder there is none.
    #[test]
    fn the_java_debug_plugin_is_found_beside_the_server() {
        let tmp = std::env::temp_dir().join(format!("hs-jdt-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&tmp);
        let server = tmp.join("bin").join("jdtls");
        assert_eq!(java_debug_plugin(&server), None);
        std::fs::create_dir_all(tmp.join("bundles")).unwrap();
        for name in [
            "com.microsoft.java.debug.plugin-0.35.0.jar",
            "com.microsoft.java.debug.plugin-0.53.1.jar",
            "other.jar",
        ] {
            std::fs::write(tmp.join("bundles").join(name), b"").unwrap();
        }
        assert_eq!(
            java_debug_plugin(&server),
            Some(
                tmp.join("bundles")
                    .join("com.microsoft.java.debug.plugin-0.53.1.jar")
            )
        );
        let _ = std::fs::remove_dir_all(&tmp);
    }

    #[test]
    fn defaults_and_overrides_resolve() {
        let r = resolve("Rust", &[]).unwrap();
        assert_eq!(
            (r.id.as_str(), r.command.as_str()),
            ("rust-analyzer", "rust-analyzer")
        );
        assert_eq!(r.language_id, "rust");
        let off = [Override {
            language: "Rust".into(),
            enabled: false,
            ..Default::default()
        }];
        assert!(resolve("Rust", &off).is_none());
        let custom = [Override {
            language: "Python".into(),
            command: "pylsp".into(),
            args: vec![],
            enabled: true,
        }];
        let p = resolve("Python", &custom).unwrap();
        assert_eq!(p.command, "pylsp");
        assert!(p.args.is_empty());
        assert!(resolve("Plain Text", &[]).is_none());
        assert!(resolve("PowerShell", &[]).is_none(), "no default command");
        let ps = [Override {
            language: "PowerShell".into(),
            command: "pwsh".into(),
            args: vec!["-File".into(), "Start-EditorServices.ps1".into()],
            enabled: true,
        }];
        assert_eq!(resolve("PowerShell", &ps).unwrap().args.len(), 2);
        assert_eq!(language_id("Plain Text"), "plaintext");
    }

    #[test]
    fn every_server_says_how_to_install_itself() {
        for spec in DEFAULTS {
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
        let r = resolve("Rust", &[]).unwrap();
        assert_eq!(r.install_command, "rustup component add rust-analyzer");
        assert!(r.install_url.starts_with("https://"));
    }

    #[test]
    fn path_lookup_finds_a_known_program() {
        let name = if cfg!(windows) { "cmd" } else { "sh" };
        assert!(on_path(name).is_some());
        assert!(on_path("definitely-not-a-program-xyz").is_none());
        assert!(on_path("").is_none());
    }

    /// jdtls unpacks as bin/jdtls (a Python script) next to bin/jdtls.bat.
    /// On Windows only the shim can be started, so only the shim may be
    /// found; elsewhere the extensionless file is the program.
    #[test]
    fn a_shim_beats_an_extensionless_script_on_windows() {
        let dir = std::env::temp_dir().join("hs-lsp-candidates-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let bare = dir.join("jdtls");
        std::fs::write(
            &bare,
            "#!/usr/bin/env python
",
        )
        .unwrap();
        let found = |p: &Path| {
            candidates(p)
                .into_iter()
                .find(|c| c.is_file())
                .map(|c| c.file_name().unwrap().to_string_lossy().to_string())
        };
        if cfg!(windows) {
            assert_eq!(found(&bare), None, "a Python script cannot be started here");
            std::fs::write(
                dir.join("jdtls.bat"),
                "@echo off
",
            )
            .unwrap();
            assert_eq!(found(&bare).as_deref(), Some("jdtls.bat"));
        } else {
            assert_eq!(found(&bare).as_deref(), Some("jdtls"));
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A jdtls unpacked without its `.bat` has only `bin/jdtls` and
    /// `bin/jdtls.py`. `.PY` is in a usual `PATHEXT`, so the script was
    /// found and handed to CreateProcess, which cannot start it: the Java
    /// server never came up (BUG-0175). It is started through Python, and
    /// a file Windows opens rather than runs is never the server.
    #[test]
    fn a_python_launcher_is_started_through_python() {
        if !cfg!(windows) {
            return;
        }
        let dir = std::env::temp_dir().join("hs-lsp-python-launcher-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("jdtls"), "#!/usr/bin/env python3\n").unwrap();
        std::fs::write(dir.join("jdtls.js"), "").unwrap();
        std::fs::write(dir.join("jdtls.py"), "").unwrap();
        let found = candidates(&dir.join("jdtls"))
            .into_iter()
            .find(|c| c.is_file())
            .expect("the Python launcher");
        assert_eq!(found.file_name().unwrap(), "jdtls.py");
        let (program, args) = launch(&found, &["-data".to_string()], &dir, &dir);
        let stem = program
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_lowercase();
        assert!(stem == "python" || stem == "py", "{program:?}");
        assert_eq!(args, [found.to_string_lossy().to_string(), "-data".into()]);
        // A program is started as it is.
        let exe = dir.join("server.exe");
        assert_eq!(
            launch(&exe, &[], &dir, &dir),
            (exe.clone(), Vec::<String>::new())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
    /// The Eclipse JDT LS 1.9 tarball's `bin/jdtls.py` quotes its paths
    /// with single quotes, which `cmd` hands to Java as they are: "Unable
    /// to access jarfile", and the Java server never came up on Windows
    /// (BUG-0176). With the server's jar beside it, Java is started on
    /// the jar, and what the server writes goes under `state`.
    #[test]
    fn a_jdtls_launcher_with_its_jar_is_started_with_java() {
        if !cfg!(windows) {
            return;
        }
        let dir = std::env::temp_dir().join("hs-lsp-jdtls-direct-test");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("bin")).unwrap();
        std::fs::create_dir_all(dir.join("plugins")).unwrap();
        std::fs::create_dir_all(dir.join("config_win")).unwrap();
        let script = dir.join("bin").join("jdtls.py");
        std::fs::write(&script, "").unwrap();
        let jar = dir
            .join("plugins")
            .join("org.eclipse.equinox.launcher_1.6.400.jar");
        std::fs::write(&jar, "").unwrap();
        let state = dir.join("state");
        let root = dir.join("work").join("shop");
        let (program, args) = launch(&script, &["--x".to_string()], &root, &state);
        let stem = program
            .file_stem()
            .unwrap()
            .to_string_lossy()
            .to_lowercase();
        assert_eq!(stem, "java", "{program:?}");
        let at = |flag: &str| {
            let i = args.iter().position(|a| a == flag).expect(flag);
            PathBuf::from(&args[i + 1])
        };
        assert_eq!(at("-jar"), jar);
        // BUG-0179: the `.bat` beside the script is started the same way.
        let bat = dir.join("bin").join("jdtls.bat");
        std::fs::write(&bat, "").unwrap();
        let (by_bat, _) = launch(&bat, &[], &root, &state);
        assert_eq!(by_bat, program);
        // BUG-0179: a configuration folder a version of the server.
        assert_eq!(
            at("-configuration"),
            state.join("jdtls").join("config-1.6.400")
        );
        let data = at("-data");
        assert!(data.starts_with(&state), "{data:?}");
        assert!(
            data.file_name()
                .unwrap()
                .to_string_lossy()
                .starts_with("shop-")
        );
        // Another project of the same name has a workspace of its own.
        let (_, other) = launch(&script, &[], &dir.join("else").join("shop"), &state);
        let i = other.iter().position(|a| a == "-data").unwrap();
        assert_ne!(PathBuf::from(&other[i + 1]), data);
        assert!(
            args.contains(&format!(
                "-Dosgi.sharedConfiguration.area={}",
                dir.join("config_win").display()
            )),
            "{args:?}"
        );
        assert_eq!(args.last().unwrap(), "--x");
        // No quote reaches Java.
        assert!(args.iter().all(|a| !a.contains('\'')));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
