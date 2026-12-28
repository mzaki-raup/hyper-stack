//! The editor's own terminal: a panel at the foot of the editor pane with
//! one or more shells, started in the open project's folder.
//!
//! The shell is PowerShell 7 where it exists, and Settings → Editor →
//! Terminal picks another. Owner's requirement, 2026-10-17.
//!
//! It is a second home for `hs-term` rather than a second implementation:
//! the session, the grid and the key handling are the terminal tool's, and
//! only the panel, its tabs and the project's folder belong here.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use hs_core::Services;
use hs_term::links::LinkTarget;
use hs_term::session::Session;
use hs_term::shells::ShellProfile;
use hs_term::widget::{TermTheme, TerminalView};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

/// Which shell a new editor terminal uses.
///
/// `configured` is Settings → Editor → Terminal, `fallback` the Terminal
/// tool's own default. With neither set this is **PowerShell 7**, which is
/// what the owner asked for; on a machine without it the first detected
/// shell is used, so the panel always opens on something.
pub fn pick_profile<'a>(
    profiles: &'a [ShellProfile],
    configured: &str,
    fallback: &str,
) -> Option<&'a ShellProfile> {
    let by_id = |id: &str| {
        if id.is_empty() {
            None
        } else {
            profiles.iter().find(|p| p.id == id)
        }
    };
    by_id(configured)
        .or_else(|| by_id("pwsh"))
        .or_else(|| by_id(fallback))
        .or_else(|| profiles.first())
}

/// `command` as PowerShell has to be given it to mean what it means to
/// `cmd` and `sh`, which is how every command here is written (BUG-0195):
///
/// - a script of the folder itself (`mvnw.cmd`) is not looked for there
///   without `.\`;
/// - a quoted program is a string until `&` calls it;
/// - `-Dexec.mainClass=x` is split at the dot and `-Pa,b` does not parse,
///   unless they are quoted.
///
/// A word the user quoted, or that uses PowerShell's own syntax, is left
/// as it is.
fn for_powershell(command: &str, cwd: &Path) -> String {
    let mut out = String::with_capacity(command.len() + 8);
    // The next word is a program, not an argument.
    let mut program = true;
    let mut rest = command;
    while !rest.is_empty() {
        let blank = rest.len() - rest.trim_start().len();
        out.push_str(&rest[..blank]);
        rest = &rest[blank..];
        // To the next blank that is not inside quotes.
        let mut quote = None;
        let end = rest
            .find(|c: char| {
                match quote {
                    Some(q) if c == q => quote = None,
                    None if c == '"' || c == '\'' => quote = Some(c),
                    _ => {}
                }
                quote.is_none() && c.is_whitespace()
            })
            .unwrap_or(rest.len());
        let word = &rest[..end];
        rest = &rest[end..];
        if matches!(word, "&&" | "||" | "|" | ";") {
            program = true;
            out.push_str(word);
            continue;
        }
        if program && word.starts_with('"') {
            out.push_str("& ");
        } else if program && is_script_of(cwd, word) {
            out.push_str(".\\");
        }
        let split = word.starts_with('-') && word.contains(['.', ',']);
        if split && !word.contains(['"', '\'', '$', '`', '(', '{', ';', '|']) {
            out.push_str(&format!("\"{word}\""));
        } else {
            out.push_str(word);
        }
        program = false;
    }
    out
}

/// Whether `word` names a script or a program that is in `cwd` itself,
/// with its extension or, for a script, without.
fn is_script_of(cwd: &Path, word: &str) -> bool {
    if word.is_empty() || word.contains(['/', '\\', '"', '\'']) {
        return false;
    }
    let lower = word.to_ascii_lowercase();
    let named = [".cmd", ".bat", ".exe", ".ps1"]
        .iter()
        .any(|x| lower.ends_with(x));
    if named {
        cwd.join(word).is_file()
    } else {
        ["cmd", "bat"]
            .iter()
            .any(|x| cwd.join(format!("{word}.{x}")).is_file())
    }
}

