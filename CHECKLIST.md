# HyperStack — implementation checklist

Mirrors the phases and milestones of [docs/07-roadmap.md](docs/07-roadmap.md).
States: `Completed` · `In-Progress` · `Pending`. Update a line only after the
work is verified (checks pass and the feature was exercised in the running
app), then commit and push.

Last updated: 2026-12-24 (BUG-0172 - a sudo-rs refusal names the Sudo Password - fixed and seen in the app, shipped in v0.175.15, task batch v0.22.15 Done; the last two app checks, FEAT-0177 (sudo on the bench server) and BUG-0166 (settings export and import), the owner typing both passwords; every batch is Done; the open items closed - CR-0113 (the test accepted), CR-0114 and FEAT-0170 (seen on the bench), BUG-0079 (not reproduced) - and depth phases I, M and S Completed with ScyllaDB and OpenSearch tried; BUG-0171 - every dropdown whose list can grow shows the rows added since its last opening - fixed and five of them seen in the app, shipped in v0.175.14, task batch v0.22.14 Done; BUG-0170 - Use Saved Credential shows connections saved since it was first opened - fixed and seen in the app, shipped in v0.175.13, task batch v0.22.13 Done; BUG-0169 - a reused token or API key keeps its kind - fixed and seen on the bench, shipped in v0.175.12, task batch v0.22.12 Done; FEAT-0121, FEAT-0122, FEAT-0124 and FEAT-0125 - their app checks seen whole on the bench: Jenkins, Redmine, Forgejo, a reused credential in Tracker and Automation; FEAT-0152 - smtp4dev and Inbucket seen whole on the bench, a second smtp4dev mailbox picked - Completed, task batch v0.12.0 Done; BUG-0141 - its test written, a list opened in a dialog stays above it - Completed, task batch v0.22.2 Done; BUG-0168 - the API Client's frame tests time the UI thread's work - Completed, task batch v0.22.11 Done, shipped with BUG-0167 in v0.175.11; BUG-0167 - a long Devtools output shows its first 20,000 characters instead of holding the window - Completed, task batch v0.22.10 Done; BUG-0082's App check made; BUG-0161 to BUG-0165 - Devtools, Logs, the Editor's Save As, the API Client and the Diagram Editor read and write picked files off the UI thread - Completed; BUG-0166 fixed and gated, its App box part done - settings export and import not checked, the owner skipped it; task batch v0.22.9 In-Progress) - before that 2026-12-20 (BUG-0160, the ERD's Export SVG off the UI thread, fixed and Completed; task batch v0.22.8 Done) - before that 2026-12-20 (BUG-0153 Completed on the owner's word; task batch v0.22.7 Done; Forge integration Completed) - before that 2026-12-20 (BUG-0158, CR-0115 and BUG-0159 fixed) - before that 2026-12-19 (FEAT-0163 Completed) - before that 2026-12-19 (BUG-0157 fixed) - before that 2026-12-19 (BUG-0140 Completed with S3's dialogs seen; BUG-0157 filed) - before that 2026-12-19 (FEAT-0169 Completed; Database's dialogs seen for BUG-0140) - before that 2026-12-19 (BUG-0156 fixed and Completed, and FEAT-0164 with it) - before that 2026-12-19 (a fourth round of app checks: FEAT-0166 and FEAT-0168 Completed; BUG-0156, a create panel leaving its list no room at the minimum window, filed) - before that 2026-12-18 (BUG-0154, a repository's Save asking for a name the form defaults, and BUG-0155, Allow Writes on Cassandra dropping the row being typed, found in that round, fixed and Completed) - before that 2026-12-18 (a third round of open App checks on the build of `main`: FEAT-0151, FEAT-0165, FEAT-0173 and FEAT-0174 Completed; pull requests' Closed and All seen for FEAT-0164) - before that 2026-12-18 (BUG-0151 and BUG-0152 fixed and Completed, BUG-0150 Completed, BUG-0153 - a long path squeezed into a Git file row - fixed and In-Progress until the owner confirms it is the overlap reported) - before that 2026-12-18 (open App checks made with the pointer on the running app: BUG-0138 and BUG-0139 Completed, FEAT-0178 Completed, BUG-0149 found, fixed and Completed, BUG-0150 fixed, FEAT-0171 Completed, BUG-0151 and BUG-0152 filed) - before that 2026-12-14 (the open App checks of v0.12.0 and v0.18.0 made against the bench: FEAT-0167 and BUG-0124 Completed, BUG-0135 to BUG-0138 filed) - before that 2026-12-13 (BUG-0134 Completed on the runner; v0.21.0 Done) - before that 2026-12-13 (CR-0111: the unlock asks first in Redis, NoSQL, Automation, Tracker, S3 and SSH) - before that 2026-12-13 (CR-0110: Queue's unlock under a protected environment asks first) - before that 2026-12-13 (BUG-0108 and BUG-0109 Completed: the bug seen on a build from before the fix, a Queue tab and a container's Remove seen following the protected environment) - before that 2026-12-13 (BUG-0134: the CI runner's build folder is pruned of the sets of the version before, by a script both workflows run; In-Progress until a removal is seen on the runner) - before that 2026-12-12 (BUG-0133 fixed: with several cursors in the editor a deletion takes the union of what each cursor asked for, so word deletions that reach each other no longer take text no cursor asked for) - before that 2026-12-12 (BUG-0132 fixed: typing and deleting at very many cursors move each cursor once and the editor's view draws only the cursors in sight; no cap on Select All Occurrences, a key at 500,000 cursors still holds the window 0.3 to 0.6 s; BUG-0133 filed for word deletion at carets close together) - before that 2026-12-12 (BUG-0131 fixed: the editor's Select All Occurrences places its cursors in one walk of the text; BUG-0132 filed for what very many cursors cost) - before that 2026-12-11 (BUG-0130 fixed: the editor's Find and Replace All place their matches in one walk of the text; BUG-0131 filed) - before that 2026-12-11 (BUG-0129 fixed: the Raw view and the plain Preview of a large API response are drawn without holding the window, and the editor's view draws a very long line by its columns in sight) - before that 2026-12-11 (BUG-0128 fixed: a large API response is read, and its history entry written, off the UI thread; BUG-0129 filed for the Raw view of such a response, found on the way) - before that 2026-12-11 (BUG-0127 fixed: a picture over the texture limit is shown scaled, in Graphics and in every picture preview; BUG-0128 filed for a hold in the API Client found on the way) - before that 2026-12-11 (the unticked checks on Completed items gone through: the holds of BUG-0084 to BUG-0088 seen in the stall log of a build from before their fixes, BUG-0081, BUG-0074 and CR-0102 seen on screen, three Test boxes closed by new tests, the remaining controls that could not wrap fixed as BUG-0126, and a Graphics crash found and filed as BUG-0127) - before that 2026-12-10 (the open on-screen checks of v0.8.0 to v0.21.0 gone through: v0.8.0 closed, BUG-0105 and FEAT-0148 Completed, a Database switch in the middle of a transaction seen for BUG-0108, and BUG-0124 and BUG-0125 found and fixed) - before that 2026-12-08 (depth phase R, ETL, Completed: FEAT-0142, the Hop Server, built, gated, tested live and seen on screen against the bench server) - before that 2026-12-06 (v0.21.0 released in v0.166.0 with the gate green: BUG-0110, a toolbar status chip folded into a column, BUG-0111, Redis's refusal showing a placeholder, and CR-0105, Allow Writes in S3 and SFTP, Completed and seen on screen; BUG-0108 seen in Database, Redis, S3 and SFTP and In-Progress until one of NoSQL, Queue, Automation, Tracker or Identity is seen; BUG-0109 In-Progress until Containers is seen; BUG-0107 Completed) - before that 2026-12-05 (v0.16.0 closed, BUG-0097 and BUG-0100 by the owner with boxes open; BUG-0106, an Email tab staying writable after its environment became protected, fixed and released in v0.165.2; BUG-0107, the Korean fallback font, built and seen on screen, awaiting the gate; the protected-guard audit filed as v0.21.0 (BUG-0108, BUG-0109, CR-0105), built today and not yet seen on screen or gated; the bench kit gained a Hop Server and seed data; depth phase S, the Email activity, built as FEAT-0148 to FEAT-0152, released in v0.165.0 with the gate green and seen on screen against all five bench mail servers, In-Progress until the rest of its screen check; BUG-0105, the CJK font fallback, In-Progress until its start-up time is measured) - before that 2026-12-04 (depth phase M, ELK, built as FEAT-0167 to FEAT-0171 and seen on screen against the bench Elasticsearch and Kibana, In-Progress with OpenSearch untested here and Discover after a Kibana sign-in not seen; depth phase J, the Forge section of the Git activity, built as FEAT-0162 to FEAT-0166 and seen on screen against the bench Forgejo, In-Progress until the row menus and the Checks view after a run are seen (the gate is green); BUG-0102 and BUG-0103 fixed, the gate pending; the Logs HTTP Server source built and seen on screen against local servers, FEAT-0161 In-Progress until it is tried on the owner's server; BUG-0101 fixed; depth phases M and I specified as FEAT-0167 to FEAT-0174; five Devtools tools released in v0.158.0; the tab and activity keys, the Browser's keys inside a page, the stall watch, Loading in the status bar and the first five holds it found released in v0.159.0 and seen on screen, FEAT-0160 still In-Progress; the remaining twelve holds (v0.15.0) released in v0.159.1 with their on-screen checks part done, two more filed as v0.16.0; the table designer (FEAT-0103) released in v0.127.0; the v0.7.4 and v0.7.6 batches and the 2026-11-06 follow-ups recorded; Kafka SASL verified against a broker; depth phases K, L and N still open on the servers this machine cannot run)

## Planning

| Item | State | Notes |
|---|---|---|
| Vision, scope, feature catalogue | Completed | `docs/01`, `docs/02` |
| Architecture, UI design, data model, security | Completed | `docs/03` – `docs/06` |
| Roadmap and decision records | Completed | `docs/07`, `docs/08` (ADR-001 … ADR-039) |
| Tool specs (24) | Completed | `docs/tools/`, one file per tool or activity |
| CI/CD and updater design | Completed | `docs/09` |
| Forgejo workflows and release scripts committed and green without a workspace | Completed | `.forgejo/workflows/`, `scripts/`, `keys/README.md` |
| Public GitHub mirror: build-time forge parameters, `.github/workflows/`, `changelog-section.ps1`, `sync-from-github.ps1`, version authority on Forgejo | In-Progress | Code, scripts, workflows and `docs/09` §10 done and gated locally; the GitHub repository, its `HS_MINISIGN_KEY` secret and the first tag release are the owner's set-up steps |

## Phase 0 — Foundation

| Item | State | Notes |
|---|---|---|
| Cargo workspace, `[workspace.package] version`, `deny.toml`, rustfmt/clippy clean | Completed | 2026-10-10, `phase-0` branch |
| Pester tests for `scripts/next-release.ps1` | Completed | `scripts/tests/next-release.Tests.ps1`: 33 cases on fixture repos; run in `ci.yml` |
| App icon master and derived sizes in `assets/icon/` (`hyperstack.ico`, PNG 16–512), `scripts/make-icons.ps1` | Completed | 2026-10-10 |
| Binary flags `--version`, `--self-test`, `--data-dir`, `--finish-update`; `build.rs` embeds `hyperstack.ico` + version resources; window icon via `with_icon` | Completed | `--finish-update` only waits for the old PID; the hand-over itself is M1 |
| `hs-core`: `Tool`/`ToolFactory`, `Services`, `ToolContext`, actions queue | Completed | |
| `hs-core`: tokio runtime, `UiWaker`, `Jobs`, `Events` | Completed | |
| `hs-core`: portable paths (`HyperStackData/`, writability probe, fallback), atomic TOML/JSON io, schema versioning | Completed | SQLite history db deferred to M3 (first consumer) |
| `hs-core`: `Connections`, `Environments`, variable substitution, `Secrets` (vault; keyring opt-in) | Completed | DPAPI remember-me deferred to M1 with the Updates/Security pages |
| `hs-core`: settings, shortcuts, i18n (Fluent), `tracing` with redaction | Completed | |
| `hs-ui`: theme, multi-row `TabStrip`, `Palette`, `Tree`, `DataTable` v1, toasts, dialogs, `EnvBanner`, `KeyValueEditor` | Completed | `SplitLayout` was built and removed with split panes on 2026-10-23 |
| `hyperstack` bin: window, title bar, activity rail, sidebar, dock, status bar, launcher, settings, workspaces, layout persistence | Completed | native window decorations in Phase 0; custom title bar later; workspaces as projects (create/clone/switch/delete, copy-from picker, per-workspace logo) 2026-10-11; launcher pinned-connection chips open or focus their SSH/S3/DB tab 2026-10-12 |
| Two dummy tools; `egui_kittest` interaction test for the tab strip | Completed | image snapshots skipped: the runner has no GPU |
| `portable-pty` verified on Windows (ConPTY DSR handshake) | Completed | PowerShell 7 profile loading is checked in M1 with the real terminal |
| Minisign key pair generated, `keys/minisign.pub` committed and embedded | Completed | key id `99C2A397C6491EAB` (`--unencrypted`), 2026-10-10 |
| `HS_MINISIGN_KEY` repository secret set on the forge (Settings → Actions → Secrets) | Completed | set by the owner, 2026-10-10 |
| `v0.1.0` published automatically and passes `verify-release.ps1` | Completed | release run 11, 2026-10-10; verified locally too |
| Phase 0 exit test (USB-stick move, no plaintext secret, nothing outside the folder) | Pending | |

## Phase 1 — MVP tools (v1.0)

### M1 · Terminal + Editor
| Item | State | Notes |
|---|---|---|
| `hs-term`: grid, listener, key encoding, `portable-pty`, shell profiles | Completed | ConPTY DSR handshake and exit detection, see CLAUDE.md |
| `tool-terminal`: tabs, splits, search, links, "open here", profile settings | Completed | search (Ctrl+Shift+F, regex/case, highlights) and Ctrl+click links (URLs, `path:line:col` → editor) 2026-10-11, also in the dock terminal; in-tab splits, broadcast and the task runner are later items of the spec |
| `hs-editor`: rope buffer, cursors, undo tree, syntect highlighting, gutter, find/replace, brackets, indent | Completed | undo is grouped linear history (tree deferred); per-line syntect cache with checkpoints; multi-cursor; Alt+F3 selects all occurrences because Ctrl+Shift+L locks the vault |
| `tool-editor`: project tree + watcher, VFS open/save, encodings, EOL, dirty handling, quick-open provider | Completed | local files only; `sftp://` and `s3://` arrive with M2; files > 32 MB open read-only, > 256 MB refused until the streaming mode |
| Markdown preview with native Mermaid subset | Completed | pulldown-cmark preview side by side (Ctrl+Shift+M); Mermaid flowcharts and sequence diagrams drawn natively (`hs-editor::mermaid`), checked against the diagrams in `docs/03` 2026-10-11 |
| Settings → Updates: version, Check now, notes, download + verify, restart-and-install, Revert | Completed | live-tested 2026-10-11: a dev build downloaded the published v0.3.0, verified it, renamed itself aside, relaunched v0.3.0 (`ok = true`), and `--revert-update` swapped the kept v0.2.0 back; both via the hidden headless flags |

### M2 · SSH/SFTP + S3
| Item | State | Notes |
|---|---|---|
| `tool-ssh`: profiles, auth methods (password/key/agent), known hosts, shell tab | Completed | ~/.ssh/config import, jump hosts and agent-forwarding are P1 |
| SFTP dual pane, transfers as Jobs, folder sync with the shell, edit-in-editor | Completed | 50/50 split tracks the window width, shell stable on mouse move (2026-10-11); transfer queue/resume, chmod dialog and the `sftp://` VFS are P1 |
| `Tunnels` service (local forward) | Completed | `hs_core::tunnels::Tunnels` + `hs_ssh::tunnels::TunnelManager`; SSH sidebar list and New Tunnel form; end-to-end test through the in-process server, live-tested through OpenSSH 2026-10-11; `-R`/`-D` are P1 |
| `tool-s3`: profiles, AWS import, SigV4 client, browsing, multipart upload, download, guarded delete, presign, `s3://` VFS | Completed | 2026-10-11: SigV4 verified against AWS examples; client tested end to end against moto (`HS_S3_ENDPOINT`); browsing, import, editor round trip, folder create and guarded delete exercised in the app. Upload/Download use native file dialogs, which cannot open headless, so they were exercised through the client test only. `s3://` VFS deferred (temp-file round trip like SFTP) |

### M3 · SQL database + NoSQL + Redis
| Item | State | Notes |
|---|---|---|
| `tool-db`: `DbSession`; SQLite, PostgreSQL, MySQL/MariaDB | Completed | 2026-10-12: `tests/drivers.rs` passes on SQLite, PostgreSQL 16 (incl. TLS `require`/`verify-full`) and MariaDB 10.11; streaming, row limit with server-side stop, cancel, introspection, read-only sessions |
| Schema browser, SQL editor with completion, run statement/selection/script, cancel | Completed | Exercised in the app on all three engines; error positions underlined; Escape cancels. `:name` parameter prompts and SQL formatting deferred |
| Result grid streaming, cell viewer, copy/export | Completed | Sort, filter, NULL styling, cell viewer, Fetch More, Copy As (6 formats), Export of all rows as a Job on a second connection (native save dialog, so not exercised headless; covered by the `FileSink` test). Column reorder/hide, transpose, Excel deferred |
| History, saved queries, transactions, read-only, destructive classifier, SSH tunnel | Completed | Guards exercised on a protected environment (refusal, Allow Writes, typed name); tunnel exercised through OpenSSH; the vault keeps the password (grep found no plaintext) |
| `tool-nosql`: `DocStore`; MongoDB (tree, find, aggregation, views, Extended JSON editing, guarded writes) | Completed | 2026-10-16: 27 unit tests plus `tests/live.rs` against MongoDB 7 in a container; exercised in the app (tree, find, table view, document editor). Schema inference and import/export pending (`docs/tools/nosql.md` §12) |
| `tool-nosql`: CouchDB (databases, `_rev`, Mango, attachments) | Completed | 2026-10-16 for databases, `_all_docs`, Mango `_find`, `_rev` conflict checks and bulk delete, against CouchDB 3 in a container; attachments and views pending |
| `tool-redis`: connection, SCAN tree, type viewers/editors, TTL, console, guards | Completed | 2026-10-16: 27 unit tests plus `tests/live.rs` against a real server (`HS_REDIS=…`); exercised in the app against Redis 8.6 — key tree with type badges, JSON/gzip/binary string viewers, list table, console rendering and the FLUSHALL guard, Info sections. Command completion, Pub/Sub, the live dashboard and Sentinel/Cluster sessions are still open (`docs/tools/redis.md` §11) |

### M4 · API client + Git
| Item | State | Notes |
|---|---|---|
| `tool-api`: request editor, auth (incl. OAuth2, SigV4), send, response viewer, history, curl import/export | Completed | editor, send, response viewer, history and curl import/export landed 2026-10-15..19; OAuth 2.0 (client-credentials, password, refresh grants with a token cache) and AWS SigV4 (`send::DynamicAuth`, signed with `hs_core::objstore::sigv4`) 2026-10-22, with a SigV4 known-answer test and an OAuth token fetch against a mock endpoint. The authorization-code flow and digest remain open (P1) |
| Collections as files, variable scopes, importers (Postman, Insomnia, Bruno, OpenAPI) | Completed | collections as files and Postman done 2026-10-15; Insomnia v4, Bruno folders and OpenAPI 3 (JSON/YAML) importers 2026-10-18 (`tool-api::importers`, 5 tests) |
| Git read side in the editor: `hs-git` (status, diffs, log, branches over the git CLI), branch + change letters in the tree, Source Control list, diff viewer (inline / side by side), history with commit details, gutter change markers | Completed | 2026-10-12, ahead of M4 at the owner's request: parsers and a real fixture repository in `hs-git` tests; exercised in the app on a repo with staged/unstaged/deleted/untracked files, a tag and a second branch (tree, list, both diff modes, arrow stepping, history and Down, Esc, live refresh on an outside edit, live gutter while typing) |
| `tool-git`: stage/unstage (file + hunk), commit, branches, stash, fetch/pull/push via CLI, protected-remote guard | Completed | Source Control supports stage/unstage/discard, commit/amend/sign-off with a Conventional Commit prefix picker, stash, branch create/switch/delete/rename, set upstream, remotes add/edit/remove, lightweight and annotated tag create/delete/push, fetch/pull/push, hunk actions, protected-push confirmation, merge/rebase/cherry-pick with Continue/Skip/Abort state controls, interactive rebase (pick/squash/fixup/drop/reorder), whole-file conflict resolution (Keep Ours / Keep Theirs / Mark as Resolved) and a block-by-block conflict editor with Ours / Theirs / Both / a typed result per block. Signed tags are deliberately left to the terminal so no pinentry prompt can block the app. Engine tests cover cherry-pick, rebase operations, interactive rebase, annotated tags and conflict parsing/resolution (all with fixture repositories that disable signing). |

