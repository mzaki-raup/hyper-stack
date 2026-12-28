//! A formatter command per language (editor.md §5): the text goes in on
//! its standard input and comes back laid out on its standard output.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use hs_core::settings::LanguageServer;

/// A formatter Settings knows how to start.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FormatterSpec {
    /// `hs_editor::languages::Language::name`.
    pub language: &'static str,
    pub command: &'static str,
    /// `{file}` stands for the file's path.
    pub args: &'static [&'static str],
    /// Installs it on every platform; empty when there is only a page.
    pub install_command: &'static str,
    pub install_url: &'static str,
}

const fn prettier(language: &'static str) -> FormatterSpec {
    FormatterSpec {
        language,
        command: "prettier",
        args: &["--stdin-filepath", "{file}"],
        install_command: "npm install -g prettier",
        install_url: "https://prettier.io",
    }
}

const fn clang_format(language: &'static str) -> FormatterSpec {
    FormatterSpec {
        language,
        command: "clang-format",
        args: &["--assume-filename={file}"],
        install_command: "pip install clang-format",
        install_url: "https://clang.llvm.org/docs/ClangFormat.html",
    }
}

pub const DEFAULTS: &[FormatterSpec] = &[
    FormatterSpec {
        language: "Rust",
        command: "rustfmt",
        // By itself it takes the text for the 2015 edition.
        args: &["--edition", "2024", "--emit", "stdout"],
        install_command: "rustup component add rustfmt",
        install_url: "https://github.com/rust-lang/rustfmt",
    },
    prettier("TypeScript"),
    prettier("JavaScript"),
    FormatterSpec {
        language: "Python",
        command: "black",
        args: &["--quiet", "-"],
        install_command: "pip install black",
        install_url: "https://black.readthedocs.io",
    },
    FormatterSpec {
        language: "Go",
        command: "gofmt",
        args: &[],
        install_command: "",
        install_url: "https://go.dev/dl",
    },
    FormatterSpec {
        language: "Java",
        command: "google-java-format",
        args: &["-"],
        install_command: "",
        install_url: "https://github.com/google/google-java-format",
    },
    clang_format("C"),
    clang_format("C++"),
    FormatterSpec {
        language: "SQL",
        command: "sqlfluff",
        args: &["format", "--dialect", "ansi", "-"],
        install_command: "pip install sqlfluff",
        install_url: "https://sqlfluff.com",
    },
    prettier("JSON"),
    prettier("YAML"),
    FormatterSpec {
        language: "TOML",
        command: "taplo",
        args: &["format", "-"],
        install_command: "npm install -g @taplo/cli",
        install_url: "https://taplo.tamasfe.dev",
    },
    prettier("Markdown"),
    prettier("HTML"),
    prettier("CSS"),
    prettier("GraphQL"),
    FormatterSpec {
        language: "Shell",
        command: "shfmt",
        args: &["-"],
        install_command: "",
        install_url: "https://github.com/mvdan/sh",
    },
    FormatterSpec {
        language: "Lua",
        command: "stylua",
        args: &["-"],
        install_command: "cargo install stylua",
        install_url: "https://github.com/JohnnyMorganz/StyLua",
    },
    FormatterSpec {
        language: "HCL",
        command: "terraform",
        args: &["fmt", "-"],
        install_command: "",
        install_url: "https://developer.hashicorp.com/terraform/install",
    },
];

/// How long a formatter may take, and a language server asked to format.
pub(crate) const LIMIT: Duration = Duration::from_secs(10);

/// What to start: the command as it was written, and its arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Command {
    pub name: String,
    pub args: Vec<String>,
}

/// The formatter that is switched on for `language`.
pub(crate) fn resolve(language: &str, rows: &[LanguageServer], file: &Path) -> Option<Command> {
    let row = rows.iter().find(|r| r.language == language && r.enabled)?;
    let spec = DEFAULTS.iter().find(|s| s.language == language);
    let own = row.command.trim();
    let name = if own.is_empty() { spec?.command } else { own };
    let args: Vec<&str> = match row.args.split_whitespace().collect::<Vec<_>>() {
        typed if !typed.is_empty() => typed,
        // Another command does not take the built-in one's arguments.
        _ if own.is_empty() => spec?.args.to_vec(),
        none => none,
    };
    let file = file.to_string_lossy();
    Some(Command {
        name: name.to_string(),
        // Put in after the split, so a path with a space stays one.
        args: args.iter().map(|a| a.replace("{file}", &file)).collect(),
    })
}

/// Who formats a document, the first that can (editor.md §5).
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Way {
    Command(Command),
    Server,
    Json,
    Nothing,
}