/// One shell in the panel.
struct Shell {
    session: Session,
    view: TerminalView,
    title: String,
    /// Typed as soon as the shell is up (a build or run command).
    pending: Option<String>,
    /// This shell is running a web application: its output is read until
    /// it names an address, which is then opened in the Browser once.
    /// Owner's requirement, 2026-10-17.
    watch_web: bool,
    /// Started by Run or Build, with a command of its own: the shell
    /// the toolbar's Stop interrupts.
    ran: bool,
}

/// A shell that was asked for and is not up yet.
///
/// Opening a pseudo-terminal and creating the process takes half a second
/// to more than one, and finding the installed shells can take longer
/// (WSL is asked); both ran on the UI thread when the panel was opened or
/// Run was pressed (BUG-0096). An ask waits here instead: first for the
/// shells to be known, then for its session from the blocking pool.
struct Ask {
    cwd: PathBuf,
    env: Vec<(String, String)>,
    /// Typed once the shell answers.
    pending: Option<String>,
    /// The tab's name when it is not the shell's own (a build, a run).
    title: Option<String>,
    watch_web: bool,
    /// The shell being started and its session, once the shells are known.
    starting: Option<(
        ShellProfile,
        hs_core::runtime::Offload<Result<Session, String>>,
    )>,
}

/// What a frame of the panel produced for the editor to act on.
#[derive(Default)]
pub struct PanelOut {
    /// A Ctrl+clicked link.
    pub link: Option<LinkTarget>,
    /// The address a web application just reported, to open once.
    pub url: Option<String>,
}

#[derive(Default)]
pub struct TerminalPanel {
    pub open: bool,
    shells: Vec<Shell>,
    active: usize,
    /// Why no shell could be started; cleared when one is asked for again.
    error: Option<String>,
    /// Where the shells of this panel were started, so a project change
    /// does not silently move a running shell.
    cwd: Option<PathBuf>,
    /// Shells asked for and not up yet, oldest first.
    asks: Vec<Ask>,
}

impl TerminalPanel {
    /// Show the panel, starting the first shell if there is none yet.
    pub fn show(&mut self, s: &Services, root: Option<&Path>) {
        self.open = true;
        if self.shells.is_empty() && self.asks.is_empty() {
            self.spawn(s, root, None);
        }
    }

    /// Open the panel and run `command` in a shell of its own. With
    /// `web`, the first address the program prints is handed back from
    /// [`TerminalPanel::panel_ui`] for the Browser to open.
    pub fn run(&mut self, s: &Services, root: Option<&Path>, command: &str, web: bool) {
        self.run_with_env(s, root, command, web, &[]);
    }

    /// `run`, with variables set in the shell's environment first - so
    /// they reach the program whatever the shell is, without a
    /// `$env:` / `set` / `export` prefix that only one of them reads.
    pub fn run_with_env(
        &mut self,
        s: &Services,
        root: Option<&Path>,
        command: &str,
        web: bool,
        env: &[(String, String)],
    ) {
        self.open = true;
        // The command names the tab, so a build and a run are told apart
        // at a glance.
        let title = command
            .split_whitespace()
            .next()
            .unwrap_or("run")
            .to_string();
        self.ask(s, root, Some(command.to_string()), env, Some(title), web);
    }

    /// The shell the last Run or Build started, while it is alive.
    fn last_run(&self) -> Option<&Shell> {
        self.shells
            .iter()
            .rev()
            .find(|t| t.ran && t.session.exited().is_none())
    }

    /// Whether Stop has a shell to interrupt.
    pub fn can_stop(&self) -> bool {
        self.last_run().is_some()
    }

    /// Interrupt what the last Run or Build started: Ctrl+C in its shell,
    /// as typing it there would. The shell itself stays.
    pub fn stop(&mut self) {
        if let Some(t) = self.last_run() {
            t.session.write(b"\x03");
        }
    }

    /// Open the panel with a shell in `dir`, whatever the project's own
    /// folder is: "Open Terminal Here" on a folder in the tree.
    pub fn show_in(&mut self, s: &Services, dir: &Path) {
        self.open = true;
        self.spawn(s, Some(dir), None);
    }

