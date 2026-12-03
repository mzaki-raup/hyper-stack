# GOTCHAS.md

Known mistakes and their fixes. Read the section for your area before starting work, and add new entries under the matching heading as `- [YYYY-MM-DD] Symptom → Correct approach`.

## Git, Merges and Releases

- **`origin` has no fetch refspec, so `git fetch origin` refreshes nothing.** `remote.origin.fetch` is unset in this checkout: `origin/main` only moves when *you* push to it, never when the release workflow commits on `main`. A branch cut from `origin/main` after a release was based on the previous release's commit and built without the work merged in between (the phase-2 Git branch, 2026-11-05). Before branching or merging, fetch with the refspec spelled out - `git fetch origin +refs/heads/main:refs/remotes/origin/main` - or compare against the forge's `branches/main` API.
- **A merge resolution and its commit must be one `&&` chain, and the
  marker count a hard gate inside it.** On 2026-10-30 the resolver
  script died on a `/tmp` path, the `;` after it let `git add && git
  commit && git push` run anyway, and a merge with `<<<<<<<` in
  `CHANGELOG.md` reached `main` (run 2346, cancelled by the repair push
  a minute later). The shape that cannot do this is
  `resolve && test "$(grep -c '^<<<<<<<\|^=======\|^>>>>>>>' CHANGELOG.md)" = 0 && git commit …`
  - every step a gate, nothing after a `;`.

- **Never read a push's result through `| grep -v remote | tail -1`.**
  The Phase 3 merge was "pushed" that way on 2026-10-29, the push
  failed, the pipeline printed nothing, and `main` sat a release behind
  until the next branch was cut from `origin/main` and conflicted with
  work that assumed the merge was there. A push is a gate: check its
  exit code (`git push … || echo PUSH FAILED`) and `git log -1
  origin/main` after it, exactly as a `cargo` gate is checked by its
  exit code and not by eye.

- **Commit gates must check exit codes.** `cargo clippy ... | grep ... ; git commit` committed code with lint errors. Use `cargo clippy ... >/dev/null 2>&1 && git commit`, not a check on printed output.
- **Never use `--no-verify` or `--no-gpg-sign`.** If GPG signing fails, fix the agent (see the gpg-agent note below). Don't bypass it.
- **gpg-agent cache.** `%APPDATA%\gnupg\gpg-agent.conf` sets `default-cache-ttl 14400`. The agent re-reads it only after `gpgconf --reload gpg-agent`. `gpgconf --kill gpg-agent` drops the cache.
- **CHANGELOG conflict markers.** A merge of `vX.Y.Z` into a feature branch left `<<<<<<<`, `=======`, and `>>>>>>>` in `CHANGELOG.md` for five releases, and nothing caught it. Run `grep -n '^<<<<<<<\|^=======\|^>>>>>>>' CHANGELOG.md` before any merge commit. CI now fails on markers in tracked text.
- **Resolving a CHANGELOG conflict.** Never keep "both". The released section belongs to the release workflow, so keep its generated text as is. Unreleased keeps only items not yet released. Confirm with `grep -c '^<<<<<<<\|^=======\|^>>>>>>>' CHANGELOG.md` (must print `0`).
- **Writing Unreleased notes before a release lands** guarantees that conflict. Expect it, and resolve it as above.
- **New workspace member on a branch + merged release bump.** `update-version.ps1` can't see a crate that exists only on the branch, so `Cargo.lock` keeps its old version and every `--locked` command fails with "cannot update the lock file". Run a plain `cargo check`, then commit the one-line lock fix. The release job may already have tagged `main`.
- **Diff base.** `git diff <base>..HEAD` for "the last N days" needs the right base commit. A wrong base produced empty diffs for six crates in review.
- **Fluent/English locale** is the source for all visible strings. Edit `locales/en.ftl` with the Edit tool, never a heredoc. (See Patch Scripts.)

## Release Pipeline and Updater

- **CI must pass `-j 4` like everything else on this machine.** The Forgejo runner *is* the owner's Windows box, so an unbounded `cargo test --workspace` there exhausts the page file exactly as it does from a shell: run 471 died with `rustc-LLVM ERROR: out of memory` / `STATUS_ILLEGAL_INSTRUCTION` compiling `hs-container`'s lib test, on a commit that changed only Markdown and PNGs. `.claude/rules/build-and-run.md` has mandated `-j 4` for local work all along; `.forgejo/workflows/{ci,release}.yml` did not, and now do. The `.github/` copies are deliberately left unbounded - those run on GitHub-hosted machines. `scripts/build-and-package.ps1` still builds unbounded. Fixed 2026-10-31.
- **An out-of-memory CI failure looks like a code failure.** It is reported as `could not compile <crate>`, and the crate named is simply whichever one was unlucky, not the one at fault. Before debugging the code, check whether anything else was running on the machine - a GUI app, a screenshot harness, another cargo - and re-run on a quiet machine.

- **A red release run after "Published vX.Y.Z with 6 assets." is a verification failure, not a failed release.** The release is live by then; the step that follows downloads it and runs the exe's `--self-test` *on the runner*, as LocalSystem in session 0. Run 494 (v0.115.2) went red there, the self-test stopping after `ok background job` - the next check, `pty spawn`, opens a pseudo-console and gives the probe shell ten seconds - while the same downloaded exe passed every check on the desktop, and `scripts/verify-release.ps1 -Tag v0.115.2` run locally verified the whole release. Confirm with that script before treating the release as broken; the self-test's terminal probe is the part the service session can trip. Found 2026-11-04. Since BUG-0042 each check's line is flushed as it prints, the probe gets a second, longer try, and a panic in it is a `FAILED` line - so a red verify now names its reason.
- **Asset names are a contract** with `hs-core::update`. Don't rename `HyperStack.exe`, `HyperStack-<version>-windows-x64.zip`, `manifest.json`, `manifest.json.minisig`, `SHA256SUMS.txt`, or `CHANGELOG-<version>.md`.
- **Release job OOM (run 79)** happened while the runner was busy. Keep release builds separate from other heavy jobs.
- **`wry::WebView::open_devtools`** exists only with `debug_assertions` or the `devtools` feature. Debug builds, clippy, and tests pass without it. Only the CI release build fails (run 61). The binary enables `features = ["devtools"]`. Check with `cargo build --release --locked -p hyperstack` before pushing.
- **Renaming a running exe** is allowed on the same volume. Overwriting it is not. The updater renames old → moves new → relaunches, so keep `HyperStackData/update/` on the same volume as the exe.
- **Updater downloads the zip.** The bare exe is over the forge edge's 100 MB limit, so the updater downloads the release zip and extracts the exe from it.
- **Runner `%TEMP%` is upper case.** The runner service uses `C:\WINDOWS\SystemTemp` (LocalSystem), but `canonicalize` returns `C:\Windows\…`. Build expected paths from the canonical folder, or compare case-insensitively (see `crates/hyperstack/src/editor_tests.rs`).
- **Tag and mirror.** The release job's last step fast-forwards GitHub to the version commit (never forced), pushes the tag, and dispatches GitHub's workflow. Never set a Forgejo push mirror while GitHub is writable.
- **Changes made on GitHub** come back with `scripts/sync-from-github.ps1` (fast-forward only).
- **Every GitHub job** is guarded with `if: github.server_url == 'https://github.com'`. Forgejo Actions also reads `.github/workflows/` and can't fetch published actions.
- **Release notes** are generated from commit subjects. Hand-edit only the Unreleased section.

## Patch Scripts and Text Editing

- **`git apply --unidiff-zero` places a hunk by its new-side line number.** Staging only some hunks of a `git diff -U0` (one commit per item) put every hunk after a dropped one a few lines off, silently: an added match arm landed one line late. Lower each kept hunk's new start by what the dropped hunks before it added (`scratchpad/stage.py` did this), then read `git diff` of what is left before committing.
- **A backslash pair in a heredoc reaches the script as one backslash.** A Python patch script passed inline lost half its backslashes on the way (`'\\u{00A9}'` arrived as `'\u{00A9}'`, a Python escape error; a Windows path lost its separators). Write the script to a file with raw strings and run the file.
- **Re-running a half-applied patch duplicates work** (two `LspStatus` definitions, two toolbar blocks). Make each step idempotent: test for a marker that exists only after that step. Don't test the first line of the replacement, since it usually appears in the anchor too. Write each step to disk as it succeeds.
- **`grep -c` the markers after any re-run.** Checking "new text present" isn't enough when the new text starts with the old text.
- **Unicode escapes in Python.** `\u{b7}` or `\u{2192}` in a Python string is an error ("truncated \uXXXX escape"). Put the character itself in the text, or build it with `chr()`. Doubling the backslash writes a literal `\\u` into Rust, which compiles to the wrong thing.
- **Windows paths in Python.** Use raw strings (`r"C:\Users\..."`). `"C:\Users"` fails on `\U`.
- **Windows paths in TOML.** Use single-quoted literal strings (`kubeconfig_path = 'C:\Users\...'`). A double-quoted TOML string processes `\U`, and an invalid escape fails the whole file. The symptom was only "skipping connection …: TOML parse error" and a profile that never appeared.
- **Heredocs.** Use `<<'EOF'` (quoted). An unquoted heredoc expands `` `backticks` `` (blanking names in doc comments) and `$name` (turning Fluent text into `Remove { }?`, a parse error that dropped the whole message). Better still, write the script to a file with the Write tool and run it.
- **`the_bundled_locale_parses_without_junk`** fails the gate on bad Fluent entries. A locale error otherwise shows only as "locale en has 1 syntax errors" in the log.
- **Quoting accidents.** Two lost patches came from quoting, not logic. Write scripts to files.
- **Python on Windows writes CRLF.** `open(p, 'w')` translates `\n` to `\r\n`, so a patched LF file comes back with every line changed (git warns "CRLF will be replaced by LF"). Open with `newline=''` for reading and writing. Fix a damaged file with `sed -i 's/\r$//'`.
- **After a release, CHANGELOG's Unreleased has no subheadings.** The release commit resets it to `- (nothing yet)`, so a script that finds `### Fixed` (or any heading) by searching forward from `## Unreleased` lands in the version just released and files the line under it. Bound the search at the next `## ` heading, and replace the placeholder when it is there.
- **A blanket `sed` over a field name hits every struct that has it.** Adding `tint: None` after every `image: None,` in the files that build a `dashboard::Entry` also hit the Git sidebar's own `SidebarRow`, which has an `image` field of its own. The compiler stops that one as an unknown field, but a struct that does have the same field would take the edit silently. Match the struct's name in the pattern, or check every hit's struct before keeping it.
- **Rewriting a large file from a read can truncate it.** A read of a very large file may return fewer lines than the file has (the reported `totalLines` is the truth), so a read-modify-write script writes only what it saw. On 2026-11-29 `engine.rs` lost the last ~80 lines of its test module this way, and the compile was fine until the tests ran. Edit in place with anchored replacements; before writing a whole file, compare the lines read with `totalLines`.
- **The Bash tool can refuse a long heredoc** ("unexpected EOF while looking for matching `'`") even when quoted, depending on the text. Nothing in it ran. Write the script to a file with the Write tool and run the file.
- **`while read` drops a last line that has no newline.** `... | tr '\n' ' ' | while IFS= read -r l; do log "$l"; done` never runs its body: `read` fills `l` and then returns false at end of input. The bench kit's heavy seed loaded SQL Server and ClickHouse correctly and printed nothing about either. Write `while IFS= read -r l || [ -n "$l" ]`, or don't strip the newline (CR-0095, 2026-11-08).

## Windows Environment and Build

