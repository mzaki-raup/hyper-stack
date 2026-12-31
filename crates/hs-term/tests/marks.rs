//! The shells of this machine send the marks HyperStack asks them for
//! (FEAT-0248). A shell that is not installed is left out, and WSL, which
//! is slow to start, runs only with `HS_WSL` set. `HS_PROFILE` lets PowerShell
//! read the user's profile.

use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_term::commands::Command;
use hs_term::integration::with_marks;
use hs_term::session::Session;
use hs_term::shells::{self, ShellProfile};

/// The commands `s` has told of, once `ready` says so.
fn wait(s: &Session, what: &str, ready: impl Fn(&[Command]) -> bool) -> Vec<Command> {
    let start = Instant::now();
    loop {
        let list: Vec<Command> = s.commands.lock().iter().cloned().collect();
        if ready(&list) {
            return list;
        }
        assert!(
            start.elapsed() < Duration::from_secs(60),
            "{}: no {what} in\n{}\n{list:?}",
            s.profile.id,
            s.visible_text(50)
        );
        std::thread::sleep(Duration::from_millis(30));
    }
}

/// Wait for the first prompt: what is typed before it can be read by
/// something the profile runs.
fn settled(s: &Session) {
    let start = Instant::now();
    let (mut seen, mut since) = (String::new(), Instant::now());
    while seen.trim().is_empty() || since.elapsed() < Duration::from_millis(1500) {
        assert!(start.elapsed() < Duration::from_secs(40), "no prompt");
        std::thread::sleep(Duration::from_millis(50));
        let now = s.visible_text(50);
        if now != seen {
            (seen, since) = (now, Instant::now());
        }
    }
}

fn check(profile: ShellProfile, native: &str) {
    let files = std::env::temp_dir().join(format!("hs-marks-{}", std::process::id()));
    check_as_is(with_marks(profile, &files), native);
}

fn check_as_is(profile: ShellProfile, native: &str) -> Session {
    let id = profile.id.clone();
    let s = Session::spawn(profile, None, 100, 30, 200, Arc::new(|| {})).expect("a shell");
    settled(&s);
    // A prompt tool that writes the prompt after our hook leaves the first
    // one without its end: from the second on it has it.
    let typed = [
        "echo first",
        "echo one",
        "",
        native,
        "nosuchcommand_hs",
        "echo two",
    ];
    for t in typed {
        s.write(format!("{t}\r").as_bytes());
    }
    let list = wait(&s, "end of the last command", |l| {
        l.len() >= 5 && l.iter().all(|c| !c.running())
    });
    let term = s.term.lock();
    let commands = s.commands.lock();
    let told: Vec<_> = list
        .iter()
        .skip(1)
        .map(|c| {
            let (text, whole) = commands.output(&term, c);
            assert!(whole, "{id}");
            (commands.typed(&term, c), text.trim().to_string(), c.code)
        })
        .collect();
    assert_eq!(told.len(), 4, "{id}: an empty line is no command");
    assert_eq!(told[0], ("echo one".into(), "one".into(), Some(0)), "{id}");
    assert_eq!(told[1].0, native, "{id}");
    assert_eq!(told[1].2, Some(7), "{id}: the program's own code");
    assert_eq!(told[2].0, "nosuchcommand_hs", "{id}");
    assert!(told[2].1.contains("nosuchcommand_hs"), "{id}");
    assert!(told[2].2.is_some_and(|c| c != 0 && c != 7), "{id}");
    assert_eq!(told[3], ("echo two".into(), "two".into(), Some(0)), "{id}");
    drop(term);
    drop(commands);
    s
}

/// PowerShell's line editor is a script module, which an account with no
/// policy of its own (a service's) may not run: each test sets its own.
const POLICY: &str = "PSExecutionPolicyPreference";

fn all(prefix: &str) -> Vec<ShellProfile> {
    let mut found: Vec<_> = shells::detect()
        .into_iter()
        .filter(|p| p.id.starts_with(prefix))
        .collect();
    for p in &mut found {
        if matches!(p.id.as_str(), "pwsh" | "powershell") {
            p.env.push((POLICY.into(), "RemoteSigned".into()));
            if std::env::var_os("HS_PROFILE").is_none() {
                p.args.push("-NoProfile".into());
            }
        }
    }
    found
}