pub(crate) fn way(command: Option<Command>, server: impl FnOnce() -> bool, json: bool) -> Way {
    match command {
        Some(c) => Way::Command(c),
        None if server() => Way::Server,
        None if json => Way::Json,
        None => Way::Nothing,
    }
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Failure {
    NotFound,
    /// It could not be started, or its text could not be read.
    Broken(String),
    /// It ended with an error: what it wrote about it.
    Refused(String),
    TooLong,
    Cancelled,
}

/// Give `text` to the command and take back what it makes of it. Blocks:
/// not for the UI thread.
pub(crate) fn run(
    command: &Command,
    dir: &Path,
    text: String,
    limit: Duration,
    cancelled: impl Fn() -> bool,
) -> Result<String, Failure> {
    let program = hs_lsp::registry::on_path(&command.name).ok_or(Failure::NotFound)?;
    let broken = |e: std::io::Error| Failure::Broken(e.to_string());
    let mut child = hs_core::paths::background_command(program)
        .args(&command.args)
        .current_dir(dir)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(broken)?;
    let was_blank = text.trim().is_empty();
    // All three at once: a full pipe on one side would stop the others.
    let mut stdin = child.stdin.take().expect("piped");
    std::thread::spawn(move || {
        // One that refuses its arguments never reads it.
        let _ = stdin.write_all(text.as_bytes());
    });
    let out = read_all(child.stdout.take().expect("piped"));
    let err = read_all(child.stderr.take().expect("piped"));
    let until = Instant::now() + limit;
    let status = loop {
        if let Some(status) = child.try_wait().map_err(broken)? {
            break status;
        }
        let stop = if cancelled() {
            Failure::Cancelled
        } else if Instant::now() >= until {
            Failure::TooLong
        } else {
            std::thread::sleep(Duration::from_millis(10));
            continue;
        };
        hs_core::paths::kill_tree(child);
        return Err(stop);
    };
    let read = |from: std::sync::mpsc::Receiver<Vec<u8>>| {
        // What it left running may hold the pipe open.
        from.recv_timeout(Duration::from_secs(2))
            .unwrap_or_default()
    };
    let (out, err) = (read(out), read(err));
    if !status.success() {
        let said = String::from_utf8_lossy(&err).trim().to_string();
        return Err(Failure::Refused(if said.is_empty() {
            status.to_string()
        } else {
            said
        }));
    }
    let out = String::from_utf8(out).map_err(|e| Failure::Broken(e.to_string()))?;
    // The buffer keeps its own line endings.
    let out = out.replace("\r\n", "\n");
    if out.trim().is_empty() && !was_blank {
        // Not a formatter that takes the text this way.
        return Err(Failure::Refused(
            String::from_utf8_lossy(&err).trim().to_string(),
        ));
    }
    Ok(out)
}

fn read_all(mut from: impl Read + Send + 'static) -> std::sync::mpsc::Receiver<Vec<u8>> {
    let (send, got) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut all = Vec::new();
        let _ = from.read_to_end(&mut all);
        let _ = send.send(all);
    });
    got
}

/// `(start, end, replacement)` in characters.
pub(crate) type Edit = (usize, usize, String);

/// The lines that differ, the last first, so that the cursor and the folds
/// stay with the rest.
pub(crate) fn changes(old: &str, new: &str) -> Vec<Edit> {
    let diff = similar::TextDiff::configure()
        .timeout(Duration::from_secs(1))
        .diff_lines(old, new);
    // Where each line of the old text begins.
    let mut starts = vec![0];
    for line in diff.old_slices() {
        starts.push(starts[starts.len() - 1] + line.chars().count());
    }
    let mut edits: Vec<Edit> = diff
        .ops()
        .iter()
        .filter(|op| op.tag() != similar::DiffTag::Equal)
        .map(|op| {
            let (was, is) = (op.old_range(), op.new_range());
            let text = diff.new_slices()[is].concat();
            (starts[was.start], starts[was.end], text)
        })
        .collect();
    edits.reverse();
    edits
}

/// The first `line:column` a formatter names, from 0.
pub(crate) fn place(said: &str) -> Option<(u32, u32)> {
    said.split(|c: char| !(c.is_ascii_digit() || c == ':'))
        .find_map(|part| {
            let mut numbers = part.split(':').filter(|n| !n.is_empty());
            let line: u32 = numbers.next()?.parse().ok()?;
            let col: u32 = numbers.next()?.parse().ok()?;
            Some((line.checked_sub(1)?, col.saturating_sub(1)))
        })
}

