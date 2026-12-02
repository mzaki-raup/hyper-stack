//! Shell profiles: what to run for "a terminal" on this machine.

#[cfg(windows)]
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ShellProfile {
    /// Stable id: "pwsh", "powershell", "cmd", "git-bash", "wsl:Ubuntu", "sh:/bin/zsh".
    pub id: String,
    pub name: String,
    pub icon: String,
    pub exe: String,
    pub args: Vec<String>,
    pub env: Vec<(String, String)>,
}

impl ShellProfile {
    pub fn new(id: &str, name: &str, icon: &str, exe: impl Into<String>, args: &[&str]) -> Self {
        Self {
            id: id.into(),
            name: name.into(),
            icon: icon.into(),
            exe: exe.into(),
            args: args.iter().map(|a| a.to_string()).collect(),
            env: Vec::new(),
        }
    }
}

/// Detect the shells available on this machine, best first.
/// Detected profiles, computed once per process (detection runs `wsl -l`,
/// which can take seconds). Call [`prefetch`] at startup so the first
/// terminal opens without waiting.
pub fn profiles() -> std::sync::Arc<Vec<ShellProfile>> {
    CACHE.get_or_init(|| std::sync::Arc::new(detect())).clone()
}

static CACHE: std::sync::OnceLock<std::sync::Arc<Vec<ShellProfile>>> = std::sync::OnceLock::new();

/// The detected profiles if detection has finished, and `None` while it
/// has not - never a wait. This is the one for the UI thread: [`profiles`]
/// waits for the detection thread, and with WSL slow to answer that was
/// half a second of a window that did not respond (BUG-0092). Detection
/// is started here if nothing has started it.
pub fn ready() -> Option<std::sync::Arc<Vec<ShellProfile>>> {
    if let Some(found) = CACHE.get() {
        return Some(found.clone());
    }
    static STARTED: std::sync::Once = std::sync::Once::new();
    STARTED.call_once(prefetch);
    None
}

/// Run detection on a background thread so [`profiles`] is instant later.
pub fn prefetch() {
    std::thread::Builder::new()
        .name("hs-shell-detect".into())
        .spawn(|| {
            let _ = profiles();
            let wake = WAKE.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(wake) = wake {
                wake();
            }
        })
        .ok();
}

/// What [`wake_when_found`] was given.
static WAKE: std::sync::Mutex<Option<std::sync::Arc<dyn Fn() + Send + Sync>>> =
    std::sync::Mutex::new(None);

/// Have `wake` called when the shells have been found - at once if they
/// already have. The app gives its repaint here, so a pane that says
/// "Looking for the shells…" ([`ready`] gave `None`) is drawn again when
/// there is something to draw, without asking for a frame on a timer
/// while it waits. A pane that polled with `request_repaint_after` never
/// let a frame settle: `Harness::run` in a test gave up on it, the first
/// time the detection happened to be slower than the test (found by the
/// gate, 2026-12-02).
pub fn wake_when_found(wake: impl Fn() + Send + Sync + 'static) {
    let wake: std::sync::Arc<dyn Fn() + Send + Sync> = std::sync::Arc::new(wake);
    *WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(wake.clone());
    // Found before this was said: the detection thread had nobody to
    // tell. (Found between the two lines: it is told twice, which is one
    // frame too many and nothing worse.)
    if CACHE.get().is_some() {
        wake();
    }
}

pub fn detect() -> Vec<ShellProfile> {
    let mut out = Vec::new();
    if cfg!(windows) {
        detect_windows(&mut out);
    } else {
        detect_unix(&mut out);
    }
    out
}