#[test]
fn powershell_7_sends_its_marks() {
    for p in all("pwsh") {
        check(p, "cmd /c exit 7");
    }
}

#[test]
fn windows_powershell_sends_its_marks() {
    for p in all("powershell") {
        check(p, "cmd /c exit 7");
    }
}

/// Where scripts may not run, PowerShell can start without its line editor:
/// nothing is marked then, and it works as before.
#[test]
fn powershell_without_its_line_editor_is_left_as_it_is() {
    for mut p in all("pwsh").into_iter().chain(all("powershell")) {
        p.env.retain(|(name, _)| name != POLICY);
        p.env.push((POLICY.into(), "Restricted".into()));
        let s = Session::spawn(
            with_marks(p, &std::env::temp_dir()),
            None,
            100,
            30,
            200,
            Arc::new(|| {}),
        )
        .expect("a shell");
        settled(&s);
        if !s.visible_text(50).contains("without PSReadline") {
            continue; // Windows let it load: the test above has that case.
        }
        s.write(b"echo ('le' + 'ft')\r");
        let start = Instant::now();
        while !s.visible_text(50).contains("left") {
            assert!(start.elapsed() < Duration::from_secs(60), "no answer");
            std::thread::sleep(Duration::from_millis(30));
        }
        assert!(s.commands.lock().iter().next().is_none());
        assert!(!s.visible_text(50).contains("133;"));
    }
}

#[test]
fn git_bash_sends_its_marks() {
    // Git for Windows in a folder of its own is not in the shells' list.
    let elsewhere = std::env::var("HS_GIT_BASH")
        .map(|exe| ShellProfile::new("git-bash", "Git Bash", "", exe, &["--login", "-i"]));
    for p in all("git-bash").into_iter().chain(elsewhere) {
        check(p, "sh -c 'exit 7'");
    }
}

#[test]
fn bash_in_wsl_sends_its_marks() {
    if std::env::var_os("HS_WSL").is_some() {
        for p in all("wsl:") {
            check(p, "sh -c 'exit 7'");
        }
    }
}

/// The file written for a zsh of this machine, run by the one in WSL. Its
/// user has a `ZDOTDIR` of their own, a hook that writes the prompt anew
/// each time, and an option that changes how arrays are read.
#[test]
fn zsh_in_wsl_sends_its_marks() {
    if std::env::var_os("HS_WSL").is_none() {
        return;
    }
    let tmp = std::env::temp_dir().join(format!("hs-zsh-marks-{}", std::process::id()));
    let own = tmp.join("own");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join(".zshenv"), "FROM_ENV=1\n").unwrap();
    std::fs::write(
        own.join(".zshrc"),
        "setopt ksharrays\nown() { local s=$?; PS1=\"own$FROM_ENV $s %# \" }\nprecmd_functions+=(own)\n",
    )
    .unwrap();
    for mut p in all("wsl:") {
        let zsh = with_marks(
            ShellProfile::new("sh:/bin/zsh", "zsh", "", "/bin/zsh", &[]),
            &tmp,
        );
        p.args.extend(["-e", "zsh"].map(String::from));
        p.env
            .extend(zsh.env.into_iter().filter(|e| e.0 == "ZDOTDIR"));
        p.env
            .push(("HS_ZDOTDIR".into(), own.to_string_lossy().into_owned()));
        p.env
            .push(("WSLENV".into(), "ZDOTDIR/p:HS_ZDOTDIR/p".into()));
        let s = check_as_is(p, "sh -c 'exit 7'");
        assert!(s.visible_text(50).contains("own1 7 % "), "their own prompt");
    }
    std::fs::remove_dir_all(&tmp).unwrap();
}

#[test]
fn unix_shells_send_their_marks() {
    for p in all("sh:") {
        if p.exe.ends_with("bash") || p.exe.ends_with("zsh") {
            check(p, "sh -c 'exit 7'");
        }
    }
}