### M5 · Logs + Devtools core
| Item | State | Notes |
|---|---|---|
| `tool-logs`: local file engine, SSH source, parsers, filters, highlights, structured view, find, bookmarks, saved sources | Completed | 2026-10-22: `engine::FileFollower` (append, truncation, rotation, 64 MB tail open; 3 tests), SSH `tail -F` over `hs_ssh::SshClient::exec`, local/remote command sources, pasted text; `parse` (plain, JSON, logfmt, syslog, nginx, postgres; 8 tests), `filter` chips + highlights (2 tests), saved sources and presets (1 test), virtualised list with structured columns, find, jump to time, bookmarks, detail pane, Open in Editor. P1 sources (Docker/k8s/journald/Event Log), merge and alerts remain |
| Logs: Auto picks a parser without withholding the log | Completed | `ingest` showed lines at once with a running guess and re-read the sample when the verdict changed, instead of buffering 64 lines first: `journalctl -f -u docker` on an idle unit looked empty until a parser was picked by hand (owner's report, 2026-10-23) |
| Logs: a syslog or plain line whose payload is logfmt gives up its level | Completed | `absorb_embedded_logfmt`: `level=`, `msg=` and `time=` inside a journalctl line become the record's level, message and timestamp, so the row colours and `level ≥ WARN` filters it (2026-10-23) |
| Logs: dashboard home tab | Completed | Saved sources, filter presets and open tabs as stats, Start Here actions, the saved sources as rows and the shared Open Here previews; the dashboard reports no uri and no affinity so it cannot steal an OpenRequest (2026-10-23) |
| Logs: sidebar in three sections, flat saved list, drag and edit | Completed | Saved Logs 40% / Running Service 30% / Filter Presets, each scrolling on its own; environment grouping dropped, `hs_ui::reorder` grips, `SavedSource::order` persisted, Edit Source… reuses the Add form and tidies the old file on a rename (2026-10-23) |
| Logs: Running Service detection | Completed | `services.rs`: process list, Docker, Podman, systemd and kubectl probed off the UI thread, matched against a `KNOWN` table of servers, existing paths only, falling back to the follow command; a saved service drops off the list; 3 tests (2026-10-23) |
| Logs: one tab per saved log | Completed | `TabInfo::uri` carries each tab's `current_uri`, so the sidebar focuses an open log instead of opening a second tab (2026-10-23) |
| Logs: the list scrolls horizontally | Completed | Rows claim the width of the longest line (`Shared::max_chars` × the monospace glyph), so `ScrollArea::both` has something to scroll and a long line is no longer cut, with or without the assistant column (2026-10-23) |
| Assistant: Markdown tables fit the panel | Completed | Cells wrap to the measured panel width instead of the unbounded width inside the horizontal scroll area, with a fair share per column; 3 kittest tests, one comparing a narrow panel with a wide one so an ignored width fails (2026-10-23) |
| Logs: the level word is coloured inline | Completed | `parse::level_span` finds it after a level key (`level=info`) or as a bare word, and the row paints that span in the level's colour through a `LayoutJob`; a highlight rule still wins (2026-10-23) |
| Logs: a running service fills the whole configure form | Completed | `services::format_for` picks the parser, and `AddSource::from_service` sets the source type, the path or the follow command and the connection (2026-10-23) |
| Settings: configurable AI prompt buttons | Completed | `hs_core::prompts` holds the shipped defaults for every activity and the user's changes (order, name, prompt, hidden, added); Settings → AI Assistant → Prompt Buttons edits them per activity and every tool reads `QuickAction::for_activity`; global, not per workspace; 6 tests; verified end to end (2026-10-23) |
| Logs: AI assistant column (§15.1) | Completed | `split_for_assistant`, review-only, five quick actions, a `filter` action block Insert turns into chips; context redacted first. Built 2026-10-23: hard-right toolbar control, `logs.ai` in the palette, context is the selection plus 40 records either side through `leaving` |
| Logs: JVM thread dumps as a format (§17) | Completed | `Format::ThreadDump`: one record per thread with its stack folded in; `thread`, `id`, `daemon`, `prio`, `tid`/`nid`, `activity`, `state`, `state_detail`, `top`, `frames`, `locked`, `waiting_for` as filterable fields read by `absorb_continuation` from the lines below each header; `BLOCKED` and the deadlock section coloured as errors; `is_thread_header` keeps the deadlock section's quoted references from inventing threads; detection by presence, not ratio; repeated dumps stay separate snapshots; Open Thread Dump… in the toolbar, dashboard and empty state, and paste through Add Source; 7 tests including a reassembly check that no line is lost (owner's request, 2026-10-24) |
| Assistant: a picture only goes to a model that can read one | Completed | `ai::VisionSupport` (Auto/Yes/No per provider, Auto reading the model name) stops a code model being handed an image, which LM Studio tokenised as text and never answered; the attachment is a JPEG once its PNG passes 400 KB and a PNG below that so a screenshot's small text survives; the assistant shows how long it has waited and warns when the picture is held back; 3 + 3 tests, sizes measured not assumed (owner's report, 2026-10-24) |
| Logs: a thread dump's summary bar (§17.1) | Completed | A count per state with `BLOCKED` leading and coloured as an error, and a deadlock banner that follows the cycle into the threads it names through `parse::deadlock_cycle`; every count and thread name adds a field chip, so it combines with any other filter. Reads `Shared::format` so it appears for an auto-detected dump, and recomputes on `Shared::version` rather than per frame; 5 tests (owner's request, 2026-10-24) |
| Logs: per-kind icons for saved and running rows | Completed | `services::icon_for` gives a database, web server, queue, runtime or identity glyph; `saved_icon` recognises a saved source's server from its path or follow command through the same `KNOWN` table, so a saved MySQL log and a running one look alike (owner's request, 2026-10-24) |
| Logs: a runtime's log path comes from the app, not the runtime | Completed | `services::app_home` reads the first real file path off the command line and `logs_under` looks beside it, so a Node or Python app offers its own log instead of an empty field; the app's directory is the fallback rather than a made-up filename (owner's report, 2026-10-24) |
| Logs: the lists are the same in every tab | Completed | A shared `LISTS_VERSION` every writer bumps and every tab watches: each tab loaded the files once when it was created, so another tab's save, rename, reorder or delete was invisible and a saved service stayed on the other tab's Running Service list (owner's report, 2026-10-24) |
| Logs: a refused log file says what to do | Completed | `engine::explain_open` keeps the real error and adds the remedy; MySQL and PostgreSQL on Windows keep their logs under ProgramData with an ACL that admits only the service account, so "Access is denied. (os error 5)" told the reader nothing; 3 tests (owner's report, 2026-10-24) |
| Settings: AI providers in their own card | Completed | Add, the list and the configuration moved inside a `form::section`, with the width measured inside the card, so the page reads as sections rather than one card followed by loose controls (owner's request, 2026-10-24) |
| Graphics: an image Properties card | Completed | `tool-graphics::meta` reads the container itself - PNG `pHYs`/`iCCP`/`sRGB`/`gAMA`, JPEG JFIF density and APP2 ICC - for format, dimensions, megapixels, reduced aspect ratio, colour model, bit depth, real transparency, resolution, print size, colour profile, size on disk and decoded size; nothing is guessed, and a field the file omits is left out; read once per file; 9 tests (owner's request, 2026-10-24) |
| Shell: a Problems inbox on `Services` | Completed | `hs_core::problems`, written by any tool and rendered in the bottom dock's Problems tab, which was a placeholder; the shell focuses the originating tab by `current_uri` and reports when that tab has closed (2026-10-24) |
| Logs: a highlight-rule editor | Completed | The rules had no UI at all and came only from `default_highlights()`; a modal from the toolbar and the palette edits pattern, colour, bold, enabled, Report and cooldown, and names an invalid regex instead of silently dropping the rule (2026-10-24) |
| Shell: no OS console window for internal commands | Completed | The microphone, Read Aloud and the updater's `tasklist` probe went through a bare `Command::new` and flashed a PowerShell/cmd console; all internal commands now use `paths::background_command`, and the rule is recorded in CLAUDE.md (owner's rule, 2026-10-24) |
| Logs: errors reach the Problems dock tab (§15.2) | Completed | `hs_core::problems` is a sink on `Services` any tool can write to (the dock tab was a placeholder); a highlight rule gained a Report switch and a per-rule cooldown, matches are deduplicated by shape key with a climbing count, capped at 500, redacted on the way out, scanned once per record and skipped entirely when no rule reports; a closing tab clears its own, and the jump goes by `current_uri` through `GOTO_MIME` so it scrolls to the record rather than reopening the source; 8 + 3 tests (2026-10-24) |
| Shell: a cross-tool searcher registry | Completed | `hs_core::search` on `Services`: each tool registers a `Searcher` and the binary wires them up, so the asking tool never depends on the answering one (ADR-004). An error is not an empty list, one searcher per store, a panicking searcher becomes a failed answer, paths resolve at search time so a workspace switch is safe, `Query::exclude` skips one source without skipping its searcher, and answers come back in a stable order; 9 tests (2026-10-24) |
| Logs: Find Everywhere, correlate by id (§15.3) | Completed | Detection from a correlation-id field name or a UUID/hex/ULID token in the line; searched in parallel across other open Logs tabs (registered weakly, so a closed tab drops out), the SQL query history (read-only, this workspace, LIKE wildcards escaped) and the API client history (headers first, then URL, query and body, naming which); results grouped by tool under the record, each row opening the right tab, and a hit with nowhere to go says so. Redis is the one source not wired up - it needs a live connection and `tool-redis`'s driver - and is now a `Searcher` impl away; 22 tests across the four crates (2026-10-24) |
| Logs: redaction rules (§15.4) | Completed | `logs/redaction.toml` per workspace with defaults for bearer tokens, JWTs, passwords, AWS keys, api keys and e-mail; applied on Copy, Copy as JSON, Save Filtered…, assistant context and Problems entries; Mask Secrets toggle in the view; grep-the-file test as the vault has. Built 2026-10-23: `redact::RuleSet`/`Redactor`, one `LogsTool::leaving` funnel for every export, Mask Secrets in the toolbar; 6 tests including a written export grepped for four fixture secrets; verified live on a fixture log |
| Logs: collapse repeats (§15.5) | Completed | A shape key normalising numbers, UUIDs, hex ids, quoted strings and paths; consecutive same-shape records fold into one row with a count and span; shared with top-messages and Problems dedup. Built 2026-10-23: `shape::key`/`shape::fold`, a Collapse toggle, a ×N tag that opens the run on click; 7 tests; verified live on a 16-line fixture drawn as 5 rows, ×8 expanding to its records |
| Logs: the chart, and the sparkline as navigator (§10, §15.6) | Completed | `chart.rs`: the bucket follows the span in round units under `TARGET_BARS`, counted over the filtered window, gaps kept, a bar coloured by its worst level, undated records reported not hidden; click to jump (releasing Follow), drag from `press_origin` to select, Filter to Range replaces the existing after/before pair; rebuilt on version change, never per frame; 11 tests (2026-10-24) |
| Logs: saved investigations (§15.7) | Completed | `views.rs` writes `logs/views/<slug>.toml` holding the source by value (so it survives that source being renamed or deleted), chips, highlights, pinned columns, bookmarks with their notes, time zone and Follow; its own sidebar section, a naming dialog, a palette command, and Follow off on reopen; 7 tests (2026-10-24) |
| Logs: diff two time windows (§15.8) | Completed | `chart::diff_windows` counts shapes in A and B and reports appeared / vanished / moved, biggest move first with ties broken by shape so the table is stable; appeared and vanished survive any threshold; a row filters to that shape in that window. Needed a `shape::key` fix first - no word boundary between a digit and a letter meant `31ms` was never normalised, so every duration was its own shape; 9 tests (2026-10-24) |
| `tool-devtools`: JSON/YAML/TOML/XML, JWT, Base64/URL/hex, regex, cron, UUID/ULID/hash, timestamp, diff | Completed | JSON/YAML/TOML/XML, JWT, Base64/URL, hashes, generators (UUID/ULID), cron and the timestamp converter landed 2026-10-15..17; Regex Tester and Text Diff 2026-10-18 (`regex_tool`, `diff_tool`, 5 tests) |

### Container activity (owner's request, 2026-10-24, before M6)

Specified in `docs/tools/containers.md` §10, which adds the activity shell to the existing §1-§9 resource requirements; decided in ADR-026. A container
host is a `ConnectionProfile` of kind `docker`/`podman`/`k8s`/`wincontainer`,
so the vault, environments, read-only handling and ordering come from the
store that already exists.

| Phase | State | Notes |
|---|---|---|
| 1 · `DataTable` scrolls; container kinds; Settings → Containers; vault wiring | Completed | `DataTable` computes its own content width and bounds the inner `Ui` to it, so a table wider than its pane scrolls instead of clipping (4 tests, one failing against the old behaviour); S3 and SFTP fixed with it. `podman` and `wincontainer` joined the connection kinds, with `CONTAINER_KINDS`/`is_container_kind`/`is_cluster_kind` so no caller keeps its own list. New `hs-container` crate owns `[container]` fields and the list of which of them are secrets, so a field added later cannot be written in the clear (7 tests). Settings → Containers between Connections and Editor: kind-filtered Container List with per-kind reordering, the per-kind forms, Defaults and Safety, Tools. The connection detail column was extracted from `connections()` so both pages share one form rather than duplicating one that writes to the vault (2026-10-24) |
| 2 · `hs-container` Docker/Podman driver | Completed | The CLI rather than `bollard`, decided while building it (§10.3a): `bollard` reaches a socket and a TCP host but not an engine in WSL or over SSH, while prefixing reaches all four, and one `--format '{{json .}}'` parser serves both engines. `model` parses either engine's shape - Docker's line-delimited JSON with human-string labels and ports, Podman's array with `Id`/arrays/objects - and handles IPv6 mappings and `=` inside label values; `cli` builds the argv for each transport with the flags in the only order the engine CLI accepts; `run` executes it windowless and tells an unreachable daemon from a refusal, because the remedies differ. 41 unit tests plus `tests/live.rs`, verified against Docker 29.5.0 in WSL (4 containers, 4 images, 5 volumes, 3 networks). `bollard` deferred to phase 4, where streaming is actually needed (2026-10-24) |
| 3 · Activity, rail entry, dashboard, two-section sidebar, one tab per host | Completed | `tool-containers`: rail entry between S3 and Database (the rail is user-ordered, so only a default), a permanent dashboard home tab reporting **no** uri and **no** affinity so it cannot steal the activity's requests, the 40/60 sidebar with Add Container going to Settings as Add Connection does elsewhere, and `container://<id>` as the uri so one host is one tab. A host tab reads the engine on a worker thread, drains at frame start, and reads only when first drawn so restoring ten tabs does not probe ten engines at start-up. Opens from both `HOST_MIME` and `OpenRequest::Connection`, refusing a non-container profile. Saved configs live in `<workspace>/containers/*.toml` named by slug. 14 tests (2026-10-24) |
| 4 · Docker pane (Portainer-shaped) | Completed | Resource rail with counts, the filterable table, and a detail block with the ports and the verbs; Start/Stop/Restart/Kill/Remove follow the state, run off the UI thread and re-read on the same worker, and a destructive verb against a protected environment or read-only host is disabled and says which. **Published ports are links** (`hs_container::web`): wildcard addresses become the engine's own machine, localhost for local *and WSL* since Windows forwards the port, the SSH profile's host for a tunnelled engine (resolved by the tool, since `hs-container` must not depend on `hs-ssh`), IPv6 bracketed once, conventional TLS ports `https`; anything unreachable stays plain text with a reason. Logs and Exec hand off rather than being rebuilt, and **Scan Local** offers what this machine has. Three bugs only running found: a request into an activity never opened was swallowed by its home tab, `docker logs` hides a container's stderr from a stdout reader, and a distroless image has no `/bin/sh` (now Settings → Containers → Shell for Exec). 72 tests; verified on screen against Docker 29.5.0 in WSL — port link opened `https://localhost:9443`, the Logs tab followed 786 lines (2026-10-24) |
| 5 · Compose and Swarm | Completed | `hs_container::compose` rebuilds projects from the containers' own labels, so nothing goes stale when `docker compose` is run in a terminal; `docker compose ls -a` supplies the config files, which the label string cannot represent unambiguously (it is comma-joined, and so is the label set). Verbs shell out to `docker compose` for fidelity, `up` always `-d`; a project with no known file is offered only the verbs that work from the label and told why. `hs_container::swarm` reads `docker info` first and treats "not in a swarm" as a state, telling a worker apart from an engine in no swarm; off a swarm the three listings are not run at all. Compose and deploy write progress to stderr, so they go through `run::output_with_stderr` and the pane shows it. Rail gains Projects, Stacks, Services and Nodes. 25 new tests (109 in the crate); verified against Docker 29.5.0 and Compose 5.1.3 in WSL (2026-10-24) |
| 6 · Kubernetes driver and the Lens-shaped pane | Completed | `hs_container::k8s` through `kube` + `k8s-openapi` as the spec chose - in process, no `kubectl` on the machine, and kubeconfig `exec` credential plugins run because `kube` runs them. What a pane shows is not what the API returns: a pod's Status is the sentence Kubernetes never sends, derived from the container statuses as `kubectl` derives it, which is the bulk of the file and is pure so the broken cases are testable without a cluster. An account refused one listing still gets the rest. `tool-containers::cluster` is the Lens pane: header counts, the namespace **above** the rail because it narrows every list (and a change is a re-read, not a filter), seven resources with counts, the shared table, and a detail block under the list - two columns rather than three, since a third leaves the list too narrow at the 1720 px minimum and the Docker pane next door already puts its detail underneath. YAML is fetched per object on request; a **secret's values never reach it**, and neither does the `last-applied-configuration` annotation, which for an applied secret is a verbatim copy of those values and duly showed `"DB_PASSWORD":"hunter2"` under a redacted `data` block on the bench - dropped for every kind, not for secrets alone. Pod Logs/Exec/Scale/Restart move to phase 7 with the other actions (spec §10.10). 18 new tests; verified on screen against k3s 1.34 in WSL - `ImagePullBackOff` derived for the broken pod, the cluster-scoped Nodes list disabling the picker, 21 events newest-first, the pod's YAML in full, the secret's redacted (2026-10-24) |
| 7 · Apply with a dry-run diff, port-forward, CRD discovery, pod Logs/Exec/Scale/Restart | Completed | Pod **Logs** stream from the API server into a Logs activity tab - `SourceSpec::K8sPod`, a published MIME contract between the two tools and no `kubectl` anywhere; `tool-logs` depends on `hs-container` the same way it already depends on `hs-ssh` (a driver library is not a tool crate, ADR-004). **Restart** writes the `restartedAt` annotation, which *is* a rollout - deleting pods would lose the surge rules; **Scale** sends a merge patch to the `scale` subresource as `kubectl scale` does, and asks first because scaling to zero takes a service down; **Delete** asks and names the object. A refused verb is disabled and says why, and every write re-reads on the same worker. **Apply** is server-side apply under the field manager `hyperstack`, gated behind a **dry run** whose preview is the server's own diff; a multi-document manifest is applied one document at a time and a failure names which. Two bugs only running found: `PatchParams::force()` is refused with `Patch::Merge` before the request leaves the process, and a request that failed to *build* was being reported as "could not reach the cluster". **Custom resources** are a rail entry: the definitions read from `apiextensions.k8s.io` rather than by walking discovery over every group, each definition's schema as its YAML, and List Objects for the objects of that kind (name, namespace, age - a custom resource's own fields are whatever its author chose). **Port forward** opens a local port onto a pod through the API server's `portforward` subresource and shows it as a link; it deliberately does **not** go through the `Tunnels` service, whose `ForwardSpec` is SSH-shaped and would have to be given an `ssh_id` that does not exist. A third bug running found: **All namespaces could not be selected** on a profile with a default namespace - choosing it emptied the field and the read put the profile's namespace back, so empty now means "chosen: all" and a separate flag means "not chosen yet". Verified against k3s 1.34 in WSL: scaled web 2 to 3, followed a pod's log, created a ConfigMap through Dry Run then Apply and deleted it again, listed the four k3s CRDs and the five Addon objects, and fetched nginx's index page through a forward on 127.0.0.1 (HTTP 200) before stopping it. **Exec** opens the pod's shell in the Terminal activity: `hs_container::exec` wraps the API server's `exec` subresource as an `hs_term` transport exactly as `hs-ssh` wraps a shell channel, and the hand-over rides in `OpenRequest::Terminal`'s existing `host` field (`k8s://<conn>/<ns>/<pod>/<container>`) so no request variant changes. Guarded on a read-only host or protected environment - a shell in a pod is unbounded write access - which the Docker pane's Exec is not; aligning that belongs with a change to the Docker side. Two more bugs only running found: `AttachedProcess` owns the connection, so letting it drop at the end of the function ended the session before it started ("exited with code 0", no output), and a `take_status()` that resolves with **no** status is not an exit. Verified against k3s 1.34: an interactive, colouring TTY in an nginx pod - `hostname` answered with the pod's name (2026-10-25) |
| 8 · AI assistant, prompt buttons, action blocks, Problems feed | Completed | The assistant is the shared panel at the toolbar's hard right, told only what is on screen - host, open list, selected object with its facts, recent events, and the YAML in the pane. Twelve prompt buttons ship through `prompts::DEFAULTS`, so Settings → AI Assistant → Prompt Buttons renames, re-orders and hides them with no migration, exactly as the spec predicted. A **yaml** block lands in the YAML pane, where Dry Run and Apply already are - the assistant gets no path to the cluster that a typed manifest does not have - and an **hs-container** block is a structured action (scale, restart, set image) that is parsed, **confirmed**, then run through the ordinary verb and apply paths; an unknown verb is refused in words rather than half-read. Set Image is expressed as a one-container manifest so server-side apply changes that image and claims ownership of nothing else. On a read-only host or protected environment the system prompt says so, so the answer suggests instead of offering (ADR-019). **Problems**: unhealthy pods, workloads short of replicas, unready nodes, stopped containers and failing health checks post one row per object, once per read rather than per frame, using the same judgement the header's "needs attention" makes so the two never disagree. Verified on screen against k3s 1.34 and Docker 29.5.0: the assistant column opens and narrows the pane, the twelve buttons are in Settings, and the inbox showed the broken pod (error) and its deployment (warning). The **Apply button on an action block was not exercised on screen** - it needs a configured AI provider, which this bench has none of; the parsing, the patch shape and the refusals are covered by tests (2026-10-25) |
| 9 · Sidebar and Settings polish across every connection activity | Completed | Owner's review of 2026-10-25. The container host list gained the **drag grip** its spec always called for and **Pin to Home**, by using the `connection_row` every other activity's list already used; the activity gained a rail colour of its own for Coloured Activity Icons. **Edit This Connection…** is first in that shared menu everywhere (Edit This Host… for a container), opening Settings with the profile selected rather than only the page. **Connect** sits after Test Connection in both forms and shares one `save_draft` with Save, so what opens is what reached disk. The connection form is **one column** again - its sections were drawn straight into the page's horizontal split and laid out side by side. Images, volumes, networks, stacks, services and nodes got **detail views** (`docker::summary`, with the containers running an image). **One tab per host** fixed: the sidebar asked with a `Text` request, which the shell has no reuse rule for, so it asks as a connection now. S3's **buckets moved out of the sidebar into a column of the pane**, with the folders of the open bucket under it (2026-10-25) |

### Shell fixes from the owner's review (2026-10-25)

| Item | State | Notes |
|---|---|---|
| Closing the window hangs the process | Completed | The tokio `Runtime`'s `Drop` waits for every blocking task and `main` returning is what drops it; a follower parked in a blocking read never returns. Reproduced with a Logs tab following a quiet container (alive and unresponsive after 60 s, with the `cmd /C wsl … docker logs --follow` child still there), fixed by leaving through `std::process::exit` after the layout is saved and the tools dropped, plus a watchdog armed on the first close request. Verified: 2.1-2.5 s to exit with that same tab open |
| Restart and Install leaves two copies running | Completed | The same hang - the new version waits 30 s for the old pid and then opens beside it. Fixed by the above; the updater's own close arms the watchdog too |
| A followed command outlives its tab | Completed | The stop flag never reaches a thread parked in `read`, so the `Runner` kills the child, and on Windows the tree (killing `cmd /C …` leaves `wsl.exe` holding the pipe). 78 orphans from earlier runs were cleaned up; verified 1 follower while open, 0 after closing the tab. Regression test asserts the read ends on drop, with a timeout so the failure is a failure rather than a hang |
| Toolbar in the work pane's column; rail and sidebar a row higher | Completed | The toolbar is its own panel declared after the two left panels, so it spans what they leave - as the status bar already did - and is skipped when the tab has no toolbar. Verified on screen against the owner's "Proposed Toolbar" shot |
| No tab is bound to an environment | Completed | `Tool::environment` removed with its two consumers: the banner's "This tab is pinned to …" note and the tab colour fallback. The banner is the workspace's active environment, the same for every tab. The connection profile keeps its Environment field, which is what the protected read-only guard reads |
| Home gains an activity toolbar | Completed | The rail's own entries for this workspace, in rail order, icons only with the name on hover, Settings after a separator; colours follow Coloured Activity Icons. A click opens the activity's dashboard (the request carries no item), and Settings opens on its last page - verified on screen: General the first time, Connections after a visit |
| New Note and the strip's `+` do nothing | Completed | Both ask for a new tab, and the "open this activity → its dashboard" shortcut answered them by focusing the dashboard already in front. It is gated on `reuse` now, so an explicit new-tab request is never swallowed, and the `+` asks for a new tab of the activity rather than for the activity. Containers hides the `+` altogether (owner's decision), as the other connection activities do. Verified on screen: New Note and `+` each open a note tab |
| A connection tab is named after its connection | Completed | S3 titled its tab after the *bucket*; it takes the profile's name now, kept in its own saved state so a restored tab reads right before anything connects. Every connection activity also follows a rename (`ConnectionsChanged`) without disturbing the session. Verified on screen |


### Icon work from the owner's review (2026-10-26)

| Item | State | Notes |
|---|---|---|
| Outline on activity icons, theme-aware, slightly thick | Completed | `hs_ui::icons::outlined_text`: epaint has no text stroke, so the ring is the glyph drawn eight times at 1.5 pt offsets (diagonals by √½) under the real one. `Theme::icon_outline` picks light on dark and dark on light. Gated to **coloured** icons - around a plain one, already the theme's text colour, the ring reads as a glow. Verified on screen in both modes |
| A switch for it in Settings → Appearance → Sidebar | Completed | `appearance.rail_icon_outline`, on by default and disabled (with a reason on hover) while Coloured Activity Icons is off. A test parses a settings file written before the field existed and asserts it comes back **on**, since the container's `#[serde(default)]` is what fills it |
| Home toolbar: bigger icons, gaps, hover indicator | Completed | 22 px glyphs, 8 px apart, and a hover plate with an accent edge. Verified on screen |
| A tab wears its own item's icon | Completed | `Tool::tab_icon` in Terminal (shell profile, CLI profile, pod), Containers (host kind), Graphics (kind) and Devtools (utility). The container kind and the CLI key live in the tab's saved state, because `tab_icon` is asked every frame with no `Services`; the container kind is re-taken on the first draw so an older tab heals. Verified on screen in all four: Git Bash's branch and WSL's penguin, a Kubernetes polygon beside a Docker container, image/icon/diagram, and five different Devtools utilities |


### Icons, tooltips and the top bar (owner's review, 2026-10-26)

| Item | State | Notes |
|---|---|---|
| Tooltips above the mouse cursor | Completed | `TipExt` anchors to the pointer with a 16 pt gap. egui has no global anchor - `on_hover_text` anchors to the widget - so all 156 call sites across 35 files were converted, and `tip_disabled` was added for the disabled case. Measured on screen: the tooltip's bottom edge lands ~19 px above the cursor; near the window top it falls back to below |
| Devtools' sidebar highlighted and swallowed Base64 | Completed | The dashboard's `self.utility` is only its default, so the row read as selected and the `!=` guard refused the click on it. The row now asks what the **active tab** holds |
| Both dashboards keep their activity's icon | Completed | A consequence of `tab_icon`: Graphics showed a house, Devtools whatever utility the field defaulted to |
| Terminal toolbar: no picker, no size, Clear gets an icon | Completed | The tab is its shell now that it carries the shell's name and icon |
| Graphics: Properties above Transparency | Completed | What the file *is* before what to do to it |
| SSH tunnels: several forwards per host, tidily | Completed | The list groups by the host each forward goes through, with a count; the add card has a heading, the fields in the order they are thought about, and **Add Another**, which keeps the host and clears the ports |
| Every shell has its own icon | Completed | Two drawings of the PowerShell brand tell 7 from Windows PowerShell; cmd, Git Bash and each WSL distribution have their own. Nushell has no Nerd Font logo and takes the windowed terminal. Verified on screen - the first glyph tried for Git Bash drew a cube, so it kept the branch mark |
| An SSH host wears its OS | Completed, **probe unverified live** | `hs_ssh::os`: one read-only probe, parsed by a pure function with 9 unit tests (Ubuntu, a derivative via `ID_LIKE`, the Red Hat rebuilds, macOS/BSD, WSL, Windows, empty, name-only, id round-trip). The id is kept on the profile so the sidebar needs no connection. **The probe itself has not been run against a live SSH server**: the in-repo test server has no `exec` handler, and the containerised one was not reachable within the time spent. The glyph table is proven by the WSL rows in the Terminal list, which read from it |
| Fields readable in every theme | Completed | `Theme::field_bg()` + an outline on inactive widgets; covers combo, checkbox, radio, slider rail and text edit. `every_scheme_separates_a_field_from_its_card` enforces it |
| Work pane header band | Completed | All thirteen: Scratchpad, Editor, Terminal, SSH, Database, Redis, NoSQL, S3, Container, API, Image, Icon, Diagram editor and generator, Logs. Tools return `ToolHeader`; the shell draws it, so spacing and emphasis cannot drift. Empty facts drop out with their rules; a fact may colour its leading word where the colour is information (HTTP methods) |
| Multi-row toolbars | Completed | `toolbar::row_break` allocates the row's full width, which is what forces a wrap in `horizontal_wrapped` - `available_width()` would be a stub that fits where it is. Logs 3 rows, Diagram editor 2 |
| Empty toolbar strips removed | Completed | `Tool::draws_toolbar()`; Devtools, Browser and Settings |
| Editor: language toolchain version | Completed | `langver` asks each toolchain once on the blocking pool and caches it; one parser copes with rustc, go, java, node, python, php and lua formats |
| Editor sidebar lists the workspace's projects | Completed | Language logo, name, path, drag to reorder; right-click for Edit This Project Settings (jumps into Settings with it selected) and Remove From List. One tab per project - a second click focuses rather than duplicates |
| Editor work pane is two columns | Completed | Project / Source Control in a resizable left column, editor tabs on the right, toolbar spanning both, and a Folder toggle to collapse it |
| Editor dashboard and permanent tab | Completed | All three of `wants_home_tab`/`home_is_dashboard`/`wants_dashboard_home`. The tab wears the Workspace icon and the workspace name - read in `set_home_tab`, not `ui`, because a tab nobody draws never runs `ui` |
| Saved AI providers show their own logo | Completed | `provider_icon` matches a saved provider back to its gallery entry on kind + endpoint; a hand-edited endpoint falls back to the capability glyph rather than guessing |
| Per-project Git settings | Completed | user.name, user.email, user.signingkey, commit.gpgsign (Inherit/Yes/No), init.defaultBranch, remote.origin.url - all `--local`, and an empty field unsets rather than blanks |
| Editor: the workspace keeps a project list | Completed | `hs_core::projects`, one `projects.toml` per workspace: name, root, detected language, order, per-project Git identity. Loaded into `Services` at start-up and on every workspace switch |
| Settings -> Editor -> Project List | Completed | Top card of the page: drag to reorder, language logo per row, Add Project Folder, and per-project settings for name, root and Git user/e-mail (written to that repository's own `.git/config`, never global) |
| Scratchpad preview resolves variables and opens links in the Browser | Completed | `Environments::substitute_lenient`; `markdown::render` returns `MarkdownResponse { link_clicked }` from link ranges kept beside the `LayoutJob`, bare `http(s)://` addresses autolinked; the tool opens the URL with `OpenRequest::Url` |
| Collection variables compare and sync across collections and workspaces | Completed | `collection_copy_dialog`: source workspace + collection (read from disk, so what a request would see), New/Same/Differs per key, Copy Selected or Sync All into the draft |
| Globals are one application-wide set | Completed | `hs_core::globals` (`HyperStackData/globals.json`), applied to every `Environments` the app loads and re-applied on save; the API client reads the shared file and refreshes on `globals::version()`; a legacy per-workspace file is migrated once |
| Settings -> Environments: Collection Variables and Global Variables cards | Completed | Same list/detail shape as the environment card; `VarSource` drives the right column; a collection save publishes `api.collections` so open tabs reload |
| A workspace switch keeps every tab alive | Completed | `HyperStackApp::parked` holds the leaving workspace's `TabSpace`; tab ids come from `tabspace::NEXT_TAB_ID`; tunnels no longer stopped on switch |
| The Browser address bar takes keys after New Tab | Completed | The host reads egui focus itself: SetFocus back to the main window on an egui click, views disabled while a text field is focused, re-applied as a new view's child window appears |
| Script variable aliases | Completed | `pm.environmentVariables` / `pm.globalVariables` / `pm.collectionVars` / `postman.*` name the Postman scopes |
| Apply reads what a model actually writes | Completed | `assist::normalise`: `action`/`type`/`kind` tags, camelCase and kebab-case, tagless request descriptions |
| Test Connection for every connection kind | Completed | Probes for docker/podman/wincontainer (CLI on the blocking pool), k8s (API server), qdrant, webdav, nexus |
| Container read errors carry the command line | Completed | `read_inventory` appends `Command: …` from `Invocation::to_line` |
| Run for a project without a runnable file, with per-project run settings | Completed | `ProjectEntry.run: RunConfig`; `project::run_command_with`; env set through the shell profile's environment |
| SSH file pane follows a typed `cd` | Completed | `hs_ssh::cd_target` reads the prompt row on Enter; titles still followed where a prompt sets one |
| Every activity dashboard laid out as a page | Completed | Terminal, SSH, Containers, Database, NoSQL, Redis, S3, API Client, Graphics, Devtools, Logs - one `hs_ui::dashboard::saved_dashboard` draws band, figures, Start Here, the saved grid and Open Here |
| Container hosts report their engine version | Completed | `hs_core::versions::ensure_with` caches a closure's answer; engines answer over their CLI, clusters over the API server, asked once per session and blank until they do |
| Dashboard Add buttons reach the right form | Completed | `settings:connection:new:<kind>` opens Settings -> Connections with an empty form of that kind; `settings:terminal:cli:new` opens an empty CLI form |
| The Editor dashboard laid out as a page | Completed | The Scratchpad's shape: band, equal summary boxes, Start Here (Add Project Folder, Manage Projects), Saved Projects as a grid of name-over-path cells, Open Here. `hs_ui::dashboard::item_button` is the shared cell |
| The Editor keeps its dashboard | Completed | The home tab reports no uri, no affinity and no project roots, and draws no toolbar; a file opened anywhere gets a tab beside it. Pinned by `one_tab_per_project_with_its_files_inside` |
| The Scratchpad dashboard laid out as a page | Completed | `hs_ui::dashboard::{head, rule, section, Stat, stats, open_tabs_section}`; band, equal-width summary boxes, Start Here, Saved Notes grid, Open Here. Shared helpers, so the other activities follow without drift |
| A project's language can be set by hand | Completed | `hs_core::projects::LANGUAGES` (26 ids, shared with `langver::display_name`); the Settings field is pre-selected from detection, "Detect from the folder" is the empty value, and the choice reaches the tab icon, the sidebar row and the header band |
| Editor dashboard shows Open Here | Completed | The shared `hs_ui::dashboard::open_tabs` grid under the project list, as in every other activity |
| NoSQL and Redis actions carry labels | Completed | Reload Databases on the NoSQL container tree; Reload, Rename, Set TTL, Never Expire, Delete and Add Member in the Redis value pane and Info tab. The Redis key filter row keeps bare icons - 300 px has no room for words |
| The NoSQL container path sits over its pane | Completed | Out of the toolbar, which belongs to the whole tab, and above the right column it describes |
| Removing never deletes a folder | Completed | `Projects::remove` drops the entry only; the confirmation says the folder stays, and `removing_an_entry_leaves_the_folder_alone` fails if that ever changes |
| A removed thing takes its tabs with it | Completed | `close_tabs_for_connection` and `close_tabs_under` in the shell; wired to connection deletion and project removal |
| Every toolbar button carries icon and label | Completed | Scratchpad, Editor (incl. the debugger's five step controls and Debug Panel), SSH, Containers, Logs, Graphics image/icon, diagram editor and generator. The house idiom `format!("{} {}", ph::ICON, s.t(key))` everywhere; tooltips kept only where they add something the label does not (shortcut hints, explanations). The browser's address bar is deliberately left unlabelled |
| Database pickers are named | Completed | Transaction, Show Rows, Timeout |
| SSH toolbar reshaped | Completed | Host name, separator, then the state light and its word directly left of Connect/Disconnect; the size readout removed as the Terminal's was |
| Diagram canvas tools follow the canvas | Completed | Hidden in the Source view, where they have nothing to act on |
| Brand marks match the icons beside them | Completed | Nerd Font logos are cell-sized (0.559 em) where Phosphor's are em-sized (0.722); the interface's glyph fallback is now a second, scaled registration of the bundled font (`hs-icon-fallback`, 1.29). The terminal and editor families keep the unscaled copy, and a test holds the scaled one last in `Proportional` so it can never draw the letters |
| Workspace and Environment labelled in the toolbar | Completed | Bold, 13.5 px, full text colour, a separator each side with 8 px of room |
| Windsurf / Devin in the provider gallery | Completed | In the local group: neither ships a callable API, so the entry is pre-filled for a bridge on `localhost:3003` and its blurb says what has to be running |
| Every connection kind gets its own icon | Completed | One `hs_ui::icons::connection_icon(kind, engine)` behind Settings, the four activities' sidebars and their tabs. **Three of the first choices were wrong**: Phosphor is installed before the Nerd Font and shadows `U+E76E` (PostgreSQL → a safe), `U+E7B0` (Docker) and `U+EBCA` (bash → a cube). `scratchpad/collide.py` now compares the two cmaps; the shadowed ones were replaced with unshadowed mascots - the elephant, the dolphin, Mongo's leaf - and each was checked at 4-12x |
| AI providers keep their real marks where one exists | Completed | Google, Azure and AWS from the Material and devicon sets. Everything else has no logo in the font, so the existing stand-ins stay - several of which are already apt (DeepSeek's whale, Moonshot's moon, Mistral's wind, Anthropic's asterisk) |
| Docker, Podman and Kubernetes get their own marks | Completed | The whale and the helm from the bundled Nerd Font; Podman has no logo there, so it takes a neutral package. Unified into one `hs_ui::icons::container_kind_icon` - the activity and Settings each had a copy. The activity's own icon stays the shipping container. Checked at 8x: Docker reads as the whale, Podman as a package; **Kubernetes' helm is soft at 14 px** and `ph::POLYGON` was arguably crisper, so that one is worth a second opinion |
| Workspace and Environment labelled, moved right | Completed | Behind a separator from the actions. In a right-to-left layout the control is added before its label, and the pairs in reverse: a nested `horizontal` inherits the direction and a nested `with_layout` takes all the remaining width |


### M6 · Hardening and 1.0
| Item | State | Notes |
|---|---|---|
| Protected environments in all tools; e2e secret-grep test; `cargo deny` clean | Pending | |
| Importer polish, workspace export, `.gitignore` template, `.local.toml` overrides | Pending | |
| Performance pass against budgets | Pending | |
| Updates: daily check + badge, install on exit, install from file, CHANGELOG rendering, crash auto-revert, read-only fallback | Pending | |
| Docs, release packaging per platform, `en` translations complete | Pending | |
| `release: 1.0.0` published | Pending | |

## Phase 2 — Depth

| Item | State | Notes |
|---|---|---|
| Containers: Docker/Podman, Compose, remote over SSH | Completed | The Container activity, 2026-10-24: Docker, Podman, Kubernetes and Windows containers, images, Compose, pod logs into Logs, a shell in a pod (see the Container activity section above) |
| API: Rhai scripts, runner, WebSocket/SSE, GraphQL, cookies/proxy/certs | Completed | Task batch v0.25.0 (FEAT-0199 to FEAT-0206, the section at the end of this file), released in v0.187.0. Rhai is closed by ADR-020 - scripts are JavaScript on Boa - so "scripts" added the assertions table (owner, 2026-12-26) |
| SQL: SQL Server, inline editing, explain, CSV import, Excel export | Completed | Inline editing, explain tree, CSV import and Excel export landed as depth programme phase B (2026-10-30); the ER diagram, DDL generator and the schema and data compares as phase H (2026-10-31); SQL Server with FEAT-0068 (2026-11-01) |
| NoSQL: Elasticsearch/OpenSearch | Completed | Built as depth phase M (FEAT-0167 to FEAT-0171, 2026-12-04): the connection, the Search tab, the Logs source, Open in Kibana and the health card; what is still to be seen on screen is in the phase M row below. OpenSearch untested (none on the bench). OpenSearch 2.17.1 tried 2026-12-23 (phase M row) |
| NoSQL: DynamoDB, indexes (create and drop), schema inference, import/export, copy collection, CouchDB views/replication | Completed | Task batch v0.26.0 (FEAT-0207 to FEAT-0215, 2026-12-27; its section at the end of this file says what each store has). DynamoDB was checked against DynamoDB Local only; a PartiQL console is not built |
| Redis: dashboard, slowlog, pub/sub, streams, big-key finder, bulk ops | Completed | Depth programme phase A, 2026-10-30 |
| Logs: Docker/k8s/journalctl/Event Log sources, merge, statistics, alerts | Completed | Docker and Kubernetes sources through the Container activity (2026-10-24); journald, Event Log, merge, statistics and alerts as depth programme phase D (2026-10-30) |
| Editor: tree-sitter, minimap, snippets, formatter, three-way merge | In-Progress | Filed 2026-12-26 as task batch v0.27.0 (FEAT-0216 to FEAT-0221). VS Code extensions are deferred: the Editor stays as it is (owner, 2026-12-26) |
| Editor: AI assistant (1min.AI / OpenAI-compatible, edit blocks, Cascade; ADR-019) | Completed | 2026-10-11, owner's request ahead of the roadmap: chat with file/selection context, diffs with Apply/Reject (one undo step each), Cascade rounds, Settings → AI Assistant with several providers, Fetch Models and Test Connection; exercised in the app against a mock server speaking both the 1min.AI and the OpenAI SSE formats; API key stored in the vault and the data folder grepped clean. Not yet tried against the live 1min.AI service or a real LM Studio |
| Editor: several project roots, each with its own editor tabs | Completed | 2026-10-12: one editor tab, a row of file tabs per project, Other Files row, close guards, Ctrl+F4 / Ctrl+Alt+PgUp/PgDn, routing from other tools via `uri_affinity`, one-file layouts migrated; tool-level test with real services, and exercised in the app (command-line folder, tree, terminal Ctrl+click, unsaved-close dialog, restart restore) |
| Editor: one window tab per project with a multi-row strip of file tabs inside (replaces "Open Files In") | Completed | 2026-10-12, owner's request: exercised in the app (a two-project tab split into two project tabs, 13 files wrapping in the file strip, 10 project tabs wrapping in the window strip, close and the file-tab menu), editor tool test, tab strip kittest |
| Editor: "Open Files In" setting (Separate Tabs default, Project Rows with wrapping rows) | Completed | 2026-10-12, after the owner found files "overwriting" the tab: exercised both modes in the app (new tab per tree click, focus of an open file, projects carried to new tabs, live switch, a 14-file row wrapping) and in the tool-level test |
| AI: model dropdown from the provider's model list | Completed | 2026-10-12: LM Studio-style `/v1/models` list, 1min.AI built-in list, custom id, refresh, error shown in the list; exercised against the mock server |
| Git: log graph, blame, merge/rebase/cherry-pick, conflicts | Completed | The Git activity, 2026-10-29/30 (phases 2 and 3 in the Git activity section) |
| SSH: port-forward UI, broadcast, server monitor | Completed | Depth programme phase E, 2026-10-30 |
| S3: metadata/tags/versions, sync, policy viewer | Completed | Depth programme phase F, 2026-10-30 |
| Shell: drag and drop, global search, installed mode | Completed | Drag and drop and global search: task batch v0.28.0 (FEAT-0222 to FEAT-0224), released in v0.190.0. Installed mode is not wanted: the app stays portable (owner, 2026-12-26: "Remain Portable, not need install mode") |
| Delivery: Linux x64 via `cargo-zigbuild`, beta channel, mirror source | Pending | On hold (owner, 2026-12-26: "For linux and MacOS release, hold on first") |
| Devtools: network tools, process viewer, snippets, `.env` editor, scratchpad | Completed | Network Check, Listening Ports, Snippets and the .env editor as depth programme phase G (2026-10-30); the scratchpad is its own activity |

## Phase 3 — Reach

| Item | State | Notes |
|---|---|---|
| Kubernetes | Completed | In the Container activity, 2026-10-24: contexts, namespaces, workloads, pod logs/exec/port-forward, describe, apply with a dry-run diff |
| gRPC, mock server, OpenAPI export | Completed | Task batch v0.29.0, 2026-12-28: OpenAPI export (FEAT-0225), the mock server (FEAT-0226) and gRPC (FEAT-0227: reflection and proto files, unary and server-streaming calls; client and two-way streaming are not built) |
| SQL: ER diagram, DDL, schema/data compare, ClickHouse/DuckDB | Completed | ER diagram, DDL and the compares in phase H (2026-10-31); ClickHouse and DuckDB with FEAT-0068 (2026-11-01), verified by `tests/engines.rs` and on screen |
| NoSQL: Cassandra/ScyllaDB | Completed | Depth phase I (FEAT-0172 to FEAT-0174), 2026-12-04: the connection, keyspaces → tables → rows with paging by state and reviewed writes, the CQL console; Cassandra 5.0.9 on the bench; ScyllaDB untested (none on the bench); Address Translation for nodes advertised at an address this machine cannot reach (FEAT-0175, seen on screen); the gate green, released in v0.163.0 and v0.164.0; the on-screen check finished 2026-12-18 (FEAT-0173, FEAT-0174 Completed). ScyllaDB 6.2.3 tried 2026-12-23 (phase I row) |
| Forge integration (GitHub/GitLab/Forgejo) | Completed | Project listing, clone and avatars done (Git activity phase 4, 2026-10-29); a tab per host with its repositories, the Files view, shallow clones and clone into a picked folder (FEAT-0100 to FEAT-0102, CR-0053, 2026-11-05); PRs, issues and CI status built 2026-12-03 (depth phase J, FEAT-0162 to FEAT-0166), the gate green, released in v0.161.0; the on-screen checks were seen in the 2026-12-18 and 2026-12-19 rounds, and every item is Completed (2026-12-20) |
| Plugin API (WASM) | Pending | Deferred, no item filed (owner, 2026-12-26: "Defer WASM, Remain what Hyperstack have now, for now") |
| Detachable tabs, audit log, presentation mode | Completed | Audit log and presentation mode built as task batch v0.30.0 (FEAT-0228, FEAT-0229), released in v0.192.0; the audit log records writes and destructive commands only (owner, 2026-12-26). Detachable tabs are deferred, no item filed: not needed beside the other tab features (owner, 2026-12-29) |
| macOS runner and bundle, aarch64 builds | Pending | On hold (owner, 2026-12-26) |

## UI follow-up (2026-10-14)

| Item | State | Notes |
|---|---|---|
| Workspace selected logo, post-create workspace name/logo editing, fixed Workspace settings route | Completed | 2026-10-15: created a workspace with a logo in the running app; the logo shows on the switcher button and in the list; Settings → Workspace renames and replaces the logo |
| Persistent pinned Settings tab, Welcome page migration, Quick Open popup, notification history, app logo | Completed | 2026-10-15: Welcome now lives on the Home tab; Settings and Home are pinned and present in every workspace |
| Clickable appearance palettes and editor file-tab width setting | Completed | 2026-10-15: swatches pick the scheme for their mode; theme mode persists across restart (checked twice with the harness) |
| Project-root tab deduplication and encoding selection/reopen | Completed | 2026-10-15 |
| Reusable AI assistant across terminal, SSH, SQL, S3 and API tools | Completed | 2026-10-15: shared panel in Terminal, SSH, SQL, S3, API client and Graphics; fenced blocks get Copy/Insert |

## Owner's requests (2026-10-15)

| Item | State | Notes |
|---|---|---|
| Theme mode System/Dark/Light persisted on Windows 10 | Completed | ADR-022; both egui visuals slots filled |
| Home tab first in the rail; sidebar toggle and Settings at the bottom; rail labels and order setting | Completed | Settings → Appearance → Activity Rail |
| Accessibility settings page with Read Aloud (TTS) and reduce motion | Completed | `hs_core::tts`, `Tool::speakable` |
| Settings import/export behind the master password | Completed | `hs_core::portable` bundle |
| Workspace settings between Appearance and Environments: rename, logo, environment compare/sync | Completed | Accessibility sits between Appearance and Workspace |
| Editor: full file path row under the file tabs | Completed | click copies |
| Editor: run/debug/language features (Zed-inspired) | Completed | Run (F5); LSP client (`hs-lsp`, 2026-10-15): completion, hover, diagnostics/Problems, definition, references, rename, format; DAP client (`hs-dap`, 2026-10-16): configurations, breakpoints, stepping, variables, call stack, console; both with an adapter/server table in Settings. Conditional breakpoints, watches and code actions are later requests |
| Database cell viewer previews pictures and documents | Completed | `hs_core::sniff` |
| Devtools: Jasypt, JWT, Firebase tokens, PKI messages, hashes, Base64 | Completed | `tool-devtools`, 19 unit tests with known answers |
| API client (Postman-like, import/export, JavaScript scripts, variables, auth, snippets, libraries) | Completed (P0 + scripts) | `tool-api` on Boa; runner, WebSocket, Server-Sent Events and GraphQL since batch v0.25.0; OAuth 2 pending |
| Graphics tool with AI assistant | Completed | `tool-graphics`; AI enhancement through a provider pending |
| Browser with ad/script blocking, inspect, forced dark, per-workspace tabs, Shift+click links | Completed (Windows) | `tool-browser` + `browser_host` (WebView2); other platforms pending |
| Print/snip of web, Markdown, console, code, query and result, S3 listing | Completed | Snip (PNG) and Print… (HTML) for every tool; Redis has no tool yet |
| Terminal: Nushell between Command Prompt and Git Bash (auto-detected) | Completed | `hs_term::shells` (2026-10-15, request 3) |
| Devtools: secrets into the environment/vault, variables usable everywhere, one tab per utility, inputs persisted | Completed | `hs_ui::varpeek`, `Services::expand`, `for_save()` keeps only `{{references}}` |
| `{{variable}}` fields get a view/copy of the value | Completed | eye button → peek popup (devtools, API URL) |
| Title-bar icon rhythm (Read Aloud beside Snip/Print) | Completed | `icon_menu` on `icon_button` (2026-10-15, request 4) |
| Graphics sidebar tidy: aligned rows, full-width sliders, crop placeholder on the canvas | Completed | `Rows` grid helper, `slider_block`, `crop_overlay` |
| Scratchpad: notes collection with sidebar list, pinning, one tab per note, dual pane, AI assistant | Completed | `docs/tools/scratchpad.md` |
| API client assistant that fills the client (collections, requests, fields, scripts, docs) | Completed | `tool-api::assist`, `hs-api` blocks with Apply; `api_tests.rs` |
| Performance pass over the new code | Completed | per-frame digests/verification/parsing cached; assistant context rebuilt on change |
| Graphics: crop placeholder resizes from every edge/corner; live Adjust sliders; Grayscale/Invert toggles | Completed | press-origin grip test, preview layer, `fix/graphics-crop-live-adjust` |
| Speech to text toggle in every AI assistant (offline Windows Speech) | Completed | `hs_core::stt`, `hs_ui::mic`; macOS/Linux engines pending |
| Dictation keeps the phrase in flight on stop; listening time cap | Completed | continuous `RecognizeAsync`, `stop` on stdin, `stt_max_secs` |
| Home workspace cards larger with the workspace logo | Completed | `home::workspace_card` |
| Download for editor files/folders (ZIP), notes, API bodies, devtools outputs | Completed | `hs_core::download`, `tool-editor::zip_dir` |
| Rail labels on by default | Completed | `appearance.rail_labels = true` |
| Delete any workspace (default included) with its data, one must remain; logos wherever a workspace is named | Completed | `Registry::remove`/`startup_name`, switcher, Settings → Workspace |
| AI assistant quick actions in every tool; Insert and Run through each tool's own guarded Run | Completed | `hs_ui::ai_assistant::QuickAction`, ADR-019 amended 2026-10-16 |
| Assistant header and toolbar wording the same in every tool | Completed | Start a New Chat / Close Assistant; "AI Assistant" |
| Terminal and SSH selection readable (premultiplied blend, contrast, cleared on resize) | Completed | `hs_term::widget::blend`/`readable`, `Session::resize` |
| API client and devtools lay out JSON and XML without reordering keys | Completed | `hs_core::fmt`, `ResponseView`, `BodyView::set_text_pretty` |
| Devtools URL encoder/decoder with scopes and a parts table | Completed | `tool-devtools::url_tool`, 5 tests |
| Install button for a missing language server or debug adapter | Completed | registry `install_command`/`install_url`, status bar and Settings |
| Workspace logo in the Startup Workspace dropdown and the environment compare headers | Completed | `settings_ui::ws_icon` |
| Devtools YAML checker and YAML ↔ properties converter | Completed | `tool-devtools::yaml`, 6 tests |
| Editor lays out minified JSON and source maps on open | Completed | `Doc::lay_out_minified`, setting, `.map` = JSON |
| Terminal and SSH drag selects from the pressed character | Completed | `press_origin` anchor, direction-aware side |
| AI providers that are not OpenAI-compatible: Anthropic, Gemini, Azure OpenAI, AWS Bedrock | Completed | `hs_core::ai` six kinds, `Services::ai_credentials`, SigV4 for Bedrock, 17 tests; exercised in the app against the mock server and the forms checked for each kind. Not yet tried against the live services |
| Add a provider from a gallery of services with per-kind fields | Completed | `settings_ai::CATALOGUE`, 15 services in 3 groups, computed grid |
| Home page workspace cards aligned, with a gap before New Workspace | Completed | `tools::home::workspace_card` |
| Devtools YAML tabs keep their own text | Completed | `yaml::State::buffer`, test `each_tab_keeps_its_own_text` |
| Activity rail scrolls, with Home, the sidebar toggle and Settings pinned | Completed | `app::rail`; a short window used to draw the last entries over each other |
| Inspect docked under the page in the browser | Completed | `browser_host::set_devtools_panel`, CDP front end on a local port, off by default (docs/06-security.md) |
| One sidebar header everywhere: title and buttons on one line | Completed | `hs_ui::form::sidebar_header`, SSH, S3, database, Redis and NoSQL |
| Redis key list aligned and indented, "Redis 8.6.3" in the toolbar | Completed | selectable labels instead of stretched buttons |
| SFTP pane copies files and folders to and from the system clipboard | Completed | `hs_core::clipboard_files` (CF_HDROP, 5 tests), `upload_tree`/`download_tree`, palette commands; Copy and paste exercised live against `devsshd` 2026-10-16 |
| A Windows shim (jdtls.bat) wins over an extensionless file of the same name | Completed | `registry::candidates` goes through `PATHEXT` only; same in `hs_dap::adapters`; jdtls exercised live, completion answered |
| SFTP pane: right-click menu, New File, Permissions, Download Zipped, Material file icons, double-click to parent | Completed | `SshTool::entry_menu`/`perms_dialog`/`download_zipped`, `tool-ssh::perms` (5 tests, every mode round-trips), `hs_core::archive` (4 tests, zip/tar/tar.gz), `DataTable::row_icons`. Menu, dialog and icons exercised live against devsshd |
| Drag a row to reorder a list, with a drop indicator | Completed | `hs_ui::reorder` (4 tests) + `ConnectionStore::order`/`reorder` (3 tests) + `terminal.shell_order` (1 test); done for SSH hosts, database, Redis, NoSQL, S3, Settings → Connections and the shell profiles — SSH exercised live, UI and files agree. API collections, folders and requests reorder and move between levels through `SideAction::MoveItem` (2026-10-21) |
| Activity rail entries can be hidden, and come back when a tool is used | Completed | `appearance.rail_hidden`, `App::reveal_rail` at the `open_tool_in` choke point and on connection save; Show checkbox beside the order arrows. Exercised live: hid Redis, saved its connection, icon returned; hid Browser, opened it from Home, icon returned |
| Rail order, visibility and sidebar widths per workspace; workspace picker on the Activity Rail card; Coloured Activity Icons switch (plain by default) | Completed | `workspace::RailPrefs` in `workspace.toml` `[rail]`, seeded from the global Appearance values; `app::rail`, `reveal_rail`, the sidebar panel (id carries the workspace) and the launcher read the open workspace; Settings edits any registered workspace through `Registry::peek` + `save_meta` (2026-10-23) |
| Upscale as its own job; Enhance stops resizing; per-job settings and ComfyUI workflows | Completed | `ImageJob::Upscale`, `UpscaleMode`, `ImageWorkflow::upscale_target`/`upscale_ratio`, the refiner and restorer fields, `COMFY_UPSCALE`/`COMFY_ENHANCE`, Upscale and Enhance cards in Settings, a fourth button in the Graphics form; six mock-server tests cover both jobs on all five backends (2026-10-23) |
| Generate Picture no longer overlaps the assistant; workspace logos larger and centred | Completed | The form scrolls in its own share of the column, `ai_assistant` clamps a too-small split, `app::ws_mark` at `WS_MARK_TITLE`/`ROW`/`LIST` everywhere a workspace is named (2026-10-23) |
| Window Size in Settings → General → Startup | Completed | Live width and height from `ViewportInfo::inner_rect`, and a Size picker of Full Screen or Custom, resizing through `ViewportCommand::InnerSize`/`Maximized`. Shares of the screen were offered and withdrawn the same day (2026-10-23) |
| Strict 1720 × 860 minimum window size | Completed | `WindowState::MIN_SIZE` and `DEFAULT_SIZE` both 1720 × 860, enforced by `with_min_inner_size`, by the Width and Height fields, by `sanitised` replacing a smaller saved geometry and by `HyperStackApp::enforce_min_size` pushing back against a resize from outside the app (owner's rule, 2026-10-23) |
| Graphics sidebar tool list on the shared list row | Completed | `form::list_row` for Image, Icon, Diagram Editor and Diagram Generator: larger icon and label, vertical spacing, the open tab's tool selected (2026-10-23) |
| Updater downloads the release zip and unpacks the executable | Completed | `updater::check_inner` prefers `<platform>-zip`, `extract_exe` after the manifest check, the extracted file re-checked against the bare entry, then the self-test; unit test builds a zip in memory (2026-10-23) |
| Refresh Status re-reads PATH and rechecks every server and adapter | Completed | `hs_core::env_path` (registry on Windows, 3 tests); exercised live: Java went from Not found to Found with no restart |
| Command and Arguments fields in the extension tables are as wide as the page | Completed | `extension_field_widths`; a fixed width made the window grow every frame |
| Debug adapter for JavaScript and TypeScript | Completed | `js-debug`, TCP; `launch.json` "type": "node"/"pwa-node" maps to it |
| Run and Debug ask about unsaved files (Save All / Ignore / Cancel) | Completed | `hs_ui::dialog::three_way`, `save_all_dirty` |
| Home: pinned connections are really pinned, above Recent, bigger headings and pills by kind | Completed | `ConnectionProfile::pinned` + `set_pinned`, `form::pin_menu`, `launcher::kind_colour`/`pill`/`section_heading`; exercised live — pinning a host wrote the flag and the pill appeared |
| One tab per connection, three for an SSH host | Completed | `app::tabs_per_connection`, `unbound_tab`; every tool routes its sidebar clicks through the shell |
| Pinned tabs keep their name, with a colour marker | Completed | `TabItem::icon_only_when_pinned`, `PINNED_TEXT_WIDTH` (1 test); browser stays icon-only |
| The AI assistant is a column in every tool, closed only by its toggle | Completed | `ai_assistant::split_for_assistant`; database, terminal, SSH and S3 converted (API client and Graphics already split). Verified live: the terminal reflowed 131x33 to 80x33, so the area really shrank |
| Devtools: generators, TOML and XML check and format, cron builder | Completed | `tool-devtools::generate` (12 tests) and `::markup` (9 tests) and `::cron` (12 tests, including that every built expression passes its own check), `fmt::pretty_xml_with` for the indent; generators and cron exercised live |
| Devtools → Cron: a checked expression is explained in a Cron Type / Match / Details grid | Completed | `cron::explain`; verified live — `0 30 9 ? * MON,WED,FRI` reads as "At 09:30, on day of the week MON,WED,FRI." for Spring and Quartz, rejected for Unix |
| Devtools → Generators: each generator keeps its own result card | Completed | `generate::State::output`/`set_output`, card titled by generator; verified live — a password generated between two visits left the UUID list intact |
| Database: one connection per window tab, many query tabs inside it | Completed | `QueryDoc` + `doc()`/`doc_mut()`, `query_tabs` strip, `State::queries`/`active_query`; verified live — two Untitled tabs kept separate text, the dirty dot followed the right one, and Ctrl+Enter ran the tab in front |
| Home: the sidebar carries the workspace, Pinned and Recent | Completed | `launcher::side`, drawn under the page when no tabs are open; verified live |
| Home: Get Started in the owner's order | Completed | workspace, environments, connection, project, terminal, quick open; verified live |
| API client: the method picker is as tall as the URL field | Completed | `form::field_row` sizes a control to `form::field_height`; verified live at 4x — both frames share a top and bottom edge |
| Dialog buttons right-aligned everywhere | Completed | audited all 28 modals; the SQL guard, Save Query and S3 New Folder were left-aligned and now match |
| API client: the two script boxes are the same height | Completed | each gets half the pane in its own scroll area |
| Shell: Split Right/Down removed from the tab menu and default keys | Completed | menu entries and `tab.split_*` bindings dropped, palette commands kept; verified live — a Database tab's menu ends at Duplicate |
| Shell: split panes removed entirely | Completed | Owner's decision, 2026-10-23: `hs-ui::split` deleted, `TabSpace::split` and `Layout::split` gone, the three palette commands and actions dropped. Every split after the first swapped a pane's tab instead of dividing it, the tree spanned activities, and the new pane could never hold a chosen tab (docs/04 §2.4) |
| Shell: Duplicate refused where a second tab is meaningless | Completed | `Tool::current_connection` + `tabs_per_connection` (SSH 3) and `can_duplicate_tab` (Graphics); verified live — Duplicate greyed on a Database tab |
| Connections: Pin to Home in every connection sidebar | Completed | `form::connection_row` carries the menu for SSH, Database, Redis, NoSQL and S3; verified live — pinned a SQLite profile from the Database sidebar |
| Home: pinned connections grouped by type, in rail order | Completed | `pinned_by_kind` ranks groups by `app::rail_order`; verified live — a DB heading with its colour dot above the pill |
| Home: the workspace logo sits beside the sidebar title | Completed | `form::sidebar_header_icon`, falling back to the workspace glyph; verified live |
| Home: Recent rows align left | Completed | `Atom::grow()` holds the row at full width with the label at the left edge; verified live |
| Database: the row number is frozen beside the grid | Completed | `grid::paint_gutter` numbers the rows the table drew, outside the scroll area; verified live — the numbers held while the data scrolled to `PASSPORT_ISSUE_DATE` |
| Database: the result footer stays reachable when narrow | Completed | laid out right to left, the filter box shrinks first; verified live — Copy As and Export both whole with the assistant open |
| Database: generated statements are terminated | Completed | Open Data and Count Rows emit `SELECT …;`; verified live against SQLite |
| Database: the result grid scrolls horizontally | Completed | `grid::show` wraps the table in a horizontal `ScrollArea` sized from the columns' own widths; verified live — a 12-column result reached `PASSPORT_EXTEND_DATE` and beyond with the assistant open, and a 3-column result still fills the pane with no scrollbar |
| Database: Open Data runs in its own query tab | Completed | `run_in_new_tab` fills an empty Untitled tab or adds one, then runs; `reusable_tab` covered by three unit tests. Verified live against a SQLite fixture — Open Data on `cand` filled the blank tab with `SELECT * FROM cand` and 40 rows, then Count Rows opened a second tab with `SELECT COUNT(*) FROM cand` = 40 and left the first untouched |
| Database: Prettify lays the open query out again | Completed | `sqlformat` 0.5 (MIT OR Apache-2.0, `cargo deny` clean); verified live — a one-line join became 13 indented lines |
| API client: the method is coloured, in the tab too | Completed | `ui::method_rgb` fixed colours, `TabItem::title_prefix` colours only the method; verified live — GET, POST, PUT and DELETE tabs each in their own colour |
| API client: one window tab per request | Completed | `uri_affinity` claims an `api://` URI only while the tab is empty, the exact URI focuses the tab that has it; verified live — Ping filled the empty tab, Health opened a second, Ping again focused the first |
| API client: drag a request between folders | Completed | `Reorder::scoped` names each level in the drag payload, `Move::From` carries it; verified live — four drags in and out of a folder, each correct on disk |
| API client: a copy or a clashing drop is numbered " 001" | Completed | `model::next_copy_name` and `free_name` (3 tests); verified live |
| API collections: drag to reorder at every level | Completed | one `hs_ui::reorder` per level keyed by collection and folder, `Collection::order` for the collections themselves; verified live — a request, a request inside a folder and a whole collection each moved and the move was on disk |
| Settings → Workspace lists every workspace | Completed | a Workspaces section from `Registry::load`, `SettingsEffect::RunAction` carries `ws:<name>` and `ws.new` to the shell; verified live |
| Browser: forced dark mode covers the whole page | Completed | the filter moved from `html` (which inverted its own background) to `body`, `html` left dark; verified live — example.com stays dark to the end of the page |
| The browser address bar can be typed into | Completed | `Cmd::AddressFocus` + `EnableWindow(child, FALSE)` in `browser_host`; verified live — typed example.com into the bar and the page navigated |
| Browser page tabs show the site's favicon | Completed | `hs_core::favicon` (4 tests) fetches `/favicon.ico` per origin and normalises it to a 32px PNG; `TabItem::icon_uri` draws it; verified live — the DuckDuckGo tab shows its duck |
| Database: the schema is a column beside the editor, not a sidebar block | Completed | `schema_column` in a resizable `Panel::left`; verified live — hiding the sidebar leaves the version, filter and tree in place |
| AI assistant in Redis and NoSQL | Completed | `ai_assistant::split_for_assistant` plus a `body`/`assistant_column` split so the column still draws on the tool's early-return paths; `redis.ai` and `nosql.ai` in the palette, Read Aloud reads the last answer; verified live — both columns open, including while the connection is down |
| Settings → Security: credentials table, masked passwords, per-row reveal that lapses | Completed | `crate::credentials` (4 tests), `SettingsEffect::CopySecret` and the clipboard timer in `app.rs`; verified live — the grid lists all eight columns, a wrong master password is refused, the right one revealed one row and it re-masked after 30 s |
| SFTP actions echo their command into the shell pane | Completed | `tool_ssh::echo_sftp` writes them as comments (mkdir/touch/mv/rm/chmod); verified live against devsshd, which now swallows comment lines like a real shell |
| The AI Assistant button is hard right on every toolbar | Completed | `right_to_left` group in editor, terminal, SSH, SQL, S3, API client, Graphics and Scratchpad; verified live in the editor, SQL and SSH |
| UI casing: a parenthetical on a label starts with a capital | Completed | 13 strings in `locales/en.ftl` plus `redis::profile::mode_label`; rule recorded in CLAUDE.md; verified live — "None (Direct connection)", "Standalone" |
| Settings → Connections: Test Connection between Save and Delete | Completed | `conn_test` (2 tests): SSH, S3, SQL, Redis, MongoDB and CouchDB through their own drivers, on the runtime; verified live — SQLite answered "Connected. SQLite 3.50.2" and a Redis server that was not running answered "timed out" |
| Graphics: one tab per image, reopening focuses the tab that has it | Completed | `uri_affinity` answers only while the tab is empty, both open paths go through `Services::open`; verified live — red then blue made two tabs, reopening red focused its own |
| Documentation, screenshots, GIF | Completed | docs updated 2026-10-15; superseded by the 2026-10-19 documentation and screenshot pass below |

## Owner's requests, 2026-10-17

Raised directly by the repository owner on 2026-10-17, tracked here so
the queue does not live only in a conversation. Items marked *do not
start* are held or deferred by the owner's instruction.

| Item | State | Notes |
|---|---|---|
| API client: outer-tab Duplicate copies the request, numbered, in its folder | Completed | `Tool::duplicate_state` + `ApiTool::duplicate_state`; verified live — one click produced `New Request 001` on disk and one new tab |
| API client: folder New Request numbers against the folder | Completed | `free_name` over `sibling_names`; verified live — three clicks gave New Request, 001, 002 |
| API client: the sidebar's New Request button creates a request | Completed | `home_for_new_request`; offers a collection when there are none; verified live |
| API client: the list is the source of truth for the workspace | Completed | every creation path (button, folder menu, tab Duplicate) now writes into a collection on disk; verified live against the collection file |
| API client: request-name row above the action bar, renaming in place | Completed | `name_row` writes through on Enter or blur; verified live — renaming to Orders updated the list row and the tab |
| API client: drag a request between folders, sibling, parent and sub | Completed | `reorder::drop_onto` makes a folder a target in its own right; verified live — into a collapsed empty folder and back out again |
| Browser: one outer tab per workspace, carrying its icon and name | Completed | `Tool::single_tab` + `tab_icon`/`tab_icon_uri`; verified live — the tab reads `default` with the workspace glyph |
| Browser: Favorites tab - tree with folders, per-workspace store | Completed | `store::Favorites` + `side.rs`; verified live — a page added from the toolbar appeared with its real favicon, Open/Edit/Delete on right-click, and the detail pane narrowed the page rather than covering it |
| Browser: Passwords tab - per-workspace store | Completed | `store::Passwords`; the three secret fields hold vault references only; verified live — a new login showed `Nothing stored.` and the locked-vault warning |
| Browser: Add to Favorites in the toolbar | Completed | root, an existing folder or a new one; verified live against `favorites.json` |
| Browser: Fill in Password in the toolbar | Completed (partly) | matches by host and fills the page's own username/password/API-key fields through `Cmd::Script`; verified live — the dialog matched `duckduckgo.com` and refused while locked. **HTTP basic auth and passkeys cannot be filled**: one is a native dialog outside the page, the other a WebAuthn exchange |
| Editor: Java debug adapter | Completed | `java-debug` in `hs_dap::adapters`, answering `"type": "java"`; two tests, one of which refuses any argument holding a placeholder nothing substitutes |
| Editor: the debugger's traffic in the log at debug level | Completed | CR-0124: `hs_dap::client::trace_line`, one line per message sent and read, names and numbers only; read in the app's log for a Java session, 2026-12-26 |
| Editor: Run/Debug asks about unsaved tabs | Completed | the three-way prompt already existed for both Run and Debug; it skipped documents with no path, so a brand-new file was never mentioned or written. `save` already falls back to Save As, so the filter was the only thing in the way |
| Devtools: Unit Conversion tool | Completed | `convert.rs`: Time, Epoch, Numbers, Data Size and Duration panes, each with its own inputs and result; 10 unit tests; verified live — 1 hour = 3600 s with every unit listed, and 255 = 0b11111111 = 0o377 = 0xFF = `ÿ` |
| Database: word-wrap toggle in the query field | Pending | held by the owner, 2026-10-17 - do not start |
| Shell: middle-click slowness | Pending | deferred by the owner, not reproducible - do not start |

## Owner's requests, 2026-10-17 (second batch)

A second set raised by the repository owner on 2026-10-17. Most of
these share one mechanism - a permanent first tab per activity, with a
dashboard of what that activity has open - so the shared parts are
listed first.

| Item | State | Notes |
|---|---|---|
| Shell: a tool's first window tab is permanent | Completed | `Tool::wants_home_tab` + `TabEntry::home` + `TabItem::permanent`; verified live — the Database home tab offers only Close Others and Close to the Right and wears no close cross |
| Shell: remove the add-new-tab button from the window strip | Completed | `TabStrip::show_new_tab`; the inner strips (editor files, database queries, browser pages) keep theirs |
| API client: a permanent home tab with the workspace logo and name | Completed | `ui::home`; the tab carries the workspace's logo and name with no method prefix, the pane shows the summary when there are collections and the what-to-do options either way; verified live on an empty workspace |
| API client: duplicate a collection or a folder with everything in it | Completed | `model::deep_copy` gives new ids throughout; one test proves a duplicated folder shares no ids with the original |
| API client: the list refreshes wherever a request is created | Completed | an `Event::Custom` on `api.collections` after every write; the writing tab skips its own |
| Terminal: permanent home tab with a dashboard of open terminals | Completed | the shell now starts on the first frame that draws a terminal, not when the tool is made, so the home tab has none; verified live — the dashboard listed 6 shells and 0 open tabs, and opening one gave a live PowerShell beside it |
| SSH: permanent home tab with a dashboard of open connections | Completed | same grid; the card carries the host |
| Database: permanent home tab with a dashboard of open connections | Completed | `hs_ui::dashboard` + `OpenTabs`; verified live — the dashboard showed 1 connection, 1 open tab and a captured thumbnail of the query pane, and clicking the card focused that tab |
| NoSQL: permanent home tab with a dashboard of open connections | Completed | same `hs_ui::dashboard` grid; the card carries the store kind and connection |
| Redis: permanent home tab with a dashboard of open connections | Completed | verified live — the permanent Redis tab shows the summary and the empty state |
| S3: permanent home tab with a dashboard of open connections | Completed | the card carries the open bucket |
| Browser: permanent first tab, no tab context menu | Completed | `has_menu` is false for home and browser tabs; the window strip's + is gone |
| Home: permanent first tab, no tab context menu | Completed | as above |
| Graphics: permanent first tab | Completed | `wants_home_tab`; the sidebar and preview pane are untouched |
| Devtools: permanent home tab with a dashboard of open tools | Completed | counts the utilities the drawer offers |
| Scratchpad: permanent home tab with a dashboard of open notes | Completed | counts the workspace's notes |
| Shell: a permanent tab is named after its activity | Completed | `Tool::set_home_tab`, told before the first frame so a tab the user never opened is named too; verified live — "Devtools" (not "Base64"), "Scratchpad" (not "New Note") and "Terminal" (not the saved shell), each with the activity's icon. Owner's report, 2026-10-17 |
| Shell: pinned tabs start to the right of the permanent tab | Completed | the strip's leading zone is the permanent tab then the pinned ones (`TabLayout::lead`), and `TabSpace::regroup` keeps the saved order to match; verified live — pinning a note moved it next to the Scratchpad tab instead of in front of it. Owner's request, 2026-10-17 |
| Shell: a dashboard home tab draws no toolbar | Completed | Save, Run and Download would aim at nothing |
| Shell: a restored layout keeps its tabs | Completed | the home flag is saved with the layout; a layout without one gains a home tab rather than turning the first saved connection or note into a dashboard (`tabspace_tests`, 1 test); verified live — the Database connection, the note and the shells all came back with their panes |
| Devtools: a utility clicked in the sidebar opens a tab of its own | Completed | the home tab reported the default utility as the item it was showing, so the click focused the dashboard; a dashboard answers no request for an item now. Owner's report, 2026-10-18; verified live - Base64 opened beside the permanent tab |
| Shell: remove the bottom dock's terminal | Completed | the Terminal activity and the editor's panel are the two places for a shell; Ctrl+` is the editor's now. Owner's request, 2026-10-18 |
| Editor: an installed language server is found without Refresh Status | Completed | PATH is read from the system at startup (`hs_core::env_path::refresh`), since the inherited value comes from an Explorer started at login; verified live - Java/jdtls read Found on a fresh start, and `C:\Libraries\jdtls\bin` is indeed only in the registry value. Owner's report, 2026-10-18 |
| Editor: Run uses the editor's terminal, not the Terminal activity | Completed | Build beside it, and "Open Terminal Here" too. Owner's report, 2026-10-18 |
| API client: drag a request or folder anywhere, including another collection | Completed | the move carries both ends and saves both files; a collection header is a drop target too, so a collapsed or empty one can be reached; the open tab follows a request that changed collection (1 test); verified live - into another collection's folder, into another collection's root, into a sibling folder, into a sibling sub-folder, a whole folder across collections, and a folder dropped into its own child left the tree untouched. Owner's report, 2026-10-18 |
| Browser: a favourites bar under the address bar, with a Settings -> Browser toggle | Completed | `tool-browser::favbar`: Chrome's click rules (current page / middle or Ctrl+click for a new page behind), folders as menus with sub-menus, cut names, overflow behind a » (1 test); verified live - the bar drew under the address row with the seeded favourites and folder, and Settings -> Browser shows the toggle. Owner's request, 2026-10-18 |
| Editor: a terminal inside the editor | Completed | `tool-editor::terminal` - a resizable panel at the foot of the pane (Ctrl+`, toolbar, palette), started in the project's folder, several terminals per panel, PowerShell 7 by default and any shell from Settings -> Editor -> Terminal (2 tests); verified live - the panel came up on `D:\Temp\javademo` with a live pwsh, a second terminal opened beside it and the dock terminal still worked (the dock's was removed on 2026-10-18 at the owner's request) |
| Editor: detect a project's language and offer its tooling | Completed | `tool-editor::project` - Maven, Gradle, Cargo, npm, Go, .NET, Python, Make, CMake, with Spring Boot read from the pom or the Gradle build file; the project's wrapper preferred over the Settings -> Editor -> Build Tools paths; Build (Ctrl+Shift+B) and Run both go to the editor terminal; a web app opens in the Browser at the address it prints (10 tests); verified live - Run on a Node project typed `npm run dev` in the editor terminal and the Browser opened http://localhost:5173 |
| Shell: a dashboard home tab is never taken over by a connection | Completed | `Tool::home_is_dashboard` keeps `unbound_tab` and the URI router off it; verified live — clicking a Database connection opened a second tab beside the permanent one instead of consuming it |
| Devtools: bandwidth and speed conversion | Completed | a Bandwidth pane with both families and a transfer-time calculator; two tests |

## Owner's requests, 2026-10-19

Raised during the Git and settings sessions that ran from 2026-10-18 late
evening into 2026-10-19 (owner's time zone, Asia/Kuala_Lumpur). The two
process rules are standing instructions, mirrored in CLAUDE.md; every other
item below was documented in the affected docs before the code was written.

| Item | State | Notes |
|---|---|---|
| Process: plan first and document a request in every affected document before coding | In effect | each request's design was written first in `docs/tools/git.md`, `docs/04-ui-design.md`, `docs/05`, `docs/06`, `docs/tools/api-client.md`, `README.md`, this file and `CHANGELOG.md` |
| Process: create a proper feature branch before editing code | In effect | `feat/m4-git-branch-management`, `feat/m4-git-interactive-rebase`, `feat/credentials-edit-and-env-export`, `feat/git-conflict-editor`; each passed CI before merging |
| Git: rename a branch and set its upstream | Completed | `write::rename_branch`/`set_upstream`, branch menu; fixture test checks the tracking branch |
| Git: remotes add/edit/remove; tags create/delete/push | Completed | `write::{add_remote,set_remote_url,remove_remote,tags,create_tag,delete_tag,push_tag}`; a protected remote or tag asks first |
| Git: merge, rebase and cherry-pick with Continue / Skip / Abort | Completed | `OperationState` detection plus the three commands; the menu follows Git's paused state |
| Git: Conventional Commit prefix picker in the commit box | Completed | `COMMIT_PREFIXES`; picking a type prepends it once, Clear removes it |
| Git: whole-file conflict resolution | Completed | Keep Ours / Keep Theirs / Mark as Resolved on a conflicted row; `resolve_conflict` rewrites and stages the file |
| Git: interactive rebase | Completed | `write::rebase_interactive` writes the todo into the git dir and runs `git rebase -i` with a sequence editor, so no editor opens; pick/squash/fixup/drop/reorder; exercised in the app (a commit dropped) |
| Git: annotated tags | Completed | a message makes `git tag -a`; `tag.gpgSign=false` so no pinentry can block the app; engine test |
| Git: line-level conflict editor | Completed | `hs-git::conflict` parses two-way and diff3 blocks (CRLF and malformed blocks kept); the main area shows Context, Ours and Theirs per block with Ours / Theirs / Both / Custom, All Ours / All Theirs, and Save and Mark Resolved; exercised in the app (Both and Custom) |
| Credentials: Action column with Reveal Secret / Edit Secret, password and key editable behind the master password | Completed | `credentials::Row` carries a password and a key secret (SSH key passphrase); reveal covers both; edit asks the master password, moves typed values into the vault and never writes plaintext. Exercised in the app: reveal showed `hunter2`, edit saved `n3w-secret` as `secret:` and the vault re-read it; the profile TOML had no plaintext |
| Environments: edit variables in place and export to Postman / Insomnia / Bruno / flat JSON, secrets omitted | Completed | `tool_api::env_export` (2 tests incl. a round-trip through the importer); Export menu on the Variables card; secret rows write an empty value and Postman keeps `type: secret`. Exercised in the app: edited and saved `api_base`, exported a Postman file with the real value |
| Scrollable sidebar lists: Home, Terminal, SSH hosts, database, NoSQL, Redis, S3, API client, Browser, Graphics, Devtools and Scratchpad | Completed | Every tool sidebar list is a ScrollArea under a fixed header; DB, Redis, NoSQL, API, editor, Home, Scratchpad, Browser and Graphics already were, and Devtools, SSH, S3, Terminal and the Settings page list now match. The Devtools list hid its last group at 900 px. See `docs/04` §1.5 |
| Terminal: a Settings page between Security and Connections with a reorderable Terminal List of CLI profiles (mysql, psql, mongosh, redis-cli, claude, opencode, custom) and PATH suggestions; each shows in the Terminal activity sidebar | Completed | `CliProfile` + `Terminal.cli` in `settings.toml [[terminal.cli]]`; arrows reorder, Add/Edit/Remove, enabled toggle, Suggestions from PATH, icons, `{{workspace}}` start folder; clicking a CLI opens a tab and types its command line. Verified live: added Test Shell (`cmd /k echo Hello from CLI`) and it ran in a new tab; added Claude Code from Suggestions (disabled) and moved it above Test Shell, the TOML order changed. P1: per-profile environment injection and icon colour |
| Documentation, screenshots and GIF for every feature | Completed | README screenshots restructured into 16 categories with a category index; new shots for the Git conflict editor and interactive rebase, credentials (table and Edit Secret), environment export, Connections, Redis, NoSQL, Regex Tester and Text Diff; Settings shots retaken on 0.44.0; Home, Editor, Terminal and Production retaken; obsolete Welcome shot removed; walkthrough GIF rebuilt from the current set; `docs/screenshots/README.md` records the fixtures and harness |

## Owner's requests, 2026-10-20 (UI/UX consistency)

| Item | State | Notes |
|---|---|---|
| Document the UI/UX consistency rules | Completed | `CLAUDE.md` Project rules and `docs/04-ui-design.md` §1.6; branch `fix/ui-ux-consistency` |
| Graphics dashboard: "What To Do" top spacing, centred cards, aligned function actions | Completed | 10 px heading offset, one-line 180×44 cards, three-column function grid with a 140 px action column |
| AI Assistant hard right in the Diagram Editor and Generator | Completed | `assistant_right` wraps the shared button in a `right_to_left` layout |
| Diagram Outline icons and section separators | Completed | Shape icons per node, arrow icon per edge, separators before Properties, Outline and Status |
| Diagram Preview / Source / Split, source on the right and live | Completed | Toolbar modes; JSON is regenerated from the document every frame in a read-only code editor |
| Generator prompt clears the old diagram and names the rejected field | Completed | `start` clears `doc`/view; repair text now carries the validator message |
| Assistant answer → Update/Generate Diagram | Completed | `can_insert` plus a labelled button; parses Archify IR or `.hdiag` JSON |
| Tab strip right margin / last close button | Completed | `STRIP_RIGHT_PAD` 14 px in `hs_ui::tabs` |
| Image and Icon Undo/Redo, Ctrl+Z / Ctrl+Y, global limit | Completed | snapshots in `GraphicsTool`, Settings → General → Behaviour → Undo Limit 1–100 |
| Diagram database cylinder and edge arrow/route/line attributes | Completed | Cylinder draws the body, full top ellipse and only the front half of the bottom ellipse; edge grid has Arrow/Route/Line |
| Offline diagram generation without an AI provider | Completed | **Offline Draft** splits the prompt into steps and chains them; tested in the app and unit-tested |
| Generator provider/model picker and Set AI Provider | Completed | Per-run Provider and Model; **Set AI Provider** opens Settings → AI Assistant (`settings:ai`) |
| More templates | Completed | CI Pipeline, Support Triage and Event Architecture added to the template gallery |
| Diagram title/frame toggle | Completed | `DiagramDoc.show_title`; layout emits a dashed title frame, properties has the checkbox |
| Frame drag, resize and selection | Completed | Outline selection and accent frame; border drag moves nodes, corner grip scales them |
| Edge label drag and line styles | Completed | `label_at`, draggable label, Solid/Dashed/Dotted painting and SVG |
| Assistant as a column | Completed | `assistant_column` uses a right `Panel`; Copy and Update/Generate at the top |
| Dashboard New Diagram/Generation enabled | Completed | Cards and function rows enable both actions |
| Assistant Markdown and inline actions | Completed | Shared panel renders headings/lists/inline code; Copy, Replace Diagram and Append JSON per answer; JSON example hint |
| Dashboard card centring | Completed | Custom painted card with a centred icon and label |
| Tab rows fit | Completed | Layout uses the narrowest row budget; `every_row_fits_inside_the_strip` test |
| Node, edge and frame colours | Completed | Outline/Fill/Text on nodes, Outline/Label on edges, Text/Outline/Fill/Text on frames; frames use their style in the canvas and SVG |
| Frame title position/alignment | Completed | Outer title and each inner frame: Top/Bottom, Left/Middle/Right |
| Add and populate inner frames | Completed | Add Frame wraps selection/all; auto-add to selected frame; dragging a node into a frame adds it |
| Edge label drag reliability | Completed | Same midpoint as painter and an accent drag indicator |
| API Add Folder toolbar | Completed | New Collection, New Folder, New Request, Import, History; folder disabled without a collection |
| Unique API names | Completed | ` 001`, ` 002` suffix for duplicate collections and folders |
| Tab text/close margin | Completed | 8 px gap before the cross |
| API sidebar Material icons | Completed |' `folder-api` for collections and `fileicons::for_folder` for folders |
| Scratchpad note reordering | Completed | Grip on unpinned rows, persisted in `notes/order.json`, pinned notes fixed on top |
| Empty separator hidden | Completed |' Separators only render when a node or edge is selected |
| Refresh every screenshot and the walkthrough GIF, README licence MIT | Completed | README licence MIT; on 2026-10-22 every PNG the README references (126 of them) and `hyperstack-demo.gif` were retaken at 1400x960 from the `tool-logs` branch, plus new Logs and Manage Collection shots; `docs/screenshots/README.md` records the harness and fixtures |
## Owner's requests, 2026-10-19 (Graphics diagrams)

The Graphics activity becomes four tools — Image, Icon, Diagram Editor and
Diagram Generator — in two releases. Requirements and design:
[docs/tools/diagrams.md](docs/tools/diagrams.md). The Archify schema adaptation
is pinned to v3.2.0 and recorded in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md)
and ADR-025.

| Item | State | Notes |
|---|---|---|
| Process: plan and document this request before coding | Completed | `docs/tools/diagrams.md`, `docs/02`, `docs/03`, `docs/04`, `docs/07`, `docs/08` (ADR-025), `README.md`, this file and `CHANGELOG.md` updated 2026-10-19; branches `feat/graphics-diagram-suite` (docs) and `feat/graphics-activity-shell` (Phase 1) |
| Release 1: Graphics activity sidebar, dashboard home and Recent section | Completed | Sidebar lists Image/Icon/Diagram Editor/Diagram Generator with right-click menus; the permanent tab is a dashboard with What To Do, the function list and the screenshot grid; Recent persists and focuses a tab; verified in the running app — dashboard, two tabs and a focused card; `feat/graphics-activity-shell` |
| Release 1: separate Image and Icon tabs, settings left, preview right, Convert to Icon | Completed | Image and Icon are separate tabs; the activity sidebar keeps the functions, the picture settings moved into an in-pane panel; Convert to Icon opened an Icon tab with its own settings; verified in the running app |
| Release 1: icon colour-key transparency with eyedropper and tolerance | Completed | `Op::TransparentColor` (per-channel tolerance 0–100), the Transparency section at the top of Icon Settings, Pick on Canvas, live checkerboard preview and a removable operation; 6 Graphics tests; verified live — picked `#285AA0` on the canvas, cleared the background, the white label remained; `feat/graphics-icon-transparency` |
| Release 1: `hs-diagram` model, validation, layout, scene and PNG/SVG/PDF export | Completed | `crates/hs-diagram` with model, strict Archify-adapted IR, validation codes/limits, flow ranks and architecture grid, routing, scene, SVG, PNG (`resvg`) and PDF (`svg2pdf`); 16 tests; both templates exported and the PNGs checked visually; branch `feat/hs-diagram-core` |
| Release 1: Diagram Editor, flowchart and architecture | Completed | Implemented: Diagram tab from the sidebar, canvas with pan/zoom/grid, selection and node drag, add process/decision/note, connect mode, undo/redo, properties/outline, flow and architecture templates, save/open `.hdiag`, SVG/PNG/PDF export. Drafts autosave and close into `graphics/drafts/`; Save to Project writes `docs/diagrams/`; resize grips, Shift-click multi-select align/distribute and edge label/waypoint editing are in. Mermaid flowchart import remains for R2; verified in the running app (project save, templates, node drag, add, undo) |
| Release 1: Diagram Generator | Completed | Flowchart/architecture picker, prompt, three examples, Use Template, Generate/Stop, async `hs_core::ai` call, strict IR parse/validation, one repair round that sends the validation reasons back to the model, offline template fallback, preview, Open in Editor (writes a generated `.hdiag`) and PNG/PDF export. Verified in the app with the offline path; the real-provider path is not exercised because the test data folder has no provider |
| Release 1: AI assistant in all four tools | Completed | Image, Icon, Diagram Editor and Diagram Generator all open the shared review-only assistant; four quick actions each plus More Suggestions (the shared panel); text-only context (picture metadata/operations, diagram/outline ids and labels); verified in the app with the generator panel open |
| Release 1: Archify schema adaptation and notices | Completed | Pinned v3.2.0; `THIRD_PARTY_NOTICES.md`, the adapted schemas and the strict Rust validator are committed; About now shows the compiled-in Third-Party Notices in a collapsible section, with a test that the pinned commit, Archify and MIT text are present |
| Release 1: tests, documentation, screenshots and GIF | Completed | 22 shell tests, 14 Graphics tests, 16 `hs-diagram` tests and the migration test pass; every Graphics screenshot (dashboard, image, icon, crop, operations, editor, architecture, generator, assistant column, source split, shapes, edge, Save to Project, ERD, sequence) was retaken on 2026-10-22 and the walkthrough GIF carries them |
| R1.1: Save Diagram to a project | Completed | `Tool::project_roots` + `OpenTabs::set_projects` publish Editor roots; the Save to Project modal has Project / Subfolder (`docs/diagrams`) / File name, overwrite confirmation and the saved path; verified in the app by saving `Checkout-flow.hdiag` into a seeded project |
| R1.1: Draft autosave while typing | Completed | Debounced (1 s) hash-checked autosave into the same stable draft file the close path uses; `dirty` stays set; unit test covers the debounce |
| R1.1: Resize handles, multi-select align/distribute | Completed | Bottom-right grip; Shift-click selection; six align actions and two distribute actions; unit test for align-left |
| R1.1: Edge labels and waypoints | Completed | Click an edge to select, label field, Add/Clear Waypoints and draggable handles; Delete removes the edge; unit test |
| Release 2: ERD structured columns and sequence fragments | Completed | Entity columns named/typed with PK/FK/UQ, Add/Remove Column, edge cardinality picker, sequence fragments (`alt`/`loop`/`opt`) added/edited/removed in Properties, activation bars; tested |
| Release 2: Fragment ranges, column order and DDL import | Completed | Editable fragment from/to, entity column move up/down, SQL `CREATE TABLE`/FK import; parser and layout tests |
| Release 2: draw.io multi-page import | Completed | Page picker for multi-page `.drawio`/XML; compressed and uncompressed pages; tests cover page names, choosing the second (compressed) page, a missing page and an undecodable page (added 2026-10-22 - the branch had claimed them); image cells unsupported |
| Release 2: Diagram Editor review pass (2026-10-22) | Completed | Sequence-click panic, deleted nodes left in frames, edge-id reuse, zoom-to-pointer, undo gaps, stale selections, scene/autosave caches, Align pairing |
| Release 2: Frame-to-frame edges | Completed | An edge endpoint may be a frame: validator, layout (routes from the frame rectangle) and the Edge tool (click a frame border) accept it; lines are matched to edges by id; validator, layout and editor tests |
| Release 2: ERD and sequence diagrams | Completed | ERD: Entity table nodes, typed columns with PK/FK/UQ, cardinality, DDL import. Sequence: participants, messages, dashed returns, activations, alt/loop/opt fragments and (2026-10-22) note strips from Properties and Mermaid `Note` lines. draw.io image cells import as placed, labelled nodes (the bitmap itself is out of scope); layout and import tests cover each |
| Release 2: Archify JSON import and draw.io XML import | Completed | Archify JSON through the strict IR; plain and compressed draw.io XML with vertices, edges and shape mapping; tests cover both formats and page selection |
| Release 2: `.diagram.json` alias and schema migration | Completed | `.diagram.json` opens/saves as an alias; schema v2 migrates v1 documents in `from_json` and writes the new marker on save, with tests |

## Git activity (owner's request, 2026-10-29; `docs/tools/git-activity.md`)

| Phase | State | Notes |
|---|---|---|
| 1 — Foundation: stores, `tool-git` crate after Editor, dashboard, sidebar, header band, File Status + commit, Settings → Git, Remove From List | Completed | `hs_core::git_repos`, `hs_core::git_hosts`, `hs_core::langver` (moved from the editor), `Services.git_repos`/`git_credentials`, `tool-git::{GitTool, pane::RepoPane}`, `settings_ui::{Page::Git, RepoDraft, repo_list/detail, credential_list/detail, git_general}`, routes `settings:git[:repo:new[:remote]|:repo:<id>|:credentials]` and `git:remove:<id>`, `close_tool_tabs_under`. Verified on screen 2026-10-29: dashboard, sidebar, repo tab, diff, stage, commit (`git log` shows it), Remove From List (folder intact), Settings forms |
| 2 — Work pane: left tree, History graph, commit details, Blame, hunk actions, conflict editor | Completed | `hs_git::{graph, blame, log_with}`, `tool-git::{tree, history, blame, conflict, diffview}`; verified on screen 2026-10-29: tree with branches/tags, graph with a merge and two tips, commit details and file diff, blame at a commit, hunk unstage (`git status` agrees), conflict resolved with Both and staged |
| Repository icons uploaded in Settings → Git (tab, sidebar, dashboard, list) | Completed | `GitRepos::{icon_file, set_icon, remove_icon}` under `<workspace>/git/icons/`, `hs_ui::icons::image_uri` (bytes:// registered once per stamp), `form::list_row_image`, `dashboard::item_button_image` / `Entry.image`, `Tool::tab_icon_uri` |
| 3 — Operations: branch/merge/rebase/cherry-pick/tag/stash verbs, Git Flow, guards, file history | Completed | `tool-git::verbs` (panels → `Op`), tree and History context menus, `operation_bar` (Continue / Skip / Abort), `Confirm::Run` guards, `hs_git::write::{merge_with, fetch_remote, push_branch, delete_remote_branch}`; File History landed in phase 2. Verified on screen 2026-10-29 |
| 4 — Hosts: Remote/Localhost sources, host APIs, Fetch Project, clone as a Job, credential hand-off | Completed | `tool-git::hosts` (list/whoami per kind, parser tests), `tool-git::auth` (vault token → helper file, `with_env`, test), `hs_git::write::{clone, credential_env, fetch_env, pull_env, push_env}`; Settings → Git Fetch Project dropdown (`hs_core::fuzzy`), Clone and Save as `Jobs::spawn`, credential Test. The hand-off is a one-command `credential.helper` through `GIT_CONFIG_*` rather than `GIT_ASKPASS` (same promise: never on a command line). Verified on screen 2026-10-29 with a Localhost clone; the host listings are covered by fixture tests, not a live token |
| 5 — AI Assistant with git quick actions and runnable command blocks | Completed | `hs_ui::ai_assistant::AssistantPanel` in `RepoPane::assistant_column` (hard-right toggle), `assistant_context` (status / bounded staged diff / log on the blocking pool), `prompts::DEFAULTS` for `git` (six buttons), Insert → commit box or clipboard + terminal, Insert and Run → `OpenRequest::Terminal { command }` in the root. Verified on screen 2026-10-30 |
| 6 — Polish: host avatars, probed summaries, palette commands, screenshots | Completed | `hosts::fetch_avatar` + `GitRepos::set_icon_bytes` on project choice; `GitTool::probe_figures` (status per saved repository, 60 s); `GitTool::commands`/`RepoPane::run_command` (14 commands); Up/Down in `status_column` and `HistoryView::list`; `docs/screenshots/git-*.png`. Verified on screen 2026-10-30 |

## The depth programme (owner's request, 2026-10-30; `docs/10-depth-programme.md`)

| Phase | State | Notes |
|---|---|---|
| A — Redis depth: Info dashboard with sparklines, Slowlog, Client List, Pub/Sub, Streams, big-key finder, bulk ops with dry run | Completed | `tool-redis::depth`, `runner::{parse_sample, big_keys, bulk, subscribe}`, `client::{slowlog, client_list, client_kill, memory_usages, expire_many, persist_many, rename_many, stream_view, publish, pubsub}`; live test against Redis 8.6.3 in WSL; verified on screen 2026-10-30 |
| B — SQL depth 1: Explain tree, inline editing, CSV import, Excel export | Completed | `tool-db::{plan, edit, import}`, `export::XlsxSink`; verified on SQLite on screen 2026-10-30, PostgreSQL / MySQL plan parsing by tests on captured JSON (the WSL PostgreSQL refused TCP from Windows this session, so the drivers test could not reach it) |
| C — SQL engines: SQL Server (tiberius), ClickHouse (HTTP), DuckDB (feature-gated) | Completed | FEAT-0068 (ADR-030), 2026-11-01: `driver::{mssql, clickhouse, duckdb}`, with Oracle through `driver::odbc`; DuckDB is bundled, not feature-gated, because the owner asked for it in the shipped app. Verified by `tests/engines.rs` against SQL Server 2022, ClickHouse 24.8 and Oracle Free, and on screen. Db2 (also `driver::odbc`) is unverified: IBM's driver failed on the test machine |
| D — Logs depth: journalctl and Windows Event Log sources, merge, statistics panel, alerts | Completed | `parse::{Journal, EventLog, journal_command, eventlog_command}`, `SourceSpec::Merge` + `engine::merge_loop`, `ui::{compute_stats, AlertScan}`; verified on screen 2026-10-30 |
| E — SSH depth: port-forward manager, broadcast input, server monitor | Completed | `SshTool::{tunnels_panel, start_saved_forwards, monitor_strip}`, `tool-ssh::{broadcast, monitor}`, `SshFields::forwards`, `TerminalResponse::input`, `Session::writer`; verified on screen 2026-10-30 against WSL sshd |
| F — S3 depth: object metadata / tags / versions, sync with dry run, policy and CORS viewer | Completed | `objstore::s3::{get_tags, put_tags, list_versions, restore_version, delete_version, bucket_policy, bucket_cors}`, `S3Tool::details_pane`, `tool-s3::sync`; verified on screen 2026-10-30 against MinIO |
| G — Devtools depth: network tools, process / port viewer, snippets, `.env` editor | Completed | `tool-devtools::{net, ports, snippets, envfile}` as four new utilities; verified on screen 2026-10-30 |
| H — SQL depth 2: ER diagram, DDL generator, schema compare, data compare | Completed | `DbSession::table_schema` on all three drivers, `tool-db::{schema, ddlgen, erd, compare}`, `Cmd::{Snapshot, CompareSchemas, CompareData}`, four dialogs, palette commands and shortcuts; `hs_core::tool::GRAPHICS_MIME` moved out of `tool-graphics` so the ERD can be handed over. Verified against real SQLite databases: `tool-db/tests/drivers.rs::sqlite_table_schema` for the introspection SQL, and `hyperstack/src/db_tests.rs` drives all four features through the `Tool` trait with real services and kittest — the ERD's hand-over to Graphics, the DDL dialog's controls and script, and both compares against a second connection including their generated SQL. Export landed 2026-10-31 (`erd::to_svg`, Ctrl+Alt+Shift+D), and `tests/drivers.rs::{postgres_table_schema, mysql_table_schema}` now read live PostgreSQL 16 and MySQL 8 catalogs and build the snapshot, ERD, SVG and DDL from them. Exercised on screen 2026-10-31 against two SQLite fixtures, with four screenshots in the README: the ERD in the Diagram Editor, its SVG export, the DDL dialog including a SQLite-to-PostgreSQL dialect switch, and both compares with the SQL they generate. All three ledger items' App boxes are ticked: `TASKS.md` `FEAT-0063` to `FEAT-0065`; 2026-10-31 |
| I — Cassandra / ScyllaDB driver in the NoSQL activity | Completed | Specified 2026-12-03 (`docs/tools/nosql.md`, *Cassandra / ScyllaDB*); built 2026-12-04 on `feat/depth-i-cassandra` as FEAT-0172 to FEAT-0174 with two on-screen fix rounds: the `scylla` 1.10 driver (ADR-040, rustls with ring), the `cassandra` connection with Test Connection, keyspaces → tables → rows paged by the driver's paging state, writes as reviewed CQL statements, Count, Indexes, a cancel for reads, and the CQL console with completion, a statement classifier and its guards, and History. Live tests pass against the bench's Cassandra 5.0.9 (bench profile `cassandra`, which now advertises 127.0.0.1). Seen on screen 2026-12-04 (`docs/screenshots/nosql-cassandra-rows.png`, `nosql-cassandra-console.png`). Open: **ScyllaDB is untested** (none on the bench). The rest of the on-screen check was made 2026-12-18 - a row's UPDATE review, a key edit refused, the `audit` refusal, a protected environment read-only until Allow Writes (FEAT-0173); TRUNCATE and DROP run behind the typed confirmation and refused on a protected environment, History's right-click menus (FEAT-0174) - and both are Completed. The gate green 2026-12-04 (6acca92); released in v0.163.0. **Closed 2026-12-23:** ScyllaDB 6.2.3 tried on the bench server (a container beside the kit, port 9043, no sign-in, the Cassandra seed loaded): on screen it connects, lists its keyspaces, reads `shop.products` (36 rows) and its indexes; of the live tests, the type reads and the console pass, and five fail on what the Cassandra seed has and this ScyllaDB has not (a password, a role, an SAI index, a second address) and on the server being named Scylla - not gone through one by one. ScyllaDB lists its index-backing tables among the tables |
| J — Forge integration in the Git activity: pull requests, issues, CI status | Completed | Built 2026-12-03 as FEAT-0162 to FEAT-0166 (`docs/tools/git-activity.md`, the Forge section): `tool-git::{forge, forge_view, forge_lists}`, for GitHub, GitLab and Forgejo / Gitea. Seen on screen against the bench Forgejo: the section and its counts, a push with a saved token moving the Checks dot, a draft pull request and an issue created from the app, the wrong-token state with Open Settings, a local-only repository without the section (`docs/screenshots/git-forge.png`). GitHub and GitLab are verified from recorded answers only (no token for them here). Three statuses set through Forgejo's API were seen listed in the Checks view later the same day, with Open Log in Browser. Everything else was seen on screen in the rounds of 2026-12-18 and 2026-12-19: the row menus, Check Out, Copy Link, the tree's tooltips, a commit with no status, the panel in a short window (after BUG-0156), and Refresh's disabled look, held long enough to see by a proxy that slowed the API. This repository's own head on the owner's forge was not seen. The gate green 2026-12-03 (a74ebe8); released in v0.161.0 |
| K — Automation activity: Jenkins, TeamCity, GitHub Actions, GitLab CI, Forgejo Actions, AWX, Puppet | Completed | Six kinds built 2026-10-31; Puppet built 2026-11-06 (PuppetDB nodes, reports, logs; orchestrator deploy) against a mock server and recorded answers on screen. Jenkins and Forgejo exercised on screen and live against containers, GitHub and GitLab read live; TeamCity live against the bench server since 2026-11-06, AWX only against a mock server (it cannot run here), and GitHub / GitLab writes likewise (owner kept writes local). Closed by the owner 2026-12-02 with AWX's App box open (FEAT-0083) |
| L — Queue activity: RabbitMQ, Kafka, NATS, MQTT brokers with connections, credentials, Settings → Queue, dashboard, peek / publish / purge | Completed | Added 2026-10-30; scope widened to Redis Streams too (owner, 2026-10-31). `tool-queue` with all five drivers, Settings → Queue and the tab built; live tests pass against `hs-rabbitmq`, `hs-kafka`, `hs-redis`, `hs-nats`, `hs-mqtt`, and every kind listed, peeked and published on screen (2026-10-31). Kafka SASL PLAIN and SCRAM-SHA-256/512 verified 2026-11-06 against `hs-kafka-sasl` for topics and consumer groups. Closed by the owner 2026-12-02 with Kafka over TLS and OAUTHBEARER never run against a broker (FEAT-0071, FEAT-0072; the umbrella FEAT-0066 closed with them) |
| M — ELK: Elasticsearch / OpenSearch as a Logs source and a NoSQL Search tab, Kibana deep links | Completed | Added 2026-10-30. Specified 2026-12-03 (`docs/tools/elk.md`); built 2026-12-03/04 as FEAT-0167 to FEAT-0171 on `feat/depth-m-elk`: the connection and `hs_core::elastic`, the Logs Elasticsearch source, the NoSQL Search tab, Open in Kibana and Saved Objects, the health card, with two review rounds and two layout fixes found on screen. Seen on screen 2026-12-04 against the bench's Elasticsearch 8.15.3 and Kibana (`docs/screenshots/logs-elasticsearch.png`, `nosql-elastic-search.png`, `nosql-elastic-health.png`). Open: **OpenSearch is untested here** (no OpenSearch on the bench; its answers come from its API reference), seen again 2026-12-14 at the window's minimum: FEAT-0167 Completed (the API key, a wrong password's sentence); the Logs source's chip and Find, Load Older, saved and opened again, a wrong pattern's error state (FEAT-0168); Load More, an aggregation, the column hidden and shown (FEAT-0169); yellow, red, stopped and refused cluster cards (FEAT-0171). Still open: a bad query's error state (BUG-0135), the column dragged (FEAT-0169), Discover after signing in to Kibana (FEAT-0170), the card's tooltip (FEAT-0171); found on screen and filed: BUG-0136 (Add Source's Source dropdown after an Elasticsearch source) and BUG-0137 (an Elasticsearch tab restored before the vault is unlocked). The gate green 2026-12-04 (450fb0d); released in v0.162.0. **Closed 2026-12-23:** OpenSearch 2.17.1 tried on the bench server (a container beside the kit, port 9201, security off, a 120-line `hs-logs` index): on screen it connects as OpenSearch, health Green, lists the index and searches it (50 of 120 hits); not tried as a Logs source. Discover seen after the owner's sign-in to Kibana (FEAT-0170) |
| N — Tracker activity: Jira, Redmine, GitLab / GitHub / Forgejo issues, Confluence with connections, credentials, Settings → Tracker, dashboard, edit / transition / comment | Completed | All six kinds built 2026-10-31. Redmine and Forgejo exercised on screen and live against containers (status, edit with review, comment, create), GitHub and GitLab read live; Jira and Confluence only against a mock server (they need a licence key), and GitHub / GitLab writes likewise (owner kept writes local). Closed by the owner 2026-12-02 with Jira's and Confluence's App boxes open (FEAT-0086, FEAT-0091) |
| O — Scratchpad folders: folders and subfolders, drag to reorder or move (pinned notes excepted), `name 001` on a clash | Completed | Added 2026-10-30. `hyperstack::tools::scratchpad`: folders are real directories under `notes/`, `find_note`, per-level `order.json` (folders keyed `/Name`), `collapsed.json`, `level_entries`, `{create,rename,move}_folder`, `move_note`; the tree drawn with `hs_ui::reorder` the way the Browser's favourites are; Ctrl+P lists notes with their folder; `hs_core::storage::unique_name` (case-insensitive ` 001`). 12 new tests. Exercised on screen 2026-10-31 — nested folders, a drag in, a name clash, search and Ctrl+P paths, restart survival, an in-folder save with no stray copy, the guarded delete (`docs/screenshots/scratchpad-folders.png`); `TASKS.md` `FEAT-0067` |
| P — Identity activity: Keycloak through its Admin REST API - connections, Settings → Identity, dashboard, users, groups, roles, clients, sessions, events, realm export, every write guarded and audited | Completed | Added 2026-11-08 (`docs/tools/idm.md`, ADR-032). Provider and safety layer 2026-11-08, live against the bench Keycloak 26.8.2; the screens built 2026-11-14 and walked on screen against it (create, review save and typed delete of a throwaway user, a protected environment read-only until Allow Writes). The AI assistant, the per-object palette verbs, Show Effective for client roles, Include Sub-Group Users, the JSON views and the Version Lookup account (CR-0099) added and walked on screen 2026-11-14/15. A failed login, End Session and Log Out All on a throwaway realm, and a real export as the master admin walked on screen 2026-11-15/16; FEAT-0109 to FEAT-0116 Completed. The LDAP provider (FEAT-0117) Completed 2026-11-20: users, groups and the Directory section (tree, attribute editor with review, move, leaf delete), live against the bench OpenLDAP and walked on screen. The Active Directory mode (FEAT-0118) built 2026-12-07 on the LDAP provider, live against the bench Samba AD over LDAPS and walked on screen (enable, disable, unlock, reset, nested groups). Its mark is our own drawing, kept by the owner's choice; FEAT-0118 Completed in v0.169.0. Phase set Completed on the owner's word, 2026-12-07; what the spec lists as not built (a group's kind and scope, effective members on a group, the primary group, Kerberos) is not in it |
| Q — Analytics activity: Metabase through its REST API drawn natively (tree, questions with charts, dashboards with filters, SQL), then Tableau Server's views as pictures with their data and extract tasks and SAS Viya's reports and CAS tables, Power BI Report Server, Apache Superset and Grafana (also a Logs source), all read-only | Completed | Specified 2026-11-20 (`docs/tools/analytics.md`, ADR-034); all six providers shipped (Metabase v0.139.0, Tableau, SAS Viya, Superset, Power BI Report Server, Grafana v0.149.0-v0.151.0, plus the Logs Grafana source); chart polish (FEAT-0143) in v0.152.0 and Power BI's NTLM sign-in in v0.153.0; closed by the owner 2026-12-02 with the App boxes of Tableau, SAS Viya and Power BI open - only the owners' servers can make them (FEAT-0131, FEAT-0133, FEAT-0137) |
| R — ETL activity: Apache Hop alone, read-only — a project's pipelines and workflows drawn as their real canvas from the design files, with node detail, metadata (connections with Open in Database, run configurations, datasets, unit tests) and variables, secrets masked; Hop Server status, runs and logs | Completed | The shell is built (FEAT-0138, 2026-11-30: crate, project list, Settings page, dashboard, sidebar, tab with the folder walk) so are the tree, the filter, Search and Recent (FEAT-0139, 2026-12-01), and so is the canvas with Export SVG (FEAT-0140, 2026-12-01; closed by the owner 2026-12-02 with its side-by-side with Hop GUI unmade, Hop not being installed here), and so are node detail, the metadata tables with Open in Database, variables and the secret rules (FEAT-0141, 2026-12-08), and so is Hop Server - status, runs with their transforms and logs, Run and Stop behind the guard, seen on screen and tested live against the bench's Hop Server 2.20.0 (FEAT-0142, 2026-12-08; unit-test runs not offered, the server has no call for them). Specified 2026-11-26 (`docs/tools/etl.md`, ADR-035); FEAT-0138 to FEAT-0142. Talend, Pentaho, Airbyte, NiFi and Airflow each assessed and dropped (ADR-035) |
| S — Email activity: the test mail a local SMTP catcher holds, read in a tab per server - Mailpit, MailCatcher, MailHog, smtp4dev and Inbucket behind one provider trait; the message list with search and Live, the message beside it (text, HTML as sanitised text with its links and source, headers, raw, attachments) with Open in Browser; delete and mark read, guarded; never sends | Completed | Specified 2026-12-01 (`docs/tools/email.md`, ADR-038); built 2026-12-04/05 on `feat/depth-s-email` as FEAT-0148 to FEAT-0152 with three on-screen fix rounds: `tool-email` with the provider trait and all five providers, the MIME decoder (`mail-parser`, ADR-038's addendum), Settings → Email, the dashboard, the list with search, paging and Live, the message with its five sub-tabs, delete and mark read behind the protected-environment guard. Live tests pass against all five bench servers, each left with its six seeded messages. Seen on screen 2026-12-05 on all five servers (`docs/screenshots/email-*.png`). Seen again 2026-12-05 on the bench Mailpit: paging, multi-select, Headers, Raw, Save .eml, Save Attachment, the image preview, delete several, and a protected environment with Allow Writes (which found BUG-0106). FEAT-0149 and FEAT-0150 Completed. FEAT-0148 Completed 2026-12-10: the narrow window gone through at the window's minimum, which found and fixed BUG-0124; Open in Browser for MailCatcher and MailHog's disabled verbs seen the same day. Seen 2026-12-14: multi-select with Ctrl and Shift on MailHog, Headers, Raw, Copy Message ID, Save .eml, Save Attachment, the image preview, Open in Browser for MailCatcher and Inbucket, Inbucket's mailboxes picked, Mailpit under a protected environment with Allow Writes, MailHog's refusal sentence through the palette. Seen 2026-12-18 with the pointer: the seed's seven on MailHog, MailCatcher, smtp4dev and Inbucket, and Mark Read's reason on hover on MailHog and MailCatcher (BUG-0138 Completed). A disabled Open in Browser's and Copy Link's reason on hover (BUG-0149 Completed) and Mark Unread's on Inbucket seen the same day. Open: a second smtp4dev mailbox, which the bench's server would need configured (FEAT-0152). The gate green 2026-12-05 (a0070c4); released in v0.165.0. **Closed 2026-12-23:** the second smtp4dev mailbox was added to the bench and seen (FEAT-0152 Completed), the last open point |
| Credentials of every new activity (K, L, M, N) accept a token and an API key beside user / password | Completed | Owner's rule, 2026-10-30; see docs/10-depth-programme.md "Credentials". Automation (K), Queue (L), Tracker (N) and ELK (M, FEAT-0167: None, Username and Password, Token, API Key sent as `Authorization: ApiKey`) take `password`, `token` and `api-key` credentials in the vault; ELK's API key read live against the bench. **Closed 2026-12-23:** nothing of the rule is open; a reused credential keeps its kind (BUG-0169) |

## Owner's requests, 2026-10-22 (UI batch)

| Item | State | Notes |
|---|---|---|
| Tab tooltip names the activity, not its id | Completed | `TabSpace::views` takes an `activity_title` lookup; "api" reads "API Client" |
| Drag grip centred on its row everywhere | Completed | `hs_ui::reorder::row` paints the dots after the row body, at the row's vertical centre (34 px and 44 px rows alike) |
| Scratchpad pinned notes: small pin in the grip slot, note icon kept | Completed | pinned rows allocate `GRIP_WIDTH` and paint a 11 px pin there |
| Scratchpad, API client and Graphics picture assistant columns docked like the others | Completed | all three go through `split_for_assistant`; no hand-cut 390 px column remains |
| Per-activity sidebar widths (Settings included), persisted | Completed | `appearance.sidebar_widths` keyed by activity id; egui panel id per activity |
| Lower-case UI text audited | Completed | 15 Fluent values recased; the rest start with URLs, option names or `e.g.` on purpose |
| API client: Package Libraries section, tab, import/upload/custom | Completed | `model::PackageLibrary` under `api/libraries/`; sidebar lower section; `api://library/<id>` tab; file import and URL fetch on the runtime |
| API client: insert a library from the script toolbar | Completed | Snippets → Insert Package Library writes `// @library <name>`; `inherited_scripts` resolves directives from collection, folders and the request |
| API client: Manage Collection… tab | Completed | `api://manage/<id>`: name, collection variables, globals, auth, scripts, libraries, docs |
| API client: requests inherit the collection's scripts | Completed | already true (`inherited_scripts`, outermost first); now editable on the Manage page and covering package libraries |
| Split panes: close option | Superseded | `tab.unsplit` / Close Split shipped 2026-10-22 and went with split panes on 2026-10-23 |
| Rail icons coloured per activity | Completed | `app::activity_colour` |
| Home → Graphics opens the Graphics dashboard | Completed | `open_tool_in` focuses an activity's dashboard home tab when no request is given |
| Closing the app ends every session | Completed | `eframe::App::on_exit` drops every tool; sessions live in the tool structs |
| ERD entity text visible | Completed | label colour chosen by contrast with the fill (`contrast_text`) |
| Diagram Editor Properties pane tidy | Completed | one label/control grid per section, one heading style, aligned column and fragment rows |
| Graphics: send the picture to the assistant ("Explain this Image") | Completed | `ai::ImagePart` on `Message`; all five providers' builders carry it (1min.AI via `/api/assets` + `attachments.images`); `AssistantPanel::attachment`, cached per render in the picture tab |
| Graphics: AI image generation (1min.AI) and New Image drafts | Completed | `ai::generate_image` (`IMAGE_GENERATOR` / `IMAGE_VARIATOR`, download of `temporaryUrl`); Generate Picture form in the assistant column; New Image dialog from sidebar menu, dashboard tile, Functions row and palette; drafts under `graphics/drafts/images`. Not verified against the live service from this machine - the request shapes follow docs.1min.ai as fetched 2026-10-22 |
| Graphics: AI image editing and enhancement of the current picture | Completed | `ai::ImageJob` {Generate, Edit, Enhance}; Edit = `IMAGE_VARIATOR` (Dzine default, Strength → `structure_match`/`image_strength`), Enhance = `IMAGE_UPSCALER` (`stable-image`, Stability AI 4x, prompt optional); job selector and per-job model in the Generate Picture form. SDXL 1.0 stays the generation default; 1min.AI documents no SDXL image-to-image, so the edit model is a typed field. Same live-service caveat |
| Settings → AI Assistant: self-hosted image providers with workflow settings | Completed | `ai::Provider::{SdWebUi, ComfyUi, SwarmUi, InvokeAi, Fooocus}`, `ai::ImageWorkflow` on `AiProvider`, `hs_core::ai_local` (txt2img/img2img/extra-single-image; ComfyUI upload/prompt/history/view with built-in or pasted workflows; SwarmUI session + GenerateText2Image; InvokeAI graph via enqueue_batch; Fooocus-API text-to-image + upscale-vary); gallery presets for AUTOMATIC1111, SD.Next, Forge, ComfyUI, SwarmUI (+ backend), InvokeAI, Fooocus, Stability Matrix packages. Request shapes follow each project's API docs as read 2026-10-22; not run against a live server from this machine |
| Graphics: Generate / Edit / Enhance on self-hosted providers | Completed | `generate_image` dispatches on `Provider::self_hosted()`; Checkpoint field replaces the 1min.AI model id; per-provider model fields |
| Settings → AI Assistant arranged by capability (chat / image) | Completed | `ai::Capability`; gallery, list and kind picker grouped; `Ai::chosen()`/`chat_providers()` skip image kinds, `image_providers()` for Graphics |
| AI answers rendered as Markdown (tables, lists, quotes, rules) | Completed | `hs_ui::ai_assistant::parse_blocks` + `markdown_text`; pipe tables as a striped `egui::Grid` in a horizontal scroll; tests for tables, lists, quotes, rules and paragraph joins |
| API client: Manage Collection tabbed by category, variables saved as typed, proper tab title/icon | Completed | `ui::ManagePage`; `tab_title_prefix` None off Request mode; `tab_icon` gear / package glyphs |
| Graphics: Functions-row icons and Image left-click menu | Completed | `Function::action_icon`; `Popup::menu` with its own id beside the context menu |
| Graphics: every diagram-editor and generator label through Fluent | Completed | ~80 literals (toolbar, Import menu, align menu, properties pane, pickers, canvas hints, templates, file filters) moved to `gfx-*` keys; `source_view`, `placement_picker`, `align_picker`, `color_cell`, `stop` take `Services` |
| SSH: protected environments (banner, frame, overwrite guard) | Completed | `env_id` from the profile, `Tool::environment()` reported so the shell paints the banner and red frame; `is_protected()` (profile's environment, else the active one); an upload onto a protected host that would replace a listed file asks first (`ssh-overwrite-confirm` names the host). Delete already named the host; the shell stays unfiltered, as specified |
| Database: transaction state asked of the server (Postgres, MySQL) | Completed | `PgSession::probe_in_tx` / `MySession::probe_in_tx` after every statement; `tx_effect` text classifier kept as fallback |
| API client: import/export off the UI thread | Completed | `ImportDone`/`ImportSlot`, `ExportSlot`, applied in `poll`; `api-import-busy` guard |
| Graphics: fal.ai as an image provider, a model per purpose (generate, edit, enhance, upscale, describe), generations as cancellable Jobs | Completed | FEAT-0099, ADR-031: `hs_core::ai_fal` (queue API, per-purpose catalogue, key probe), `Provider::Fal`, `AiProvider::fal`, Models by Purpose in Settings, `GenJob` with Stop in Graphics; 6 mock tests, 8 units, the vault grep; exercised in the app up to fal.ai's own 401 with a throwaway key — a run with a real key is the owner's |
| Self-hosted image backends exercised against mock servers | Completed | `crates/hs-core/tests/ai_local_mock.rs` (6 tests: WebUI, ComfyUI, SwarmUI, InvokeAI, Fooocus, extra JSON + error); a live run on a real server stays the owner's check - none is installed here |
| Bottom dock Logs tab with a level setting; tool errors mirrored into the log | Completed | `dock::DockTab::Logs`, `logging::Logging::set_filter` (reload layer), `general.log_level`, Behaviour card combo, `Action::Toast` → `tracing` |
| ComfyUI readable workflow errors; assistant input block never overlaps the conversation | Completed | `ai_local::comfy_error` (+ test); bottom-up input layout in `hs_ui::ai_assistant` |

## Owner's requests, 2026-10-31 to 2026-11-05 (v0.7.4 batch and v0.7.6 batch, first half)

| Item | State | Notes |
|---|---|---|
| Settings → Security → Credentials lists every saved credential, Git ones included (BUG-0036) | Completed | Docker, WebDAV, Nexus, container registry, AI provider and Git credential rows; Edit works on them; app v0.114.0 |
| Queue, Tracker and Automation connections wear their product's mark (CR-0024) | Completed | Nerd Font marks per kind, a fallback where none exists; app v0.114.0 |
| Scratchpad dashboard folder count and a larger folder glyph (FEAT-0076) | Completed | Folders card before Notes; folder glyph 22 px against a note's 20 px; app v0.114.0 |
| Miscellaneous bugs (BUG-0037) | Completed | App v0.115.0 |
| Mock-server tests survive AdGuard's loopback filter (BUG-0039) | Completed | App v0.115.0 |
| Material icons inside each activity's work pane (FEAT-0084) | Completed | App v0.115.0 |
| Opening the Scratchpad no longer hangs the app (BUG-0040) | Completed | Regression from v0.115.0; fixed in app v0.115.1 |
| One UI standard across every activity (CR-0025) | Completed | The parent of CR-0026 to CR-0045; every child Completed, the last (CR-0042) on 2026-11-06 |
| Shared control behaviour, toolbar strips, tables, tab strips and sidebar headers (CR-0026 to CR-0030) | Completed | App v0.115.2. CR-0027's NoSQL pane and CR-0028's Tracker, Containers and NoSQL headers are code-reviewed only (no server here) |
| Scratchpad: one pin for the note, sidebar and tab (CR-0041, BUG-0041) | Completed | App v0.115.2 |
| Queue and Automation sidebars titled after their activity; fixed tabs in their activity's colour (CR-0042, CR-0043) | Completed | App v0.115.2; CR-0042 seen on the v0.122.0 build |
| Self-test survives a sinking terminal probe; deleting a connection removes its vault credentials (BUG-0042, BUG-0043) | Completed | App v0.116.0 |
| Add-and-focus Settings targets per kind; Remove From List deletes a profile and its credential (FEAT-0093, FEAT-0094) | Completed | App v0.116.0 |
| Add and Manage buttons land on the right Settings form (CR-0044); Editor work pane and Source Control layout (CR-0035); multi-coloured product icons (CR-0036); Start Here's button on the light theme (CR-0045) | Completed | App v0.117.0. Source Control's Refresh Status (BUG-0038) was closed as working on v0.116.0 |
| Spacing passes: Redis, S3 and Queue (CR-0031); Database results (CR-0032); Automation, Tracker and Logs (CR-0033); Containers and SSH (CR-0034); NoSQL (CR-0039) | Completed | CR-0031 in app v0.118.1, the rest in v0.118.2; each pane walked on screen against the bench servers |

## Owner's requests, 2026-11-05 (v0.7.6 batch, second half)

| Item | State | Notes |
|---|---|---|
| Tracker and Automation: fields the server fills (FEAT-0095) | Completed | `CreateForm.assignees` (Redmine members, Jira assignable users); `hs_ui::form::pick_field` for Assignee, Priority and the Run form's ref (`ParamKind::Pick`, branches from the forge); `hs_ui::datefield::date_field` for Due Date; Change Status as a key/value table and a list of rows; `tool_automation::logfmt` lays a run's log out in steps. Checked against the bench Redmine and the Forgejo instance |
| Database: results per query tab, double-click to edit (FEAT-0096) | Completed | `Stash` per query tab uid, swapped when the front tab changes; a running tab keeps the panel until it ends; double-click opens Edit Cell on an editable result |
| S3: the folder column is a tree (FEAT-0097) | Completed | `tool_s3::tree::FolderTree` drawn with `hs_ui::tree`; learned from the delimiter listings, lazy loads on an opened caret and always for the root, expansion kept across Refresh; breadcrumb folders wear their Material icon |
| SSH: a forward has a name (FEAT-0098) | Completed | `ForwardSpec.name`, `SavedForward.name` on the profile; the list and Kept Forwards lead with it |
| Redis key list sorted folders first (CR-0037) | Completed | one partition in `KeyTree::walk` |
| Settings polish and the UI standard (CR-0038) | Completed | Credentials card at page width without an empty Key column; the Oracle/Db2 client requirement as a field hint; Home toolbar names (fixed-width buttons) from Settings → Appearance → Activity Rail; rules in `.claude/rules/ui.md` and `docs/04-ui-design.md` |
| S3 kind colours, calendar width, table cells, Home toolbar spacing (CR-0046) | Completed | Nexus/WebDAV tints and the S3 tab icon; `CALENDAR_WIDTH`; `table::cell_layout()` with a 34 px / 14.5 px bold header on `DataTable` and the database grid; 2 px between Home's labelled buttons |

## Owner's requests, 2026-11-05 (Git hosts and UI polish)

| Item | State | Notes |
|---|---|---|
| Git hosts: a tab per host with its repositories, phase 1 (FEAT-0100) | Completed | Hosts section (the credentials), host tab with the repository column and an inner strip of repository tabs over the existing pane, clone on first open under host/owner/name, registration in the list, one tab per host and per repository; anonymous credentials list public repositories. Phases 2 and 3 followed in FEAT-0101 and FEAT-0102 |
| Git: the language's logo in its colour on rows and tabs (CR-0047) | Completed | `repo_conn_icon` through `language_conn_icon`; picture wins, chosen glyph stays plain |
| Browser tab icons, custom library colour, Terminal and SSH focus, Home Recent glyphs (CR-0048) | Completed | star and key; amber `library_icon`; `pending_focus` / `focus_term`; `activity_colour` on Recent |
| Dashboard polish: coloured Home tool list, Material collection cards, centred card icons (CR-0049) | Completed | `tool_card` colour behind Coloured Activity Icons; `item_button_art` centres the mark; `folder-api` on the API entries |
| Nothing grows on hover (CR-0050) | Completed | `Theme::apply` zeroes egui's hover, press and open expansion |
| Git hosts: the Files view - read, edit, add files, phase 2 (FEAT-0101) | Completed | Files row under Workspace; lazy folder tree; preview in the editor engine, Edit / Save / Discard, New File, New Folder, Open in Editor; a save re-reads the status so File Status shows it. Phase 3 in FEAT-0102 |
| Git hosts: rename, delete, upload, a branch picker in Files, shallow clones, phase 3 (FEAT-0102) | Completed | Rename and Delete (guarded) on the picked row, Upload through the system picker, a local-branch picker that checks out through the pane's verbs, Settings → Git → Shallow Clones from Hosts |
| Database: the table designer (FEAT-0103) | Completed | Design Table… / New Table… open a designer tab: columns, indexes and foreign keys as a form, the ALTER or CREATE script underneath, refusals for what the engine cannot do, Apply through the guarded run path; verified on the bench MySQL and SQLite 2026-11-06; app v0.127.0 |
| Database: schema- and database-level DDL (FEAT-0104) | Completed | New / Rename / Drop Schema from the tree (Database on MySQL and ClickHouse), a Databases group on PostgreSQL and SQL Server, a dialog with the statement, typed confirmation on a drop, optional CASCADE; seen on the bench PostgreSQL 2026-12-06 (schema and database, each created, renamed and dropped), menu wording and the server's refusal seen on MySQL; SQL Server, ClickHouse, DuckDB and Db2 by unit test only |

## Owner's requests, 2026-11-06 (marks, Git follow-ups and the layout standard)

| Item | State | Notes |
|---|---|---|
| Kafka's mark in teal; real marks for Puppet, Qdrant, MQTT, S3, Redmine, MySQL and MariaDB (CR-0051, CR-0052) | Completed | Seen on rows, tabs and header bands; app v0.123.0 |
| Git: a host click opens beside an open repository tab (BUG-0044); clone into a picked folder and register it as an Editor project (CR-0053); Settings → Git lists wear the sidebar's marks (CR-0054) | Completed | App v0.124.0 |
| AI Assistant provider rows wear their marks in colour (CR-0055); list rows cut with an ellipsis (BUG-0045) | Completed | App v0.125.0 |
| Git dashboard Saved Hosts card and Add Host (CR-0056); Containers saved commands and configs coloured, working and cut to the row (BUG-0046); Browser side tabs and Logs sidebar rows in colour (CR-0057, CR-0058) | Completed | App v0.126.0 |
| One layout standard for tables, inputs and pane spacing (CR-0061) | Completed | The standard is written in `.claude/rules/ui.md`; the designer and the app-wide pass are built, gated and checked on screen 2026-11-18 |
| Home's activity toolbar shrinks to one row and wraps when it cannot (CR-0064) | Completed | Built 2026-11-06; every box checked 2026-11-07 |
| Coloured icons on every dashboard's saved cards; inner tabs follow Material icons (CR-0065) | Completed | Built 2026-11-06; every box checked 2026-11-07 |

| Quick Open and Commands icons in their kind's colour and Material picture (CR-0066) | Completed | Built 2026-11-06; every box checked 2026-11-07 |
| Clear History / Remove / Delete from a right-click in every activity (CR-0067) | Completed | Database, API, Graphics, Home Recent, SSH forwards, Devtools snippets, Editor and Git cards built; built, gated and every menu seen on screen 2026-11-07 |
| Material icons on every list row (CR-0068) | Completed | Database, Git, Editor, Containers, NoSQL, Redis, S3, Scratchpad built; checked on screen, Material on and off, 2026-11-18 and 2026-11-19 |
| Database: a new or filled query tab comes to the front (BUG-0047) | Completed | Fixed 2026-11-06 and seen on screen then and on 2026-11-18; closed by the owner 2026-12-02 with the Test box open (the tool could not be built headless then); the Test box made 2026-12-11 for New Query, through the shell's own test harness |

## Owner's requests, 2026-12-01 (Devtools: five more tools)

| Item | State | Notes |
|---|---|---|
| YAML to JSON and JSON to YAML, all of YAML, key order kept (FEAT-0153) | Completed | Two more modes on the YAML tab; merge keys applied in place, `.inf` and `.nan` refused, YAML 1.1 words quoted. Seen on screen 2026-12-01 |
| Lorem Ipsum generator with a length in paragraphs, sentences, words or characters (FEAT-0154) | Completed | The fifth generator on the Generators tab; exact counts, a seed, the classic opening as an option. Seen on screen 2026-12-01 |
| QR Code: text, link, Wi-Fi, contact, email, SMS, phone and place (FEAT-0155) | Completed | Drawn dark on white, saved as PNG or SVG; every kind's code read back by an independent decoder in a test. Seen on screen 2026-12-01 |
| Delimited Text: CSV, tabs or any delimiter to a table, another delimiter, Markdown or JSON (FEAT-0156) | Completed | Delimiter detected; ragged rows counted. Seen on screen 2026-12-01 |
| Format: prettify and minify JSON, XML and SQL (FEAT-0157) | Completed | Language detected; the two minifiers never change what the text says. The Database activity shares the SQL formatter. Seen on screen 2026-12-01 |

## Owner's requests, 2026-12-01 (keys for tabs and activities; a window that never stalls)

| Item | State | Notes |
|---|---|---|
| Ctrl+Tab / Ctrl+Shift+Tab turn the activity's tabs; Alt+PageDown / Alt+PageUp walk the rail (FEAT-0158) | Completed | Seen on screen 2026-12-02: Devtools' tabs both ways, the rail round both ends and past a hidden activity, and from inside a shell with nothing left in the prompt. App v0.159.0 |
| Browser: Ctrl+T and Ctrl+N open a page, Ctrl+Tab turns the pages, also while a web page has the keyboard (FEAT-0159) | Completed | Seen on screen 2026-12-02 with the address bar focused and after a click inside a page; a page's own script cannot fire them (the keys must be held down). App v0.159.0 |
| The stall watch, and Loading with a percentage in the status bar (FEAT-0160) | Completed | The watch and the Loading line are built and seen on screen 2026-12-02 (a 20,000-file project read from 3% to 45%); every activity timed without a screen; nine of twenty-three opened on screen then; every entry of the rail opened 2026-12-11 with no stall line but the Browser's first page (520 ms, BUG-0095), which is all that is left. The watch and the Loading line are in app v0.159.0. Closed by the owner 2026-12-02 with the App box open (not every activity opened on screen) |
| Opening a shell no longer holds the window (BUG-0083), nor does a Terminal tab restored at startup (BUG-0092); the workspace logo is no longer read on every frame (BUG-0080) | Completed | Seen on screen 2026-12-02: the shell opens with no stall line, the start's log is clean where it had 536 ms, a replaced logo shows within a second. App v0.159.0 |
| The language-server lookup and Base64 no longer work on every frame (BUG-0081, BUG-0082) | Completed | Fixed 2026-12-01, each with its test, in app v0.159.0; closed by the owner 2026-12-02, neither looked at on screen then; BUG-0081 seen on screen 2026-12-11 (the missing server named in the status bar, found once installed); BUG-0082's page is still not seen - its file is picked in a native dialog |
| ETL: opening a Hop project holds the window (BUG-0079) | Completed | Not reproduced 2026-12-02, in the harness or in the running app (538 and 20,000 files, no stall line); the watch now names the call in the owner's own log. **Closed by the owner, 2026-12-23**, as not reproduced; nothing was changed |
| The other holds the audit and the watch found (BUG-0084 to BUG-0096, without BUG-0092) | Completed | All twelve built 2026-12-02, each with its test, the gate green: the vault's key off the UI thread, large Editor files and Graphics pictures read off it, the shell's own files written by one ordered queue, the palette, the Database tree, the S3 and SSH listings, the Git and Settings disk reads, the Scratchpad's walk, the Editor's terminal panel, Loading before a web view. Seen on screen 2026-12-02: the vault, a 3 MiB file restored and saved, a 12-megapixel photograph restored and transformed, the Scratchpad, the Browser's Loading during its 718 ms, the Settings pages, eight clean starts. A second screen check the same evening walked the rest: the master password changed and the Unlocking line caught on screen, a 100 MB file restored and reloaded, a 3,000-file folder deleted, sliders dragged on the photograph and Save As, a Logs source and Listening Ports' Kill Process, 3,000 tables, 3,001 notes, Quick Open in 20,000 files, Run. Eight of the twelve are Completed: BUG-0090 and BUG-0096 with every box ticked, and BUG-0084 to BUG-0088 and BUG-0093 closed by the owner with the "seen before the fix" box left open. The last four - BUG-0089 and BUG-0091 (a slow disk), BUG-0094 (S3 and SSH; the bench's were not running) and BUG-0095 (the Browser's hold itself) - were closed by the owner later that day with those boxes open. App v0.159.1. 2026-12-11: the holds of BUG-0084 to BUG-0088 seen in the stall log of a release build from before the fixes (`6f42f92`) - 231 and 272 ms at Unlock, 217 ms for a 117 MiB file, 553 and 287 ms for a 42.7 MP photograph, 284 ms at Logs' Reopen, about 175 ms a frame with 50,000 tables; BUG-0093's did not show with a 12,000-file project and stays open |
| The diagram editor's per-frame work; native file dialogs hold the window while open; Graphics encodes a saved picture in the frame; opening a Logs source holds 223 ms (BUG-0097 to BUG-0100) | Completed | Filed 2026-12-02 from the v0.15.0 review and its two screen checks; v0.16.0. Fixed and seen on screen 2026-12-05: the file dialogs, the Graphics saves and the diagram editor. The Logs hold did not come back in timing or on screen, so nothing was moved; BUG-0097 and BUG-0100 were closed by the owner with boxes open (see `TASKS.md`) - BUG-0100's Docs box among them: `docs/GOTCHAS.md` has its entry, `CHANGELOG.md` has no line for it, nothing having been fixed. The gate green 2026-12-05; app v0.165.1 |

## Owner's requests, 2026-12-02 (a web server's logs)

| Item | State | Notes |
|---|---|---|
| Logs: an HTTP Server source - a web server's folders in a browse column, the log file it serves beside it, tail by byte range, Follow, Load Older; the JSON trailer for every source (FEAT-0161) | Completed | Closed by the owner 2026-12-05 with its App box open (the owner's own server, dragging the column's edge and a narrow window never checked); the line limits and one file per tab confirmed the same day. Built 2026-12-03 and seen on screen against two local servers (one with byte ranges, one without). Open: the owner's own server, the column's edge dragged, and the owner's word on the line limits |
| Logs: a source added from the dashboard opens in a tab (BUG-0101) | Completed | Found and fixed 2026-12-03 while checking FEAT-0161; seen on screen with three sources; the gate green |
| Text outside the bundled fonts draws as empty boxes: an installed CJK font as every family's last fallback (BUG-0105) | Completed | Found 2026-12-04 by the Email screen check (a Japanese subject drew as boxes) and fixed the same day (`hs_ui::fonts`); "日本語" seen drawn 2026-12-05 in the list and the message header on all five mail servers, then a Japanese file name in the Editor's project tree and Japanese and Chinese values in a Database grid (the Korean ones drew as boxes: BUG-0107). The gate green 2026-12-05; app v0.165.0. Start-up measured 2026-12-10: 347 ms to the window with the fallback and 350 ms without on the debug build, 329 and 333 ms on a release build, no stall line in a warm start |
| Korean text draws as empty boxes: a second installed font for Hangul after the CJK one (BUG-0107) | Completed | Found 2026-12-05 while closing BUG-0105's check (Microsoft YaHei has no Hangul) and fixed the same day (`hs_ui::fonts`: Malgun Gothic on Windows, Apple SD Gothic Neo on macOS, Noto Sans CJK KR or NanumGothic on Linux), with its test. Seen on screen 2026-12-05: Korean values in a SQLite grid and a Korean subject in the bench Mailpit's list. The gate ran 2026-12-05 and it shipped in v0.166.0 |

## Depth phase J, 2026-12-03 (what the Forge section's screen check found)

| Item | State | Notes |
|---|---|---|
| Git: a repository tab restored at start-up has its saved credential (BUG-0102) | Completed | Fixed 2026-12-03, with its test; before, Fetch, Pull and Push ran without the token until the repository's sidebar row was clicked. The gate green; seen on screen 2026-12-03 (a restored tab pushing with its token) |
| Git: a saved credential is the one git is given, before the machine's own credential helper (BUG-0103) | Completed | Fixed 2026-12-03, with its test, for Fetch, Pull, Push, Clone and Check Out; the push with a saved token seen on screen with no sign-in window. The gate green; seen on screen 2026-12-03 (a restored tab pushing with its token) |

## Depth phase I, 2026-12-04 (address translation, and what its screen check found)

| Item | State | Notes |
|---|---|---|
| NoSQL: address translation for a Cassandra connection - a node advertised at an address this machine cannot reach (FEAT-0175) | Completed | The owner's request of 2026-12-04; v0.20.0. The profile's translation list, the Address Translation table in the form, the connect error naming the unreachable address with Add a Translation. Live against the bench's Cassandra 5.0.9; seen on screen 2026-12-04 (`docs/screenshots/nosql-cassandra-translation.png`); not seen: Save refused with a bad row (a headless test covers it) and a `{{variable}}` row. The gate green; app v0.164.0 |
| NoSQL: Test Connection tries the form, not the saved profile (BUG-0104) | Completed | Found 2026-12-04 by FEAT-0175's on-screen check and fixed the same day, with its test, for MongoDB, CouchDB, Qdrant and Cassandra; each seen on screen with an unsaved edit. The gate green; app v0.164.0 |

## Depth phase S, 2026-12-05 (what the Email screen check found)

| Item | State | Notes |
|---|---|---|
| Email: at the smallest window the message column keeps its five sub-tabs' labels and its action row (BUG-0124) | Completed | Found 2026-12-10 by FEAT-0148's narrow-window pass and fixed the same day: the list's range leaves the message column its sub-tabs, `form::button` wraps in every wrapping row, the HTML sub-tab scrolls above the action row, a restored tab keeps a real frame's list width. Seen on screen against the bench's MailCatcher. The Inbucket picture retaken and Mailpit's added on 2026-12-14, once the bench's two servers stored mail again, with Mailpit's own message column seen reading |
| Email: a tab that connected before its environment was protected is guarded too (BUG-0106) | Completed | Seen on screen 2026-12-05 while closing FEAT-0150's check: a tab open across a switch to a protected environment, and one restored at start, still offered Delete. Fixed the same day, with its test (`Guard::follow`); seen again on the bench Mailpit: restored under Production the four verbs are disabled, No Environment enables them, Production disables them again. The gate green; app v0.165.2 |

## The protected guard everywhere, 2026-12-05 (v0.21.0, the audit BUG-0106 called for)

| Item | State | Notes |
|---|---|---|
| A tab follows its environment where it is used, not at connect, in Database, Redis, NoSQL, Queue, Automation, Tracker and Identity (BUG-0108); Containers' guard takes the active environment for an unbound host (BUG-0109); S3 and SFTP refuse their writes on a protected environment until Allow Writes (CR-0105) | Completed | Built 2026-12-05, each with its tests (the crates' own tests, clippy and fmt ran). The whole gate ran 2026-12-05 (2,375 tests) and it shipped in v0.166.0, 2026-12-06, with BUG-0110 (a toolbar status chip folded into a letter-wide column) and BUG-0111 (Redis's refusal showed `{$env}`), both found on screen and Completed. Seen on screen: Database (a switch, a restart, Protected ticked in Settings), Redis (a switch, a restart), S3 and SFTP (refused, allowed after Allow Writes, locked again after a switch) - CR-0105 Completed, with README screenshots `s3-allow-writes.png` and `ssh-allow-writes.png`. A Database switch inside a transaction was seen 2026-12-10. Seen 2026-12-13: the bug itself on a build of the commit before the fix (a restored Database tab writable inside the red frame), Queue on a local Redis (a switch, the unlock, a switch back, a restart, Protected ticked in Settings), and a container's Remove refused on an unbound WSL Docker host under PROD and allowed under Dev - BUG-0108 and BUG-0109 Completed. Not seen: NoSQL, Automation, Tracker and Identity on screen; no live-server test was run |
| A toolbar's caption stays whole and on its row's middle line when the toolbar wraps (BUG-0125) | Completed | Found 2026-12-10 while checking BUG-0108's switch in the middle of a transaction ("Show" ended one row of Database's toolbar and "Rows" began the next) and fixed the same day with a shared `toolbar::label` at nine sites; seen on screen in Database; the gate green the same day |
| A button or menu button that may be disabled moves to the next row of a wrapping row, and the captions outside the main toolbars stay whole (BUG-0126) | Completed | 2026-12-11: thirty controls in twenty files added to their row with `ui.add_enabled` instead of a `Ui` of their own, twenty-one captions through `toolbar::label`; a test reads every source for the next one. Gate green; API Client's disabled New Folder seen moving to its own row in a 232 px sidebar, and the Settings, Devtools and Editor rows seen unchanged at 1736x900. The rows that need a server were not seen (the bench was down) |
| Graphics: a picture over the largest texture (8192 px a side) is shown scaled instead of ending the app, and so is every picture preview (BUG-0127) | Completed | 2026-12-11: `hs_ui::texfit` - Graphics scales only the texture's pixels and lays the canvas out at the picture's own size; a texture loader before egui's does the same for every `egui::Image` (S3, API Client, Database cells, Base64, Analytics, a workspace's logo). Gate green; a 9000 x 6000 photograph opened restored at start, flipped, saved at 9000 x 6000 and restored again, and shown in API Client's response preview. A release build was not made |
| API Client: a response of many megabytes no longer holds the window when it arrives (BUG-0128) | Completed | 2026-12-11: the body is read and the history file written in the task that fetched it; the longest frame for 16 MB went from 408 ms to 7 ms in the test, and three large responses arrived in the app with no stall line |
| API Client: the Raw view and the plain Preview of a large response no longer hold the window (BUG-0129) | Completed | 2026-12-11: Raw is drawn through the editor's view, which now draws a very long line by its columns in sight; the Preview shows the first 20,000 characters. 13 s, 8 s and 47 s before; a few milliseconds a frame in the test and no stall line in the app |
| Editor: Find no longer holds the window when its matches are spread through a large text (BUG-0130) | Completed | 2026-12-11: each match is placed in one walk of the text, and Replace All cuts it the same way. 15 s for 9,797 matches in 16 MB before; no stall line in the app now |
| Editor: Select All Occurrences places its cursors in one walk of the text (BUG-0131) | Completed | 2026-12-12: each occurrence's place is counted on from the one before. 1.6 s for 10,000 occurrences in 8 MB in a test, 6 ms now; in the app Alt+F3 on a word with 9,797 occurrences in a 16 MB Raw view writes no stall line. No cap was added |
| Editor: very many cursors make typing and drawing slow (BUG-0132) | Completed | 2026-12-12: typing and deleting move each cursor once (3.3 s for three characters at 40,000 cursors in a test, under 1 s now and growing with their number, not its square), and the view draws only the cursors in sight. In the app 50,000 cursors type, delete and scroll with no stall warning, and 587,820 selected in a 16 MB Raw view no longer slow every frame. No cap, the owner's decision of 2026-12-12: at 500,000 cursors a key still holds the window 0.3 to 0.6 s (debug build) |
| Editor: deleting a word at carets close together takes text no caret asked for (BUG-0133) | Completed | 2026-12-12: with several cursors a deletion takes the union of what each cursor asked for on the text as it was. Ctrl+Delete with carets at 1 and 3 in `abc def` left `aef` and leaves `adef`; Ctrl+Backspace no longer lets a caret inside another's deletion delete a further word; Backspace at a caret on the end of a one-character selection no longer takes the character before it. Seen in the app with two carets in one word, with Undo; 300,000 random cases agree with a model |
| CI: nothing prunes the runner's build folder, and it fills C: (BUG-0134) | Completed | 2026-12-13: `scripts/prune-target.ps1` runs in `ci.yml` and `release.yml` before the first build and removes the build sets of the version before (and every set when the toolchain moves). Twelve Pester tests; on this machine's own build folder it freed 91.7 GB and left the dependencies' sets. On the runner, run 804 (the first branch job after v0.173.12) removed 96 of 96 folders and freed 140.5 GB; the dependencies' old sets (about 46 GB) and 4.5 GB of sets in cargo's old layout wait for the next toolchain |
| Queue: the unlock under a protected environment asks first (CR-0110) | Completed | 2026-12-13: one click on the toolbar's Read-only button used to allow Publish, Purge and Delete; it now opens a question naming the environment, and only its Allow Writes unlocks the tab. Tested (failed first), the whole gate (2,491 tests), and seen on a local Redis Streams broker: the question with the broker down and up, Cancel, Allow Writes, a publish. Redis, NoSQL, Automation, Tracker, S3 and SSH still unlock in one click |
| Redis, NoSQL, Automation, Tracker, S3, SSH: the unlock under a protected environment asks first (CR-0111) | Completed | 2026-12-13: the toolbar's unlock in each, and the palette's S3: Allow Writes and SSH: Allow Writes, open a question naming the environment; only its Allow Writes unlocks the tab. One shared question type in hs-core. Tested (failed first in all six), the whole gate (2,498 tests), and seen in all six: the question, Cancel, Allow Writes; a Redis write refused before and made after. With CR-0110, every activity's unlock now asks |

## Owner's requests, 2026-12-24 (v0.23.0, the Editor's IntelliJ-style workbench)

| Item | State | Notes |
|---|---|---|
| Editor: a stripe of tool windows beside the side column (FEAT-0180) | Completed | Built, gate run and checked on screen 2026-12-24, the Commit view and the Problems and Debug buttons too; README pictures taken |
| Shortcuts: a binding can belong to one activity; IntelliJ's keys in Editor tabs (FEAT-0181) | Completed | Built, gate run and checked on screen 2026-12-24: the keys in an Editor tab, Ctrl+B elsewhere, the rows in Settings → Shortcuts and a rebind |
| Search Everywhere on Shift, Shift (FEAT-0182) | Completed | Built, gate run and checked on screen 2026-12-24 from an Editor tab and Home, with the Settings switch off and on |
| Editor: Go to Implementation, Type Declaration, Back / Forward, Recent Files, Structure (FEAT-0183) | Completed | Built, gate run and checked on screen 2026-12-24 with rust-analyzer on a trait and its two implementations |
| Editor: Maven and Gradle modules - the tree's marks and the build window (FEAT-0184) | Completed | Built, gate run and checked on screen 2026-12-24 with a Maven build (Reload too) and a Gradle one |
| Palette: the list keeps the height of its narrowest query (BUG-0173) | Completed | Test first, fixed, gate run and seen in Search Everywhere 2026-12-24 |
| Editor tabs: Go to Implementation is Ctrl+Alt+I (CR-0116) | Completed | Gate run and the key seen in the app with rust-analyzer 2026-12-24 |
| Editor: Ctrl+Alt+click goes to the implementation (FEAT-0185) | Completed | Test first, gate run and seen in the app with rust-analyzer 2026-12-24 |
| Editor: the run toolbar, a second row under the editor's own (FEAT-0186) | Completed | Tests, gate run and seen in the app 2026-12-24; what was not looked at is in the item's Notes |
| Editor: run and build configurations made from the build files (FEAT-0187) | Completed | Tests, gate run and seen in the app 2026-12-24; what was not looked at is in the item's Notes |
| Editor: saved run configurations and Edit Configurations (FEAT-0188) | Completed | Tests, gate run and seen in the app 2026-12-24; what was not looked at is in the item's Notes |
| Terminal: Stop and Ctrl+C reach the program when the app was started ignoring Ctrl+C (BUG-0174) | Completed | Test first, fixed, gate run and seen in the app 2026-12-24 |
| Language servers: a `.py` launcher is started through Python (BUG-0175) | Completed | Test first, fixed, gate run and seen in the app's log 2026-12-24 |
| Language servers: the Java server is started on its jar (BUG-0176) | Completed | Test first, fixed, gate run; the server seen ready in the app 2026-12-24, the click in a Java file not pressed (the item's Notes) |
| Editor: profiles and run options in Edit Configurations (FEAT-0189) | Completed | Tests, gate run and seen in the app 2026-12-24; what was not looked at is in the item's Notes |
| Editor: Expand All and Collapse All in the Project pane (FEAT-0190) | Completed | Tests, gate run and seen in the app 2026-12-24; what was not looked at is in the item's Notes |
| Editor: Ctrl+click as in IntelliJ, the word underlined (CR-0117) | Completed | Tests and gate run 2026-12-25; seen in the app in a Java and a Rust project |
| Editor: an implementations arrow in the gutter (FEAT-0191) | Completed | Tests and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Editor: Show Usages beside the cursor, Ctrl+Alt+F7 (FEAT-0192) | Completed | Tests and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Editor: Edit Configurations lists the generated configurations (CR-0118) | Completed | Tests and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Editor: Run and Build sub menus in the Configuration dropdown (CR-0119) | Completed | Tests and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Editor: several Maven or Gradle goals as one command (FEAT-0194) | Completed | Tests and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Editor: generated Debug configurations and Java debugging (FEAT-0193) | Completed | Tests and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Shell: the app opens on Home with the tabs restored (CR-0120) | Completed | Test and gate run 2026-12-25; seen in the app |
| Shell: an inner tab can be maximized to the window (FEAT-0198) | Completed | Editor, Database, Browser and Git hosts; `TabStrip::maximize`, `Tool::inner_tabs`, `view.maximize_tab` |
| Editor: a go-to asked while the language server starts says so (BUG-0182) | Completed | `lsp::is_starting`, `LspAction::Starting` |
| Shell: Snip Work Pane leaves the pane's own columns out (CR-0125) | Completed | `hs_ui::tabs::alone` |
| Browser: Maximize Tab's key works while a page has the keyboard (BUG-0183) | Completed | `PAGE_ACTIONS` |
| Editor: a Java server that cannot read the JDK says so (BUG-0178) | Completed | Test and gate run 2026-12-25; the warning seen in the log, not on screen |
| Editor: the file's own words when the server has nothing (FEAT-0195) | Completed | Test and gate run 2026-12-25; seen in the app, what was not looked at is in the item's App box |
| Shell: a workspace opens on Home (CR-0121) | Completed | Test and gate run 2026-12-25; seen in the app |
| Editor: a gap between the Configuration rows (CR-0122) | Completed | Gate run 2026-12-25; seen in the app |
| Editor: generated configurations grouped by kind, lists dragged into order (FEAT-0196) | Completed | Tests and gate run 2026-12-25; seen in the app |
| Editor: the Java server runs on a JDK it can start on (BUG-0179) | Completed | Tests and gate run 2026-12-25; seen in the app on JDK 21 with JDT LS 1.64.0 |
| Editor: the Debug button lists the generated Debug configurations and edits its own (FEAT-0197) | Completed | Tests and gate run 2026-12-25; seen in the app |
| Editor: a debug frame with no source file opens no tab (BUG-0180) | Completed | Test and gate run 2026-12-25; seen in the app |
| Editor: no Java Debug for a Kotlin entry point (BUG-0181) | Completed | Test and gate run 2026-12-25; seen in the app |
| Editor: Call Stack names a class without a file by its class (CR-0123) | Completed | Test and gate run 2026-12-25; seen in the app |
| Build: Clippy 1.101 and a test module that is not last (BUG-0177) | Completed | Fixed and gate run under Rust 1.101, 2026-12-25 |

## Phase 2 and 3, what is left (filed 2026-12-26, task batches v0.25.0 to v0.30.0)

The owner, 2026-12-26: "can you continue on these from the checklist", then
the seven answers recorded in the rows above. Six batches in the order they
run, one branch each; the items are in `TASKS.md`. Not filed: installed mode
(not wanted), the plugin API and VS Code extensions (deferred), detachable
tabs, and the Linux and macOS delivery rows (on hold).

### v0.25.0 — API depth (`batch/v0.25.0`)

| Item | State | Notes |
|---|---|---|
| API: an assertions table per request (FEAT-0199) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; shipped in v0.187.0 |
| API: the collection runner with its report (FEAT-0200) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; Ctrl+F6, since the spec's Ctrl+Shift+R was taken; shipped in v0.187.0 |
| API: a proxy, for the app and per request (FEAT-0201) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; http and https proxies, SOCKS not built; shipped in v0.187.0 |
| API: the cookie jar (FEAT-0202) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; cookies with an expiry are stored, in the vault only; shipped in v0.187.0 |
| API: client certificates per host (FEAT-0203) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; shipped in v0.187.0 |
| API: WebSocket requests (FEAT-0204) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; shipped in v0.187.0 |
| API: Server-Sent Events requests (FEAT-0205) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; shipped in v0.187.0 |
| API: GraphQL body, introspection and schema explorer (FEAT-0206) | Completed | 2026-12-26 on `batch/v0.25.0`: gate and app check done; shipped in v0.187.0. The query has no colours yet |
| API: History keeps a sent URL with its vault secrets in the clear (BUG-0184) | Completed | 2026-12-26 on `batch/v0.25.0`: reproduced, fixed (the escaped form too), gate and app check done; shipped in v0.187.0 |
| API: a send that fails shows an error icon and no reason (BUG-0185) | Completed | 2026-12-26 on `batch/v0.25.0`: reproduced, fixed, gate and app check done; shipped in v0.187.0 |
| API: a refused client certificate always says so (BUG-0186) | Completed | 2026-12-26 on `batch/v0.25.0`: found and fixed; shipped in v0.187.0 |

### v0.26.0 — NoSQL depth (`batch/v0.26.0`)

| Item | State | Notes |
|---|---|---|
| NoSQL: create and drop an index (FEAT-0207) | Completed | MongoDB, CouchDB and Cassandra; Qdrant's stay read-only |
| NoSQL: a MongoDB error is the server's sentence (BUG-0187) | Completed | Found by FEAT-0207 |
| NoSQL: Qdrant's Next Page is always empty (BUG-0188) | Completed | Fixed against a mocked scroll; seen in the app on Qdrant 1.18.3, 2026-12-28 |
| Explain's Ctrl+Shift+X never fires (BUG-0189) | Completed | Database and NoSQL: Ctrl+Shift+Q; pressed by the owner, 2026-12-29 |
| NoSQL: Explain, with the plan as a tree (FEAT-0208) | Completed | MongoDB and CouchDB; Cassandra and Qdrant have no such answer |
| NoSQL: schema inference from a sample (FEAT-0209) | Completed | Every store; at random on MongoDB |
| A dropdown in a dialog opens behind it (BUG-0190) | Completed | Found by FEAT-0210; fixed once for every dropdown |
| NoSQL: saving a document sorts its fields (BUG-0191) | Completed | Found by FEAT-0212 |
| NoSQL: export a collection (FEAT-0210) | Completed | Every store; four formats |
| NoSQL: import into a collection (FEAT-0211) | Completed | MongoDB and CouchDB |
| NoSQL: copy a collection to another connection (FEAT-0212) | Completed | MongoDB and CouchDB, either way; whole collections |
| NoSQL: CouchDB design documents and views (FEAT-0213) | Completed | Queried, made, edited and deleted; `group_level` and list functions not yet |
| NoSQL: CouchDB replication (FEAT-0214) | Completed | Between saved connections, once or continuously; filters not yet |
| NoSQL: DynamoDB (FEAT-0215) | Completed | Checked against DynamoDB Local, never AWS |
| Bench: the servers and data of the new kinds (CR-0126) | Completed | DynamoDB Local, CouchDB views and a database to replicate into, a MongoDB collection of every type |

### v0.27.0 — Editor depth (`batch/v0.27.0`)

| Item | State | Notes |
|---|---|---|
| Editor: folding (FEAT-0217) | Completed | Ctrl+click beside a fold tried by the owner, 2026-12-29 |
| Editor: the minimap (FEAT-0218) | Completed | Checked 2026-12-27; dragging in it tried by the owner, 2026-12-29 |
| Editor: snippets with tab stops (FEAT-0219) | Completed | 2026-12-27 |
| Editor: an external formatter, and Format on Save (FEAT-0220) | Completed | 2026-12-27 |
| Editor: the three-way merge editor (FEAT-0221) | Completed | 2026-12-27: resolved from the Git activity and the Editor in a real merge, `git status` clean |

### v0.28.0 — Shell (`batch/v0.28.0`)

| Item | State | Notes |
|---|---|---|
| Editor: projects in subfolders, with Java's run configurations (FEAT-0230) | Completed | The owner, 2026-12-28 |
| Editor: Run and Build in PowerShell (BUG-0195) | Completed | Wrappers, `-Dexec.mainClass`, several profiles, a program path with spaces |
| Shell: files dropped on the window (FEAT-0222) | Completed | Tried by the owner by hand, 2026-12-29 |
| Shell: dragging between tools (FEAT-0223) | Completed | Tried by the owner by hand, 2026-12-29 |
| Shell: Search Everywhere finds saved items of every tool (FEAT-0224) | Completed | Queries, requests, notes, snippets and log sources, seen in the app with their tools closed |

### v0.29.0 — API reach (`batch/v0.29.0`)

| Item | State | Notes |
|---|---|---|
| API: export a collection as OpenAPI 3 (FEAT-0225) | Completed | With saved examples; exported both ways and read back in the app |
| API: the mock server (FEAT-0226) | Completed | Released in v0.191.0 |
| API: gRPC (FEAT-0227) | Completed | Reflection and proto files, unary and server-streaming calls; released in v0.191.0 |

### v0.30.0 — Reach (`batch/v0.30.0`)

| Item | State | Notes |
|---|---|---|
| Shell: the audit log of writes and destructive commands (FEAT-0228) | Completed | Built 2026-12-28; the gate green and seen in the app |
| Shell: the log redactor is told the vault's secrets (BUG-0197) | Completed | Built 2026-12-28; the gate green and seen in the app |
| Git: a host's version has a time limit of its own (BUG-0198) | Completed | Built 2026-12-28; the gate green and seen in the app |
| Shell: presentation mode (FEAT-0229) | Completed | Built 2026-12-28; the gate green and seen in the app |

### v0.31.0 — Shell: done and healthy (`batch/v0.31.0`)

| Item | State | Notes |
|---|---|---|
| Shell: notify when long work is done (FEAT-0231) | Completed | |
| Home: environment health (FEAT-0232) | Completed | |

### v0.31.1 — Security review (`batch/v0.31.1`)

| Item | State | Notes |
|---|---|---|
| Database: a write can pass as a read on a read-only connection (BUG-0199) | Completed | checked on the bench's PostgreSQL, MySQL and SQL Server, 2027-01-01 |
| Git: a saved token is given to any host (BUG-0200) | Completed | |
| Git: Discard and Delete treat a file name as a pattern (BUG-0201) | Completed | checked in the app, 2027-01-01 |
| Git: opening a folder can run a command from its .git/config (BUG-0202) | Completed | checked in the app, 2027-01-01 |
| SFTP and S3: a name from the server can write outside its folder (BUG-0203) | Completed | checked in the app, 2027-01-02 |
| S3 and SSH: Read-Only on a connection does nothing (BUG-0204) | Completed | checked in the app, 2027-01-02 |
| API: a typed password or token is saved in plain text (BUG-0205) | Completed | |
| Database and Containers: a confirmed write does not ask the guard again (BUG-0206) | Completed | checked in the app, 2027-01-02 |
| Terminal and SSH: a host can write the clipboard, and a paste can run a command (BUG-0208) | Completed | checked in the app, 2027-01-02 |
| SFTP: a file that claims a huge size ends the app (BUG-0209) | Completed | checked in the app, 2027-01-02; a file opened for editing was BUG-0234 |
| Service clients: an API key follows a redirect to another host (BUG-0210) | Completed | |
| Analytics: Superset SQL Lab checks only the first word (BUG-0211) | Completed | |
| Small gaps found by the review (BUG-0212) | Completed | |
| Shell: the notifications panel hides all but one entry (BUG-0222) | Completed | |
| Git: a repository's own filter commands run without a question (BUG-0221) | Completed | Moved to task batch v0.41.0 |

### v0.31.2 — Speed review (`batch/v0.31.2`)

| Item | State | Notes |
|---|---|---|
| Logs: a full window freezes the app and stops alerting (BUG-0213) | Completed | |
| Editor: a busy language server holds the window (BUG-0214) | Completed | |
| Redis: Pub/Sub and a scan go on after their tab closes (BUG-0215) | Completed | |
| Redis: the key tree draws every row on every frame (BUG-0216) | Completed | |
| Browser: the window may redraw without pause in the background (BUG-0217) | Completed | |
| NoSQL: results are copied and formatted on every frame (BUG-0218) | Completed | |
| Git and shared tree: every line and file is drawn (BUG-0219) | Completed | |

### v0.32.0 — Shell: compare environments (`batch/v0.32.0`)

| Item | State | Notes |
|---|---|---|
| Shell: compare two environments (FEAT-0233) | Completed | Checked on stand-in servers; Docker, Kafka, NATS, Redis Streams and MQTT not tried |

### v0.33.0 — Scratchpad: runbooks (`batch/v0.33.0`)

| Item | State | Notes |
|---|---|---|
| Scratchpad: runbooks (FEAT-0234) | Completed | Checked on stand-in servers; Docker, a real SSH host and database servers not tried |

### v0.34.0 — Shell: incident timeline (`batch/v0.34.0`)

| Item | State | Notes |
|---|---|---|
| Shell: incident timeline (FEAT-0235) | Completed | Checked on stand-in servers; a Docker or Podman engine's events not tried |
| Logs: a jump picks another record while a filter is on (BUG-0223) | Completed | |
| Shell: drag to scroll, and the wheel over sliders and numbers (FEAT-0263) | Completed | |

### v0.35.0 — Quick wins (`batch/v0.35.0`)

| Item | State | Notes |
|---|---|---|
| NoSQL: compare two documents (FEAT-0236) | Completed | checked on the bench's CouchDB, 2027-01-01 |
| Redis: watch a key (FEAT-0237) | Completed | |
| API: compare a response (FEAT-0238) | Completed | |
| API: copy a request as code (FEAT-0239) | Completed | |
| Database: chart a result (FEAT-0240) | Completed | |
| Email: compare two messages, and a preview by width (FEAT-0241) | Completed | checked on the bench's Mailpit, 2027-01-01 |
| Scratchpad: link a note to a connection, issue or query (FEAT-0242) | Completed | |
| API: a gRPC test took a saved time for a leaked answer (BUG-0225) | Completed | Test only; the app did not change |
| Build: zbus and zvariant advisories (BUG-0226) | Completed | Linux only; no Windows build contains them |

### v0.36.0 — Data tools (`batch/v0.36.0`)

| Item | State | Notes |
|---|---|---|
| Database: pin a result and compare the next run (FEAT-0243) | Completed | |
| S3: storage map (FEAT-0244) | Completed | |
| Queue: send dead letters back (FEAT-0245) | Completed | Tried on RabbitMQ 3 and 4; other brokers do not say where a message died |
| Identity: why does this user have this role (FEAT-0246) | Completed | |
| ETL: which pipelines read or write a table (FEAT-0247) | Completed | |
| Database: the data compare mistakes rows and NULLs (BUG-0227) | Completed | |
| v0.36.1 · Queue: peeking a quorum queue can lose its messages (BUG-0228) | Completed | RabbitMQ 4.0 to 4.2 not run |
| v0.36.1 · Queue: Send Back refuses a quorum queue on RabbitMQ 4 (BUG-0229) | Completed | |

### v0.37.0 — Operations tools (`batch/v0.37.0`)

| Item | State | Notes |
|---|---|---|
| Terminal: commands, their output and their time (FEAT-0248) | Completed | |
| SSH: one command on many hosts (FEAT-0249) | Completed | |
| Logs: patterns (FEAT-0250) | Completed | |
| Containers: why did it restart (FEAT-0251) | Completed | |
| Automation: compare a failed run with the last good one (FEAT-0252) | Completed | |

### v0.38.0 — Developer tools (`batch/v0.38.0`)

| Item | State | Notes |
|---|---|---|
| Editor: Local History (FEAT-0253) | Completed | |
| Editor: run one test (FEAT-0254) | Completed | |
| Git: bisect (FEAT-0255) | Completed | |
| Tracker: start work on an issue (FEAT-0256) | Completed | |
| Browser: send a captured request to the API client (FEAT-0257) | Completed | |
| Devtools: chains (FEAT-0258) | Completed | |
| Graphics: a diagram from Compose or a namespace (FEAT-0259) | Completed | |
| Containers: a value from a container's label is run by the shell in WSL (BUG-0230) | Completed | |

### v0.39.0 — Shell comfort (`batch/v0.39.0`)

| Item | State | Notes |
|---|---|---|
| Shell: row density (FEAT-0260) | Completed | |
| Shell: a first-run guide (FEAT-0261) | Completed | |
| Shell: undo a delete (FEAT-0262) | Completed | |

### v0.40.0 — Filed from v0.39.0

| Item | State | Notes |
|---|---|---|
| Shell: import connections from DBeaver (FEAT-0264) | Completed | a made-up file of six connections imported in the app; no password is read |

### v0.41.0 — The two items left Pending

| Item | State | Notes |
|---|---|---|
| Database: only the query tab in front keeps its unsaved text over a restart (BUG-0224) | Completed | three tabs seen over a restart in the app |
| Git: a repository's own filter commands run without a question (BUG-0221) | Completed | off until trusted; the verbs that write through a filter wait |
| Git: a received repository's hooks and other config commands run on the user's own verbs (BUG-0232) | Completed | the owner chose one question for all of them, 2026-12-31 |

### v0.41.1 — Found by a failed release run and by the app checks

| Item | State | Notes |
|---|---|---|
| Tests: the tracker's Start Work test can click its status dropdown too early (BUG-0233) | Completed | |
| Tests: the Editor's local-history test can count a file still being written (BUG-0237) | Completed | |
| Tests: the Editor's local-history test still reads a version's temporary file (BUG-0238) | Completed | |
| SFTP: a huge file opened for editing takes all the memory (BUG-0234) | Completed | 50 MB, the owner's choice; checked on the bench's SSH host, 2027-01-01 |
| Database: a statement that is only an executable comment does nothing, and says nothing (BUG-0235) | Completed | Seen on the bench's MySQL 8.4.13, read-only and writable, 2027-01-01 |
| Compare dialogs open at full height before anything is chosen (BUG-0236) | Completed | Email on a stand-in for Mailpit, NoSQL on the bench's MongoDB, 2027-01-01 |

### v0.41.2 — Seen beside the app checks of v0.31.1

| Item | State | Notes |
|---|---|---|
| S3: the toolbar's Presigned URL and Delete take no click (BUG-0239) | Completed | closed by the owner as not a defect of the app: another program's window lay over the buttons |
| Containers: a write refused after its question says nothing (BUG-0240) | Completed | a toast in every view; seen on Docker in WSL, 2027-01-02 |

### v0.41.3 — The four items left In-Progress

| Item | State | Notes |
|---|---|---|
| API Client: a deleted request leaves its secrets in the vault (BUG-0231) | Completed | fixed with tests; checked in the app, 2027-01-02: the token left the vault after the Undo time |
| Editor: rename, long lines and debugger output (BUG-0220) | Completed | tests for the debugger's output added and checked in the app with debugpy, 2027-01-02 |
| API, Devtools and variables: a secret shown, kept or left behind (BUG-0207) | Completed | the popup's clipboard checked in the app, 2027-01-02 |
| Editor: tree-sitter highlighting for thirteen languages (FEAT-0216) | In-Progress | Built and checked on Windows; the other languages keep `syntect`. Not compiled on Linux or macOS |
