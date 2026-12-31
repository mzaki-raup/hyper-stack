//! Has PowerShell, bash and zsh send the marks [`crate::commands`] reads
//! (docs/tools/terminal.md, FEAT-0248).
//!
//! The shell starts as it always did, with the user's own profile, and none
//! of their files is written: PowerShell is given the script as its first
//! command, bash runs it from `PROMPT_COMMAND` at its first prompt, and zsh
//! reads one file of ours that hands over to the user's. A shell, or a
//! version, whose prompt cannot take the marks is left as it is.

use std::path::Path;

use crate::shells::ShellProfile;

/// `profile`, set up to send the marks. `files` is a folder of the app's
/// own for the one shell that needs a file.
pub fn with_marks(mut profile: ShellProfile, files: &Path) -> ShellProfile {
    let id = profile.id.as_str();
    let program = Path::new(&profile.exe)
        .file_name()
        .map(|n| n.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    if matches!(id, "pwsh" | "powershell") {
        profile
            .args
            .extend(["-NoExit", "-Command", POWERSHELL].map(String::from));
    } else if id == "git-bash" || program == "bash" {
        profile.env.extend(bash());
    } else if id.starts_with("wsl:") {
        // Whatever shell the distribution opens: only bash looks at these.
        profile.env.extend(bash());
        let own = std::env::var("WSLENV").unwrap_or_default();
        let sep = if own.is_empty() { "" } else { ":" };
        let passed = format!("{own}{sep}PROMPT_COMMAND/u:{BASH_VAR}/u");
        profile.env.push(("WSLENV".into(), passed));
    } else if program == "zsh" && write_zsh(files) {
        let own = std::env::var("ZDOTDIR").unwrap_or_default();
        profile.env.push(("HS_ZDOTDIR".into(), own));
        profile
            .env
            .push(("ZDOTDIR".into(), files.to_string_lossy().into_owned()));
    }
    profile
}

fn write_zsh(files: &Path) -> bool {
    let file = files.join(".zshenv");
    std::fs::read_to_string(&file).is_ok_and(|t| t == ZSH)
        || (std::fs::create_dir_all(files).is_ok() && std::fs::write(&file, ZSH).is_ok())
}

const BASH_VAR: &str = "HS_SHELL_MARKS";

fn bash() -> [(String, String); 2] {
    [
        ("PROMPT_COMMAND".into(), format!("eval \"${BASH_VAR}\"")),
        (BASH_VAR.into(), BASH.replace('\n', " ")),
    ]
}

/// One line when sent. `PROMPT_COMMAND` may have been added to by the
/// user's own files by the time this runs: what they added stays, between
/// our two. Neither variable is passed on to what the shell runs.
const BASH: &str = r#"unset HS_SHELL_MARKS; export -n PROMPT_COMMAND;
if [ "$TERM" != dumb ] && [ $((BASH_VERSINFO[0]*100+BASH_VERSINFO[1])) -ge 404 ]; then
__hs_before() { local s=$?; printf '\033]133;D;%s\007\033]133;A\007' "$s"; return "$s"; };
__hs_after() { local s=$?; case "$PS1" in *'133;B'*) ;; *) PS1="$PS1"'\[\e]133;B\a\]';; esac; return "$s"; };
PS0='\e]133;C\a'"${PS0-}";
__hs_boot='eval "$HS_SHELL_MARKS"';
__hs_last=$((${#PROMPT_COMMAND[@]}-1));
for __hs_i in "${!PROMPT_COMMAND[@]}"; do PROMPT_COMMAND[__hs_i]="${PROMPT_COMMAND[__hs_i]//"$__hs_boot"/:}"; done;
PROMPT_COMMAND[0]="__hs_before"$'\n'"${PROMPT_COMMAND[0]}";
PROMPT_COMMAND[__hs_last]="${PROMPT_COMMAND[__hs_last]}"$'\n'"__hs_after";
unset __hs_boot __hs_last __hs_i;
__hs_before; __hs_after;
fi"#;

/// Without a double quote in it, which Windows' own quoting of arguments
/// would have to escape.
///
/// `$?` is given back to the user's prompt as the command left it: many
/// prompts colour themselves by it. A native program's code is
/// `$LASTEXITCODE`, which a failing cmdlet leaves as it was, so a new entry
/// in `$Error` says which of the two failed.
const POWERSHELL: &str = r#"if ($ExecutionContext.SessionState.LanguageMode -eq 'FullLanguage' -and $function:PSConsoleHostReadLine -and -not $global:__hs) {
$global:__hs = @{ prompt = $function:prompt; read = $function:PSConsoleHostReadLine; error = $null };
function global:prompt {
$ok = $?; $native = $global:LASTEXITCODE; $failed = $global:Error[0];
$code = if ($ok) { 0 } elseif ($native -and [object]::ReferenceEquals($failed, $global:__hs.error)) { $native } else { 1 };
[Console]::Write([char]27 + ']133;D;' + $code + [char]7 + [char]27 + ']133;A' + [char]7);
if (-not $ok) { Write-Error 'failed' -ErrorAction Ignore };
$text = (& $global:__hs.prompt) -join '';
if (-not $text) { $text = 'PS>' };
$text + [char]27 + ']133;B' + [char]7
};
function global:PSConsoleHostReadLine {
$line = & $global:__hs.read;
if ($line -and $line.Trim()) { [Console]::Write([char]27 + ']133;C' + [char]7) };
$global:__hs.error = $global:Error[0];
$line
}
}"#;

/// zsh reads `.zshenv` first, from `ZDOTDIR`: this one puts the user's
/// `ZDOTDIR` back and reads theirs, so every file after it is theirs too.
const ZSH: &str = r#"# Written by HyperStack; read only by the shells it starts.
if [[ -n "$HS_ZDOTDIR" ]]; then export ZDOTDIR="$HS_ZDOTDIR"; else unset ZDOTDIR; fi
unset HS_ZDOTDIR
[[ -r "${ZDOTDIR:-$HOME}/.zshenv" ]] && source "${ZDOTDIR:-$HOME}/.zshenv"
if [[ -o interactive && "$TERM" != dumb ]]; then
  __hs_before() { local s=$?; printf '\033]133;D;%s\007\033]133;A\007' "$s"; return $s }
  __hs_after() { local s=$?; [[ "$PS1" == *'133;B'* ]] || PS1="$PS1"$'%{\e]133;B\a%}'; return $s }
  __hs_start() { printf '\033]133;C\007' }
  # Put in at the first prompt, when the user's own files have been read.
  # `emulate`: under ksh_arrays the user's hooks but the first would be lost.
  __hs_boot() {
    emulate -L zsh
    precmd_functions=(__hs_before ${precmd_functions:#__hs_boot} __hs_after)
    preexec_functions+=(__hs_start)
    __hs_before; __hs_after
    unfunction __hs_boot
  }
  typeset -ga precmd_functions preexec_functions
  precmd_functions+=(__hs_boot)
fi
"#;

#[cfg(test)]
mod tests {
    use super::*;

    fn profile(id: &str, exe: &str) -> ShellProfile {
        ShellProfile::new(id, id, "", exe, &["-x"])
    }

    #[test]
    fn a_shell_that_cannot_take_the_marks_is_left_as_it_is() {
        let none = Path::new("does-not-matter");
        for (id, exe) in [
            ("cmd", "cmd.exe"),
            ("nu", "nu.exe"),
            ("sh:/bin/sh", "/bin/sh"),
        ] {
            let p = with_marks(profile(id, exe), none);
            assert_eq!(p.args, ["-x"]);
            assert!(p.env.is_empty());
        }
    }

    #[test]
    fn the_powershell_script_needs_no_escaping() {
        assert!(!POWERSHELL.contains('"'));
    }

    #[test]
    fn the_file_for_zsh_is_written_to_our_own_folder() {
        let dir = std::env::temp_dir().join(format!("hs-zsh-{}", std::process::id()));
        let p = with_marks(profile("sh:/bin/zsh", "/bin/zsh"), &dir);
        assert!(
            p.env
                .contains(&("ZDOTDIR".into(), dir.to_string_lossy().into_owned()))
        );
        assert_eq!(std::fs::read_to_string(dir.join(".zshenv")).unwrap(), ZSH);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