fn on_path(exe: &str) -> Option<PathBuf> {
    let path = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path) {
        let candidate = dir.join(exe);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

#[cfg(windows)]
fn detect_windows(out: &mut Vec<ShellProfile>) {
    let pf = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".into());
    let pf86 =
        std::env::var("ProgramFiles(x86)").unwrap_or_else(|_| r"C:\Program Files (x86)".into());
    let local = std::env::var("LOCALAPPDATA").unwrap_or_default();
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());

    // PowerShell 7 (pwsh): PATH, Program Files, or the Store install.
    let pwsh = on_path("pwsh.exe")
        .or_else(|| {
            Some(PathBuf::from(format!(r"{pf}\PowerShell\7\pwsh.exe"))).filter(|p| p.is_file())
        })
        .or_else(|| {
            Some(PathBuf::from(format!(
                r"{local}\Microsoft\WindowsApps\pwsh.exe"
            )))
            .filter(|p| p.is_file())
        });
    if let Some(p) = pwsh {
        out.push(ShellProfile::new(
            "pwsh",
            "PowerShell 7",
            "",
            p.to_string_lossy(),
            &["-NoLogo"],
        ));
    }
    let ps5 = PathBuf::from(format!(
        r"{windir}\System32\WindowsPowerShell\v1.0\powershell.exe"
    ));
    if ps5.is_file() {
        out.push(ShellProfile::new(
            "powershell",
            "Windows PowerShell",
            "",
            ps5.to_string_lossy(),
            &["-NoLogo"],
        ));
    }
    let cmd = PathBuf::from(format!(r"{windir}\System32\cmd.exe"));
    if cmd.is_file() {
        out.push(ShellProfile::new(
            "cmd",
            "Command Prompt",
            "",
            cmd.to_string_lossy(),
            &[],
        ));
    }
    // Nushell: PATH, the MSI/winget install, cargo install, scoop.
    let home = std::env::var("USERPROFILE").unwrap_or_default();
    let nu = on_path("nu.exe")
        .or_else(|| {
            Some(PathBuf::from(format!(r"{local}\Programs\nu\bin\nu.exe"))).filter(|p| p.is_file())
        })
        .or_else(|| {
            Some(PathBuf::from(format!(r"{home}\.cargo\bin\nu.exe"))).filter(|p| p.is_file())
        })
        .or_else(|| {
            Some(PathBuf::from(format!(r"{home}\scoop\shims\nu.exe"))).filter(|p| p.is_file())
        })
        .or_else(|| {
            Some(PathBuf::from(format!(
                r"{local}\Microsoft\WinGet\Links\nu.exe"
            )))
            .filter(|p| p.is_file())
        });
    if let Some(p) = nu {
        out.push(ShellProfile::new(
            "nu",
            "Nushell",
            "",
            p.to_string_lossy(),
            &[],
        ));
    }
    for base in [&pf, &pf86] {
        let bash = PathBuf::from(format!(r"{base}\Git\bin\bash.exe"));
        if bash.is_file() {
            let mut p = ShellProfile::new(
                "git-bash",
                "Git Bash",
                "",
                bash.to_string_lossy(),
                &["--login", "-i"],
            );
            p.env.push(("TERM".into(), "xterm-256color".into()));
            out.push(p);
            break;
        }
    }
    // WSL distributions: `wsl.exe -l -q` prints UTF-16LE, one name per line.
    if let Some(wsl) = on_path("wsl.exe")
        && let Ok(o) = hs_core::paths::background_command(&wsl)
            .args(["-l", "-q"])
            .output()
    {
        let text = decode_utf16le_or_utf8(&o.stdout);
        for name in text
            .lines()
            .map(|l| l.trim().trim_matches('\0'))
            .filter(|l| !l.is_empty())
        {
            out.push(ShellProfile::new(
                &format!("wsl:{name}"),
                &format!("WSL · {name}"),
                "",
                wsl.to_string_lossy(),
                &["-d", name],
            ));
        }
    }
}

#[cfg(not(windows))]
fn detect_windows(_out: &mut Vec<ShellProfile>) {}

fn detect_unix(out: &mut Vec<ShellProfile>) {
    if let Ok(sh) = std::env::var("SHELL")
        && std::path::Path::new(&sh).is_file()
    {
        let name = std::path::Path::new(&sh)
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        out.push(ShellProfile::new(
            &format!("sh:{sh}"),
            &format!("{name} (login shell)"),
            "",
            sh.clone(),
            &["-l"],
        ));
    }
    if let Some(nu) = on_path("nu")
        && !out.iter().any(|p| p.exe == nu.to_string_lossy())
    {
        out.push(ShellProfile::new(
            "nu",
            "Nushell",
            "",
            nu.to_string_lossy(),
            &[],
        ));
    }
    for (exe, name) in [
        ("/bin/zsh", "zsh"),
        ("/bin/bash", "bash"),
        ("/usr/bin/fish", "fish"),
        ("/bin/sh", "sh"),
    ] {
        if std::path::Path::new(exe).is_file() && !out.iter().any(|p| p.exe == exe) {
            out.push(ShellProfile::new(
                &format!("sh:{exe}"),
                name,
                "",
                exe,
                &["-l"],
            ));
        }
    }
}

#[cfg(any(windows, test))]
fn decode_utf16le_or_utf8(bytes: &[u8]) -> String {
    if bytes.len() >= 2 && bytes[1] == 0 {
        let units: Vec<u16> = bytes
            .chunks(2)
            .map(|c| u16::from_le_bytes([c[0], *c.get(1).unwrap_or(&0)]))
            .collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `ready` is the detection's answer once there is one - the same list
    /// `profiles` gives - and it is what starts the detection when nobody
    /// has.
    #[test]
    fn ready_gives_the_detected_shells_once_they_are_known() {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        let found = loop {
            if let Some(found) = ready() {
                break found;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "detection never finished"
            );
            std::thread::sleep(std::time::Duration::from_millis(20));
        };
        assert!(std::sync::Arc::ptr_eq(&found, &profiles()));
    }

    #[test]
    fn at_least_one_shell_is_detected() {
        let shells = detect();
        assert!(!shells.is_empty(), "no shell found on this machine");
        for s in &shells {
            assert!(
                std::path::Path::new(&s.exe).is_file(),
                "{} does not exist",
                s.exe
            );
            assert!(!s.id.is_empty() && !s.name.is_empty());
        }
    }

    #[test]
    fn utf16_decoding_handles_wsl_output() {
        let text = "Ubuntu\r\nDebian\r\n";
        let bytes: Vec<u8> = text.encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode_utf16le_or_utf8(&bytes), text);
        assert_eq!(decode_utf16le_or_utf8(b"plain"), "plain");
    }
}