/// The path a document without one is given, for `{file}`.
pub(crate) fn untitled(root: Option<&Path>, token: &str) -> PathBuf {
    root.unwrap_or(Path::new("."))
        .join(format!("untitled.{token}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(name: &str, args: &[&str]) -> Command {
        Command {
            name: name.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
        }
    }

    fn row(language: &str, command: &str, args: &str) -> LanguageServer {
        LanguageServer {
            language: language.into(),
            command: command.into(),
            args: args.into(),
            enabled: true,
        }
    }

    #[test]
    fn a_language_is_formatted_by_the_command_that_is_switched_on() {
        let file = Path::new("my files/a.ts");
        assert_eq!(resolve("TypeScript", &[], file), None, "off by default");
        let on = [row("TypeScript", "", "")];
        assert_eq!(resolve("Rust", &on, file), None);
        assert_eq!(
            resolve("TypeScript", &on, file),
            Some(command("prettier", &["--stdin-filepath", "my files/a.ts"]))
        );
        let own_args = [row("TypeScript", "", "--tab-width 8")];
        assert_eq!(
            resolve("TypeScript", &own_args, file),
            Some(command("prettier", &["--tab-width", "8"]))
        );
        let own = [row("TypeScript", " dprint ", "")];
        assert_eq!(
            resolve("TypeScript", &own, file),
            Some(command("dprint", &[]))
        );
        let off = [LanguageServer {
            enabled: false,
            ..on[0].clone()
        }];
        assert_eq!(resolve("TypeScript", &off, file), None);
    }

    #[test]
    fn the_command_comes_before_the_server_and_the_server_before_json() {
        let c = command("prettier", &[]);
        let asked = || panic!("the server is not asked");
        assert_eq!(way(Some(c.clone()), asked, true), Way::Command(c));
        assert_eq!(way(None, || true, true), Way::Server);
        assert_eq!(way(None, || false, true), Way::Json);
        assert_eq!(way(None, || false, false), Way::Nothing);
    }

    /// `sort` is on every system, reads its input and writes it changed.
    #[test]
    fn the_text_goes_in_and_comes_back() {
        let dir = tempfile::tempdir().unwrap();
        // More than a pipe holds. Windows' own `sort` takes a text without
        // `\r\n` for one line, and refuses it.
        let text = "b\r\na\r\n".repeat(100_000);
        let out = run(&command("sort", &[]), dir.path(), text, LIMIT, || false);
        let sorted = format!("{}{}", "a\n".repeat(100_000), "b\n".repeat(100_000));
        assert!(out == Ok(sorted));
    }

    #[test]
    fn a_failure_says_what_the_formatter_said() {
        let dir = tempfile::tempdir().unwrap();
        let go = |c: Command| run(&c, dir.path(), "x\n".into(), LIMIT, || false);
        assert_eq!(go(command("hs-no-such-tool", &[])), Err(Failure::NotFound));
        match go(command("sort", &["no-such-file"])) {
            Err(Failure::Refused(said)) => assert!(!said.is_empty()),
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn one_that_takes_too_long_or_is_cancelled_is_ended() {
        let dir = tempfile::tempdir().unwrap();
        let slow = if cfg!(windows) {
            command("ping", &["-n", "30", "127.0.0.1"])
        } else {
            command("sleep", &["30"])
        };
        let began = Instant::now();
        let limit = Duration::from_millis(200);
        let out = run(&slow, dir.path(), String::new(), limit, || false);
        assert_eq!(out, Err(Failure::TooLong));
        let out = run(&slow, dir.path(), String::new(), LIMIT, || true);
        assert_eq!(out, Err(Failure::Cancelled));
        assert!(began.elapsed() < Duration::from_secs(8));
    }

    #[test]
    fn only_the_lines_that_differ_are_changed_and_as_one_step() {
        let old = "fn é(){}\nkeep\nlast";
        let new = "fn é() {}\nkeep\nlast\n";
        let edits = changes(old, new);
        assert_eq!(
            edits,
            [(14, 18, "last\n".into()), (0, 9, "fn é() {}\n".into())]
        );
        let mut buf = hs_editor::Buffer::from_text(old);
        let mut cursors = hs_editor::Cursors::single(11);
        let id = egui::Id::new("t");
        let language = hs_editor::languages::detect("a.rs");
        let mut view = hs_editor::EditorView::new(id, language, true, 13.0);
        view.apply_edits(&mut buf, &mut cursors, &edits, None);
        assert_eq!(buf.text(), new);
        assert_eq!(cursors.primary().head, 12, "still in the line kept");
        buf.undo();
        assert_eq!(buf.text(), old);
        assert!(changes(old, old).is_empty());
    }

    #[test]
    fn a_failure_is_put_where_the_formatter_says() {
        let rustfmt = "error: expected `;`\n --> <stdin>:12:5\n  |\n12 | let a";
        assert_eq!(place(rustfmt), Some((11, 4)));
        assert_eq!(place("[error] a.ts: SyntaxError (3:15)"), Some((2, 14)));
        assert_eq!(place("Cannot parse: 1:4: x ="), Some((0, 3)));
        assert_eq!(place("failed with 2 errors"), None);
    }

    #[test]
    fn every_formatter_is_for_a_language_there_is() {
        for spec in DEFAULTS {
            let known = hs_editor::languages::MENU
                .iter()
                .any(|(name, _)| *name == spec.language);
            assert!(known, "{}", spec.language);
        }
    }
}
