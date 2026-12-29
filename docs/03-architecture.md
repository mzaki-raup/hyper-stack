# 03 — Architecture

**Status:** draft · **Last updated:** 2026-12-02

## Shutting down (2026-10-25)

The process leaves through `std::process::exit`, not by returning from
`main`. Returning drops `Services`, and with it the single
`tokio::runtime::Runtime`, whose `Drop` **waits for every blocking
task**: a follower parked in a blocking read never returns, so the
window vanished and the process stayed, which is what forced Task
Manager. By the time the event loop ends, the layout and window state
are saved (the frame the close was requested) and `App::on_exit` has
dropped the tools, which is what ends the sessions and flushes the log;
what is left is memory the OS reclaims.

A watchdog backs it up: the first time a close is requested the shell
arms a thread that exits the process a few seconds later whatever is
still running, so a driver, a `Drop` that waits on a child or a WebView2
teardown can delay the close but never prevent it.

Separately, anything that follows a child process must be able to
**end** that child from outside the reading thread: a stop flag is not
enough when the reader is parked in `read`, and on Windows killing a
`cmd /C …` leaves its grandchild holding the pipe, so the kill has to
take the tree.


## 1. Overview

HyperStack is a single Rust binary built on **eframe/egui**. The UI runs on the
main thread in immediate mode; all I/O runs on a **tokio** runtime in background
threads and talks to the UI through channels. Each tool (editor, database, API
client, …) is a separate crate implementing one `Tool` trait and is hosted in a
tab by the shell. Shared concerns — connections, environments, secrets, jobs,
events, settings, theme — live in `hs-core` and `hs-ui` and are handed to every
tool through a `Services` handle.

```mermaid
flowchart TB
    subgraph bin["hyperstack (binary)"]
        Shell["App shell<br/>window · tab space · launcher<br/>command palette · settings · dock"]
    end
    subgraph tools["tools/* (one crate each)"]
        Ed[tool-editor] ; Db[tool-db] ; Nq[tool-nosql] ; Rd[tool-redis] ; Lg[tool-logs] ; Api[tool-api] ; Ssh[tool-ssh]
        S3[tool-s3] ; Git[tool-git] ; Term[tool-terminal] ; Dev[tool-devtools] ; Ctr[tool-containers]
    end
    subgraph shared["shared crates"]
        UI["hs-ui<br/>tab strip · data table · tree · palette · theme widgets"]
        Editor["hs-editor<br/>rope buffer · highlighting · editor widget · diff"]
        GitCore["hs-git<br/>status · diffs · log · branches (git CLI)"]
        Lsp["hs-lsp<br/>LSP client · server registry · text edits"]
        Dap["hs-dap<br/>DAP client · adapters · launch configs"]
        TermCore["hs-term<br/>terminal grid · PTY · SSH shell transport"]
        Core["hs-core<br/>Tool trait · Services · workspace model · connections<br/>environments · secrets · jobs · events · settings · i18n · storage"]
    end
    Shell --> tools
    Shell --> UI
    tools --> UI
    tools --> Editor
    Ssh --> TermCore
    Term --> TermCore
    tools --> Core
    UI --> Core
    Editor --> Core
    TermCore --> Core
```

## 2. Crate layout

