//! Ctrl+C reaches the program a shell is running, however the app itself
//! was started. In a file of its own: the state it sets is the whole
//! process's.
#![cfg(windows)]

use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_term::session::Session;
use hs_term::shells::ShellProfile;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn SetConsoleCtrlHandler(handler: *const std::ffi::c_void, add: i32) -> i32;
}

/// A launcher that ignores Ctrl+C (a script, a detached start) hands that
/// state to the app, and the app to its shells: the editor's Stop and a
/// typed Ctrl+C then did nothing to a running program (seen 2026-12-24).
#[test]
fn ctrl_c_interrupts_a_program_when_the_app_was_started_ignoring_it() {
    // SAFETY: a null handler with TRUE only sets this process's "ignore
    // Ctrl+C" flag, as such a launcher would have left it.
    unsafe { SetConsoleCtrlHandler(std::ptr::null(), 1) };
    let dir = std::env::temp_dir().join(format!("hs-interrupt-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("scratch folder");
    let marker = dir.join("after.txt");
    let profile = ShellProfile::new("cmd", "cmd", "", "cmd.exe", &[]);
    let s = Session::spawn(profile, Some(&dir), 100, 12, 100, Arc::new(|| {})).expect("a shell");
    std::thread::sleep(Duration::from_secs(2));
    s.write(b"ping -n 60 127.0.0.1\r");
    std::thread::sleep(Duration::from_secs(3));
    s.write(b"\x03");
    std::thread::sleep(Duration::from_millis(500));
    // Runs only once the shell has its prompt back.
    s.write(b"echo x> after.txt\r");
    let start = Instant::now();
    while !marker.exists() && start.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let interrupted = marker.exists();
    s.kill();
    let _ = std::fs::remove_dir_all(&dir);
    assert!(interrupted, "ping went on after Ctrl+C");
}