- **Disk filled by `target/debug`.** It reached 280 GB (150 GB in `debug/incremental`) and filled D:, causing `os error 112` in the middle of `cargo test --workspace`. Delete `target/debug/incremental` (cache only; `debug/deps` stays, and the next build isn't a full rebuild). Check after long sessions. On 2026-11-02 it did it again at a far larger size: D: was down to **16 MB** free and deleting that one folder returned **523 GB**. Check free space *first* when a build misbehaves - a full disk does not announce itself, it shows up as `LNK1140: limit exceeded for program database` (the linker cannot write the PDB) and as mock-server tests failing with `error sending request for url (http://127.0.0.1:…)`, neither of which looks like "disk full".
- **AdGuard resets loopback connections, and "cannot reach its own mock server" is the symptom (found 2026-10-31, diagnosed 2026-11-02).** This cost an afternoon twice, because the first note lived under "Headless and GUI Testing" where nobody looks for a network fault, and because "pause AdGuard" reads as sufficient and is not. Tests that start a server on `127.0.0.1` fail with `os error 10054` (WSAECONNRESET, "forcibly closed by the remote host") when several run at once: `tool-automation`'s five `tests/mock.rs` tests failed three-to-five at a time, varying per run, while `--test-threads=1` passed four of five. It is **not** the project's code - four ephemeral loopback servers in plain Python (`socket` + `threading`, no tokio, no reqwest) fail at the same rate - and it is **not** an abortive close, so adding `TcpStream::shutdown` to a harness does not help. The cause is AdGuard's `adgnetworkwfpdrv` / `adgnetworksockdrv` filters. **Disabling protection in AdGuard's own interface does not fix it**: the drivers stay attached. `Stop-Service 'Adguard Service' -Force` does, even though both drivers still report Running afterwards. Diagnose with `python -I scripts/loopback-probe.py` before suspecting a driver or a test: four `ok` lines mean loopback is fine and the fault is in the code, any `10054` means it is not (BUG-0039).
- **`target/debug/build` grows without bound, not only `incremental` (found 2026-11-30).** This cargo keeps each crate's test binaries and their `.pdb` files under `target/debug/build/<crate>/<hash>/out`, one set per fingerprint and about 185 MB per test binary: the main checkout held 244 GB there (151 sets for `hyperstack` alone) beside 109 GB of `incremental`, and D: reached 0 bytes twice, the second time taking the WSL VM down with it (`Wsl/Service/CreateInstance/E_FAIL` until space was freed). Delete both folders after a long session; it costs only a slower next build.
- **`du -sh target/debug` is not the way to check this.** It took minutes against a folder that size and had to be killed. `Get-PSDrive D | Select-Object Free` answers instantly, and free space is the number that matters.
- **`LNK1140: limit exceeded for program database`.** The PDB outgrew its format limit. No code change causes or fixes it. Don't set `CARGO_PROFILE_DEV_DEBUG=0` on the command line. That changes every fingerprint, rebuilds the whole workspace, and fills D: quickly. If it recurs, set the debug level in `Cargo.toml` so the fingerprint is stable.
- **Paging file exhaustion.** `cargo test --workspace` can fail with "the paging file is too small" (os error 1455), then "found invalid metadata files for crate …" on every later run. The parallel build exhausts the commit limit, not RAM. Delete `target/debug` and use `-j 4`. A rustc killed mid-write leaves corrupt `.rmeta`/`.rlib` files.
- **Two cargo invocations on one target folder** serialise on the build lock.
- **A background `cargo test` started before a new crate is registered** fails on the missing module. Re-run after registering.
- **DSH Windows sandbox** can fail with `SetNamedSecurityInfoW … grantWrite` or `sandbox-local windows-acl temp grant materialization failed`. Don't widen the workspace or edit ACLs by hand. Run the `diagnose-windows-sandbox-acl` skill on the failing path and on `%TEMP%`.
- **Resolving a command on PATH.** On Windows only, resolve through PATHEXT. Never fall back to the bare name, since a file with no extension can't be started ("%1 is not a valid Win32 application"). `jdtls` shipped both `bin/jdtls` (Python) and `bin/jdtls.bat`, and the bare path won.
- **Refreshing PATH.** A process keeps the PATH it started with. `hs_core::env_path::refresh` re-reads `HKCU\Environment` and the machine's `Session Manager\Environment` (expanding `REG_EXPAND_SZ`). Settings → Editor → Refresh Status calls it. Never `std::env::set_var("PATH", ...)`: it's unsound while other threads read the environment. Keep the value beside it, and have lookups ask for it.
- **Canonical paths.** `std::fs::canonicalize` adds a `\\?\` prefix. Strip it before storing or comparing editor project roots, or saved paths and URIs stop matching.
- **Child windows.** Windows Explorer or other installs made while HyperStack is open are invisible until restart. The same applies to tools installed while a shell was open.
- **No console windows.** An internal command with a bare `std::process::Command::new` flashes a console. Use `hs_core::paths::background_command` (sets `CREATE_NO_WINDOW`). The microphone, Read Aloud, and the updater's `tasklist` probe all did this until 2026-10-24.
- **Deliberate OS hand-offs** (`explorer`, `open`, `xdg-open` for Reveal in Explorer, and the updater relaunching the app) are the only commands allowed to open things outside the app.
- **Clipboard files (CF_HDROP).** A Windows file list is a 20-byte `DROPFILES` header followed by UTF-16 paths, each NUL-terminated, with an extra NUL ending the list. It carries paths, not bytes. "Copy a remote file" must download to `HyperStackData/tmp/` first (cleared at start). See `hs_core::clipboard_files`.
- **Global shortcuts.** Ctrl+Shift+L is `vault.lock`. The editor uses Alt+F3 for select-all-occurrences. Pick a different combo when there's a collision.
- **Release build fails with "Access is denied".** A running `HyperStack.exe` keeps its own file locked. Run `Stop-Process -Name HyperStack -Force` before `cargo build --release`. During development, always use `--data-dir ./tmp-data` so the real `HyperStackData/` is never touched.
- **Two GnuPG installations share one `~/.gnupg` here.** `gpg` on the Git Bash PATH is MSYS GnuPG 2.4.5 and cannot read the keyboxd `pubring.db` that `common.conf`'s `use-keyboxd` selects: it reports `skipped "<key>": No secret key` and lists no keys at all, which looks like a lost key and is not. Only `C:\Program Files\GnuPG\bin\gpg.exe` (2.5.16) sees them, and it is what `gpg.program` points git at. Probe signing with that full path, never the bare `gpg`. The harmless-looking `sending fd … to keyboxd: Input/output error` it prints is not the failure; read the `[GNUPG:]` status lines for `SIG_CREATED` or `Timeout`.
- **Several cargo builds at once exhausted the page file (2026-11-07).** Agents building in parallel on one target folder failed with `LNK1102: out of memory` and `os error 1455` ("the paging file is too small"), though RAM was free: each build's rustc and link.exe jobs count against the commit limit together, and `-j 4` per build is not `-j 4` overall. When more than one build shares the target directory, run each with `-j 2` (or let one build finish first); if `.rmeta`/`.rlib` errors follow, delete `target/debug` as above.
- **Loopback connections reset at random: a network filter, not the code (2026-11-13).** `tool-automation`'s `tests/mock.rs` failed 3-6 of 6 with `os error 10054` ("forcibly closed by the remote host") on `127.0.0.1`, and so did test binaries built days earlier that had passed. A bare Python socket server and client on loopback reproduced it (20-40 % of connections reset, HTTP or not), so no HyperStack code was involved. It started after the Windows updates of 2026-11-11 with AdGuard, ExpressVPN and Tailscale running; with those paused, 800 of 800 loopback connections and every mock test passed. Before debugging a reset in a mock-server test, run a plain loopback check (`python -I` a socket server and client) to rule the machine out. The CI runner is this machine, so CI fails the same way until the filters are paused.

## Build and Dependency Gotchas (Rust)

- **CI runs `cargo deny check`; the local gate does not.** A branch whose `fmt`, `clippy`, tests and `--self-test` all pass locally can still go red on the runner, because `cargo deny`'s advisories come from the RustSec database and that moves on its own: run 485 failed on `RUSTSEC-2026-0433` (`pulldown-cmark` 0.13.5) with no dependency change on the branch at all. The fix is usually one line - `cargo update -p <crate>` for a patch bump - but find out first whether the code is actually exposed and say so, rather than implying a vulnerability was shipped. Run `cargo deny check` before a push if the branch has been open a while; the other CI step the local gate skips is the release build plus `--version` / `--self-test` on the exe.
- **Edition 2024 reserved keyword.** `gen` fails to parse ("expected identifier, found reserved keyword"), which broke 18 places from one field. Name it `generate`.
- **`egui::Id::new(x)`** needs `x: Hash + Debug`. A helper taking `id_salt: impl Hash` must add `+ std::fmt::Debug`, or use `Id::new(base).with(salt)`.
- **Items after a test module.** Appending functions to a file puts them after `#[cfg(test)] mod tests`, which clippy refuses ("items after a test module"). Insert before the test module. `cat >>` is safe only for files without one.
- **`serde_json::Value::Object` is a sorted map.** Field order is lost. The JSON tree can't keep order without `preserve_order`, which would change every tool's JSON. For JWTs, re-serialising changes the signature input. Compact the user's text instead (`jwt::compact_json`).
- **rust-embed.** `#[include]` and `#[exclude]` need the `include-exclude` feature. Without it the derive fails silently, and every `Locales::get` call reports "no associated function".
- **`kafka-protocol` implements `Request` only with both `client` and `broker` on.** With `client` alone the messages encode, but `KEY`, the response type and `send::<R: Request>` do not exist ("the trait `Request` is not implemented for `ApiVersionsRequest`"). Neither feature adds a dependency; the compression features do (lz4 and zstd are C).
- **`async-nats` consumer `Info::paused` is behind a server-version feature** (`server_2_11`); with only `server_2_10` on the field does not exist.
- **bson extended JSON.** `Bson::try_from(serde_json::Value)` and `into_relaxed_extjson` need bson's `serde_json-1` feature, which the driver doesn't enable. Depend on `bson` directly with that feature.
- **mysql_async + rustls.** `ClientConfig::builder()` panics when two crypto providers are compiled in (reqwest brings aws-lc-rs, the app uses ring). Install ring as the process default once before connecting (`driver::mysql::install_crypto_provider`).
- **tokio-rustls, the same panic.** `Network Check`'s TLS pane hit it too:
  the handshake runs on the tokio runtime, so the panic killed the task
  silently and the spinner never stopped. `tool-devtools::net::install_crypto_provider`
  installs ring once, and the handshake itself carries a 10 s timeout so a
  stuck peer can't hang the pane either (2026-10-31).
- **reqwest.** The workspace reqwest has no `form` or `multipart` feature. `send::form_body` and `send::multipart` build the bodies by hand.
- **`egui_extras`' `datepicker` feature pulls in `jiff`**, a second date library beside `chrono`, and its `DatePickerButton` takes a `jiff::civil::Date`. The app's date field is `hs_ui::datefield` instead: a dozen lines of civil-calendar arithmetic (Hinnant's days-from-civil), no dependency, labels from the caller's locale (FEAT-0095, 2026-11-05).
- **A tuple comparison moves its parts.** `if sh.listing_for != (bucket, prefix)` moved both `String`s into the temporary, and a later use in the same task failed to compile; compare the fields (`sh.listing_for.0 != bucket || …`) or clone.
- **russh-sftp `write()`** opens with `WRITE` only and fails on a file that doesn't exist. Use `create()` (`CREATE | TRUNCATE | WRITE`).
- **Boa (JavaScript).** Native closures must be `Copy`. Host state goes through a `thread_local!` record (`script::HOST`), written before `run` and read after. `JsValue::to_json` needs `&mut Context`. Strings come out as `to_std_string_escaped()`.
- **`Tool` is `Send`.** A per-frame cache on tool state must be `Arc`, not `Rc`.
- **`wry` is a Windows-only dependency** of the binary (`[target.'cfg(windows)'.dependencies]`). The tool crate must stay free of platform code so Linux clippy passes.
- **A new dependency edge inside the workspace still changes `Cargo.lock`.** Giving `tool-logs` the workspace's `reqwest` adds one line to the lock file (the crate's own dependency list), so `cargo check --locked` refuses with "the lock file needs to be updated" although no crate version moved. Run the first check once without `--locked`, look at the diff (one line), then go back to `--locked` (2026-12-03).

## Clippy and Lints

- **Don't let lints pile up.** Fix them, or use a scoped `#[allow(...)]` with a reason. Never a crate-wide allow.
- **Clippy must pass with `-D warnings`** on every crate, including Linux.
- **A new toolchain brings new lints (BUG-0060).** The runner moved to Rust 1.100 on its own, and its `needless_range_loop` failed a docs-only commit on two `for i in 0..n` loops that index one collection by the counter. Iterate with `iter_mut().enumerate()` and keep `i` for the Move Up / Move Down bounds; when clippy fails with no Rust change on the branch, check `rustc --version` first.

## Shell and UI Layout (egui)

- **A hand-made menu at the pointer can close in the frame it opens - so do not hand-make one.** A row's menu drawn as an `egui::Area` at the click's position and closed by "a click outside its rect" reads the click that opened it as one: egui rounds an area's place to a whole pixel, so a click at x = 437.6 is left of a menu at 438 - on a scaled screen about every other time, and the menu never shows. The forge's tables had this for one commit (FEAT-0164 found it, in a test that clicked the middle of a cell's text; a click at a whole pixel does not show it). A `DataTable` row's menu is `DataTable::show_with_menu`, which draws the caller's items in the row's own `context_menu`: opening, closing, Escape and the keyboard are egui's, as for every other menu (2026-12-03).
- **`egui::Spinner` asks for a repaint on every frame it is drawn.** One in the status bar for "a job is running" ran every visible pane at the display's rate for as long as the job lasted, where the frame loop had been coming back four times a second. Anything that is on screen for the length of a job is a still mark; a spinner belongs in a pane that is only there while it waits (found in review, FEAT-0160).
- **"The UI thread never blocks" has to be measured, because nothing fails when it is broken.** A tool that starts a process, reads a folder or searches `PATH` inside `ui()` passes every test; the window just stops for a moment. The stall watch (`hyperstack::stall`, FEAT-0160) times every call the shell makes into a tool and logs the slow one by name, and `stall_tests` does the same without a screen. The first run found the Terminal starting its shell on the tab's first frame (0.5 to 1.2 s, BUG-0083) - and found the ETL tab, which the report was about, innocent even with 20,000 files, which no amount of reading the code would have settled.
- **A check that costs a file system call does not belong in a function asked every frame.** Three found in one pass: the workspace logo read and hashed per frame by the title bar (BUG-0080), a language server's command searched for in every `PATH` folder per frame by a status segment (BUG-0081), a picked file Base64-encoded per frame (BUG-0082). The cure is the same each time: keep the answer, and ask again on a change or after a few seconds - `PATH` lookups five seconds, a logo's `metadata` one.
- **Ctrl+Tab needs its key taken out of the frame's input.** egui moves the focus only on a bare Tab or Shift+Tab, so Ctrl+Tab is free for a shortcut; but a focused multi-line `TextEdit` still inserts a tab character for it and the terminal sends one to the shell. The shell's dispatch consumes the key (`consume_key`) for the four tab and activity actions when they trigger (FEAT-0158).
- **Alt+Tab never reaches an application on Windows**, so it cannot be a shortcut; the activities took Alt+PageDown and Alt+PageUp, beside the tabs' Ctrl+PageDown and Ctrl+PageUp (owner's choice, 2026-12-01).
- **egui cannot draw a colour glyph, and a font setting cannot change that.** epaint 0.35 fills a glyph's outline white into the font atlas and tints it with the text colour, so a COLR, SVG or bitmap emoji font comes out flat or not at all. Colour emoji are painted *over* the text by `hs_ui::emoji`, an egui plugin's `output_hook` (ADR-037, FEAT-0147); don't try to register an emoji font as a fallback instead.
- **A glyph's `chr` is the first character of its cluster, not its own.** egui keeps one glyph per character, but when the shaper answers a cluster with several glyphs each gets the cluster's first character: a joined family's three people all say "man", and a heart's U+FE0F says "heart". Reading `row.glyphs[i].chr` to find emoji drew three men and never saw a U+FE0F. Take the characters from `galley.job.text`, row by row (`glyphs.len()` characters, plus one for `ends_with_newline`). An elided galley is still its text's start; only the overflow character that ends its last row (`job.wrap.overflow_character`) is not in the text, so take one character fewer there. A row that does not match is left alone rather than read from `chr`. Found in the running app, the elided case in review (FEAT-0147).
- **A text field's galley is its whole document: work per galley must not be work per emoji picture.** The first cut of `hs_ui::emoji` rasterised a picture for every emoji in a galley when it first saw it. A long note is one galley, so off-screen emoji were decoded and scaled on the UI thread, and enough of them filled the atlas, which emptied itself, filled again and asked for another frame, for ever. Lay a galley out once (which emoji, where, which glyph), make pictures only for quads inside the clip, never empty a full cache every frame, and when a picture cannot be had leave the text untouched rather than hide the outline. Also: a selected label gets a new galley address every frame (`paint_text_selection` copies it), so anything cached by galley address is a miss per frame there - keep the per-galley pass cheap and cache the shaper's answers by string. Found in review (FEAT-0147).
- **A texture made in `output_hook` misses its own frame.** `Context::end_pass` takes the textures delta *before* it calls the plugins, so a texture allocated or updated in the hook is delivered with the next frame while this frame's shapes already use it. Take the delta again at the end of the hook and append it to `output.textures_delta` (`hs_ui::emoji`, with a test).
- **Hide a glyph by collapsing its quad, not by making it transparent.** A text shape's `override_text_color` repaints every glyph vertex at tessellation, so a vertex made transparent in the galley comes back coloured. Put the glyph's four vertices (`first_vertex..+4`, only when its `uv_rect` is not nothing - a blank glyph has none and `first_vertex` points at its neighbour's) on one point.
- **Selectable rows and labels grow 1 px a side on hover, with expansion
  at zero.** egui 0.35 sizes a button's inner margin as `button_padding +
  expansion - bg_stroke.width` for its state, and a selectable button
  (`Button::selectable`, `ui.selectable_label` / `selectable_value` /
  `toggle_value`) draws no frame while inactive - so the theme's 1 px
  inactive stroke is subtracted but never drawn, and the item jumps to full
  size under the pointer. Zeroing `expansion` cannot fix it. Use
  `hs_ui::form::selectable_label` / `selectable_value` / `toggle_value` /
  `add_selectable`, which draw with no inactive stroke (owner's report,
  2026-11-07: Containers, Redis, NoSQL).

- **A label sits high beside a text field in a `ui.horizontal` row.** egui
  fixes a horizontal row's height from `spacing.interact_size.y` when the
  row opens; a `form::line_edit` is taller (FIELD_MARGIN), so the label is
  centred on the old, shorter row. Setting `interact_size.y` inside the
  closure (`match_field_height`) is too late. Fix: open the row with
  `form::centred_row` / `centred_row_wrapped`, which set the height first
  (CR-0061; owner's report: "main." and "Script" in the table designer).

- **A focus request made in the frame of a click loses to the click.** egui hands the clicked widget the keyboard focus when the frame ends, after any `request_focus` the same frame made. The SSH sidebar's row click set a flag the shell read in that very frame, the row kept the focus and typing went nowhere - though the same flag set by an open request (a frame later) worked. Keep such a request alive for two frames (`focus_term: u8`), or make it from the next frame (CR-0048, 2026-11-05).
- **`ConnIcon.image` is a `&'static str`**: it names a vendored logo, never a picture loaded at run time. A repository's uploaded icon (a `bytes://` URI made per session) cannot ride on a `ConnIcon`; keep it beside the icon and choose the row helper by it - `list_row_image` with the picture, `conn_list_row` with the `ConnIcon` - and in `tab_icon_uri` prefer the picture over `ConnIcon::uri()` (CR-0047, 2026-11-05).
- **A label in an `egui::Grid` row is drawn at its own height.** A grid row is as tall as its tallest cell, and each cell starts at the row's top, so a plain label beside field-height inputs sits high, and so does a small button. Give the label a field-height cell with a centred layout (or use `form::label` in a `form::field_grid`), and use the field-height `form::button` beside fields (BUG-0058, 2026-11-09).
- **A `ScrollArea` is never shorter than 64 px unless told.** `min_scrolled_height` defaults to 64, so in a short panel a scroll area given less takes 64 anyway and spills over whatever is laid out below it - the debug console's output ran under its evaluate field. Set `.min_scrolled_height(0.0)` on a scroll area that shares a short space with a row under it (BUG-0055, 2026-11-09).
- **A hidden `egui::Panel` drawn at `exact_size(0.0)` forgets its width.** Hiding a column by showing it at size 0 stores 0 as the panel's size, so when it is shown again it clamps to its minimum and the user's drag is lost. Skip `Panel::show` while the column is hidden; egui keeps the stored width for the id until it is shown again (BUG-0054, 2026-11-08).
- **`ui.put` inside a painted button moves the row's cursor.** Home's toolbar buttons are painted on an `allocate_exact_size` rect; placing the name under the glyph with `ui.put(text_rect, Label)` allocated that rect in the parent too, so each next button started after it and the row stair-stepped down the page. Paint text inside a painted control (`painter().layout_job` with `TextWrapping { max_rows: 1, overflow_character: Some('…') }` for a truncated line), never place a widget there (CR-0038, 2026-11-05).
- **`split_for_assistant` hands back a child `Ui` whose clip rectangle
  *excludes* the assistant's column.** Drawing the column through that
  child (`child.new_child(...)` with the panel rect) clips every pixel
  of it away: the toggle lit up, the content narrowed, and the column
  stayed empty (Git activity, 2026-10-30, two rebuilds to see it). Keep
  the outer `Ui` (`let outer = ui; let ui = &mut content;`, as the
  terminal does) and make the column's child from `outer`.

- **egui's file loader does not take a bare path, and a `file://` URI
  with a `?v=` query is not found either.** Both drew the "could not
  load" warning triangle in place of the uploaded repository icon
  (2026-10-29, twice on screen). What works is what the API tool's home
  icon does: read the bytes and `ctx.include_bytes("bytes://…", bytes)`
  once per (path, modification stamp) - `hs_ui::icons::image_uri` keeps
  the set of names it has registered so an unchanged file costs a `stat`
  per frame and nothing more.

- **A `right_to_left` scope beside other widgets on one `horizontal`
  row gets only the width that is left**, and in a narrow column that
  is less than its button needs: the commit box of the Git activity
  drew "Push After Commit" and "Commit 2 file(s)" on top of each other
  (2026-10-29, seen on screen). Put the right-aligned control on a row
  of its own, or measure before deciding they fit.
- **Switching workspaces must park the live `TabSpace`, not rebuild
  it.** Dropping the space drops every tool: the browser's session, an
  SSH shell, a database connection - and "switch back" rebuilt fresh
  copies from the saved layout that all had to log in again (owner's
  report, 2026-10-29). Parking needs tab ids that are unique across
  spaces (`NEXT_TAB_ID` is process-wide; `TabSpace::new` no longer
  counts from one), because the browser host, the open-tabs registry
  and the thumbnails all key on the id. A parked browser tool keeps its
  hub entry (its `Drop` is what removes it), so the host hides its views
  rather than destroying them.

- **Shell (2026-10-15).** The first tab of an activity becomes its home tab (`TabSpace::open` asks first). A dashboard home draws whatever it was given, so an `OpenTool` request into an activity the user had never opened was silently dropped ("View Logs" showed the Logs dashboard, not the source). `open_tool_in` now lets the first tab be the dashboard and opens a working tab beside it. Test cross-tool handoffs against a fresh workspace.
- **Theme.** `Theme::apply` used to call `ctx.set_visuals`, which writes only the visuals slot of egui's current theme. With `ThemePreference::System`, Windows 10 reports the theme after the first frame, egui switched to default light visuals, and a saved dark scheme looked lost. Use `hs_ui::theme::install`. Pin the preference with `ctx.set_theme` and fill both slots with `set_visuals_of`. Never call `set_visuals` directly.
- **Mandatory tabs.** Home and Settings are pinned tabs (`app::MANDATORY`). They're stripped from saved layouts and re-created by `ensure_mandatory_tabs`. Anything that counts, closes, or unpins tabs must skip them.
- **Tab titles.** `title()` is asked every frame and gets no `Services`, so `Action::SetTitle` is overwritten the moment it lands. A tab whose label comes from a stored profile must keep the name in its own saved state.
- **`hard_right` is only for toolbars.** `hs_ui::toolbar::hard_right` draws into a corner the shell reserves in `ui.data`. Called anywhere else (for example a settings form right-aligning Remove), it draws into the wrong toolbar and lays out the page around a widget that isn't there. The symptom was the Project List card rendering as an empty rectangle. The shell now clears the marker after each toolbar, so a stray call falls back to inline layout. Use a plain `with_layout(right_to_left)` in forms.
- **`hard_right` in tool toolbars.** The shell uses `horizontal_wrapped`, so a bare `with_layout(right_to_left)` in a hard-right group only gets the width left on the current row. The AI assistant control vanished first in a narrow window. Use `hs_ui::toolbar::hard_right`.
- **Panel width.** Tie `size_range`'s upper bound to `available_width()` and give way below a floor. Three stacked minimums (props + source + assistant = 800 px in the diagram editor) left the canvas at zero.
- **`horizontal_wrapped` and frames.** It wraps on the size a widget reports before drawing, so a row of `egui::Frame` cards runs past the panel. A nested `Ui` in a horizontal layout is unbounded too. Give the column a real width with `set_width` and compute the columns yourself: `floor((w + spacing) / (card + spacing))`. `ui.horizontal` centres items vertically, so unequal-height cards stagger. Use `horizontal_top`.
- **Escape drops focus.** egui drops keyboard focus on Escape before the tool runs, even when the tool consumes the key (closing a completion list). Request focus for the editor again after handling it.
- **`request_focus()` every frame** re-grants focus, and the field then never reports `lost_focus()` after Enter. Request it once, when nothing else has focus. If a prompt does keep re-requesting it (so the field survives a click elsewhere in the modal), read `lost_focus()` *before* the `request_focus()` call in that frame: the Git Files prompts had the calls the other way round and Enter did nothing while the button worked (FEAT-0102, 2026-11-05).
- **Plurals.** Fluent `[one]` selectors don't match string arguments. `I18n::t_args` passes canonical integers as numbers, so "1 row" and "1 tab" work. Non-canonical text ("007", "0.12.1") stays text.
- **Double layout passes.** egui lays a frame out twice when a panel's size changes (`request_discard`). `Response::clicked()` is pointer state, so the second pass sees the same click. A detail block that appears on a click therefore receives that click. Selecting a Compose project ran `config`, and the same path on the container list would have reached Remove. Store `ui.input(|i| i.time)` when the selection changes, and refuse verb clicks while it matches. Any pane where selecting a row reveals buttons needs this.
- **Buttons that re-fill their own input** (assistant quick actions) fire twice. Dedupe by `ui.input(|i| i.time)`, which is the same value in both passes. Key events don't repeat. Clicks do.
- **Output belongs to what produced it.** The Compose output block survived a selection change, so one project's `config` appeared under the next. Clear output when the selection changes.
- **Drag thresholds.** `Response::drag_started()` fires only once the pointer passes egui's drag threshold. `interact_pointer_pos()` is then a few pixels from where the button went down. Hit-test grips and handles with `ui.input(|i| i.pointer.press_origin())`. Otherwise an edge drag reads as "move". The same applies to range selections on a strip (`tool-graphics::crop_overlay`, `tool-logs` chart).
- **Never nest context locks.** `ui.data_mut(|d| … ui.input(|i| …))` takes the write lock twice. In a debug build epaint panics after ten seconds ("Failed to acquire RwLock write"). Read `ui.input` into a local first, then call `data_mut`.
- **Double-click tests.** `egui_kittest` synthetic clicks (and raw pointer events) never form a double-click. Cover double-click paths in the running app.
- **Colour blending.** `Color32` is premultiplied. Composite with `base * (1 - a) + over`, not `base * (1 - a) + over * a`. The old `hs_term::widget::blend` dimmed overlays twice, leaving selection and search hits barely visible (fixed 2026-10-16).
- **Caching derived data.** An immediate-mode `ui()` that recomputes each frame hides until data grows: `layout_approx` on a 500-node diagram, a Myers diff of two pasted configs, a regex with a 4 MiB DFA budget. Cache on a hash of the inputs (`diagram::fingerprint`, `input_key`). Test with a large document.
- **Icons.** Check a Nerd Font glyph by looking at it. The codepoint being in the font says nothing about the picture. `U+EBCA` is a cube in JetBrains Mono, not a terminal. `U+E7B0` is a thin unrelated mark, not Docker. Run `scratchpad/collide.py` before choosing a glyph, then look at the result. Use the glyph checks on screen before shipping.
- **Shortcuts and text input.** `egui-winit` turns Ctrl+V, Ctrl+Shift+V, Shift+Insert into `Event::Paste` and Ctrl+C/X into `Copy`/`Cut` before key handling. Never bind them as shortcuts. The Markdown preview is Ctrl+Shift+M for that reason.
- **Global shortcuts win over tool keys.** `run_action` forwards unknown action ids (`file.save`, `file.open`) to the active tool's `run_command`. A tool must not handle the same combo itself.
- **Right-click copy/paste** must work in the terminal and every text field we draw, per the PuTTY convention.
- **Ctrl+Shift+Enter in wrapped text fields** is unreliable with egui. Test it in the running app.
- **Text fields inside an `egui::Grid` collapse.** `TextEdit::desired_width`
  is only a wish: inside a grid cell the leftover width is tiny and every
  key and value renders as an ellipsis. Measure the row once
  (`ui.available_width()`) and place each field with `add_sized`, the way
  `hs_ui::kv_editor` does. The `.env` editor shipped with this bug and was
  caught on screen, not by a test (2026-10-31). Met again in the table
  designer's column grid (FEAT-0103, 2026-11-06): read this entry first.
- **A new `Buffer` under an old `EditorView` draws stale lines.** The view
  caches per-line spans by buffer version, and `Buffer::from_text` starts
  its versions again, so swapping the buffer leaves the old layout on
  screen - the table designer's script panel showed one character of the
  new script. Make a new `EditorView` with each new document, as the query
  tabs do (FEAT-0103, 2026-11-06).
- **Fixed slots in a row.** Two ways to reserve width, both with a catch.
  `allocate_ui_with_layout` allocates only what the child *used*, so call
  `ui.set_min_width(w)` inside it or the slot collapses to the content
  (the snippet list's name and language columns). An empty slot made with
  `add_space(w)` is `item_spacing.x` narrower than a widget of width `w`,
  so add that gap too, or the column after it shifts on the empty rows
  (the `.env` editor's Show/Hide). A slot narrower than the widget it
  holds just grows, which breaks the alignment the slot was for.
- **Vertical centring in a row.** A cell laid out with `ui.horizontal`
  hugs its content and sits at the top of a taller row. Give the cell the
  row's height and centre it:
  `allocate_ui_with_layout(vec2(w, ROW_H), Layout::left_to_right(Align::Center), ..)`
  plus `ui.set_min_height(ROW_H)`.
- **A `TextEdit` in a wrapping row does not ask for its own width.** It
  takes what is left, so after a full-width allocation (a toolbar row
  break) it collapses to a sliver and the widgets after it wrap on top of
  it - which looks like controls drawn over each other, not like a
  layout that ran out of room. `add_sized` does not help: the field is
  still measured against the space left. Draw the strip in its own
  `allocate_ui_with_layout` after the break. Terminal find bar,
  2026-11-03 (CR-0027).
- **`hard_right` measured the corner against `min_rect`,** which by the
  time a tool's toolbar ends is every row its buttons took - so the AI
  Assistant centred *between* the rows on any toolbar that wrapped. The
  corner is one row tall (`interact_size.y`); the strip's height is not
  the row's. Found in Logs, 2026-11-03 (CR-0027).
- **A `LayoutJob`'s colours survive `add_enabled(false, ..)`.** egui dims
  a widget by multiplying the *style's* colours, and a job carries its
  own, so a disabled button drawn from one keeps a bright icon. Build the
  muted job yourself (`toolbar::btn_enabled`). 2026-11-03.
- **A `Grid` centres each cell in its row** (`Align2::LEFT_CENTER`), so
  nothing you do to the *label* cell can line it up with a control that
  shares its row with a description: the row is as tall as the stack and
  the label lands in the middle of it. `add_sized`, `allocate_space` and a
  `new_child` on the returned rect all come out at the same place, because
  the grid has already aligned the cell before you see it. Put the
  description on its own row (`form::field_hint_row`) and the row is a
  field tall again. Found on the Automation Run tab, 2026-11-03 (CR-0026).
- **An `egui::Panel` remembers the size its *content* produced, not the
  size it was given, so content that under-fills ratchets the panel
  smaller every frame.** In `egui` 0.35's `panel.rs`, `show_inside_dyn`
  computes `shifted_outer_rect` from the panel's own rect and then
  shadows it with `inner_response.response.rect` before storing it as
  `PanelState`. The stored size therefore follows the content. The
  editor's debug panel lost about 3 px per repaint and settled at its
  content's minimum of ~121 px; because a repaint happens on every mouse
  move, it read as the panel resizing itself whenever the pointer moved,
  and any size the user dragged was eaten within a second. The fix is on
  our side: `ui.set_min_height(ui.available_height())` as the content's
  first call, so the content rect equals the panel rect and there is
  nothing to ratchet. This is why the shell's sidebar and dock never
  showed it - their content fills the space already. Feeding
  `default_size` from stored state does **not** help, because
  `outer_size()` prefers the persisted `PanelState` over the default
  (BUG-0037).
  **Fill it to a whole pixel, and lay a footer out bottom-up.** Two
  follow-ups (BUG-0051): `set_min_height(available_height())` let the
  stored size come back 1/32 px taller every frame (egui's layout grid
  rounds up), so the panel crept over the editor at about 2 px a second
  while open - floor the height and set it as both the min and the max.
  And a scroll area above an input row must not reserve a guessed height
  for the row (the console took 26 px for a 32 px field, and the panel
  grew to its 600 px ceiling): put the row in a `bottom_up` layout first
  and let the scroll area fill what is left. A bottom panel's ceiling is
  relative to the window (`bottom_panel_max`), never a fixed 600 px.
- **A Phosphor glyph inside `RichText::monospace()` draws as an empty
  box.** The monospace family has no icon glyphs, so the debug panel's
  Variables tree showed a tofu square where its expand caret should be
  (found on the BUG-0051 screen check). Put the glyph and the monospace
  text in separate runs of a `LayoutJob` (glyph in the body font), or in
  separate widgets; never `format!("{icon} {name}")` into a monospace
  label.
- **The resize handle is a row below the line you can see.** Measuring
  the separator in a screenshot and dragging from that row selects the
  text underneath instead; the grab area centre was one pixel lower
  (`631` drawn, `632` grabbable). Drag a row or two into the panel.
- **A panic on the UI thread looks like a hang, not a crash.** eframe's
  event loop dies while the window stays on screen, so the app reports
  `Responding = False` at **near-zero CPU** with no dialog and nothing in
  the log past startup. Low CPU is the tell: a layout or repaint loop
  burns a core, a panic burns nothing. `Get-Process HyperStack |
  Select-Object Responding, CPU` separates the two in one command, and an
  A/B against an older `target/debug/HyperStack.exe` says at once whether
  it is yours.
- **`CollapsingState::body` may only be called on a vertical `Ui`.** It
  indents, and `Ui::indent` opens with
  `assert!(self.layout().is_vertical())`. `hs_ui::reorder::Reorder::row`
  runs its closure inside a `ui.horizontal`, so a collapsing header built
  by hand in a reorderable list must wrap itself in `ui.vertical` first.
  `CollapsingHeader::show` never trips this because it makes its own
  vertical child - which is why swapping one for the other to host a
  picture froze the Scratchpad (BUG-0040, shipped in v0.115.0).
- **A detail pane drawn from a draft closes by clearing the draft, not
  the selection.** Settings panes draw their detail form while
  `state.<thing>_draft` is `Some` and highlight the list row from
  `state.<thing>_selected`. A Close button that clears only the
  selection leaves the form on screen and reads as a dead button; Save
  looked right because it cleared both. The draft is also mutably
  borrowed across the section closure, so the clear cannot be done
  inline - set a local `close` flag and act on it after the closure, as
  the credential and repository forms do (BUG-0037).
- **A bar with no `Frame` sits flush against the pane edge.** The
  editor's find bar wraps itself in
  `Frame::new().fill(theme.gutter_bg).inner_margin(Margin::symmetric(8, 6))`;
  the go-to-line bar beside it had none, so its label touched the left
  border. Bars that appear in the same place want the same frame.
- **A header band painted to the clip edge spills out of its card.**
  `table::begin_header_band` took the band's right edge from
  `ui.clip_rect()`, which inside a `form::section` card is the whole
  pane, so the Devtools Hashes and Cron tables' accent band ran past the
  card to the window edge. Bound it by `ui.max_rect()` as well: the clip
  edge only matters for a table that scrolls sideways.
- **`Reorder::row` centres its grip on everything the closure drew.**
  An open collection or folder draws its children inside the row, so
  the grip slid down beside them. A row that opens below itself uses
  `Reorder::group_row(ui, i, head_h, …)`, which centres the grip on
  the header's `head_h` only.
- **A `DataTable` with no columns still drew its header band** - a bare
  purple bar under NoSQL's "No documents". `DataTable::show` now
  returns early with no columns.
- **A glyph in a menu item or dialog button changes its accessible name.** `egui_kittest` finds widgets by their accessible name, which for `ui.button(format!("{icon} {label}"))` is the whole text, glyph included - so adding glyphs to `hs_ui::row_menu` and `hs_ui::dialog` broke the tests that looked those buttons up by their label (CR-0063, 2026-11-07). Draw glyphed items with `form::menu_item` (menus) or `form::sized_button` / `form::button` (dialog buttons), which set the accessible name to the plain label, so tests and screen readers read the label alone.
- **`dialog::confirm` owns the glyph; a caller that passes one gets two.** When `confirm` started adding the glyph to its OK / Cancel labels, callers that already passed `format!("{TRASH} {label}")` drew a double glyph. Pass plain labels; `confirm` decides the glyph from the verb (`plain_confirm_labels_get_the_dialog_glyph`, `confirm_labels_never_carry_two_glyphs`) (CR-0063, 2026-11-07).
- **`tab_icon_uri` and `image_uri_name` are called every frame.** The tab strip and the Open Here cards ask each tab for its picture on every frame; a tool that answered by reading the saved entries (or stat-ing the icon file) did disk I/O per frame. Compute the URI once per change to its inputs - the Git tool keys it on the repository id and `hs_core::git_repos::icon_generation`, which is bumped whenever a saved entry or its icon changes - and return the cached string (BUG-0048, 2026-11-07).
- **A button in a narrow `horizontal_wrapped` row wraps its own text.** In the Identity item column, "Open in Admin Console" came out one letter per line: when the row's leftover width is small, egui wraps the button's label before it wraps the row. A row of verb buttons sets `ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend)` at its top, so each label stays whole and the row moves the button down instead (2026-11-14).
- **What is left beside a `Panel::right` is not clipped to itself.** Identity's user list drew its table at the columns' natural width and painted straight under the item column on the right, because the remaining `ui` after `Panel::right(..).show(ui, ..)` keeps the parent's clip rect. Clip it to `ui.max_rect()` and put the content in a `ScrollArea::horizontal`, so a wide table scrolls inside its own column (owner's report, 2026-11-14).
- **A `DataTable` inside a `Modal` collapses to its minimum widths.** Identity's save review drew Field / Before / After as three slivers: the modal has no settled width on the frames the table sizes itself. Facts in a modal are a `form::detail_table` (one line per field, "before  →  after") instead (2026-11-14).
- **A `DataTable` in a short pane ran past it: `egui_extras` never lets a scrolling table body go under 200 px.** `TableBuilder`'s `min_scrolled_height` defaults to 200, whatever height the table was given, so a table with more rows than fit in a 150 px pane claimed 237 px. Inside an `egui::Panel` that is worse than a clipped row: when a panel's content is taller than the panel's maximum, egui cuts the reported rect back to that maximum **from the wrong edge** (`set_rect_size` anchors the bottom of a bottom panel to where the overflowing content ended), so the parent is handed the panel's top 19 px and draws over it - the ETL canvas's status line had the list's rule through it. `DataTable` now sets `min_scrolled_height` to three rows and takes what its pane has above that (test `a_long_table_in_a_short_pane_stays_inside_it`). A panel that holds a table still needs a minimum that fits the table's least height (rule, heading, header, three rows), or the same overflow returns (BUG-0078, found on screen under FEAT-0140).
- **Never give a widget a minimum height inside what is left of a pane: lay it out so it cannot be pushed past.** The canvas was `allocate_exact_size(available.max(160))` with a status line under it; in a short window the 160 won and the canvas was allocated past the pane, over the panel below, and `painter_at(its own rect)` clips nothing then. The fix is structural: the part that must stay (the status line) is laid out first in a `Layout::bottom_up`, the flexible part takes exactly what is left, and the neighbour's maximum is capped so that what is left is never too little (`CANVAS_MIN` in `tool-etl/src/ui/page.rs`). A value shown in the part laid out first but known only after the flexible part (the zoom of a fitted canvas) is last frame's, with a `request_repaint` when it changed (found in review, FEAT-0140).
- **`Sense::click()` makes a Tab stop; the bare flag `Sense::CLICK` does not.** egui 0.35's `Sense` is bitflags: `Sense::click()` is `CLICK | FOCUSABLE`. A canvas that gives each node its own widget (so egui hit-tests it and a screen reader finds it by name) must use `Sense::CLICK`, or every node on screen becomes a Tab stop and the keyboard wanders through 2,000 of them. The canvas itself is the one focusable widget (`click_and_drag`), and because a node senses clicks only, a drag that starts on a node still reaches the canvas and pans (checked on screen with Tab, FEAT-0140).
- **Wheel and pinch: gate on `response.contains_pointer()`, not on `hover_pos` inside the rect.** `pointer.hover_pos()` filtered by `rect.contains` ignores layers, so a canvas panned behind the command palette while the wheel scrolled the palette's list. `contains_pointer()` is true only when the pointer is over the widget on the top layer under it - and stays true over the widget's own children on the same layer, which `hovered()` does not (found in review, FEAT-0140).
- **Hover must not thicken a painted line either.** The rule that hover never grows anything covers hand-painted strokes: a hop drawn 2.5 px wide under the pointer and 1.5 otherwise is the same fault as a row that grows. The hop's tooltip says what it is; its stroke stays (UI audit, FEAT-0140).


- **Two writes of one file must never run together.** `storage::write_atomic` writes to `.<name>.tmp-<pid>` and renames it: one temporary name per target. While every write was on the UI thread that was safe by accident; the moment a write moves to the blocking pool, a second one of the same file can open the same temporary file. Whatever moves a write off the UI thread keeps that file's writes in a line - the shell's `Saver` queue for the layout, the window and the settings; in the Editor a process-wide list of the files being written (`WriteMark`), because one file can be open in two tabs; a lock in `Services::save_settings` (BUG-0091, BUG-0085).
- **A `Drop` that ends a child process must do it in place at exit.** Ending a followed command on a thread keeps a closed Logs tab from holding the window, but the app leaves through `std::process::exit`, which cuts a just-started thread off - and the child outlives the app, the bug of 2026-10-25 back again. `hs_core::runtime::shutting_down()` is set before the tools are dropped; a `Drop` checks it and kills in place then (BUG-0087).
- **`kill -9 0` ends the caller's own process group.** A test that wants "a process that cannot be ended" must not reach for pid 0 on Unix. The End Process test ends a child it started and stops there.
- **An async list is empty before it is read, which is not "there is nothing".** The Scratchpad's "No notes yet" showed for the moment before the first walk came back. An empty state is drawn only after an answer has been applied; before that the line says the list is being read (BUG-0090).
- **A list read off the UI thread is a walk behind, and code that writes from it must not be.** With the Scratchpad's walk on the blocking pool, a drag built the order it saved from lists that the last walk had filled: a second drag made before the walk came back wrote an order without the first one in it. An action that changes the folder's structure reads it back in place (`rescan_now`); only what runs unasked and often - the timer, the rescan after a save - goes to the pool, and a new `Offload` replaces the one in flight so an older answer is never applied over a newer one (BUG-0090, found in review).
- **What is drawn from a list is built when the list changes, and the change needs a number, not a guess.** The S3 object list made its rows, five strings a row and an icon a row on every frame; the Database schema tree copied every loaded object and built itself under the shared lock; the palette built every command, tab and file entry while it was open (BUG-0094, BUG-0088, BUG-0093). Each is kept now and built again on a change. For data another thread replaces, the change is a revision counter moved at every write to it (`objects_rev`, `nodes_rev`) - never the buffer's address or length, which a freed and reallocated list of the same size repeats. Where the state can be made new again (a reconnect), take the number from one counter for the whole app, or a fresh state starts counting from the numbers the old one used. For a question to the disk an immediate-mode screen asks every frame - is there a `.git`, what does `workspaces.toml` say - keep the answer a second (`hs_core::kept::Kept`) and forget it in the write that changes it (BUG-0089).
- **A pane that waits must be woken, not ask for frames on a timer.** Three places that waited for the shell list asked for a repaint every 100 ms until it came (`request_repaint_after`). In the app that is only wasteful; in a test it is a failure that comes and goes: `Harness::run` steps until no repaint is asked for, and gave up ("exceeded max_steps") on the one run in which the detection was slower than the test - an existing Settings test, green three gates in a row and red on the fourth. Whatever finishes the work wakes the UI once: `AppRuntime::offload` does it for the blocking pool, `hs_term::shells::wake_when_found` for the shell detection (BUG-0096, found by the gate).
- **A frame is not on screen until it ends.** To show "Loading" before work that must hold the UI thread, drawing the line and doing the work in one frame shows nothing: the window still has the frame before. Say it (frame 1), draw it (frame 2), do the work (frame 3) - the Browser's web view, a workspace switch (BUG-0095, BUG-0091, found in review).

## Tool-Specific: Terminal and Editor

- **A `OnceLock` filled on a background thread still blocks whoever asks for it first.** `hs_term::shells::profiles()` is `get_or_init`, and the detection behind it runs `wsl.exe`; prefetching it on a thread at startup only helps a caller that comes later than the thread finishes. A Terminal tab restored at startup came 536 ms too early (BUG-0092). The UI thread asks with `ready()` - `get()`, never `get_or_init` - and draws a waiting line until there is an answer.
- **Starting a shell is not a quick call.** Opening a pseudo-terminal and creating the process took 0.5 to 1.2 s here, and `TerminalTool::start` did it on the tab's first frame, so opening a shell stopped the whole window (BUG-0083). It belongs on the blocking pool with a slot the worker fills (`local_pending`, taken by `drain_local`), exactly as a pod's shell already had (`cluster_pending`); everything that waits for the shell - a pending command, the keyboard focus - was already written to wait.
- **The terminal's cells carry zero-width characters apart from the cell's own.** alacritty keeps a combining accent, a U+FE0F or a joiner in `cell.zerowidth()`, not in `cell.c`. The widget drew `cell.c` alone, so an accent typed as a combining mark vanished, "warning sign + U+FE0F" stayed a text symbol and a joined emoji came out as its parts. The run's text now takes the riders too (FEAT-0147).
- **`hs_core::paths::background_command`** is required for any internal command (see Windows section).
- **Locale parse errors** are silent unless the gate runs the locale test (see Patch Scripts).
- **`egui_kittest` (`crates/hs-editor/tests/view.rs`)** covers mouse paths headlessly. Use it alongside the running-app check.

## Tool-Specific: Databases (tool-db)

- **Postgres cancel.** A cancel request issued when a row limit is reached must be awaited before the next statement, or it can cancel that statement. Inside a transaction block it aborts the transaction, so the rest of the result must be read and dropped instead.
- **MySQL `KILL QUERY`** goes out and is awaited before draining the result.
- **Postgres `simple_query`** returns every value as server text (the psql form), which is what the grid wants. Column types come from a separate prepare, used only for alignment and unquoted numbers.
- **Transaction detection.** `driver::tx_effect` (the BEGIN/COMMIT text classifier) can't see a block opened by a function, closed by a failed statement, or left by `ROLLBACK TO`. Postgres and MySQL ask the server after each statement (`probe_in_tx`: `now() <> statement_timestamp()` / `25P02` on Postgres, `@@in_transaction` or the performance-schema row on MySQL). Keep the classifier only as fallback.
- **MySQL/Postgres in tests.** Container-backed driver tests run only when the integration environment variable is set.
- **MySQL ignores a column-level `REFERENCES`.** `parent_id int references parent(id)` parses and is silently dropped, so InnoDB creates no constraint and nothing shows in `key_column_usage` - the FK badge and `table_schema`'s foreign keys both come back empty. Only a table-level `FOREIGN KEY (...) REFERENCES ...` creates one. PostgreSQL and SQLite honour the inline form, so a test written against them passes there and quietly tests nothing on MySQL; `tests/drivers.rs` had exactly that for months, unnoticed because its live servers were not running. Found 2026-10-31.
- **SQLite reports no NOT NULL on a rowid alias.** `pragma_table_info` leaves `notnull = 0` for an `INTEGER PRIMARY KEY`, because the column is a rowid alias rather than a declared constraint. Postgres and MySQL both report a key column as `NOT NULL`, so comparing a SQLite schema against either made *every* primary key read as a difference. `table_schema` records a key column as `NOT NULL` whatever the pragma says. Found in phase H, 2026-10-31.
- **SQLite keeps `AUTOINCREMENT` only in the stored DDL.** No pragma reports it; read it from `sqlite_master.sql`, and accept it only on an `INTEGER PRIMARY KEY`, which is the only place SQLite allows it. A composite key is never one.
- **MySQL stores a string default unquoted.** `information_schema.COLUMNS.COLUMN_DEFAULT` gives `abc` for `DEFAULT 'abc'`, so writing it straight into generated DDL emits an identifier, not a string. Quote anything that is neither numeric nor flagged `DEFAULT_GENERATED` in `EXTRA`. The driver also decodes NULL and the empty string alike, so an empty default cannot be told from none.
- **Composite keys and index columns need an explicit order.** Postgres `indkey` is an array: join it with `unnest(…) WITH ORDINALITY` and sort by the ordinality, or a two-column key comes back in catalog order. MySQL has `STATISTICS.SEQ_IN_INDEX`; SQLite's `pragma_table_info.pk` is the 1-based position in the key, not a flag.
- **IBM's Db2 ODBC registration points at a file the package lacks.** `db2cli install -setup` (both v12.1.4 and v11.5.9 of the zip-only "IBM Data Server Driver for ODBC and CLI") registers `bin\db2clio.dll`, which neither package contains, so every ODBC client gets `IM003 ... system error 126`. Point the driver's `Driver` and `Setup` values at `bin\db2app64.dll`. Run the `db2cli` you mean by its full path: from a second unpacked copy, a bare `db2cli` is the first one on `PATH`, and it re-registers the old copy. Found 2026-11-01.
- **Db2 over ODBC failed on this machine with both driver releases, and the fault was the driver, not ours.** The default `SERVER_ENCRYPT` login fails with `SQL1042C`; `Authentication=SERVER` logs in, but then every result returns negative length indicators (a 32-bit `SQLLEN`), and odbc-api panics on the first one. `db2cli.exe validate -connect` works throughout. Check a driver with a second ODBC client before debugging our code: .NET's `System.Data.Odbc.OdbcConnection` from `pwsh` fails identically ("Arithmetic operation resulted in an overflow"). The driver's own diagnostics come from a `db2cli.ini` with `[COMMON] DiagPath=... DiagLevel=4` in a folder named by `DB2CLIINIPATH`; here they showed `sqlcode -1042`, reason 205, in `SQLEXSLC`, the client side of the encrypted login. Found 2026-11-01 (Windows 10.0.26300).
- **A panic inside odbc-api ends the ODBC thread.** odbc-api panics on data a driver should not return (the negative indicators above). The session's thread runs every job, so an unguarded panic killed it and the tab only said "the ODBC connection is closed". `driver::odbc::guarded` turns the panic into that statement's error. Found 2026-11-01.
- **Oracle cannot cancel PL/SQL over ODBC.** `SQLCancel` stops a running `SELECT` but not `BEGIN DBMS_SESSION.SLEEP(20); END;`, which runs to the end. A cancel test needs a long query, such as a three-way cross join of `all_objects`. Found 2026-11-01.
- **Foreign keys must be matched on columns, not names.** SQLite does not name them at all (the pragma gives an `id`), and two servers often name the same relationship differently, so a name-based compare reports differences that are not there.

- **SQL Server, Oracle and Db2 answer logins before they are ready.** Right after `docker start`, `sqlcmd` reports "Login failed for user 'sa'" and "Cannot open database" while `shop` recovers, Oracle says `ORA-12514` until `FREEPDB1` registers with the listener, and Db2 connects only once `TESTDB` is activated - minutes, not seconds. A readiness loop must probe the database itself (`state_desc = 'ONLINE'`, a `select 1 from dual` through the service, `db2 connect to testdb`), not the port (2026-11-06). The bench kit now lives in the repository under `bench/` (CR-0095): its healthchecks for these three do exactly that, and the passwords are only in the gitignored `bench/.env`, never in a committed file.

- **`Arc<T>` does not serialise without serde's `rc` feature.** Sharing the catalogue as `Arc<Catalog>` (BUG-0088) broke `serde_json::to_string(&catalog)` where it is written to its cache file; pass the value itself, `&*catalog`, rather than turning the feature on for one call.

## Tool-Specific: Logs (tool-logs)

- **Logs with a Searcher.** `has any tool seen this?` goes through `hs_core::search`. Tools implement a `Searcher` over their own store, registered by the binary. Neither side learns the other's schema.
- **Excluding a source vs skipping a searcher.** `ask_all(skip)` drops a whole searcher. `Query::exclude` drops one source. The asking Logs tab needs the second. The first would stop every other Logs tab from answering.
- **Process-wide registries** make tests order-dependent. They pass with `--test-threads=1` and fail in parallel. Serialise with a test-only mutex guard held for each test body (`tool_logs::searcher`).
- **Hold tab records weakly.** Use `Weak<Mutex<Shared>>` in long-lived registries. A strong handle keeps a closed tab's record window alive for the whole session.
- **Histogram buckets** must follow the span, in round units. A fixed per-minute bucket is useless for a week (10 080 bars in 300 px). `chart::Bucket::pick` returns the smallest round unit under `TARGET_BARS`. A computed bucket like "37 seconds" makes the axis unreadable.
- **Time-range filters** replace the after/before chips. Two overlapping time windows combine with AND and filter to nothing, which looks like a broken feature.
- **Record identity.** A record is reached by line number, never by filtered position. The window drops old records, so a position means a different record later. `GOTO_MIME` scrolls to a line. `OpenRequest::File` would reopen the source and lose the place.
- **Logs over SSH** use `hs_ssh::SshClient::exec`. Wait on this path in the running app.
- **A path in a log line is relative, and `OpenRequest::File` resolves it against the process's working directory.** `PATH_LINE` captures the fragment the program wrote (`crates/hs-core/src/lib.rs`, `OrderSvc.java`), which is almost never resolvable from where the app happens to have been started. Open in Editor handed that over unresolved: the shell found no editor tab with affinity for it, opened a **new** one, and that tab failed to read the file - leaving a blank Untitled editor and a toast as the only clue, which reads as "the editor opened but nothing is in it". Resolve before opening (as written, then beside the log file, then under each saved project root) and say so when nothing matches, the way the terminal's `LinkTarget::Path` branch already does. **Beware when testing this**: a harness that starts the app from the repository root makes the relative path resolve by accident, so it looks fixed when it is not - launch with `-WorkingDirectory` somewhere else to see the real behaviour (BUG-0037).
- **A web server does not know a `.log` is text.** nginx out of the box and Python's `http.server` serve `app.log` as `application/octet-stream`, which is how a server says "I do not know", not "this is binary". The HTTP Server source's first rule (only `text/*` is read) refused every log on such a server. `octet-stream` is treated as no content type: the first 512 bytes are looked at, and a NUL refuses the file (`http::kind_of`). Found against a local server before it reached the owner's, whose Apache does say `text/plain` (2026-12-03, FEAT-0161).
- **The home tab of a dashboard activity is "empty" and must never take a source.** `state.spec.is_none()` is true for the Logs dashboard's home tab, so "open it in this tab when it is empty" set the source there, where `ui()` returns after drawing the dashboard: Add Source did nothing visible, and the source ran unseen. Ask `opens_in_new_tab(is_home, has_source)`; `uri_affinity` already refused the home tab for the same reason (BUG-0101, 2026-12-03).
- **An error sentence must not start with a URL.** Sentences are shown through `hs_core::fmt::sentence`, which capitalises the first letter, so "http://host/app.jar is …" became "Http://host/app.jar is …". Put the address last ("only text files are read: <url> is application/java-archive") - `transport_error` and `status_error` already start with words (2026-12-03).
- **The toolbar's status chip is not the place for a failure's sentence.** `status_label` puts `Status::Failed(e)` into the chip whole; a long one pushed the Format picker under the hard-right AI Assistant button. Where the pane has its own error state (the HTTP Server tab), the chip says Failed and carries the sentence as its tooltip. The other sources still put the sentence in the chip - worth the same change when one of them is next touched (2026-12-03).
- **Prepending records is growth the "new lines" counter sees.** `refilter` counts every increase of the filtered list as unseen lines when the view is not at the bottom, and Load Older both pauses the view and makes the list longer: 2,001 older lines read as "2001 new lines". `drain_older` sets `seen_len` past the list so the next refilter takes the longer list as seen. The Grafana source had it too (2026-12-03).
- **State that belongs to the file outlives the file when a tab reads another.** `start()` clears the window but not `paused`, which Load Older sets: picking another file of the same server after a Load Older opened it paused, with a "new lines" badge for its whole tail. `pick_http_file` clears it with the bookmarks (2026-12-03).
- **A tail can be cut between a record and the JSON trailer written after it.** The first whole line of the range then starts with that trailer, which has no record to join, and each Load Older left another such orphan at its seam while the line before it went without its fields. The orphan is a record with its own number until `Shared::heal_seam` gives it to the last line of the older page (2026-12-03, FEAT-0161).
- **"Stop" checked only while waiting lets a finished read through.** `or_stop` raced the request against the flag, so a read that completed between two looks at the flag was handed on although the tab had already picked another file - and the task then wrote the first file's lines and offsets into the window the second file had been given. The flag is read again when the request completes, and the first write into the window reads it under the window's own lock (the UI sets the flag before it resets the window). Found by review, 2026-12-03.
- **A cap decided once is not a cap.** `too_big` (a file over 32 MiB on a server without byte ranges) was worked out after the first read and never again, so a file that grew past it, or a server that stopped honouring ranges mid-follow, was downloaded whole on every poll. Anything that guards repeated work is checked where the work repeats (2026-12-03).
- **`resp.text()` on a refusal downloads the refusal.** An error answer can have a body of any size; 200 characters of it are quoted. Read a refusal's body with a cap (`body_up_to(resp, 4096)`), above all in a path that runs on every poll (2026-12-03).
- **A URL the user did not type can carry a sign-in too.** The form refused `user:pw@host`, but a listing's link and a redirect's address were taken as they came, and a picked entry's address is what the saved source keeps. `http::without_sign_in` is applied to every address that did not come from the form (2026-12-03).

## Tool-Specific: Containers (tool-containers)
- **"could not reach the engine" against a WSL host leaves three
  suspects** - `wsl.exe`, the distro name, `docker` on that distro's
  PATH - and the pane used to name none of them. A read error carries
  the exact command line now (`Command: wsl.exe -d Ubuntu-24.04 --
  docker ps ...`), which can be pasted into a terminal. The same
  profile the owner reported as failing (WSL, Ubuntu-24.04) lists 14
  containers here, so the next report needs that line.

- **Compose and the container list** share the verb-click risk (see Double layout passes under Shell and UI Layout).
- **Output must be cleared** when the selected item changes.

- **A "not yet" toast outlives the phase it waited for.** The Containers sidebar's saved entries answered a click with "opening is a later phase" long after Compose (phase 5) and manifests (phase 6) shipped, because nothing listed the toast as a loose end. When a click is deferred, file the item that removes the deferral at the same time, or the dead click ships as a feature (BUG-0046, 2026-11-06).
- **An SSH engine was never run anywhere.** `cli.rs` built SSH invocations with `remote_ssh` set and its doc said "the caller runs it through `hs_ssh::exec`", but no caller did: `run::output` refused them with `Error::Remote(<connection id>)`, so every SSH host failed with "this host is reached through 01M4…" and Test Connection refused up front. The runner is now installed by the binary (`hs_container::run::set_remote`, the SSH service's `Tunnels::exec`). A doc comment that says "the caller does X" is a claim to check with a grep, not a design (BUG-0070, 2026-11-20).
- **Over TCP the engine is remote but the client is local.** `docker -H tcp://host:2375 …` runs the `docker` on this computer, so a machine without Docker installed fails with "not found on PATH" against a perfectly good remote engine. The TCP form says so and warns when the client is missing; SSH needs nothing here (BUG-0070).
- **An SSH exec's status comes after its EOF.** `hs_ssh::exec` stopped at `ChannelMsg::Eof`, so the `exit-status` that follows it was dropped and every remote command looked like it exited 0. Read until `Close` (BUG-0070).

## Tool-Specific: Devtools and Previews
- **Jasypt sizes the salt and the IV to the cipher's block size.** `StandardPBEByteEncryptor` sets both to `getBlockSize()`: 8 for `PBEWithMD5AndDES`, 16 for `PBEWITHHMACSHA512ANDAES_256`. The tool used an 8-byte salt and a 16-byte IV for both, so nothing a Spring app encrypted would decrypt here, and its own round trip still passed. Test against known answers made by Java (`javax.crypto` with a fixed salt and IV reproduces jasypt exactly; a JDK is on this machine), never only against our own encrypt (BUG-0075, 2026-11-20).
- **A Markdown table is a block, not rows.** The preview drew each table row as its own `ui.horizontal` of quarter-width labels: no grid, no header fill, and the delimiter row's alignment (`Tag::Table(Vec<Alignment>)`) thrown away. Collect the whole table, size columns from their widest cell, and anchor each galley by its alignment (`job.halign` lays a centred galley out around x = 0) (BUG-0074, 2026-11-20).
- **A minifier is a claim that the text means the same afterwards, and for SQL the dialects do not agree on what the text is.** The first `minify_sql` collapsed white space outside what it took for strings and comments. Review found the cases where another dialect reads the same characters differently: `#` starts a comment in MySQL and is an operator or a temporary table elsewhere; a backslash before a quote ends a string in MySQL and not in standard SQL; `1--2` is arithmetic in MySQL and a comment elsewhere; PostgreSQL and T-SQL nest block comments, so a `--` comment holding `/*` cannot be turned into a block comment; `$tag$…$tag$` is a PostgreSQL string, `[my  col]` a T-SQL name, and `GO`, `\` and `DELIMITER` lines must stay lines. The rule the rewrite follows: wherever two dialects disagree about what a piece of text is, leave that text and its line break exactly as written. Every case is a test in `hs_core::fmt` (FEAT-0157).
- **Minifying XML by trimming text nodes changes mixed content.** `<p>Hello <b>world</b> again</p>` lost both spaces, because the tokenizer the prettifier uses trims a text node and drops a blank one. A minifier may drop only indentation - a text node that is nothing but white space and holds a line break - never inside `xml:space="preserve"`, and a `>` inside an attribute must not end the tag (FEAT-0157).
- **`serde_norway`'s `apply_merge` moves a key.** It removes `<<` with a swap, so the map's last key lands where the `<<` was. A converter that promises key order needs its own merge (`yaml::merge_keys`). And without any merge, `<<: *base` comes out as a key called `<<` (FEAT-0153, the second half found on screen).
- **A JSON writer turns infinity and NaN into `null` without an error**, so YAML's `.inf` and `.nan` have to be refused before serialising; and a YAML 1.2 writer leaves `yes`, `no`, `on` and `off` unquoted, which YAML 1.1 readers (SnakeYAML under Spring Boot, PyYAML, Ansible) read as booleans - `"country": "NO"` must come out as `country: 'NO'` (FEAT-0153).
- **A `{{reference}}` that fails to resolve must not fall back to its own text where the text is used.** `if let Ok(v) = s.expand(x)` kept the raw `{{wifi_password}}` and the QR code carried it, drawn as if all were well. A page that only shows text may fall back; one that encodes, signs or sends it must stop with the reason (FEAT-0155).
- **The test of an encoder is an independent decoder.** Finder patterns and sizes prove a QR code looks like one; `rqrr` reading every kind's saved PNG back to its payload proves it scans. A dev-dependency is cheap for that (FEAT-0155).
- **The Generators tab's state is not saved with the tab, on purpose:** it holds the passwords it generated. Adding it to `save_state` to keep a new generator's settings would write them to the layout file (caught while adding Lorem Ipsum, FEAT-0154).
- **Palette commands of an activity are listed only while one of its tabs is in front**, so `Devtools: QR Code` matches nothing from another activity; open the tool from the Devtools dashboard or sidebar.

## Tool-Specific: Graphics and Diagrams

- **Crop overlay drag.** Use `press_origin()` for hit tests, not `interact_pointer_pos()` (see Drag thresholds above).
- **Diagram layout and fingerprint** must be cached (see Caching above).
- **Diagram editor width** must respect the panel-width rule (see Panel width above).
- **ComfyUI `/object_info`** describes combo inputs three ways: `[[names], {}]` (classic), `["COMBO", {"options": [names]}]` (V3 schema, 2026), and `{"options": [names]}`. Read all three (`ai_local::combo_options`). Reading only the first returned an empty list and reported "ComfyUI has no upscale models" against a server that had them. The mock test answers in the V3 shape so the old reader can't return.

- **What leaves the tab is not the last render.** With the render on the blocking pool (BUG-0086), `current` is the last one that finished and can be a step behind the sliders; Save As, Make ICO and Convert to Icon take `current_now()`, which renders in place when a render is due or running. And **a picture decoded off the UI thread is not there on its tab's first frames**: an existing layout test that restores a small picture and reads its rows at once failed when every picture went to the pool - which is why only files of 256 KiB and more do, and a small one is decoded where it is asked for.

## Tool-Specific: AI Assistant (hs-core::ai)

- **1min.AI is not OpenAI-compatible.** It's `POST https://api.1min.ai/api/chat-with-ai` (`?isStreaming=true` for SSE), with an `API-KEY` header (no `Bearer`), and body `{"type":"UNIFY_CHAT_WITH_AI","model":…,"promptObject":{"prompt":…}}`. The older `CHAT_WITH_AI` type on `/api/features` is gone. It takes one prompt, so the conversation is folded into a transcript. There's no model-list endpoint and no tool calling, which is why edits use SEARCH/REPLACE blocks.
- **1min.AI docs and chatplayground.ai** don't resolve from the cloud sandbox. Test against a local mock server that speaks both SSE formats. The OpenAI one ends with `data: [DONE]`. The SSE stream sends content pieces, then a result record repeating the whole answer. Ignore that record unless nothing streamed.
- **Diagnosing "the app hangs" on an assistant.** The request runs on the runtime, so the UI thread isn't blocked. What's missing is any sign of time passing. `http_client`'s `read_timeout` only fires on a silent connection, not a service grinding through a huge prompt. Ask which providers fail before suspecting the code. Two providers sharing one request path (DeepSeek and LM Studio, both `openai_body`) where only one hangs point at the payload, not the body shape.
- **Never send a picture to a model that can't read one, and never send a big one.** A 1024 px PNG at quality 100 was about 2 MB, or 2.8 MB base64 (`tool-graphics/tests/attachment.rs`). A text-only model may tokenise that as ~700 k tokens, which looked like a hang on LM Studio with qwen3-coder. Use `ai::VisionSupport` (Auto/Yes/No per provider), with `model_reads_images` as the Auto rule. It answers no for anything it doesn't recognise. A missing description is a better failure than a hang.
- **Image size.** PNG while under 400 KB (screenshots and diagrams, where JPEG smears small text). JPEG above 400 KB (photos). PNG always when there's transparency.
- **Review-only assistants** never run the code they produce. Insert and Run exist only for tools that execute.
- **fal.ai's queue routes take the owner and app, not the endpoint id.** `POST queue.fal.run/fal-ai/flux/dev` submits, but the status, result and cancel routes are `…/fal-ai/flux/requests/{id}…`; with `/dev` in them fal answers 405. Use the `status_url` / `response_url` / `cancel_url` the submit returns, and build them from the first two path segments only as a fallback (`ai_fal::queue_urls`, tested).
- **fal.ai has three hosts.** Jobs on `queue.fal.run` (or the synchronous `fal.run`), the catalogue on `api.fal.ai/v1/models`, results on `*.fal.media`. A provider's Base URL is the queue host; a custom one serves both the queue and the list (that is how the mock works). The catalogue takes no key but rate-limits an anonymous caller (429 seen on the second request), so the key is sent when there is one.
- **Testing a fal.ai key without spending.** The catalogue ignores a bad key, so it cannot test one. `GET …/requests/<made-up id>/status` answers 401 `invalid key credentials` for a bad key and 404 for a good one (`ai_fal::ping`).
- **fal.ai has no "enhance" category.** `q=enhance` returns nothing; the search is a prefix match on word stems, so `enhanc`, `restor`, `denois` find the restoring models. Narrow with `category=image-to-image` or the video tools come too.
- **fal.ai's queue routes take the owner and app, not the endpoint id.** `POST queue.fal.run/fal-ai/flux/dev` submits, but the status, result and cancel routes are `…/fal-ai/flux/requests/{id}…`; with `/dev` in them fal answers 405. Use the `status_url` / `response_url` / `cancel_url` the submit returns, and build them from the first two path segments only as a fallback (`ai_fal::queue_urls`, tested).
- **fal.ai has three hosts.** Jobs on `queue.fal.run` (or the synchronous `fal.run`), the catalogue on `api.fal.ai/v1/models`, results on `*.fal.media`. A provider's Base URL is the queue host; a custom one serves both the queue and the list (that is how the mock works). The catalogue takes no key but rate-limits an anonymous caller (429 seen on the second request), so the key is sent when there is one.
- **Testing a fal.ai key without spending.** The catalogue ignores a bad key, so it cannot test one. `GET …/requests/<made-up id>/status` answers 401 `invalid key credentials` for a bad key and 404 for a good one (`ai_fal::ping`).
- **fal.ai has no "enhance" category.** `q=enhance` returns nothing; the search is a prefix match on word stems, so `enhanc`, `restor`, `denois` find the restoring models. Narrow with `category=image-to-image` or the video tools come too.

## Tool-Specific: API Client (tool-api)
- **A script that throws on line one writes nothing, and that reads as
  "variables are not saved".** `pm.environmentVariables.set(...)` is
  not a Postman API, so the shim had no such object and the TypeError
  stopped the script before the `pm.globals.set` on the next line ran
  (owner's report, 2026-10-29). Aliases people guess at are cheap;
  provide them rather than letting a name decide whether anything at
  all is written.
- **Models do not keep to the tag the prompt names.** `#[serde(tag =
  "op")]` refused `"action"`, `"type"`, `setUrl`, `set-url` and a bare
  `{"method":..,"url":..}` with "missing field `op`" and Apply did
  nothing. Normalise before deserialising (`assist::normalise`) - the
  schema is for the client's benefit, not a test the model has to pass.

- **Partial results.** Keep Postman compatibility: the `pm` scripting object must match Postman's shape.
- **Multipart and forms.** Build them by hand with `send::form_body` and `send::multipart`. The workspace reqwest has no `form` or `multipart` feature.

## Tool-Specific: Browser (tool-browser + browser_host)
- **A message from a page is not a key press.** `window.ipc.postMessage` is open to any script on the page, so the first version of the key hand-back let a page fire the listed actions on a timer, twenty in a frame, and queue them while the Browser was hidden. The host now takes `hs-key:` only while the keys it names are down on the keyboard (`GetAsyncKeyState`, which a script cannot arrange) and only from the page showing; the tool acts on one a frame. A side effect to know when testing: `SendKeys` releases Ctrl within microseconds, before the page's message arrives, and about one press in three is refused - hold the keys the way a hand does (`keybd_event` down, wait, up) and every one lands (FEAT-0159).
- **Making a WebView2 view holds the UI thread, and has to:** `build_as_child` must run there and waits for the web view to start - 670 ms for the first view of a run and 100 to 130 ms for each after, as the stall watch measured it (BUG-0095, open).
- **A web view with the keyboard swallows every key, the app's shortcuts included.** The page script (`INIT_SCRIPT`) hands a short list of them back: it listens for `keydown` in the capture phase and posts `hs-key:<combo>` through wry's `window.ipc`; the host turns that into `HostEvent::Key` and the tool asks the shell to run the action. Three things keep it honest: the list is `PAGE_ACTIONS` and nothing else, because a page can post any message it likes; each new document asks for the list (`hs-keys?`), because an initialization script is fixed when the view is made and a key rebound later would never reach it; and the handler asks for a repaint, because nothing else wakes the frame loop for a message from a page (FEAT-0159).
- **A WebView2 child holding native focus makes egui refuse focus to
  every widget.** winit reports the *main window* as unfocused the
  moment a child HWND takes focus (WM_KILLFOCUS on the main window),
  and egui's `Memory::begin_pass` drops the focused widget whenever
  `raw_input.focused` is false - so a click on the address bar drew a
  field that could never hold a caret, and the tool's own "address bar
  focused" signal never fired at all (2026-10-29). Nothing the *tool*
  can say fixes that; the host has to put native focus back on the
  main window (`SetFocus`) when a click lands on egui rather than on a
  view, and keep the views disabled (`EnableWindow(false)`) while any
  egui text field holds focus. Read the state from `ctx` -
  `egui_wants_keyboard_input()`, `pointer.any_pressed()`,
  `input.focused` - not from commands the tool may never get to send.
- **A view's child window appears after `create` returns.** A disable
  sent in the frame that created the view lands on no HWND; it has to
  be re-applied on later syncs, and egui has to be kept repainting for
  a moment after a creation or it goes idle before the window exists
  (`settle_until`). This is why New Tab specifically lost the keyboard.
- **`tracing` lines that never appear usually mean the path never ran,
  not that logging is broken** - but check the file is growing first:
  the harness's `stop` is a hard kill and the non-blocking appender's
  last lines go with it. A once-per-two-seconds heartbeat at the top of
  the suspect function tells the two apart in one run.

- **WebView2 paints above egui.** Hide the view whenever a modal, the palette, or a popup is open (`overlay` in `app.rs`), and whenever the tab isn't visible. The tool reports its rectangle every frame, and the host clears it after use.
- **JavaScript on/off** is fixed at view creation. Flipping it rebuilds the view (`Cmd` handling in `BrowserHost::sync`).
- **Keyboard focus.** A WebView2 child holds native keyboard focus even when egui's field has it. `SetFocus` on the parent and `wry`'s `focus_parent()` both fail; the child takes focus back on its next message, and hiding the view lost a tab. `EnableWindow(child, FALSE)` works, because a disabled window can't be focused. The host disables it while the address bar has egui focus and re-enables it on blur (`Cmd::AddressFocus`, sent every frame, since one frame's gap lets the view take the keyboard back).
- **`open_devtools`** needs the `devtools` feature (see Releases).

## Tool-Specific: SFTP and Connection Forms
- **"Follow Shell Folder" cannot depend on the remote prompt.** The
  xterm title (`user@host: dir`) is set by a configured bash/zsh prompt
  and by nothing else - a bare `sh`, a root prompt or a minimal
  `.bashrc` never sets one, and the file pane sat still after every
  `cd` (owner's report, 2026-10-29). Read the command the user pressed
  Enter on from the *grid row* (`Session::cursor_line_text`), not from
  the keystrokes: Tab completion, history recall and a paste never go
  through the key encoder, and the row is what the shell will run.

- **SFTP `write()`** needs `create()` for new files (see Build and Dependency).
- **Clipboard copy** from SFTP downloads to `HyperStackData/tmp/` first (see Windows).
- **Connection profile file names.** `ConnectionStore::file_for` derives the file name from the profile's name (slugified). A hand-written fixture saved under any other name is duplicated on the first write, so the store holds two profiles with the same id. Write fixtures through the app, or name the file exactly `slug(name).toml`.
- **Vault-locked forms.** `store_typed_secrets` used to warn and continue when the vault was locked, so the typed password was saved in the TOML. It now returns `false`, and the form must not save. Any new form must check that result before `upsert`.
- **SSH Follow Shell Folder** reads the xterm title (`user@host: dir`). A remote prompt that doesn't set it leaves the file pane where it is.

## Tool-Specific: S3 (tool-s3)

- **A lazily listed tree must always ask for its root.** `FolderTree::wanted` listed only the *expanded* prefixes it did not know; after Refresh (which forgets every listing) the pane's own listing re-learned the prefix it was in, but nothing listed the bucket's root and the column stayed empty. The root is wanted whenever it is unknown, whatever is open (FEAT-0097, 2026-11-05).
- **moto keeps buckets in memory.** A restarted `moto_server` has no buckets, so the S3 tool shows `NoSuchBucket`. Re-run `seed_s3.py`.
- **moto checks request shape, not signatures.** The SigV4 unit tests against AWS's examples cover signing.
- **S3 without MinIO:** create a venv, `pip install "moto[server]"`, run `moto_server -H 127.0.0.1 -p 5055` with keys `testing` / `testing`, then `HS_S3_ENDPOINT=http://127.0.0.1:5055 cargo test -p hs-core --test s3_live`.
- **Upload and Download** use native file dialogs. Test them through the client tests, not the GUI.
- **A preview must be a capped, ranged, cancellable read.** A click is not a download: fetching the whole object to show its first screen would pull a multi-gigabyte object into memory and keep the column loading for minutes. The preview column uses `ObjectStore::get_bytes_capped(…, PREVIEW_LIMIT)`, which asks for a `Range` *and* stops reading at the limit (a server may ignore the range and send the whole body), skips objects over the limit by their listed size, runs as a cancellable job whose cancel stops the read, and caches by bucket, key and ETag (FEAT-0108, 2026-11-07).
- **`bitnamilegacy/minio:2025.7.23` has no web console.** The server starts with `--console-address :9001`, prints only the `API:` line, and nothing listens on 9001, with the default settings too. Only the S3 API is there; the bench kit publishes only that port (CR-0095, 2026-11-08). It does check keys: a wrong secret gets 403 `SignatureDoesNotMatch`, an unknown key 403 `InvalidAccessKeyId`.

## Tool-Specific: Scratchpad

- **A setting the theme carries has to say it is a theme change.** The
  shell caches its `Theme` and rebuilds it only on
  `SettingsEffect::ThemeChanged`, while a tool's sidebar builds one from
  the settings every frame. So a colour stored in `Theme` (the pin) and
  saved as a plain settings change moved in the sidebar and not on the
  tab strip. Set `theme_changed`, not `changed`. Owner's report,
  2026-11-03 (CR-0041).
- **Only the active tab draws the sidebar, and the rescan lives there.**
  A background note tab's `pins`/`notes` cache therefore never refreshes
  on its own, so anything the *strip* asks every tab - `tab_pinned()`,
  `pin_rank()` - read an empty list and drew a pinned note as unpinned.
  Load the list in `ToolFactory::create` and refresh it from the
  `scratchpad.pins` event, not from the rescan timer. Found in the
  running app, 2026-11-03 (CR-0041).

- **Ctrl+P hands a choice to the tab that listed it, not to the tab that should show it.** `quick_open_items` results come back as `OpenRequest::File` to the contributing tab directly (`qo:<tab>:<id>` in `app.rs`), bypassing `uri_affinity` routing. A tool whose tabs each hold one document must not just load whatever it is handed: the Scratchpad's `open` passes a note it does not hold back to the shell with `cx.open`, or a pick would overwrite another note's tab, unsaved edits included. This cannot loop, because the shell never routes a document to a tab whose affinity is `None` for it, nor to a dashboard home tab.
- **Don't remember where a note's file is; look it up.** With folders a note can move while a tab has it open - another tab's sidebar drag does it. Saving to a cached path would write a second copy where the note used to be. `save` calls `find_note` every time; a cached path is only a hint for the header's timestamps.
- **`download::safe_name("")` returns `"download"`.** Reused for a folder name, an empty name would silently create a folder called *download*. Check for an empty name before cleaning it.
- **A font family built by hand has only the fallbacks you give it.** The note's family (`hs-scratchpad`) was the chosen font plus egui's monospace fallbacks, which hold no Nerd Font. With one of the three Nerd Fonts chosen that never showed; with Ubuntu every icon in the note was an empty box. A family whose first font is not a Nerd Font takes the icon fallback (`hs-icon-fallback`) ahead of `emoji-icon-font`, as the interface family does. The unit test only checked the first font of each choice; it now checks the fallback too. Found in the running app, 2026-11-30 (CR-0104).

## Tool-Specific: Automation (tool-automation)

- **Jenkins does not answer a trigger with a build.** `build` / `buildWithParameters` return a queue item in `Location`; the build exists only after the quiet period (5 s by default). Read the runs again rather than expecting a number.
- **Jenkins hides console notes in the plain-text log** (`ESC[8mha:<base64>ESC[0m`, serialised hyperlinks). `logText/progressiveText` includes them; strip them before showing the text, never before computing offsets.
- **Jenkins tree queries contain `[`, `]`, `{`, `}`.** reqwest sends them fine; curl needs `-g` (`--globoff`), or it fails with exit code 3.
- **A Jenkins crumb is tied to the session that fetched it.** With a password, send the crumb's `Set-Cookie` back with the POST. An API token as basic auth needs no crumb at all.
- **Forgejo's `actions/tasks` lists jobs a runner has taken, not runs.** Without a runner a dispatched workflow shows nothing there; the waiting jobs are under `actions/runners/jobs`. Forgejo 11 has no API to cancel a run or read its log.
- **GitHub serves workflow logs only to a token**, even on a public repository (403 "Must have admin rights"). Anonymous calls are also limited to 60 an hour.
- **TeamCity's first start stops at a setup wizard** (data directory, database, licence agreement) before its REST API answers, so it cannot be scripted into a bench container quickly. It was done once on 2026-11-06 by driving the wizard in the built-in browser (the owner accepts the licence); after that the REST API creates the project, the build configuration and its step, and authorises an agent container, so `hs-teamcity` is a real bench server now (FEAT-0079). It can be done over HTTP after all: start the server with `-Dteamcity.startup.maintenance=false` (no database screen, HSQLDB created), post the licence form to `/showAgreement.html` as the super user (empty user name, the token logged as "Super user authentication token" in `teamcity-server.log`), then `POST /app/rest/users` with the `SYSTEM_ADMIN` role. Until the licence is accepted every REST call is a 302 to `/showAgreement.html`. The bench kit's test did this (CR-0095, 2026-11-08); the kit itself still leaves the licence to the owner.
- **An old TeamCity turns a password away on `/app/rest`.** TeamCity 9.x answers `/app/rest` without a session with its login page (a redirect, so reqwest ends on HTML and reports "not JSON"), and takes HTTP basic only under `/httpAuth/app/rest`; it has no access tokens (2019.1) and no `$locator` in `fields`. The driver retries a password under `/httpAuth` and lists jobs without their last build when the richer query is refused (FEAT-0119). A server that allows only Windows sign-in (NTLM) with basic turned off cannot be reached at all.
- **A TeamCity behind single sign-on never sees the password.** When TeamCity signs users in through Keycloak or Microsoft (the login page redirects to `login.microsoftonline.com` via the IdP's broker), a domain password is refused even under `/httpAuth` - "The server refused the credentials (401): Incorrect username or password". The way in is the browser's `TCSESSIONID` cookie (Browser Session, FEAT-0120), or a TeamCity-local service account if the built-in login is left on. A session ends; its refusal is the login page (not JSON) or a 401, which the driver reads as "sign in again".
- **reqwest 0.13 puts `RequestBuilder::form` behind the `form` feature.** Enable it on the crate that posts forms, not workspace-wide.
- **Windows port 8080 may already be taken** (another Java process here). The bench Jenkins runs on 8091.
- **A capability the server lacks still owes the user an answer.** Double-clicking a run switched to the Log tab only `if caps.log`, so on Forgejo - which has no run-log API - the gesture did nothing at all and looked broken. A kind without the capability opens the run's own page in the browser instead, and the runs hint says why there is no Log tab. Every `caps` branch wants that second arm (BUG-0037).

- **`reqwest::RequestBuilder::query` is not compiled in** (the workspace's reqwest has no `query` feature), so a driver that puts JSON in a URL (PuppetDB's `?query=["=","certname",…]`) percent-encodes it itself (`tool_automation::puppet::query`, tested). Adding the feature would pull `serde_urlencoded` for one caller (FEAT-0092, 2026-11-06).

## Tool-Specific: Queue (tool-queue)

- **Merging repeated commands must not drop the next one.** `while let Ok(Cmd::Refresh) = rx.try_recv() {}` stops on the first message that is not a Refresh and throws it away; a poll's Refresh followed by Consumers lost the Consumers. Use `hs_core::runtime::next_coalesced`, which keeps it.
- **RabbitMQ's management statistics lag.** `messages_ready` is updated on the statistics interval (5 s by default), so a queue read straight after a publish still shows the old depth. The live tests poll for the depth they expect instead of reading once.
- **RabbitMQ 4 refuses new transient queues** (`PUT /api/queues/…` with `"durable": false` answers 400). Make test queues durable and delete them.
- **RabbitMQ's `guest` user only signs in from localhost**, and a connection through Docker's port mapping is not localhost to the broker. The bench container sets `RABBITMQ_DEFAULT_USER`/`RABBITMQ_DEFAULT_PASS`.
- **JetStream says "no stream found for given subject"** (not only "no responders") when no stream captures a subject. Either means "publish as plain NATS"; the error can come from the publish or from its acknowledgement.
- **Kafka 4 dropped old protocol versions** (KIP-896). A client that sends fixed old versions gets nothing back; `kafka_groups.rs` asks `ApiVersions` first and picks the highest version both sides speak.
- **`OffsetFetch` v10 names topics by id, not name.** Capped at v9 so the response still says which topic an offset is for.

- **The `apache/kafka` image refuses a SASL listener without `KAFKA_OPTS`.** Its configure script does `ensure KAFKA_OPTS` once `KAFKA_ADVERTISED_LISTENERS` names `SASL_`; without it the container dies with `line 18: !1: unbound variable`. Give it `-Djava.security.auth.login.config=<a JAAS file>` and mount the file; the per-listener `KAFKA_LISTENER_NAME_*_SASL_JAAS_CONFIG` variables alone are not enough. SCRAM users are added after start with `kafka-configs.sh --alter --add-config`, **one mechanism per call**: two in one request fail with "A user credential cannot be altered twice in the same request" (FEAT-0071, 2026-11-06). The bench kit's `kafka-sasl` service (`bench/`, CR-0095) renders the JAAS file from `bench/.env` at start, so no password is committed.
- **A readiness poll on RabbitMQ's management API needs the login.** `/api/overview` answers 401 to an anonymous caller, so a "wait for 2xx" loop without credentials always times out; the bench kit's RabbitMQ seed spent its whole 150 s budget on every run until `wait_http` passed the user to curl (CR-0095, 2026-11-08).
- **Remapping a Kafka host port means moving the listener too.** The broker hands clients `KAFKA_ADVERTISED_LISTENERS`; publish 29092 to a broker listening on 9092 and advertise 29092, and a client inside the container (the bench seed) is sent to a port with nothing behind it. The bench kit makes the broker listen on `KAFKA_PORT` itself and publishes it 1:1 (CR-0095, 2026-11-08).
- **A local TLS broker cannot be verified here.** `tool_queue::tls::client_config` trusts the platform store only, so a self-signed bench certificate is refused by design; the Kafka TLS and OAUTHBEARER boxes stay open until a broker with a public certificate is available (FEAT-0071).

## Tool-Specific: Tracker (tool-tracker)

- **Redmine 6 writes CommonMark by default**, older sites Textile, and the REST API does not say which. Reading Markdown as Textile turns `# heading` into a numbered list; the profile carries a Textile switch and converts only when it is on.
- **Redmine's issue filters are all-or-nothing.** Once `f[]=` is in the query string, plain parameters such as `status_id=o` are ignored; write every filter as `f[]` / `op[]` / `v[][]`, as the web UI does (`project_id` is a scope and still works alone).
- **Jira Cloud retired `/rest/api/3/search`** for `/search/jql`, which pages by `nextPageToken` and gives no total. Data Center keeps the offset search.
- **Jira writes offsets without a colon** (`2026-10-31T10:00:00.000+0000`), which RFC 3339 parsing refuses; fall back to `%z`.
- **gitlab.com serves a public issue anonymously but not its notes** (401). Open the issue and say why the comments are missing rather than failing it.
- **GitHub's issue search needs `is:issue`** (or `is:pr`) and is limited to the first 1000 results.
- **A method named like a trait method shadows nothing.** An inherent `fn item(&self, &Value)` beside the trait's `async fn item(&mut self, &str)` resolved to the trait in `.map(|i| self.item(i))` and failed with a confusing future-type error; give the helper another name (`row`).
- **A tab that keeps its session ignores a profile edit unless it compares.** `ConnectionsChanged` fires for every profile write, and the Tracker tab only refreshed its name and queries, so a switched credential (Redmine's admin password, CR-0101) reached the tab only when it was reopened. It now keeps what it connected with and reconnects when that changes, as Identity does - but saving a query from the tab writes the profile too, so the comparison leaves the queries out or every saved query would reset the tab (BUG-0065). Automation and Queue tabs had the same shape and compare the same way now (BUG-0066); neither writes its own profile, so their comparison leaves nothing out.

## Server Versions In Headers

- **"It has no version API" is a claim to probe, not to assume.** CR-0100 listed Nexus, WebDAV, Kafka and Redmine as having no version to show; each had one somewhere else: Nexus and a WebDAV server in the `Server` response header, Kafka in the `metadata.version` range of `ApiVersions` v3 (level 25 is 4.0), Redmine on Administration → Information. Before writing a product off, read its response headers, its handshake and its admin pages against a real server (owner, 2026-11-15).
- **A digit is not a version.** `Server: AmazonS3` contains a 3; the header counts as a version only with a dotted number in it (`server_header_version`).
- **Redmine's session cookie comes on the 302.** The sign-in POST answers 302 with the new `_redmine_session`; a client that follows redirects never sees it and lands on the sign-in form again. The version read uses a client with redirects off.

## Tool-Specific: Identity (tool-idm)

- **LDAP: a `groupOfNames` must have a member, and `memberOf` is not a given.** OpenLDAP refuses a `groupOfNames` with no `member` (object class violation, 65), so a new group holds the bind DN until its first real member joins. `osixia/openldap` does not keep `memberOf` up to date, and many directories do not either, so the provider finds a user's groups by searching the groups for the user's DN (and a posix group for its uid) instead of reading `memberOf` (FEAT-0117).
- **LDAP: `ldap3::dn_escape` writes hex pairs.** `o,neil` becomes `uid=o\2cneil,…`, not `uid=o\,neil,…`; both are valid RFC 4514, and reading an RDN back must undo both - hex pairs are UTF-8 bytes (`caf\c3\a9` is `café`), so decode them as bytes, never byte-to-char (FEAT-0117).
- **LDAP: ask for `*` and the named operational attributes, never `+`.** `+` brings every operational attribute (`entryCSN`, `structuralObjectClass`, `hasSubordinates` …), which would then show as editable attributes on the user page; the provider asks for `*` plus `createTimestamp`, `modifyTimestamp` and `entryUUID`, and never reads `userPassword` back as an attribute (FEAT-0117).

- **Keycloak 26.8 checks the admin API token's audience.** A service account holding every `realm-management` role it needs still gets **401 on every admin call** - not 403 - until its client also has the realm's `kc-admin-api` client scope; the server log says *Expected audience not available in the token*. New clients do not get that scope by default, so a freshly made service-account client always hits it. The provider turns the second 401 of a token without the `kc-admin-api` scope or an `…/admin/realms/…` audience into `IdmError::Audience`, which tells the admin to add the scope (Clients → the client → Client Scopes → Add client scope → `kc-admin-api`, Default). Seen on the bench's 26.8.2; the live test creates such a client to keep it proven.
- **A realm-scoped admin is not shown the server's version.** `GET /admin/serverinfo` answers 200 for the `hs-demo` service account but without `systemInfo`; only a master admin sees `systemInfo.version`. Don't gate features on the version alone: the `features` list (newer servers only) stands in, and a 404 on a newer endpoint hides that feature for the session.
- **Keycloak 26 answers a wrong client secret with `unauthorized_client`**, description *Invalid client or Invalid client credentials* - older servers said `invalid_client`. Match the description too, or a typo in the secret reads as "turn on Service Accounts".
- **`exact=true` does nothing beside `search`.** `search=alice&exact=true` still returns `alice.nguyen`; an exact match is `username=` (or `email=`) with `exact=true`.
- **A partial `PUT` of a user drops what it leaves out.** On 24+ the declarative user profile validates the whole user and attributes absent from the body are removed, so every save reads the user again, merges the edited fields into the whole representation and writes that (`Change::merged_into`).
- **`/client-session-stats` sends its counts as strings** (`"active": "8"`); read them as either.
- **Allow Writes left every write disabled: the tab drew a stale `Caps`.** `Guarded::capabilities` turns `writes` off while the tab is read-only, and the session only refreshes its `Caps` snapshot after a request runs - so after Allow Writes, with nothing requested, every write stayed disabled with "This server is older than the supported range". The tab asks `session.provider().capabilities()` each frame instead of the snapshot. Likewise an open tab reconnects when its profile's environment or Read-Only flag changes, so protection follows the profile at once (2026-11-14).
- **Keycloak's event date filters are UTC days.** `dateFrom=2026-11-14` is the 14th in UTC; at UTC+8 a filter "to the 14th" listed rows the table showed as the 15th's morning. 26.x also takes epoch milliseconds, so the provider sends the local day's first and last instant there (`day_bound`) (2026-11-15).
- **A `tracing` test must own the process's subscriber.** `tracing::subscriber::with_default` is per thread, and a callsite first met on another test's thread with no subscriber is cached as "never"; the log test then captured nothing when run with its neighbours and passed alone. It sets the global default, which also gathers the other tests' lines (2026-11-15).
- **Keycloak hides its version from accounts outside the master realm.** `GET /admin/serverinfo` answers a realm-scoped service account with 200 and everything except `systemInfo` (seen on 26.8.2), and no public page carries the version: the console page has only a `resourceVersion` hash. Do not look for another endpoint; the profile's optional Version Lookup account (a master-realm admin) is asked once on connect, and without it the header says the version is not shown (CR-0099).
- **A table sized by `rows * ROW_HEIGHT` cuts its last row.** `DataTable` puts the item spacing under every row, so eight sessions needed 24 px more than the sum and the eighth was half hidden; and when the columns are wider than the pane, the sideways scroll bar sits over the last row unless its width is added too. `users::table` sizes with both (2026-11-15).
- **An open tab kept its old session after its profile was saved.** The tab reconnected only when the profile's environment or read-only flag changed, so a new URL, account or Version Lookup took effect only after closing the tab. It now keeps the `IdmFields` it connected with and reconnects when a save changes them (2026-11-15).
- **Two dialogs sharing one `Modal` id share a size.** Create User, Group, Role and Client were one `egui::Modal::new("idm-create")` with one grid id, and a modal and a grid both remember their last size: Create Group opened as tall as the Create Client before it, one field in a large empty box. Each kind has its own modal and grid id (2026-11-15).
- **A dialog title taken from a button's label keeps its "…".** "Regenerate Secret…" and "Log Out All Sessions…" are right on the button (more input follows) and wrong as the dialog's heading; the title trims the ellipsis (2026-11-15).

## Tool-Specific: Analytics (tool-analytics)

- **A new connection kind must be listed in `conn_test::testable`, or Test Connection is greyed out.** `start` can handle the kind and the button still never lights: `testable` is a separate allow-list, and its test lists the kinds by name. Found on the screen check of the Metabase kind (FEAT-0126); add the kind to both the function and its test.
- **Metabase keeps `setup-token` in `/api/session/properties` after setup.** Use `has-user-setup` to tell whether first-run setup is done; a seed that tests the token alone gets a 403 from `/api/setup` on its second run.
- **A Metabase API key is shown once**, at creation (`unmasked_key`). The bench seed writes it to `.state/metabase-api-key`; losing it means creating another.
- **The bench's containers come back after the WSL VM restarts, but not at once.** Metabase needs 60-90 s to answer after a restart; a tab opened meanwhile says "Nothing answered", and Retry (or Refresh) works once `/api/health` says ok. **The VM also idles out between `wsl` invocations from Windows**, so `docker ps` shows every container "Up 7 seconds" and a connection from Windows is refused (2026-11-29, the Grafana live check): hold it open with a background `wsl -e sleep 3600` for the length of the check.

- **Two plots on one page need two ids:** `egui_plot::Plot::new("name")` with the same name twice on a page paints a red "Second use of Plot ID" box over the screen. Give each `Plot::new(ui.id().with("name"))`; a dashboard has many charts (FEAT-0129).
- **A grid inside a tab's scroll area shares one scroll position across tabs** unless the area's `id_salt` includes the tab: a dashboard's second tab opened already scrolled to the first one's offset (FEAT-0129).
- **`egui_plot` follows egui one release behind its own number:** 0.36 is for egui 0.35, 0.37 for 0.36, 0.38 for 0.37. Take the one whose `egui` requirement is this workspace's, or Cargo brings a second egui and the types stop matching (FEAT-0128).
- **Metabase's `/api/card/:id/query` answers a failed query with a body, not a status:** `{"status":"failed","error":"..."}`; read `error` before `data`, or an error shows as an empty table. `data.native_form.query` is the SQL it ran, for a query-builder question too, so no second request is needed to show it (FEAT-0128).
- **Metabase: an API key's user has no personal collection.** `personal_collection_id` is null for it, so the root shows only the shared collections; a person's own collection is not among `/api/collection/root/items` and is added from `/api/user/current` (FEAT-0127). A search result names its collection but not its whole path.
- **A Superset chart made over the API has no query context, and `GET /api/v1/chart/{id}/data/` refuses it** ("Chart has no query context saved. Please save the chart again."); the UI always saves one. The bench seed supplies it, and the provider says to save the chart once in Superset (it does not build one from the chart's params; FEAT-0134). On 4.1.1, `/api/v1/me` redirects and `/api/v1/me/` answered *Not authorized* to an admin's bearer token, so the signed-in user is the name typed, not read from the server.
- **Superset 4.1 leaves `datasource_id` null on `GET /api/v1/chart/{id}`, and gives a database's connection string only at `/api/v1/database/{id}/connection`.** The chart's dataset is in its query context (`datasource.id`) or its params (`"datasource": "3__table"`); the address Open in Database matches on is the connection string's host, port and database (the password in it is masked, and never read). `GET /database/{id}` has neither (FEAT-0134).
- **Superset writes a temporal column of a chart's data as epoch milliseconds**, not text, and types its columns 0 numeric, 1 string, 2 temporal, 3 boolean; read the type, or a date shows as a 13-digit number.
- **SAS Viya's root folder listing is a guess.** `/folders/rootFolders` is tried first, then the `@rootFolder` members, and when neither can be read the error is shown: a version that swallowed both showed an empty tree for an invalid token (found by the live test, FEAT-0133).
- **A gate step chained after something that can fail is skipped, and the claim that it passed is wrong.** `python edit.py && cargo fmt && cargo clippy` ran neither when the script failed, and a later "all pass" summary left them out; run fmt and clippy by themselves, last, on the final tree, and read their output (run 633 failed on formatting, FEAT-0133).
- **Grafana's Loki frame through `/api/ds/query`** has the fields `labels`, `Time`, `Line`, `tsNs` and `labelTypes` (Grafana 11.3); the line is `Line`, its nanosecond time `tsNs`, and Loki adds `detected_level` and `service_name` labels of its own (FEAT-0136).
- **NTLM is a handshake, not a header.** `Auth::apply` must leave the request alone for `Auth::Ntlm`, and `Http::send` replays the request with `RequestBuilder::try_clone` — one with a body that cannot be cloned fails before the first send (ADR-036, FEAT-0137). The bench mock answers the Type 1 with the documented MS-NLMP §4.2.4.3 challenge and accepts any Type 3, which is enough to exercise the client without a domain.
- **Grafana's `/api/folders` lists only the folders at the root.** A nested folder (Grafana 11) is absent from it and no `parentUid` comes back; `GET /api/search?type=dash-folder&query=&limit=1000` returns every folder and names its parent in `folderUid` (FEAT-0145, bench 2026-11-29: the nested folder was invisible in the tree until the list came from search).
- **`Http::send` turns any non-2xx into the generic status sentence.** A service whose error body carries its own words (Grafana's `results.<refId>.error`, a rejected LogQL) must send the request raw (the reqwest builder) to read them; `send(...)?` short-circuits before the check and the screen shows the JSON (FEAT-0136, screen check).
- **A right-to-left `with_layout` given the tile's remaining height eats it.** In a panel tile's header row the layout took the whole height, so the panel's body was clipped away and the tile looked empty (FEAT-0145, seen on the bench); give it a fixed `allocate_ui_with_layout(..., vec2(w, 22.0), ...)`.
- **A tree id is `kind:node-id`, and a provider's node id may hold a prefix of its own.** Grafana's folders use node ids `folder:<uid>` (the Data Sources section uses `datasources`), so the tree key is `folder:folder:<uid>`; the load dispatch handed the whole key to the provider, which stripped every `folder:` and asked for the wrong folder — the row showed a caret but no children (FEAT-0135, screen check 2026-11-29). Strip the kind exactly once and pass the node id.
- **A Grafana time column is not always a string.** Loki sends RFC 3339; another data source sends epoch milliseconds, and a cell drawn raw put `1795932183141` on the chart's axis (FEAT-0135, seen on the running app). Read a number in a Time column as a date before it reaches the table (the chart code formats strings only).
- **Grafana answers a query that failed with HTTP 200.** The status is `200` and the result carries `{"results":{"A":{"status":400,"error":"parse error ..."}}}`; read every result's `error` before its `frames`, or a bad LogQL shows as an empty list (FEAT-0135/0136; `hs_core::grafana::frames` does).
- **A Grafana panel's `datasource` is an object, a uid string, or absent.** Read `{type, uid}` when it is an object, fall back to the panel's first target's `datasource`, and look the type up in `/api/datasources` when only a uid is given; the query body needs the pair, not just the uid (FEAT-0135).
- **Grafana's `gridPos` row is 30 px; this dashboard's grid row is 56.** Mapping a panel's `gridPos.h` straight onto the board's `size_y` makes every panel nearly twice as tall as Grafana draws it, and its `y` leaves gaps; scale both by 30/56 (FEAT-0135, found after the first release).
- **Grafana's `/api/search` has no offset.** `limit` is the only paging switch; ask for `offset + page` and slice the page in code, or "More" repeats the first page (FEAT-0135).

## Tool-Specific: ETL (tool-etl)

- **Hop writes `/` after `${PROJECT_HOME}`, on Windows too.** `"${PROJECT_HOME}/metadata"` with the home replaced is `D:\work\etl/metadata`: it opens, and `PathBuf` equality compares parts, so a test with `assert_eq!` on the path passed while the screen showed both separators. `project::resolve` rebuilds the path from its components; the test checks the shown text, not the path (FEAT-0138, found in the running app).
- **The same trap, one item later: `root.join("a/b.hpl")`.** The walk keeps each file as a path from the project's folder with `/` between its parts (one spelling on every platform, for the tree, the index and the stored recent list). Joining that string onto the folder for the file page and for Open in Editor showed `D:\work\etl\transforms/abort-basic.hpl`, although the entry above was a day old. A `/`-separated path of the walk is turned into a machine path only by `project::absolute`, which extends the folder part by part; nothing else joins one (FEAT-0139, found in the running app).
- **A lock held through a file write in `spawn_blocking` still stalls the UI.** The first save of the recent list ran `list.read().save()` off the UI thread - and the read guard lived through `write_atomic`'s fsync and rename, so the next pick on the UI thread (`list.write()`) waited for the disk, and parking_lot then queues the dashboard's readers behind that writer too. Moving I/O off the UI thread is not enough when the UI thread shares a lock with it: copy what is to be written under the lock, drop the guard, then write. Two such saves must also take turns (`recent::SAVING`), because `write_atomic`'s temporary file has one name per process and two writers of it can leave neither on disk. Found in review (FEAT-0139).
- **Never prune stored data against a list that may have failed to load.** The dashboard dropped every recent file whose project was not in the project list, each frame. `Projects::load` answers a TOML typo or a newer schema with an empty list, so one bad edit of `etl-projects.toml` would have emptied `etl-recent.json` for good, unasked. The view filters by the list; the store changes only where the user acts (Remove, Clear History, deleting a project - `recent::forget_project`). Found in review (FEAT-0139).
- **A cancelled Job still finishes, and a one-slot inbox lets it overwrite its successor.** `jobs.cancel` only sets the token; a walk inside one large file runs on, and when it ended it wrote `(old number, Err("Cancelled"))` over the newer walk's answer that was waiting to be drained. `drain` then dropped the stale answer and the tab sat on "Reading ..." until Refresh. `deliver` keeps the answer with the higher walk number (test). Found in review (FEAT-0139).
- **Closing a tab does not stop its Job unless the tool says so.** `Tool::on_close` gets no `Services`, so a tool cannot call `jobs.cancel` there; with the search index the orphaned walk went on to read every file of a closed project. The tool keeps its `JobHandle` and cancels the token in `Drop` (test). A struct with `Drop` cannot be built with `..Default::default()` (E0509): make the default and set the field.
- **A glyph that stands in for a picture needs its colour passed, helper by helper.** `form::Mark::tree` and `form::list_row_icon` draw a `TreeIcon::Glyph` in the control's own colour, so with Material icons off the page title and the search rows went grey beside a coloured tree. `Art::mark` and `Art::tinted` carry the picture's colour into `Mark::glyph` and `conn_list_row`; check every place an item is drawn with Material icons **off**, not only on (found by the UI audit, FEAT-0139).
- **A dependency nothing uses yet fails the gate.** The item listed `hs-diagram` and `roxmltree` for the shell; with no code using them the workspace's unused-dependency lint refuses the crate. A dependency is added by the item whose code first uses it (they moved to FEAT-0140), and the ledger says so.
- **Hop's error handling is not a hop of its own.** `<transform_error_handling><error>` names a `<source_transform>` and a `<target_transform>`; the line Hop GUI draws for it is the hop of `<order>` that already joins those two. Reading the entry as an extra edge draws the line twice. Most entries in Hop's own samples have an empty `<target_transform/>` and mark nothing (FEAT-0140).
- **Hop does not wrap a notepad, and its sizes are for its own font.** A note's `<width>` and `<height>` are the extent of its text in the designer's font (older files spell the height `<heigth>`). Wrapping the text to that width with this app's font broke one-line notes in two and left the box half empty. The note's lines are kept as written and the box is the file's size, widened where the text needs it (found on screen, FEAT-0140).
- **A deterministic text measure has to be calibrated against the screen.** `hs_diagram::text::approx_measure` is 7.4 px a character at 14 px; scaled to 12 px that is 6.3, and the app's font draws about 5.3. Geometry built on the larger figure gave names a box a fifth too wide. `graph::CHAR` is the measured figure, a little generous so a name's box holds it (FEAT-0140).
- **`hs_diagram`'s flow layout ranks downwards, and a canvas pane is wide and short.** The computed layout of a five-node file was four ranks tall and fitted at 27%. Swapping the axes (a rank is a column) and laying the boxes out without labels (so every box is the layout's least size and the spacing is even) gives a left-to-right flow that fits (found on screen, FEAT-0140).
- **`Scene::bounds()` guesses a text's width as 80 px.** It is for fitting a page roughly, not for geometry: a name centred under a square at the page's margin made the bounds start at x = 0. The export sizes its page from the drawing's own bounds (FEAT-0140).
- **A fact that depends on a Job's answer must be read after the answer is taken.** The file's facts (Hops Not Drawn) are drawn above the canvas, and the canvas takes the Job's answer when it is drawn, so the row appears one frame after the drawing. That is fine only because the canvas asks for another frame when its zoom changes; a fact that must appear in the same frame needs the answer taken before the page is laid out.


## Tool-Specific: Git activity (tool-git + hs-git)

- **A credential helper set through the environment is asked last.** `GIT_CONFIG_COUNT` / `GIT_CONFIG_KEY_n` are read after the system, global and repository configuration, and git asks its helpers in the order it read them. Git for Windows sets `credential.helper = manager` system-wide, so the app's own helper - the saved token - came after Git Credential Manager, which answered with a login it had stored for the host, or opened a browser sign-in page for a host it did not know while the push sat waiting. Give `credential.helper` an empty value first: that clears the list, and the next entry is then the only helper for that command (`hs_git::write::credential_env`). When testing anything that touches git's helpers, keep the machine's out of the test (`GIT_CONFIG_NOSYSTEM=1`, `GIT_CONFIG_GLOBAL` on an empty file), or a failing run opens that window on whoever is at the machine (BUG-0103, 2026-12-03).

- **"Unset the key so it inherits" does not hold for `remote.origin.url`.** Every other key the project form writes (`user.name`, `user.email`, `user.signingkey`, `commit.gpgsign`, `init.defaultBranch`) has a global value behind it, so clearing the box and unsetting the key hands the repository back to git's own setting. A remote URL has nothing behind it: `git config --local --unset remote.origin.url` leaves the rest of the `[remote "origin"]` section in place, and `git fetch --all --prune` then reads "origin" as a URL and dies with `fatal: 'origin' does not appear to be a git repository` plus `Could not read from remote repository`. A freshly cloned repository broke this way the first time its settings were saved with the URL box empty. An empty URL field must leave the remote alone; removing a remote belongs to the Remotes tree, which runs `git remote remove` and drops the whole section (BUG-0037).
- **That error names a remote, so it reads like a credential or network fault.** It is neither — check `git config --local --get-regexp '^remote\.'` for a remote with a `fetch` refspec and no `url` before looking at access rights.

- **A status word nobody listed is read as pending, and a pending check is polled.** `forge::check_state` sends every word it does not know to `Pending`, which is right for a host's "not started yet" words and wrong for one that has ended: Forgejo's `warning` was among them, so a commit with one warning status would have had its checks read every 15 seconds for as long as its tab was in front. When a host's status word is added or met, decide whether it has ended before letting it fall through; the six states are tested host by host in `each_hosts_words_for_a_check_are_one_of_the_six_states` (FEAT-0166, 2026-12-03).

- **A tab restored at start-up is not a tab whose row was clicked.** `GitTool::new` restored the folder and never the credential: only `show_entry` (a sidebar click) called `set_credential`, so until then Fetch, Pull and Push ran without the saved token and, later, the tab had no Forge section. What a saved entry gives a tab is bound in `refresh_from_entry`, which both paths go through (`bind_credential`; found 2026-12-03, older than the forge work).
- **A flag about the operation in flight must be set where the operation starts, not by its caller.** `exec` did `self.pushes = self.start(..) && pushes`: a second verb refused because the push was still running assigned `false`, and the push then ended without the forge being read. `RepoPane::begin` notes what an operation is only when it begins; a refused one changes nothing (2026-12-03).
- **A poll with no end is a request every few seconds for as long as a tab is open.** A check can stay pending for ever (a manual job, a dead CI, a run waiting for approval): 15 seconds a read, two requests a read on GitHub, is an anonymous rate limit gone in eight minutes. A poll has a pace that slows and an end (`forge_view::poll_every`), a client that is built once, and something that starts it again; and what it shows belongs to what it was read for - a checkout must not leave the last branch's dot on the new one.

- **The shell binds a connection to any tab of the tool that reports no connection.** `App::unbound_tab` reuses a tab whose `Tool::current_connection()` is `None` (so Home's blank tab is taken rather than left beside a new one). A tool whose tabs can hold something that is *not* a connection - a Git repository tab - must still answer `current_connection` with a key of its own, or a connection click turns that tab into the connection's (BUG-0044, 2026-11-06). The key only has to be stable and distinct from the real connection ids.

## Tool-Specific: NoSQL (tool-nosql)

- **Cassandra 5.0 ships with materialized views switched off.** `CREATE MATERIALIZED VIEW` answers `InvalidRequest: Materialized views are disabled. Enable in cassandra.yaml to use.` (`materialized_views_enabled: false`; SASI indexes and user-defined functions are off the same way). The bench Cassandra leaves those defaults alone, so its tree shows no view and `system_schema.views` is empty: the driver's view listing cannot be checked on screen there until the service's `command` also sets that line. Legacy secondary indexes, an index on a collection's values and `USING 'sai'` all work with no config change (FEAT-0172, 2026-12-03).
- **Cassandra 5 refuses a role's second password change within five seconds.** `CREATE ROLE … PASSWORD` followed at once by `ALTER ROLE … PASSWORD` for the same role fails with `code=1001 [Coordinator node overloaded] message="Password for role dev can only be changed every 5000ms."` - an "overloaded" error that has nothing to do with load. The bench seed did exactly that to bring an existing role's password back to `.env`'s and failed on its first run. Create a role that is missing, alter one only when it no longer signs in, never both in one run; a test that changes a password twice has to wait out the five seconds (FEAT-0172, 2026-12-03).
- **`cqlsh` does not stop at a failed statement; it runs the rest and exits 2 at the end.** Measured on the bench's cqlsh (Cassandra 5.0.9): a failing statement gives exit 2 whether the script comes through stdin, `-e` or `-f`, and 0 only when every statement passed - but the statements after the failure have run by then (the seed's role file reported errors on lines 3 and 5 of one run). So read the exit code, and never order a file so that a later statement is only safe if an earlier one succeeded. (The first report of this work said stdin exits 0: that was older cqlsh behaviour recalled, not tested, and it is wrong for 5.0.) (FEAT-0172, 2026-12-03).
- **The official `cassandra` image has no environment switch for authentication, and the port opens before the logins exist.** `authenticator:` and `authorizer:` are plain lines of `/etc/cassandra/cassandra.yaml` (`AllowAllAuthenticator`, `AllowAllAuthorizer`) that `docker-entrypoint.sh` never touches; the bench service's `command` rewrites them with `sed` and then execs `docker-entrypoint.sh cassandra -f`. On the first start CQL listened after 120 s, and the default superuser `cassandra`/`cassandra` was created 10 s after "Startup complete" - a port probe says ready while every login is still refused. The healthcheck is a signed-in `cqlsh` query with a `start_period` of 180 s, and it tries the seeded superuser password first and the image's default second, because the seed changes it (FEAT-0172, 2026-12-03).
- **A password reaches `cqlsh` through `--credentials`, not `-p`.** `-p` puts it on a command line (and prints a warning); `--credentials <file>` takes an ini file with a `[PlainTextAuthProvider]` section holding `username` and `password`, which must be owned by the caller and not readable by group or others (`umask 077` before writing it): a 0644 file is skipped with "Credentials file … exists but is not used, because: the file is readable by group or other" and the sign-in then fails. No `cqlshrc` is needed beside it (FEAT-0172, 2026-12-03).

## Tool-Specific: Elasticsearch and OpenSearch (hs_core::elastic)

- **`_cat/indices` counts Lucene's documents, not yours.** `docs.count` includes every nested object as a document of its own: the bench's `hs-orders` holds 60 orders and reads 185, because each order's nested `items` are counted too. A search's total (`track_total_hits`) is the 60. The live test assumed the seed's figure and failed on it; a Documents column fed from `_cat/indices` will say the larger number for any index with a `nested` field (FEAT-0167, 2026-12-03).
- **A wildcard pattern that matches no index is not an error.** `POST /nope-*/_search` answers 200 with `"_shards":{"total":0}` and no hits, where a plain name that does not exist answers 404 `index_not_found_exception`. Read as it comes, a mistyped pattern is an empty result with nothing to say why; `Page::shards` is zero for it, and that is the only sign (FEAT-0167, 2026-12-03, seen on the bench's Elasticsearch 8.15.3).
- **Percent-encoding does not keep a name inside its path segment.** `index_seg` encoded everything but plain characters and so looked safe, but `..` has nothing to encode: `/../_search` is normalised by the URL parser, and with a base that has a path (`https://gw/es`) the request leaves it. Validate what goes into a path (refuse `.` and `..` as a whole name, and what the name's own grammar forbids) before encoding it, and test with a base that has a prefix (FEAT-0167 review, 2026-12-03).
- **A URL field takes a sign-in unless it is refused.** `https://user:pw@host` typed into a connection's address is saved in the profile as plain text, shown as its host on the credentials page, and reqwest turns it into Basic so it even connects - nothing fails. Refuse it in the form's save, in `resolve` (a hand-written profile) and strip it wherever the address is shown; the HTTP Server source of Logs already did (`split_url`), the new kind had to be told (FEAT-0167 review, 2026-12-03).
- **A launcher arm written before its tab exists is a dead end.** `tool_for_kind("elasticsearch")` answered `nosql` one item ahead of the NoSQL activity learning the kind: saving a profile un-hid that rail entry and Connect opened a tab that said it could not open it. An arm goes in with the tool that opens the kind; the launcher's test now fails when `tool_nosql::ui::KINDS` lists the kind and the arm has not moved (FEAT-0167 review, 2026-12-03).
- **Building an HTTP client reads the CA file.** `Http::with_tls` calls `std::fs::read`; built in `conn_test::probe` or in a click handler, that is file I/O on the UI thread, and a CA file on a share that does not answer holds the window. Resolve the profile where the vault is at hand, build the client inside the spawned future (FEAT-0167 review, 2026-12-03).
- **A sort value's unit is known; do not guess it.** The Logs source first read a hit's time with the Grafana source's `time_of`, which takes a small number for seconds: right for a data frame of unknown origin, wrong for Elasticsearch, which sorts a `date` as epoch milliseconds and a `date_nanos` as nanoseconds and never as seconds. A test with small times read 5,000 ms as 5,000,000. `tool_logs::elastic::sort_millis` knows the two units; and a mock's times should be real ones (2026 in milliseconds), or the code under test is fed values no server sends (FEAT-0168, 2026-12-03).
- **A fixed seed and a "last 24 hours" window do not meet.** The bench's `hs-logs` is dated 2026-11-01 to 2026-11-06 for every run, and the Logs source's first read is the last 24 hours: read on any later day it holds nothing, and the lines come with Load Older. The live test gives the reads a "now" of the midnight after the seed's last line; on screen the tab opens on its empty state. Shards that fail beside ones that answer are the other trap of the same index family: `hs-*` sorted by `@timestamp` fails the shards of `hs-orders` and `hs-products`, which have no such field, with a 200 - an error only when every shard fails (FEAT-0168, 2026-12-03).

## Headless and GUI Testing

- **A counter cannot be seeded twice.** `UPDATE … SET views = views + n` adds again on every run, so an "idempotent" seed doubles the figures; the bench seed runs its counter file only while `shop.page_views` is empty. Ordinary rows are fine because every key is fixed - which also means `now()` and `uuid()` have no place in a seed: the `timeuuid` clustering values are written out (FEAT-0172, 2026-12-03).
- **Moving a compose service to another profile does not recreate its container.** Compose leaves `profiles` out of the service's config hash: after `cassandra` moved from `core` to a profile of its own, `docker compose --profile cassandra up -d cassandra` answered `Running`, with the same container id and hash. That is the wanted result, but it also means a profile edit alone can never be the reason a container restarted - and `docker compose ps -q <service>` finds the container with no `--profile` flag at all, which is why the seeds decide by "is it running" (`running` in `seed/lib.sh`), never by profile (2026-12-03).
- **`docker compose config` prints every resolved value, passwords included.** To check that the file parses, or which services a profile holds, use `docker compose config --quiet` and `docker compose --profile <p> config --services`; neither prints a value. A key missing from `.env` shows up there as a "variable is not set. Defaulting to a blank string" warning, which is the cue that `.env` and `.env.example` have drifted apart (2026-12-03).

- **Clicks go to whatever is on top, not to the window you are driving.** With another app maximised and always-on-top (the Claude desktop app on a 4K screen, `WS_EX_TOPMOST`), mouse events at the scratch window's coordinates land in that app while the keyboard, held by the scratch window, still types into it; the screenshot tool hides other apps, so it looks as if the click did nothing. Check the stacking (`EnumWindows` with `WS_EX_TOPMOST`) and give the scratch window `SetWindowPos(HWND_TOPMOST, ..., SWP_NOMOVE|SWP_NOSIZE|SWP_SHOWWINDOW)`; then the clicks work. At 4K the 1736 x 900 window is about 660 x 340 in a 1456-wide screenshot, so zoom to read it (2026-11-27).

- **`gui-smoke.ps1` takes the machine from whoever is using it.** It moves the real pointer, sends real keys and needs the window in front; with the owner working in a browser on the same screen, their typing landed in the scratch window (a filter named "mail" appeared in a dialog nobody had typed into) and the scratch window sat over their page. Before driving, read `GetLastInputInfo`: an idle time that keeps returning to zero while the harness is silent is a person. Then drive the window from behind instead (2026-12-03):
  - **Input:** `PostMessage` `WM_MOUSEMOVE`, `WM_LBUTTONDOWN`, `WM_LBUTTONUP` to the window with client coordinates, and `WM_KEYDOWN` + `WM_CHAR` + `WM_KEYUP` for text (winit takes a key's text from the `WM_CHAR` that follows its `WM_KEYDOWN`; a `WM_CHAR` alone is dropped as "probably IME"). Chords cannot be posted - the thread's key state does not follow posted messages - so use the buttons.
  - **Hold the window's thread for each batch** (`SuspendThread`, post, `ResumeThread`). winit asks to be told when the pointer leaves on the first move, and with the real pointer elsewhere that `WM_MOUSELEAVE` is posted at once; egui-winit then forgets the pointer's place and drops the press. With the batch queued whole, the leave lands after the release.
  - **Arrive from beside the target.** winit does not report a move to where the pointer last was, and after the leave egui has no place for it: a second click on the same spot did nothing until each click started with a move one pixel off.
  - **Picture:** `PrintWindow(hwnd, hdc, PW_RENDERFULLCONTENT)` after `InvalidateRect` reads the window's own surface, covered or not. A minimised window cannot be captured; keep it shown at the bottom of the stack (`ShowWindow(SW_SHOWNOACTIVATE)`, `SetWindowPos(HWND_BOTTOM, …, SWP_NOACTIVATE)`).
  - **The start still takes the foreground once.** A new process's window is activated when it shows; `ShowWindow(SW_MINIMIZE)` hands the foreground to the window that had it, then restore without activating.
  - **A process started hidden reports a 16 x 16 helper as `MainWindowHandle`.** Find the real window with `EnumWindows`: the largest visible one of the process. Minimising the helper does nothing, which looks like the call being ignored.
  - **What it cannot do:** a drag (the release is never seen as part of one, so a resizable edge does not move), the wheel, a tooltip, and a right-click menu - the pointer is "gone" again in the frame after the click, and egui's context menu does not stay for a pointer that left (a menu that has always worked, a branch row's, does not show either, which is how to tell the driver's limit from a broken menu). Say so in the item rather than claim them; a menu's actions that also have a toolbar button or a palette command can be reached that way.
- **A dialog that remembers its size moves its controls between opens.** Add Source opened as tall as the form last shown in it, so a script that clicked the kind picker at the first open's coordinates missed it at the second. Take a picture after opening a dialog before clicking in it. The cause is the one recorded as "Two dialogs sharing one `Modal` id share a size", here one dialog whose form changes with a picker: the modal and its grid now take the source kind into their ids (2026-12-03).
- **`gui-smoke.ps1 wheel` could not scroll down.** `mouse_event` takes the delta as a `uint`, so `-480` was refused, and masking with `0xFFFFFFFF` did nothing because PowerShell reads that literal as the Int32 `-1`; the mask is `0xFFFFFFFFL`. Fixed 2026-10-31.
- **AdGuard breaks loopback connections to Windows-side servers.** Found 2026-10-31; the full entry with the 2026-11-02 diagnosis and the fix that actually works now lives under "Windows Environment and Build", since it is a machine/network problem rather than a GUI-testing one. The short version: pause is not enough, stop `Adguard Service`, and the CI runner is this machine so it fails there too.
- **The window cannot be made narrow.** Its minimum is its default size, 1720 x 860 (`WindowState::MIN_SIZE`, owner's rule 2026-10-23), enforced by the viewport, so `MoveWindow` to 1000 x 800 "succeeds" and the window keeps its width. The "narrow window" pass in ui.md's *Checking a screen* list is the default size; narrow a pane by dragging its column edge instead.
- **Another app can hold the foreground.** A launcher's hotspot window (`Nextstart`) kept the foreground and `SetForegroundWindow` was refused; a tap of Alt (`keybd_event 0x12`) before the call lets the harness take it (scratchpad `fg.ps1`, 2026-11-18).
- **`keys` can drop or add characters** in a long text typed into a multi-line field (a comment arrived as `gfdChecked the **logs* rotaton`). Read back what the server stored before blaming the app, and keep typed test text short.
- **The Windows/WSL bench containers were set up in ways that break quietly** (found 2026-11-08, CR-0095). `hs-kafka-sasl` and `hs-puppetdb-fake` bind-mount their config from WSL `/tmp` (`/tmp/hs_jaas.conf`, `/tmp/hs-puppetdb`; restored 2026-11-19 for `hs-kafka-sasl` by removing the empty root-owned directory as root and rendering `bench/config/kafka/hs_jaas.conf.template` with the `KAFKA_SASL_*` values of `bench/.env` into it, piped so no value is on a command line), and `hs-jenkins` mounts its init script and password file from a spare Claude session's scratchpad under `D:\Temp\claude\`: when those go, the containers fail to start (Docker creates an empty directory in place of a missing bind-mount source) or lose their setup. `hs-postgres` was created with `POSTGRES_USER=app`, so there was no `postgres` role and no `dev` role, and both a `postgres` login and `HS_PG`'s `dev` login failed - roles `dev` and `postgres` were added. The postgres image also trusts `127.0.0.1` *inside* the container, so a password check run with `docker exec … psql -h 127.0.0.1` passes with any password: check through the published port from outside. The "Bench WebDAV" profile points at `/dav`, which answers 404; the server is at `/`. And `hs-s3` (adobe/s3mock) checks no credentials at all, so any key works - the kit uses MinIO with real keys. Recreate the bench from `bench/` rather than relying on these.
- **Git Bash rewrites absolute paths in arguments to Windows programs**, `wsl` included: `wsl -e docker run … mosquitto -c /mosquitto-no-auth.conf` reached the container as `C:/Program Files/Git/mosquitto-no-auth.conf` and it restarted in a loop. Prefix the command with `MSYS_NO_PATHCONV=1`.

- **The WSL VM stops when nothing holds it, and every bench container restarts with it.** With no terminal open in the distro, each `wsl -d Ubuntu-24.04 -- ...` call boots the VM, runs, and lets it idle out again: `docker ps` says "Up 8 seconds" every time and Superset (90 s to start) never answers. Hold it open for the length of a check with a background `wsl -d Ubuntu-24.04 -- sleep 5400` (2026-11-30).
- **On the current build a control seen at `(sx, sy)` in a `shot` is clicked at `(sx-8, sy)`,** not `(sx-8, sy-31)`: the title bar is the app's own, so there is no caption height to subtract. A click computed the old way landed a row high (the label above a pinned connection instead of the connection; 2026-11-30).
- **Click coordinates.** `click x y` takes client coordinates. `shot` and `rawshot` capture `GetWindowRect`, which includes an 8 px invisible border. A control seen at `(sx, sy)` in a screenshot is clicked at `(sx-8, sy-31)`. Using the screenshot's numbers lands a row or two low. Anything below client height (960 − 39 = 921) fails with "is not over the dev window".
- **Minimum window size.** The window is at least 1720 × 860 (since 2026-10-23). Windows enforces that against user drags but lets other processes' `SetWindowPos` through, so `HyperStackApp::enforce_min_size` pushes back each frame. A harness asking for 1400 × 960 gets the small window for a frame, then 1720 × 860. Take screenshots after a pause, before clicking anything.
- **`focus-hs` resets the window size.** Every command except `rawshot` calls it. To test a resize, do the open and click in one harness invocation, and read the result with `GetWindowRect` from a `SetForegroundWindow` call. Clear topmost afterwards. Use `D:\Temp\focus-hs.ps1`. Don't send the vault password until a screenshot shows the HyperStack window in front.
- **Native dialogs.** The first click after a native file dialog closes only re-activates the window. Click twice, or screenshot after each click.
- **`GetWindowRect` vs client area.** Use `SetProcessDPIAware()` in PowerShell before taking coordinates. Otherwise clicks drift by a row or more.
- **Keyboard via `SendKeys`** works for Ctrl+P, Ctrl+T, and Escape. Synthetic `mouse_event` clicks land only where the screenshot says, after `SetProcessDPIAware`.
- **`SendKeys` lets go of Ctrl too soon for a key inside a web page.** A Browser page hands Ctrl+Tab, Ctrl+T and the like back through a message, and the host takes it only while the keys it names are still down (`keys_are_down`, FEAT-0159). `SendKeys("^{TAB}")` presses and releases within microseconds, so about one press in three was refused and it looked like a dropped key. Press the way a hand does: `keybd_event` Ctrl down, the key down and up, then Ctrl up some 60 ms later (the same call the Ctrl+wheel entry below uses). With that, six of six presses landed.
- **A stray glyph at the very edge** of a screenshot is the desktop behind the window's invisible border.
- **Headless rfd dialogs don't open.** Seed `layout.json` (editor root and path) instead of clicking Open Folder.
- **Linux/Xvfb.** The app panics at start without `libxkbcommon-x11-0`. Install it, plus `libgl1-mesa-dri`, and it renders with llvmpipe. With no window manager, `xdotool` input is ignored until `xdotool windowfocus <id>`. `xdotool type` needs `--` before text starting with `-`.
- **Xvfb modal dialogs** can leave the window without keyboard focus. Run `xdotool windowfocus <id>` again before typing.
- **Overlay-only checks.** Test a toolbar hard-right layout in a narrow window (`hard_right` in toolbars).
- **A context menu drawn over the tab strip cannot be clicked by the
  harness.** Right-clicking a tab opens the menu at the pointer, which
  on a 36 px strip puts its first item back inside the strip - and the
  synthetic click then activates the tab under it instead of the entry.
  Right-click near the *bottom* of the tab so the menu opens below the
  strip, and click there. A menu that opens over empty space (a sidebar
  row's) has never needed this. Found 2026-11-03 (CR-0029).
- **`gui-smoke.ps1` takes window-rect coordinates, not client ones.** Its `click` adds the `GetWindowRect` origin to the numbers you pass, and `shot` captures that same rect - so a control at `(sx, sy)` in the screenshot is clicked at exactly `sx, sy`. The `screenshot - (8, 31)` rule recorded for the screenshot sets belongs to the later `hs.ps1` harness, which works in client coordinates. Mixing them puts every click 31 px high, which lands on nothing and looks exactly like the window not being focused. Found 2026-10-31.
- **`$env:TEMP` is not `%LOCALAPPDATA%\Temp` on this machine.** It is `D:\Temp`, so `gui-smoke.ps1`'s scratch data folder is `D:\Temp\hs-gui-data`. Seeding fixtures into the AppData path instead silently does nothing - the app starts fine and simply shows no connections. Read it with `pwsh -NoProfile -c '$env:TEMP'` rather than assuming.
- **A seeded connection profile also needs to be in a per-kind subdirectory.** `Connections::load` walks the *directories* under `<workspace>/connections/` and reads the `.toml` files inside each, so a profile dropped straight into `connections/` is never seen - the activity just says "no servers yet" with nothing in the log. It belongs at `connections/<kind>/<name>.toml`, e.g. `connections/forgejo-actions/forgejo-bench.toml`.
- **An Automation or Tracker profile can be seeded with no credential at all.** `auth_kinds_for` allows `none` for every kind bar GitHub/GitLab, and Forgejo's `actions/tasks` answers anonymously, so a bench server can be driven in the app with `auth = "none"` and no vault and no token. Worth knowing before minting an access token to test a read-only path.
- **A seeded connection profile needs its kind table at the top level.** `ConnectionProfile.fields` is `#[serde(flatten)]`, so a SQLite profile is `[db]`, not `[fields.db]`; a file using the latter parses, loads and contributes no connection. Older hand-written fixtures in the scratch folders still have the wrong shape, which is why they do not appear either.
- **Prefer a context-menu route over typing into the editor.** Driving a feature that reads the editor's statement means getting focus into the editor, and clicking into it does not reliably take focus from the schema tree - the keys land nowhere and the shortcut then does nothing, which looks like the shortcut being unbound. Where the same action exists on a tree node's right-click menu (Compare Data…, Import CSV…), use that: it needs no typing and works first time.
- **A native file dialog leaves focus on the tab that opened it.** After an rfd save or open returns, the next `keys` can reach a different tab than the one you mean. Re-focus with `focus-hs.ps1` and click the intended tab before sending more keys; clicking into an editor does not always take focus from the schema tree.
- **An ERD entity is measured by the label, drawn with its columns.** `hs_diagram::layout::node_size` sized an `Entity` from `node.label` while `build` draws `entity_label(node)` - the table name plus one line per column. Boxes came out one word wide and every identifier wrapped inside them (`customer_id` as "customer" over "_id"). `node_size` now measures what it draws, wraps entities at 260 px and lets their height follow the column count. Any new node kind whose drawn text differs from its label needs the same. Found 2026-10-31.
- **A kittest context starts with no fonts.** Anything drawn with a named family panics with `FontFamily::Name("hs-editor") is not bound to any fonts`. Call `hs_ui::icons::install_fonts(ui.ctx())` on the first frame and return without drawing; draw from the second (see `hs-editor/tests/view.rs`, `hyperstack/src/db_tests.rs`).
- **A `ComboBox` carries its text on a child node,** so `get_by_label("<selected text>")` finds nothing. Reach it with `get_by_role(egui::accesskit::Role::ComboBox)` — `egui` re-exports `accesskit`, so no extra dependency. Its items are `selectable_value` buttons and *are* found by label once the popup is open.
- **A kittest click on a widget below the harness's viewport does nothing.** `get_by_label` still finds the button (the node exists), but the click is a pointer event at its rect, so off screen it lands on nothing and an assertion about the click's effect fails with no error to say why. A long Settings form put Save under a 900 px harness; build the harness tall enough (`settings_tests.rs` uses 2400 px), and make the test assert something only the click could cause, so a click that went nowhere cannot pass.
- **The Nerd Font codepoint for Lua draws "TeX".** `language_icon("lua")` returned a glyph that renders as the letters TeX at row size, which went unnoticed while it was muted grey; once it was the only mark on a coloured row it stood out. Look at every glyph on screen (the icons rule says so); Lua now uses the Material file icon (CR-0036).
- **A black product logo vanishes on the dark theme.** Devicon's GitHub (`#181616`), Kafka (`#231f20`) and MariaDB (`#003545`) are one dark colour, so on the dark surface the logo is a hole. Measure a logo's fills before vendoring it (a logo with no fill brighter than the background is a black one) and keep those kinds on a glyph in the text colour (`ConnTint::Text`, CR-0036).
- **Plain `ui.label` text is matched through the node's `value`,** not its label, which kittest handles; a heading or label is therefore queryable, but prefer waiting on a button that only appears in the state you want. `pump` in `db_tests.rs` waits on "Generate Migration" for that reason: it is drawn only once a compare has actually returned differences.
- **A whole tool can be driven headlessly.** `crate::bootstrap::services` on a temp `DataDir` with `NoopWaker` and `KdfParams::FAST` gives real services; `ToolContext` is a plain struct, so frames can be run with `Harness::new_ui_state` while the tool's own tokio session does real I/O. Run a palette command by setting a field the closure takes on the next frame, and poll for the result instead of assuming one frame is enough.

- **kittest's `drop_at` snaps a dragged panel back.** It sends
  `PointerGone` in the same frame as the release, and `egui::Panel` reads
  that as a cancelled resize. Send the release yourself
  (`Event::PointerButton { pressed: false, .. }`), run a few frames, then
  remove the pointer. Find a panel's edge by moving the pointer until the
  cursor turns into the resize arrow (CR-0091 column tests).
- **A content-sized panel can't be dragged wider.** `egui::Panel` keeps
  the width its content produced; a column holding only a heading and
  "Loading…" stays at its minimum and ignores a drag. Make the content
  fill the column (`ui.set_min_width(ui.available_width().floor())`).
- **`Harness::run` fails while something loads in the background.** A
  spinner asks for another repaint, and `run` gives up after a few steps
  with "exceeded max_steps". The Identity dashboard's Recent Changes is
  read on the runtime, which finished in time locally and in one CI run,
  then didn't on a busy runner (run 569). Step until the loaded state
  shows, with a deadline, instead of `run` (`idm_tests.rs`). Found
  2026-11-17.
- **`query_by_label_contains` panics on two matches, it does not return the first.** A line that is drawn twice (a pane and its sidebar, a label and its tooltip) makes `query_by_*` and `get_by_*` panic with "two or more nodes". When any match will do, ask for all and take one: `query_all_by_label_contains(text).next().is_some()` (the shell-start test of BUG-0083).
- **A hovered widget's tooltip repeats its label, so `get_by_label` finds two.** After `node.hover()` in `egui_kittest`, the tooltip that names the node is a second accessibility node with the same text and `get_by_label("Filter")` panics with "two or more nodes". Ask by role as well (`get_by_role_and_label(Role::Button, ..)`); the panic is also a cheap proof that the tooltip shows (FEAT-0140).
- **A hand-painted canvas is testable through the accessibility tree.** `painter.text` creates no accessibility node, so nothing painted can be found by a test. Giving each node an `ui.interact` with `widget_info(WidgetInfo::selected(Button, .., name))` makes it findable, clickable and measurable (`.rect()` inside the canvas's own rect at two window sizes) without any image snapshot - this repository has none (FEAT-0140).
- **Holding Ctrl while turning the wheel** needs `keybd_event(0x11, ..)` around the `mouse_event(0x0800, ..)`; `gui-smoke.ps1 wheel` sends the wheel alone. egui turns Ctrl+wheel into `zoom_delta()` and leaves `smooth_scroll_delta` at zero, so a canvas reads the first for zoom and the second for pan.
- **A native save dialog takes keys without `SetForegroundWindow`.** After the click that opens it, `SendKeys` of the path and Enter goes to the dialog; `gui-smoke.ps1 keys` would first bring the main window forward and miss it.


## Security and Vault

- **Secrets in test data.** Any test that writes a secret must grep the data folder afterwards.
- **A new place that keeps a secret must reach Settings → Security.** The credentials table listed connection profiles only, so Git credentials, container registries, AI providers - and container, WebDAV and Nexus profiles, whose kinds `row` did not match - were stored in the vault but never shown (BUG-0036). Add the store to `crate::credentials::rows_from` and its write-back to `apply_secret_edit`.
- **Vault-locked saves** must return an error (see Connection Forms).
- **Deleting a profile must delete its secrets too.** Settings' Delete called `Connections::remove`, which only deletes the profile's TOML file, so every password, token and key the profile had moved into the vault stayed there with nothing pointing at it (BUG-0043). Delete a connection through `Connections::remove_with_secrets`, which also refuses on a locked vault rather than orphaning them. The Credentials table lists by profile, so an orphan never shows; the vault file's size is what gives it away (79 bytes empty, 209 with one password, and still 209 after the delete).
- **Protected environments** default to read-only. Check this when a new tool exposes a write action.
- **A key derivation never runs under the vault's lock, or on the UI thread.** Argon2id at the vault's settings takes most of a second. In the dialog's frame that was a window that stood still from the click on Unlock; and `change_master` derived the new key while holding the state lock, so once the work moved to the blocking pool every `get` and `is_locked` on the UI thread would have waited behind it. Derive first, then take the lock; and run the whole step through `hyperstack::vault_work`, with the dialog saying what it is waiting for (BUG-0084).

- **A secret-looking key judged by substring masks the wrong things.**
  The Devtools .env editor's `looks_secret` matched substrings: `AUTH`
  masked `AUTH_LOCKOUT_THRESHOLD`, while `SMTP_PASS` showed because only
  `PASSWORD`/`PASSWD` were listed. Split the key into words (`_`, `-`,
  `.`, camelCase) and match whole words for short ones (`PASS`, `PWD`,
  `KEY`) and substrings only for unambiguous ones (`PASSWORD`,
  `SECRET`, `TOKEN`); test with both lists (owner's report, 2026-11-07).
## Cross-Platform

- **A folder name that differs only in case is the same folder.** NTFS and APFS compare names without case, so `Work` and `work` collide on disk. Name-clash checks for anything written to the file system must ignore case - `hs_core::storage::unique_name` does. The older copies in `tool-devtools::snippets::unique_name` (case-sensitive) and `tool-api::model::next_copy_name` are for names that never become paths.
- **Platform code** lives only in `hs-core::secrets`, `hs-core::storage::paths`, `hs-core::clipboard_files`, `hs-core::env_path`, and `hs-term::pty`. Linux clippy catches leaks.
- **BOM-less UTF-16 BE** is ambiguous. Don't guess it during automatic decode. Offer an explicit encoding choice to reopen the original bytes.
- **`canonicalize` on Windows** adds `\\?\` (see Windows).
- **Platform-specific test paths** (upper-case `SystemTemp`) need canonical or case-insensitive comparison (see Release Pipeline).

## Logs and subprocesses

- **A PowerShell script handed to `powershell -Command "..."` through
  `cmd /C` is printed, not run.** `cmd` passes the quotes on, PowerShell
  sees one double-quoted string expression and echoes it with `$vars`
  expanded to nothing. Use `-EncodedCommand` with the script as UTF-16LE
  base64 (`parse::eventlog_command`) and set
  `$ProgressPreference='SilentlyContinue'` first, or a `#< CLIXML` line
  lands in the output.