```
hyper-stack/
├── Cargo.toml                      # [workspace], shared [workspace.dependencies]
├── crates/
│   ├── hyperstack/                 # bin. eframe App, main window, tab space, launcher,
│   │                               # settings UI, dock, palette wiring, tool registry,
│   │                               # tools/home.rs (Home tab), browser_host.rs (WebView2 views)
│   ├── hs-core/                    # no egui dependency except for small shared types
│   │   ├── tool.rs                 # Tool trait, ToolDescriptor, ToolContext
│   │   ├── services.rs             # Services handle (Arc of everything below)
│   │   ├── workspace/              # Workspace, TabModel, layout tree, persistence
│   │   ├── connections/            # ConnectionProfile, kinds, folders, import
│   │   ├── environments/           # Environment, variables, substitution engine
│   │   ├── secrets/                # SecretStore trait + encrypted vault (default) + OS keyring (opt-in) impls
│   │   ├── jobs/                   # JobHandle, progress, cancel, Jobs registry
│   │   ├── events/                 # EventBus (broadcast) + typed events
│   │   ├── settings/               # Settings, schema, migration
│   │   ├── storage/                # paths, TOML/JSON io, SQLite history db
│   │   ├── i18n/                   # Fluent loader
│   │   ├── update/                 # version info, release check, manifest + signature verify,
│   │   │                           # download job, rename-and-relaunch install, revert
│   │   ├── tts.rs, sniff.rs, html.rs, portable.rs   # read-aloud, content sniffing, Print… pages, settings bundles
│   │   └── runtime.rs              # tokio runtime bootstrap, UI wake-up handle
│   ├── hs-ui/                      # egui widgets with no tool knowledge
│   │   ├── tabs.rs                 # multi-row tab strip (ported compute_tab_layout)
│   │   ├── table.rs                # virtualised data grid (sort, filter, resize, copy)
│   │   ├── tree.rs                 # lazy tree (project, schema, hosts, buckets)
│   │   ├── palette.rs              # command palette / quick-open
│   │   ├── theme.rs                # palette, prebuilt themes, live preview
│   │   ├── toast.rs, dialog.rs, badge.rs, env_banner.rs, icons.rs
│   ├── hs-editor/                  # ropey buffer, highlighting (tree-sitter, syntect), editor widget, diff, the merge editor (over hs-git)
│   ├── hs-git/                     # Git read side over the git CLI: status, diffs, log, branches, line changes
│   ├── hs-lsp/                     # Language Server Protocol client: JSON-RPC over stdio, server registry, position encodings
│   ├── hs-dap/                     # Debug Adapter Protocol client: adapters over stdio/TCP, launch configurations, breakpoints
│   ├── hs-diagram/                 # diagram document, Archify-adapted IR and validation, flow/grid layout, scene, SVG/PNG/PDF export
│   ├── hs-term/                    # alacritty_terminal grid, portable-pty, russh shell
│   └── tools/
│       ├── tool-editor/
│       ├── tool-db/                # SQL: src/driver/{sqlite,postgres,mysql,tls}.rs (mssql, clickhouse, duckdb, odbc later), sql.rs (splitter, classifier), runner.rs (session task), grid.rs, complete.rs, export.rs, history.rs, profile.rs
│       ├── tool-nosql/             # documents: + src/drivers/{mongodb,couchdb,elasticsearch,dynamodb,cassandra}.rs
│       ├── tool-redis/             # key browser, type viewers, console, pub/sub, server info
│       ├── tool-logs/              # log tail viewer: sources, index, filters, parsers
│       ├── tool-api/               # requests, collections (JSON), Postman import/export, script.rs (Boa `pm` shim), send.rs
│       ├── tool-browser/           # browser chrome and page model; the native views live in hyperstack::browser_host
│       ├── tool-graphics/          # picture viewer/editor: ops.rs (pure image operations), ICO assembly
│       ├── tool-ssh/
│       ├── tool-s3/
│       ├── tool-git/
│       ├── tool-terminal/
│       ├── tool-devtools/          # twenty-two utilities: Base64, hashes, JWT, Firebase tokens, Jasypt, PKI messages (crypto.rs primitives), regex, diff, URL, YAML and JSON, Format, QR codes, delimited text, generators, cron, units, network checks, listening ports, snippets, .env
│       ├── tool-containers/
│       ├── tool-queue/             # brokers behind one driver trait: RabbitMQ, Kafka, Redis Streams, NATS, MQTT
│       ├── tool-automation/        # CI and automation servers: Jenkins, TeamCity, GitHub Actions, GitLab CI, Forgejo Actions, AWX, Puppet
│       ├── tool-tracker/           # issue trackers and wikis: Jira, Redmine, GitHub / GitLab / Forgejo issues, Confluence
│       ├── tool-analytics/         # BI servers behind a provider trait, read-only, charts with egui_plot (ADR-034)
│       ├── tool-etl/               # Apache Hop projects read from their folder: tree, search, canvas (ADR-035)
│       └── tool-idm/               # identity servers behind an IdmProvider trait: provider/keycloak/ (Admin REST), guarded.rs, audit.rs, mask.rs (ADR-032)
├── assets/
│   ├── icon/                       # app icon: hyperstack.png (512 master), hyperstack.ico, hyperstack-<size>.png
│   │                               # (regenerate with scripts/make-icons.ps1; see §13)
│   └── fonts/, themes/             # Phosphor icon font, Nerd Font for the terminal, default themes
├── locales/                        # en.ftl, …
├── docs/
├── scripts/                        # release tooling (PowerShell): next-release, update-version,
│                                   # build-and-package, verify-release (see docs/09)
├── keys/                           # minisign.pub: release-signing public key (also embedded in the app)
├── .forgejo/workflows/             # ci.yml, release.yml (active; no-op until Cargo.toml exists)
└── CHANGELOG.md                    # prepended by the release workflow
```