    pub fn toggle(&mut self, s: &Services, root: Option<&Path>) {
        if self.open {
            self.open = false;
        } else {
            self.show(s, root);
        }
    }

    /// Start a shell. `pending` is typed once it answers.
    fn spawn(&mut self, s: &Services, root: Option<&Path>, pending: Option<String>) {
        self.ask(s, root, pending, &[], None, false);
    }

    /// Ask for a shell. Nothing is started here: the panel's frame starts
    /// it once the shells are known, off the UI thread ([`Ask`]).
    fn ask(
        &mut self,
        s: &Services,
        root: Option<&Path>,
        pending: Option<String>,
        env: &[(String, String)],
        title: Option<String>,
        watch_web: bool,
    ) {
        self.error = None;
        let cwd = root
            .map(|r| r.to_path_buf())
            .unwrap_or_else(|| s.workspace.read().root().to_path_buf());
        self.asks.push(Ask {
            cwd,
            env: env.to_vec(),
            pending,
            title,
            watch_web,
            starting: None,
        });
    }

    /// Move the asks along: start those whose shell can be chosen now,
    /// and turn those whose session has arrived into shells. Never waits.
    fn advance(&mut self, s: &Services) {
        if self.asks.is_empty() {
            return;
        }
        let Some(profiles) = hs_term::shells::ready() else {
            // Still being found, on a thread of its own; the app is woken
            // when they are (`hs_term::shells::wake_when_found`).
            return;
        };
        let (configured, fallback, scrollback, font, copy, right_click, links) = {
            let st = s.settings.read();
            (
                st.editor.terminal_profile.clone(),
                st.terminal.default_profile.clone(),
                st.terminal.scrollback,
                st.editor.font_size,
                st.terminal.copy_on_select,
                st.terminal.right_click_copy_paste,
                st.terminal.link_detection,
            )
        };
        let mut i = 0;
        while i < self.asks.len() {
            if self.asks[i].starting.is_none() {
                let Some(mut profile) = pick_profile(&profiles, &configured, &fallback).cloned()
                else {
                    self.error = Some(s.t("terminal-no-shell"));
                    self.asks.remove(i);
                    continue;
                };
                let ask = &mut self.asks[i];
                if matches!(profile.id.as_str(), "pwsh" | "powershell") {
                    ask.pending = ask.pending.take().map(|c| for_powershell(&c, &ask.cwd));
                }
                profile.env.extend(ask.env.iter().cloned());
                let waker = s.runtime.waker();
                let waker: Arc<dyn Fn() + Send + Sync> = Arc::new(move || waker.request_repaint());
                let (shell, cwd) = (profile.clone(), ask.cwd.clone());
                let work = s
                    .runtime
                    .offload(move || Session::spawn(shell, Some(&cwd), 100, 12, scrollback, waker));
                ask.starting = Some((profile, work));
            }
            let arrived = self.asks[i]
                .starting
                .as_ref()
                .and_then(|(_, work)| work.take());
            let Some(arrived) = arrived else {
                i += 1;
                continue;
            };
            let ask = self.asks.remove(i);
            match arrived {
                Ok(session) => {
                    let mut view = TerminalView::new(
                        egui::Id::new(("hs-editor-term", hs_core::new_id())),
                        font,
                    );
                    view.copy_on_select = copy;
                    view.right_click_copy_paste = right_click;
                    view.link_detection = links;
                    let name = ask
                        .starting
                        .map(|(profile, _)| profile.name)
                        .unwrap_or_default();
                    self.cwd = Some(ask.cwd);
                    self.shells.push(Shell {
                        session,
                        view,
                        title: ask.title.unwrap_or(name),
                        ran: ask.pending.is_some(),
                        pending: ask.pending,
                        watch_web: ask.watch_web,
                    });
                    self.active = self.shells.len() - 1;
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    /// What the panel says while a shell is on its way: which shell is
    /// starting, or that the shells are still being found.
    fn waiting_line(&self, s: &Services) -> Option<String> {
        let ask = self.asks.first()?;
        Some(match &ask.starting {
            Some((profile, _)) => s
                .i18n
                .t_args("terminal-starting", &[("shell", &profile.name)]),
            None => s.t("terminal-finding-shells"),
        })
    }

    fn close(&mut self, i: usize) {
        if i < self.shells.len() {
            self.shells[i].session.kill();
            self.shells.remove(i);
            self.active = self.active.min(self.shells.len().saturating_sub(1));
        }
        if self.shells.is_empty() && self.asks.is_empty() {
            self.open = false;
        }
    }

    /// Draw the panel.
    pub fn panel_ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        root: Option<&Path>,
    ) -> PanelOut {
        self.advance(s);
        let mut out = PanelOut::default();
        let mut link = None;
        let mut close_panel = false;
        let mut close_shell = None;
        let mut new_shell = false;
        ui.horizontal(|ui| {
            for (i, t) in self.shells.iter().enumerate() {
                let dead = t.session.exited().is_some();
                let label = if dead {
                    format!("{} ({})", t.title, s.t("editor-terminal-exited"))
                } else {
                    t.title.clone()
                };
                if hs_ui::form::add_selectable(
                    ui,
                    egui::Button::selectable(self.active == i, label),
                )
                .clicked()
                {
                    self.active = i;
                }
            }
            if ui
                .small_button(ph::PLUS)
                .tip(s.t("editor-terminal-new"))
                .clicked()
            {
                new_shell = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui
                    .small_button(ph::X)
                    .tip(s.t("editor-terminal-hide"))
                    .clicked()
                {
                    close_panel = true;
                }
                if !self.shells.is_empty()
                    && ui
                        .small_button(ph::TRASH)
                        .tip(s.t("editor-terminal-close"))
                        .clicked()
                {
                    close_shell = Some(self.active);
                }
                if let Some(cwd) = &self.cwd {
                    ui.label(
                        egui::RichText::new(cwd.display().to_string())
                            .small()
                            .color(theme.text_muted),
                    );
                }
            });
        });
        ui.separator();
        if let Some(err) = self.error.clone() {
            ui.colored_label(theme.error, err);
        }
        if let Some(line) = self.waiting_line(s) {
            hs_ui::form::centred_row(ui, |ui| {
                ui.spinner();
                ui.label(line);
            });
        }
        let tt = TermTheme::for_theme(&Theme::from_settings(&s.settings.read().appearance));
        // Every shell is drained, not only the one on screen: a background
        // shell's event queue otherwise grows until it is selected.
        for (i, t) in self.shells.iter_mut().enumerate() {
            if i != self.active {
                let _ = t.session.drain_events();
            }
            if t.watch_web && t.session.exited().is_some() {
                t.watch_web = false;
            }
        }
        if let Some(t) = self.shells.get_mut(self.active) {
            // A command handed to a fresh shell is typed once it is up;
            // ConPTY swallows anything written before that.
            if let Some(cmd) = t.pending.take() {
                t.session.write(format!("{cmd}\r").as_bytes());
            }
            let _ = t.session.drain_events();
            if let Some(code) = t.session.exited() {
                ui.horizontal(|ui| {
                    ui.label(
                        s.i18n
                            .t_args("terminal-exited", &[("code", &code.to_string())]),
                    );
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::ARROW_CLOCKWISE,
                            s.t("terminal-restart")
                        ))
                        .clicked()
                    {
                        close_shell = Some(self.active);
                        new_shell = true;
                    }
                });
            } else {
                let r = t.view.show(ui, &mut t.session, &tt);
                if r.link.is_some() {
                    link = r.link;
                }
            }
        } else if self.error.is_none() && self.asks.is_empty() {
            hs_ui::form::hint(ui, theme, &s.t("editor-terminal-empty"));
        }
        if let Some(i) = close_shell {
            self.close(i);
        }
        if new_shell {
            self.open = true;
            self.spawn(s, root, None);
        }
        if close_panel {
            self.open = false;
        }
        // A web application says where it is listening a second or two
        // after it starts, so every shell that is watching is read each
        // frame until one does. Reading the grid is enough: the line is on
        // screen when it is printed.
        for t in self.shells.iter_mut().filter(|t| t.watch_web) {
            let text = t.session.visible_text(200);
            if let Some(url) = crate::project::served_url(&text) {
                t.watch_web = false;
                out.url = Some(url);
                break;
            }
        }
        out.link = link;
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn p(id: &str) -> ShellProfile {
        ShellProfile::new(id, id, "", format!("{id}.exe"), &[])
    }

    /// BUG-0195: what the run configurations write, as PowerShell needs it.
    #[test]
    fn a_command_is_written_for_powershell() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("mvnw.cmd"), "").unwrap();
        std::fs::write(tmp.path().join("gradlew.bat"), "").unwrap();
        let ps = |c: &str| for_powershell(c, tmp.path());
        assert_eq!(
            ps("mvnw.cmd -q -f web/pom.xml compile exec:java -Dexec.mainClass=shop.App"),
            ".\\mvnw.cmd -q -f web/pom.xml compile exec:java \"-Dexec.mainClass=shop.App\""
        );
        assert_eq!(ps("gradlew :web:run"), ".\\gradlew :web:run");
        assert_eq!(
            ps("mvn package -DskipTests -Pdev,qa"),
            "mvn package -DskipTests \"-Pdev,qa\""
        );
        assert_eq!(
            ps("\"C:/Program Files/mvn/mvn.cmd\" package"),
            "& \"C:/Program Files/mvn/mvn.cmd\" package"
        );
        // A second command of the line is a command too.
        assert_eq!(
            ps("rustc \"a b.rs\" -o \"a b.exe\" && \"a b.exe\""),
            "rustc \"a b.rs\" -o \"a b.exe\" && & \"a b.exe\""
        );
        // Written for PowerShell already, or nothing to do.
        for same in [
            ".\\mvnw.cmd \"-Dserver.port=9090\"",
            "& \"C:/x y/mvn\" -Dname=\"a.b\"",
            "mvn -Dhome=$HOME.x",
            "npm run dev",
            "",
        ] {
            assert_eq!(ps(same), same);
        }
    }

    /// The same through a real PowerShell, where there is one: the program
    /// gets the arguments as they were written.
    #[cfg(windows)]
    #[test]
    fn powershell_hands_the_arguments_over_whole() {
        let tmp = tempfile::tempdir().unwrap();
        std::fs::write(tmp.path().join("mvnw.cmd"), "@echo got %*\r\n").unwrap();
        let command = for_powershell(
            "mvnw.cmd exec:java -Dexec.mainClass=shop.App -DskipTests",
            tmp.path(),
        );
        let out = hs_core::paths::background_command("powershell")
            .args(["-NoProfile", "-NonInteractive", "-Command", &command])
            .current_dir(tmp.path())
            .output()
            .expect("Windows PowerShell is part of Windows");
        assert_eq!(
            String::from_utf8_lossy(&out.stdout).trim(),
            "got exec:java -Dexec.mainClass=shop.App -DskipTests"
        );
    }

    #[test]
    fn powershell_7_is_the_default_and_settings_win() {
        let all = [p("cmd"), p("pwsh"), p("git-bash")];
        // Nothing configured: PowerShell 7, not the first detected shell.
        assert_eq!(pick_profile(&all, "", "").unwrap().id, "pwsh");
        // Settings → Editor wins over everything.
        assert_eq!(
            pick_profile(&all, "git-bash", "cmd").unwrap().id,
            "git-bash"
        );
        // A shell that is no longer installed falls back the same way.
        assert_eq!(pick_profile(&all, "wsl:Gone", "").unwrap().id, "pwsh");
    }

    #[test]
    fn without_powershell_7_the_terminal_default_then_the_first_is_used() {
        let all = [p("cmd"), p("git-bash")];
        assert_eq!(pick_profile(&all, "", "git-bash").unwrap().id, "git-bash");
        assert_eq!(pick_profile(&all, "", "").unwrap().id, "cmd");
        assert!(pick_profile(&[], "", "").is_none());
    }
}