Rules:

- `hs-core` must not depend on any tool crate. Tools depend on `hs-core`,
  `hs-ui`, optionally `hs-editor` and `hs-term`. Tools never depend on each
  other; cross-tool features go through `Services` and events.
- Heavy optional drivers (`mongodb`, `tiberius`, `kube`) are Cargo features on
  their tool crate so a minimal build stays small.
- Platform code (`windows`, `security-framework`, `secret-service`) is confined
  to `hs-core::secrets`, `hs-core::storage::paths` and `hs-term::pty`.

### 2.1 Diagram pipeline and new shell seams

`hs-diagram` is a helper library, not a tool. It owns the editor document, the
Archify-adapted semantic IR and its validation, deterministic layout, the
resolved `Scene`, and the exports. It has no egui dependency: layout takes a
`measure` callback, so it is testable without a window. `tool-graphics` is the
only UI consumer.

```text
Doc → validate → layout(measure) → Scene ──► egui painter
                                           ├──► SVG ──► resvg ──► PNG
                                           └──► SVG ──► svg2pdf ──► PDF
```

The first phase added two shell seams:

- `GraphicsHub` (`Arc<Mutex<...>>`), passed to `GraphicsFactory`, for recents,
  drafts, the last save folder and the image→icon handoff. Implemented with
  `recents.json` under the portable data folder (not the workspace).
- `Tool::wants_dashboard_home` plus the `ensure_home_tabs` migration: a saved
  Graphics image tab marked home is cleared and a dashboard is inserted.
  Implemented and covered by `tabspace_tests`.

Image→Icon and “open this as an icon” use `OpenRequest::Text` with a private
MIME (`application/x-hyperstack-graphics`) so no core enum change is needed
yet. The remaining seams are for the diagram phases:

- `OpenRequest::NewDocument` for “new diagram/generation” requests (or the same
  private Text channel), so the sidebar and palette can create a document.
- `OpenProjects` in `hs-core`, published by the editor like `OpenTabs`, so the
  save dialog can list the Editor's open project roots.
- `TabInfo.uri` so a Recent row can focus an unsaved draft, not only a saved
  file. Saved files already focus through `OpenRequest::File`.

The Graphics home tab is a dashboard; the saved-layout migration is described
in `docs/tools/diagrams.md` §8.4.

## 3. Runtime model

```mermaid
sequenceDiagram
    participant UI as UI thread (egui frame loop)
    participant Tool as Tool (in tab)
    participant Jobs as Jobs registry
    participant Rt as tokio runtime (N worker threads)
    participant Remote as DB / SSH / HTTP / S3

    UI->>Tool: ui(&mut self, ctx)
    Tool->>Jobs: spawn(JobSpec, async move { … })
    Jobs->>Rt: spawn task, hand it a JobHandle (progress, cancel token)
    Rt->>Remote: network I/O
    Remote-->>Rt: bytes / rows / chunks
    Rt-->>Tool: mpsc::Sender<ToolMsg> (bounded)
    Rt-->>UI: ctx.request_repaint()
    UI->>Tool: next frame: drain receiver, update state, draw
```

- **One tokio multi-thread runtime** owned by `hs-core::runtime`, started before
  the window. Blocking drivers (rusqlite, some ODBC) run under
  `spawn_blocking`.
- **Tools never hold a lock across a frame.** Each tool owns its state; results
  arrive as messages drained at the start of `ui()`.
- **Repaint on demand.** Background tasks call `request_repaint()` through an
  `UiWaker` handle; the app does not spin.
- **Jobs** wrap any task longer than ~200 ms: id, title, tool, environment,
  progress (`Indeterminate | Fraction | Bytes{done,total}`), log lines, cancel
  token. The dock's Jobs panel lists them; toasts summarise completion.
- **Back-pressure.** Channels are bounded; streaming result sets and terminal
  output use chunked messages, and the sender awaits capacity.
- **The stall watch (FEAT-0160, 2026-12-01).** "The UI thread never blocks"
  is measured, not hoped: the shell times every call it makes into a tool
  on the UI thread - `create`, `pane` (`Tool::ui`), `sidebar`, `toolbar`,
  `open`, `command`, `event`, `save state` - and two pieces of its own
  work, `shell layout write` and `browser host` (the web views' sync),
  and brackets each frame (`hyperstack::stall`). A call or a frame of 100 ms or more writes a
  `WARN stall:` line that names the tool and the call
  (`the UI thread was held 412 ms by terminal pane`; `a frame took 431 ms;
  its slowest call was terminal pane (412 ms)`); a frame that is slow with
  no slow call in it is the shell's own work and says so. From 30 ms a
  call is written at debug level, for a measuring session. A call site
  writes at most one line of each kind in five seconds (the warning has
  its own count, so a pane that is noted often still gets it), and a quick call costs two
  clock reads and no allocation. The same measurement runs without a
  screen in `stall_tests`: every activity is created and drawn in a test
  harness, from the rail and as a tab, and the time of each call is
  printed; `HS_HOP_PROJECT` adds a Hop project opened from its folder.
  Fix what the log names by moving the work to the runtime and drawing a
  Loading state meanwhile - never by raising the threshold.
- **Three shapes for work that leaves the UI thread (v0.15.0,
  2026-12-02).** The holds the watch and the audit named were fixed with
  the same three pieces, and a new one should reach for them first:
  - **`AppRuntime::offload`** (`hs_core::runtime::Offload<T>`): run a
    closure on the blocking pool and keep its one answer for the UI
    thread to `take` at the start of a frame; the UI is woken when it
    arrives, and dropping the handle drops the answer, so work that was
    overtaken is simply never read. A file read, a key derived, a shell
    started, a picture decoded.
  - **`hs_core::kept::Kept<K, V>`**: an answer from the disk held for a
    short time and asked for again after it. For a question an
    immediate-mode screen puts on every frame - is there a `.git` here,
    what does `workspaces.toml` say - where a second's staleness is
    right and a system call a frame is not. A cache the app itself can
    invalidate is cleared by the write that changes the file.
  - **`hyperstack::saver::Saver`**: the shell's own files (the layout,
    the window's place, the settings) written one at a time, in the order
    asked, off the UI thread; `flush` waits for the queue where the files
    must be on disk first (closing, leaving a workspace, an update).
  - **`hs_core::file_dialog`** (BUG-0098, 2026-12-05): the native file
    dialogs. `rfd::FileDialog` waits for its answer where it is called,
    and called from the frame it held the window for as long as the
    dialog was up (`the UI thread was held 60326 ms by editor command`).
    Nothing outside that module names `rfd` now - a test reads the
    sources to keep it so. A dialog is asked for through
    `rfd::AsyncFileDialog`, made on the UI thread (macOS makes its panel
    there) and waited for on the runtime; the frame that asked returns
    at once and the answer is taken on a later frame, so the stall watch
    has nothing to count while a dialog is open. Code drawn every frame
    (a Browse button) uses `file_dialog::one(key, clicked, || dialog)`,
    which gives the path on the frame it arrives; code run once (a
    command, a menu item) keeps a `FileAsk<C>` with what it was going to
    do and takes both at the start of a frame.
    `hs_core::download::save_bytes` / `save_copy` ask the same way,
    write on the blocking pool, and `download::saved(key)` gives the
    result. **One dialog at a time for the whole app:** a second ask is
    refused while one is up, and the shell drops clicks, the wheel and
    keys for the main window meanwhile (`raw_input_hook`), so the window
    paints but what the dialog was asked for cannot change under its
    answer - the modal behaviour the waiting call gave, without the
    wait. Input is dropped only while the dialog itself is on screen:
    a write that follows the pick (a download's copy) runs with the
    window taking input again, though a second ask is still refused
    until that write is done.
  Two rules come with them. **Two writes of one file never run
  together:** `storage::write_atomic` names its temporary file after the
  target, so whatever moves a write off the UI thread must also keep
  that file's writes in a line. And **a `Drop` that ends a child process
  off the UI thread does it in place once the app is closing**
  (`hs_core::runtime::shutting_down`): the process leaves through
  `exit`, and a thread started then would be cut off with the child
  still running.

## 4. The `Tool` trait

```rust
// hs-core/src/tool.rs (sketch)

pub struct ToolDescriptor {
    pub id: &'static str,          // "editor", "db", "api", "ssh", "sftp", "s3", "git", "terminal", "devtools.json"
    pub title_key: &'static str,   // Fluent key
    pub icon: &'static str,        // Phosphor glyph
    pub category: ToolCategory,    // Code, Data, Network, Infra, Utilities
    pub accepts: &'static [Accept],// what can be dropped/opened in it: LocalFile, RemoteFile, Connection(kind), Text
}

pub trait Tool: Send {
    fn descriptor(&self) -> &ToolDescriptor;

    /// Tab label, may change (file name, "query #3 — staging", host name).
    fn title(&self) -> Cow<'_, str>;
    fn dirty(&self) -> bool { false }          // shows the unsaved dot; blocks close
    fn environment(&self) -> Option<EnvId>;    // drives the env banner colour

    /// Main area. Called every frame the tab is visible.
    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext);
    /// Optional left sidebar content (project tree, schema, collections).
    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {}
    /// Optional toolbar row under the tab strip.
    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {}

    /// What the tab would do with an item let go on it - files from the
    /// system, or something dragged from another tool - as the outline says
    /// it; `None` when it does not take it (docs/04, FEAT-0222, FEAT-0223).
    fn drop_hint(&self, item: &DragItem, services: &Services) -> Option<String> { None }
    fn take_drop(&mut self, item: DragItem, cx: &mut ToolContext) {}
    /// Open the remote file this tool started dragging, in the Editor.
    fn drag_open(&mut self, id: &str, cx: &mut ToolContext) {}
    /// Every frame the tab is not in front: hand over finished results.
    fn background(&mut self, cx: &mut ToolContext) {}

    /// Commands exposed to the palette and shortcuts while this tab is active.
    fn commands(&self) -> Vec<CommandDescriptor>;
    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool;

    /// Persistence for workspace restore. Must not include secrets.
    fn save_state(&self) -> serde_json::Value;
    fn on_close(&mut self) -> CloseDecision { CloseDecision::Close }

    /// Cross-tool: something was dropped or "opened with" this tool.
    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool { false }
    /// What the tab shows (`file://` path, connection id), so the shell
    /// focuses it instead of opening the same thing twice.
    fn current_uri(&self) -> Option<String> { None }
    /// When no tab shows `uri`: how well this tab would take it (lower is
    /// better, `None` declines). The editor holds several projects and
    /// answers for files open in a background row or inside a project.
    fn uri_affinity(&self, uri: &str) -> Option<u8> { None }
    /// Typed events from the bus the tool subscribed to.
    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {}
}

pub trait ToolFactory: Send + Sync {
    fn descriptor(&self) -> &ToolDescriptor;
    fn create(&self, services: Services, restore: Option<serde_json::Value>) -> Box<dyn Tool>;
    /// What reads the tool's saved items for Search Everywhere, off the UI
    /// thread and with no tab open (docs/04 §4, FEAT-0224).
    fn saved_items(&self, services: &Services) -> Option<SavedReader> { None }
}
```

`ToolContext` gives a tool, per frame: `services: &Services`, the current
`EnvId`, a `ui_waker`, the `theme`, and an `actions` queue for requests that
the shell must execute (open a tab with another tool — routed by
`current_uri`/`uri_affinity` to a tab that already has the item, or always a
new tab with `OpenToolNewTab` — focus a tab, show a dialog, start a job, set
status text).

The shell keeps a **tool registry** (`Vec<Box<dyn ToolFactory>>`) populated at
startup. A tab is `TabModel { id, factory_id, tool: Box<dyn Tool>, pinned,
colour, group }`.

## 5. Services (shared state)

| Service | Responsibility | Backing |
|---|---|---|
| `Connections` | CRUD for `ConnectionProfile` of every kind, folders, tags, colour, import | TOML files in workspace |
| `Environments` | Named variable sets, active environment, `{{var}}` substitution with scopes (global → workspace → environment → collection → request) | TOML files |
| `Secrets` | `get/set/delete(SecretRef)`; never returns to UI unless user clicks "reveal" | encrypted vault in `HyperStackData/` (default); OS keyring opt-in |
| `Jobs` | spawn, list, cancel, progress events | in-memory + tokio |
| `Events` | typed broadcast: `ConnectionChanged`, `EnvironmentSwitched`, `FileSaved{uri}`, `JobFinished`, `GitStatusChanged{repo}`, `ThemeChanged` | `tokio::sync::broadcast` + UI drain |
| `Storage` | app data paths, workspace folder, atomic file writes, SQLite history db | `rusqlite` bundled |
| `History` | query history, request history, SSH command history, recent files | SQLite |
| `Settings` | typed settings with defaults, migration, change notifications | TOML |
| `I18n` | Fluent bundles, `t!("key", args)` | `fluent` |
| `Shortcuts` | keymap, conflict detection, per-tool scopes | TOML |
| `Update` | current `VersionInfo`, scheduled/manual check, candidate release, download Job, verification, install/revert state machine, `update/state.toml` | `reqwest`, `minisign-verify`, `sha2`, `semver` |
| `Tunnels` | SSH port-forward manager used by DB and API tools transparently; trait in `hs-core::tunnels`, implemented by `hs_ssh::tunnels::TunnelManager` (local forwards) | `russh` |
| `Runbook` | who runs a step of a note: each tool registers a `hs_core::runbook::Runner` for its own languages at start-up, so Scratchpad depends on no tool (docs/tools/scratchpad.md §7) | in-memory |
| `Timeline` | what happened in a window of time: each tool registers a `hs_core::timeline::Source` for its own places, and Home's Incident Timeline asks them all (docs/04, FEAT-0235) | in-memory |
| `Transfers` | shared transfer queue for SFTP, S3 and local copies (resume, verify, conflict rules) | tokio tasks |

All services are `Arc<…>` with interior `RwLock`/`Mutex` or are actor tasks with
a command channel; `Services` is `Clone` and cheap to pass.

## 6. Cross-tool integration

Integration is deliberately shallow and typed — no tool knows another tool's
internals:

| Flow | Mechanism |
|---|---|
| Open an SFTP or S3 file in the editor and save back | `OpenRequest::File(Uri)` where `Uri` is `file://`, `sftp://host/path`, `s3://profile/bucket/key`; `hs-core::vfs` provides `read/write/stat` per scheme; editor saves through the VFS |
| Query result → request body / fixture file | Result grid "Copy as JSON" and "Send to… → API client (new request body)" emits `OpenRequest::Text{mime:"application/json", body}` |
| Git diff → editor, "open file at line" | `OpenRequest::File(uri).with_line(n)` and `OpenRequest::Diff{left, right}` |
| Project tree / SFTP / Git → "Open terminal here" | `OpenRequest::Terminal{cwd, host: Option<HostId>}` |
| DB and API through SSH tunnel | profiles reference an `ssh_tunnel: Option<HostId>`; `Tunnels` service opens/reuses the forward |
| Environment switch | `Event::EnvironmentSwitched`; each tool re-resolves variables and shows the banner. A protected-environment guard does not wait for an event (`EnvironmentSwitched`, `EnvironmentsChanged`, `ConnectionsChanged`): the tab reads its environment as it is now on every frame it is drawn (`Services::env_change`, docs/06 §3), and at start the shell sets the saved active environment before it restores the tabs (BUG-0108) |
| Containers "exec" / "logs" | exec opens a terminal tab with a `Transport::Docker`/`Kubectl` in `hs-term`; logs open the log viewer with a `LogSource::Docker{container}` |
| SSH / SFTP "Tail this file" | `OpenRequest::Log(LogSource::Ssh{host, path})` opens the log viewer |
| Log line mentions a key like `user:123` | "Look up in Redis" sends `OpenRequest::RedisKey{connection, key}` |
| DB client "Redis" / "MongoDB" | kind `redis` connections open `tool-redis`, document-store kinds (`mongodb`, `couchdb`, `elasticsearch`, `dynamodb`, `cassandra`) open `tool-nosql`; all share `Connections`, tunnels, history and the destructive-action guards |
| Document → JSON everywhere | a document from `tool-nosql` can be sent to the editor, the API client (request body) or the devtools JSON tool; a response body or SQL row can be inserted as a document |

## 7. Persistence

See [05-data-model-and-storage.md](05-data-model-and-storage.md) for schemas.
Summary:

- **Data folder** `HyperStackData/` beside the executable (portable by default, ADR-017):
  settings, themes, shortcuts, history SQLite, known hosts, cache, logs, the
  secret vault and the built-in `default` workspace. Resolved once at startup
  by `hs-core::storage::paths`; every other module asks it, nothing else
  computes paths.
- **Workspace folder**: by default `HyperStackData/workspaces/<name>/`; optionally any
  folder the user chooses, often `.hyperstack/` inside a repo: connection
  profiles, environments (without secrets), API collections, saved queries,
  snippets, tab groups, layout. Plain TOML/JSON so it diffs well in git.
- **Secrets**: `HyperStackData/vault.hsv`, encrypted with a master password; entries keyed
  by `<workspace-id>/<secret-id>`. OS keyring is an opt-in alternative.
- Writes are atomic (write temp, fsync, rename). The layout file is saved
  debounced (1 s after last change) and on exit.

## 8. Error handling and logging

- Library code returns `Result<T, Error>` with `thiserror` enums per crate;
  tools convert to a user-facing `UiError { title, detail, hint, retry }`.
- Nothing panics on remote failure. A disconnected driver puts its tab in a
  "disconnected" state with a Reconnect button.
- `tracing` with a rolling file appender in `HyperStackData/logs/` and an in-app
  Output panel; log level configurable; secrets are redacted by a layer that
  knows every `SecretRef` value currently loaded.

## 9. Cross-platform strategy

| Concern | Windows | Linux | macOS |
|---|---|---|---|
| Window / GPU | eframe wgpu (fallback glow) | same | same |
| Local PTY | ConPTY via `portable-pty` | `portable-pty` (forkpty) | same |
| Secrets | encrypted vault in `HyperStackData/` (default); Credential Manager via `windows` crate (opt-in) | encrypted vault (default); Secret Service via `keyring` (opt-in) | encrypted vault (default); Keychain via `keyring` (opt-in) |
| Paths | `HyperStackData\` beside `HyperStack.exe`; fallback `%LOCALAPPDATA%\HyperStack` only if that folder is not writable | `HyperStackData/` beside the binary when writable (AppImage/tarball use), else `$XDG_DATA_HOME/hyperstack` | `HyperStackData/` beside the binary when writable, else `~/Library/Application Support/HyperStack` (app bundles are read-only) |
| Shell detection | PowerShell 7 / 5, cmd, Git Bash, WSL distros | `$SHELL`, bash, zsh, fish | `$SHELL`, zsh, bash |
| Fonts | system font enumeration (ported) | fontconfig via `fontdb` | CoreText via `fontdb` |

CI builds and runs tests on all three. Windows is the primary dev target and
gets the first release.

## 10. Testing strategy

- **Unit tests** in every crate: variable substitution, SQL destructive-statement
  classifier, tab layout math, URI parsing, importers (fixture files from
  Postman, Insomnia, Bruno, OpenAPI, `.ssh/config`, AWS credentials).
- **Driver integration tests** behind `--features integration` using Docker
  containers (Postgres, MySQL, MinIO, OpenSSH, Redis) via `testcontainers`.
- **Snapshot tests** for egui widgets using `egui_kittest` (renders a widget
  headless and compares to a stored image) for the tab strip, table and env
  banner.
- **End-to-end smoke** on CI: launch the binary, restore a fixture workspace,
  open each tool, exit cleanly; assert no plaintext secret in the data folder.

## 11. Performance budgets

| Metric | Budget |
|---|---|
| Cold start to first frame | < 600 ms |
| Frame time with 10 tabs, one terminal streaming | < 8 ms (idle frames skipped) |
| Result grid | 1 M rows virtualised; first 500 rows visible < 100 ms after server responds |
| Editor | 100 MB file opens in < 2 s, typing latency < 16 ms |
| Tab strip relayout | O(n) per frame, n ≤ 200 tabs |
| Memory | < 150 MB idle with 10 tabs |

## 12. Eden Explorer as a reference (no code reuse)

Eden Explorer (`../eden-explorer`) solved several of the same problems in the
same toolkit. HyperStack **does not copy or depend on any of its code**
(ADR-014). It is used the way one reads a well-built neighbour's source: to
learn the behaviour, the pitfalls and the crate choices, then write a fresh
implementation that fits HyperStack's own architecture (`Tool` trait,
`Services`, portable data folder, cross-platform core).

| Problem | Where Eden solved it (read for behaviour and gotchas) | HyperStack writes |
|---|---|---|
| Multi-row wrapping tab strip, min tab width, tab gap, pin, drag, context menu | `gui/windows/containers/tabs.rs` | `hs-ui::tabs`, generic over a `TabItem` trait, with its own layout math and `egui_kittest` snapshots |
| Terminal grid on `alacritty_terminal`, key → bytes encoding, shell profile detection, PowerShell profile / Oh My Posh / Clink / Nerd Font handling | `core/terminal.rs`, `terminal_shells.rs`, `gui/windows/terminal_panel.rs` | `hs-term` with a `Transport` enum and `portable-pty` |
| SSH shell over `russh`, SFTP, host key verification UX | `core/ssh_shell.rs`, `core/remote/sftp.rs`, `core/remote/credentials.rs` | `tool-ssh` and `hs-core::vfs::sftp`, cross-platform from the start |
| S3 SigV4 without the AWS SDK, S3-compatible endpoints | `core/remote/s3.rs` | `hs-core::objstore` on async `reqwest`, multipart and versions added |
| Git status with `gix`, `.gitignore` semantics | `core/git.rs` | `tool-git` status layer plus the hybrid CLI design |
| SQLite browsing edge cases (WAL, locked files, immutable URI) | `core/sqlite.rs` | `tool-db` SQLite driver (`DbSession`) |
| Syntect highlighting, Markdown + native Mermaid rendering | `core/syntax_highlight.rs`, `core/mermaid.rs`, `core/preview.rs` | `hs-editor` highlighter, `tool-devtools` Markdown preview |
| Command palette ranking and rendering, keymap format, shortcuts page | `gui/windows/command_palette.rs`, `core/fuzzy.rs`, `core/keymap.rs` | `hs-ui::palette` with provider trait, `hs-core::shortcuts` |
| Theme system with custom palettes and live preview | `gui/windows/customizetheme.rs` | `hs-ui::theme` |
| Fluent i18n layout, OS locale detection | `locales/`, i18n loader | `hs-core::i18n` |
| Known UX gaps to avoid (Settings sidebar not keyboard-navigable, icon font codepoint clashes) | `CLAUDE.md` notes | Full keyboard traversal and a bundled icon font from day one |

Rule for contributors: it is fine to open Eden's file to understand *what* it
does and *why*; it is not fine to paste from it. If a snippet is so generic
that both projects would write it identically (a hex helper, an HMAC call),
write it again anyway.

## 13. Application icon

The icon is a dark `</>` tile on blue and orange stacked layers, ringed by six
coloured tool tiles (settings, Git, search, wrench, database, terminal) on a
transparent background (owner's design, 2026-11-08, CR-0097); the 512×512 master is `assets/icon/hyperstack.png`. Every derived
file is committed and regenerated only by `scripts/make-icons.ps1`, so a build
never needs ImageMagick.

| Where it appears | Source | How |
|---|---|---|
| Windows executable (Explorer, taskbar, Alt-Tab, file properties) | `assets/icon/hyperstack.ico` (16–256, 256 as PNG, smaller as BMP) | `crates/hyperstack/build.rs` embeds it with the `winresource` crate as the first icon resource, alongside `FileDescription`, `ProductName`, `FileVersion`/`ProductVersion` from `CARGO_PKG_VERSION`, `OriginalFilename = HyperStack.exe` and a manifest declaring `asInvoker` and per-monitor-v2 DPI awareness |
| Window title bar and taskbar at runtime (all platforms) | `assets/icon/hyperstack-256.png`, `include_bytes!` | `eframe::NativeOptions.viewport.with_icon(egui::IconData { rgba, width, height })`, decoded once at startup with the `image` crate (PNG feature only) |
| Launcher header, Settings → About, update dialog | `hyperstack-64.png` / `hyperstack-128.png` embedded | drawn as an `egui::Image` from a `ColorImage` texture loaded once |
| Linux desktop entry | `hyperstack-<size>.png` for 16…512 | packaging copies them into `hicolor/<size>x<size>/apps/hyperstack.png` and ships a `.desktop` file (Phase 2) |
| macOS bundle | `hyperstack.icns` (generated by the script when `iconutil` exists) | `Info.plist` `CFBundleIconFile` (Phase 3) |
| Release zip `README.txt`, forge release page | no icon needed | the forge shows the repository avatar; upload `hyperstack-256.png` as the repo avatar |

Rules: never resize the icon at runtime from the 512 master (ship the exact
sizes), keep the `.ico` around 110 KB (the 16–128 frames are uncompressed BMP
on purpose; only the 256 frame is PNG), and treat a changed master as a
user-visible change (`feat:`-level release note).
