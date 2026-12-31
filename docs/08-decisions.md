# 08 — Architecture decision records

**Status:** draft · **Last updated:** 2026-10-10

Each record: context, options, decision, consequences. Status is *Proposed*
until the first code lands against it.

---

## ADR-001 · Language: Rust

**Context.** The brief asks for Rust "or anything suitable". The author has
shipped Eden Explorer in Rust, and a portable single-executable distribution
is a hard requirement.

**Options.** Rust · TypeScript/Electron · C# / .NET (Avalonia) · Go (Wails).

**Decision.** Rust, edition 2024, stable toolchain.

**Consequences.** Single static binary (ideal for portable use), predictable
memory, excellent async and driver ecosystem (`tokio-postgres`, `mysql_async`,
`redis`, `russh`, `reqwest`). Slower UI iteration than web stacks; mitigated by
egui's immediate mode. Compile times managed by a workspace with many small
crates.

---

## ADR-002 · GUI toolkit: egui/eframe (not Tauri, Iced, Slint, GPUI)

**Context.** The app is widget-heavy: tables, trees, editors, terminals,
split layouts, many tabs.

| Option | For | Against |
|---|---|---|
| **egui/eframe** | Eden Explorer proves it handles a multi-row tab strip, a terminal panel, a theme system and a palette well, so the design risk is known; fast custom widgets; immediate mode makes "many tabs with live data" simple; `egui_kittest` for tests; no runtime dependency, which suits a portable exe | Text editing widget is basic (we build our own in `hs-editor`); accessibility weaker than native |
| Tauri (Rust backend + web UI) | Monaco editor and xterm.js for free; huge web ecosystem | Two languages, IPC boundary for every table row, WebView memory and startup, depends on the system WebView2 (not self-contained for portable use), inconsistent WebView versions on Windows/Linux |
| Iced | Elm-style, retained, nice | Smaller ecosystem for tables/editors; no proven reference for this UI shape |
| Slint | Declarative, fast | Commercial licence considerations for some uses; less flexible for dynamic widget-heavy UIs |
| GPUI (Zed) | Excellent editor rendering | Not yet a stable standalone toolkit; macOS-first history |

**Decision.** egui/eframe 0.35 with the `wgpu` backend (glow fallback).

**Consequences.** We own the editor widget (ADR-005) and write every shell
widget ourselves (ADR-014). We accept egui's accessibility limits and
compensate with full keyboard navigation (AccessKit is enabled in eframe and
gives screen readers a baseline).

---

## ADR-003 · Cross-platform from day one; Windows ships first

**Context.** Eden Explorer is Windows-only and uses many Win32 APIs. DevOps
and DBA users are frequently on Linux/macOS.

**Decision.** `hs-core`, `hs-ui`, `hs-editor`, `hs-term` and all tools compile
on Windows, Linux, macOS from the first commit; CI builds all three. Platform
code is confined to three modules (secrets, paths, PTY). Windows gets the first
polished release.

**Consequences.** Terminal uses `portable-pty` rather than calling ConPTY
directly; secrets use a trait with the encrypted vault as the portable default
and native keyrings as opt-in. Windows-only conveniences Eden Explorer has
(shell context menu, Everything search) are deliberately not in scope.

---

## ADR-004 · One crate per tool, a single `Tool` trait, monolithic binary

**Context.** We want tools to be independent, testable and, later, pluggable.

**Options.** One big crate · one crate per tool linked statically · dynamic
libraries · WASM plugins from the start.

**Decision.** One crate per tool implementing `Tool`/`ToolFactory` from
`hs-core`; tools never depend on each other; the binary registers factories.
Dynamic/WASM plugins are Phase 3, and only for devtools and importers at first.

**Consequences.** Parallel compilation, clear ownership, `cargo test -p
tool-db` works alone. Cross-tool features must go through `Services`,
`OpenRequest` and events, which keeps coupling explicit.

---

## ADR-005 · Editor engine: own widget on `ropey` + `syntect`, tree-sitter later, LSP maybe

**Context.** egui's `TextEdit` is not a code editor (no virtualisation, no
multi-cursor, slow on large text). The editor is also needed by the DB tool
(SQL), API tool (bodies), devtools (JSON), Git (diff) and logs (read-only).

**Options.** egui `TextEdit` · `egui_code_editor` crate · own engine · embed
Monaco via WebView (contradicts ADR-002).

**Decision.** Build `hs-editor`: `ropey` rope buffer, line-indexed, cursor set
with multi-cursor, undo tree, incremental `syntect` highlighting cached per
line and invalidated on edit, virtualised rendering of visible lines only,
pluggable gutters (line numbers, git signs, diagnostics), read-only and diff
modes. Tree-sitter (`tree-sitter` + `tree-sitter-highlight`) in Phase 2 for
folding and structural selection. LSP client is P2 behind a feature flag.

**Consequences.** M1 is the longest milestone. In return every text surface in
the app shares one engine, one theme mapping and one keymap.

---

## ADR-006 · Git: hybrid `gix` for reads, `git` CLI for writes and network

**Context.** `gix` (gitoxide) is fast and pure Rust for status, log, diff,
blame; its push, merge and rebase support is incomplete or young. `git2`
(libgit2) covers more but brings a C dependency, its own credential handling
and no system credential helper integration by default.

**Decision.** `gix` for repository discovery, status, log graph, diff, blame,
refs. Shell out to the user's installed `git` for commit (to honour hooks and
signing), fetch/pull/push (to reuse their credential helpers and SSH config),
merge, rebase, cherry-pick, stash. Parse `--porcelain` output; stream progress
into Jobs. Detect missing `git` and show a clear install hint.

**Consequences.** Behaviour identical to the user's terminal (same hooks,
config, credentials, signing). A `git` binary is required for write
operations; read-only browsing works without it. Can revisit when `gix` ships
stable push/merge.

**Amended 2026-10-12.** The first Git feature to ship is the read-only Git
view in the editor, and it reads through the `git` CLI as well (`hs-git`:
porcelain v2 status, diffs, log, branches, `--no-optional-locks`), not
`gix`: one dependency instead of a large one, identical answers to the
user's terminal (config, attributes, worktrees), and the parsers are small
and tested against a real repository. `gix` comes back if status or log on
large repositories proves too slow through the CLI; `hs-git`'s API does not
change when it does. Consequence: without `git` installed the Git view
shows an install hint instead of read-only data.

---

## ADR-007 · Database drivers: native per-engine crates behind a `DbDriver` trait (not sqlx)

**Context.** We need runtime-dynamic queries, streaming results, cancel,
schema introspection and multiple engines.

**Options.** `sqlx` (compile-time checked, `Any` driver) · per-engine crates ·
ODBC for everything.

**Decision.** `DbDriver` trait in `tool-db` with implementations on
`rusqlite` (SQLite, blocking → `spawn_blocking`), `tokio-postgres`,
`mysql_async`, `tiberius` (SQL Server), and `odbc-api` as an escape hatch for
Oracle and others. Document stores are not `DbDriver`s (see ADR-008b). `sqlparser` for statement splitting and the
destructive classifier.

**Consequences.** Per-engine code for introspection queries (information_schema
differs), but full control over streaming, cancellation (`pg_cancel_backend`,
`KILL QUERY`), type decoding and explain plans. `sqlx`'s compile-time checking
offers nothing for ad-hoc queries.

**Amended in M3 (2026-10-12).** The abstraction landed as one `DbSession`
trait object per tab with an `Engine` enum, not a separate `DbDriver` plus
`Dialect`. Statement splitting and the classifier use the tool's own
dialect-aware tokenizer instead of `sqlparser`: the classifier needs the
verb, CTE bodies and a missing WHERE, and `sqlparser` rejects much valid
dialect SQL (procedures, `DELIMITER` scripts, extensions) that still has to
be split and guarded. PostgreSQL runs over the simple-query protocol so
values keep the server's text form (docs/tools/database.md §15).

---

## ADR-008 · Redis is its own tool, not a `DbDriver`

**Context.** Redis is key-value with rich types, TTLs, pub/sub and streams.
Forcing it into a SQL-shaped result grid would hide most of its value.

**Decision.** `tool-redis` on the `redis` crate (tokio, RESP3, cluster and
sentinel features), with a key tree, type-specific viewers, a console and later
a server dashboard. Shares connections, tunnels, environments and guards with
everything else.

**Consequences.** Some duplicated plumbing (connection state, console) with
`tool-db`; shared pieces (console widget, history) live in `hs-ui`/`hs-core`.

---

## ADR-008b · NoSQL document stores are their own tool with a `DocStore` trait

**Context.** MongoDB, CouchDB, Elasticsearch, DynamoDB and Cassandra share a
shape — containers of JSON-like documents, queried by a store-specific
language, often schemaless — that neither a SQL result grid nor a Redis key
tree serves well. Users asked for viewing and manipulating these stores.

**Options.** Fold MongoDB into `tool-db` as a driver with a JSON column ·
one tool per store · one `tool-nosql` with a `DocStore` trait and per-store
query editors.

**Decision.** `tool-nosql` with a `DocStore` trait (list containers, count,
find/scan with paging, get/put/delete documents, run native query, list/manage
indexes, infer schema, import/export) and per-store **query front-ends**
(Mongo filter/aggregation editor, Mango/CouchDB, Elasticsearch Query DSL,
DynamoDB key-condition builder + PartiQL, CQL console). Document rendering
(tree, flattened table, raw JSON with type badges) and editing (JSON editor
with store-specific type preservation such as Extended JSON for Mongo) are
shared. Drivers: `mongodb`; CouchDB via `reqwest` against its HTTP API;
Elasticsearch/OpenSearch via `reqwest` (official clients are thin wrappers
anyway); DynamoDB via SigV4 + `reqwest` (reusing the S3 signer) rather than
the full AWS SDK; Cassandra via `scylla`.

**Consequences.** One coherent document UI across stores, shared guards and
history, small binary. Store-specific features (CouchDB views, Elasticsearch
`_cat`, DynamoDB GSIs) are exposed through optional trait extensions so the
common UI stays simple.

---

## ADR-009 · Log viewer: indexed file engine, sources behind a `LogSource` trait

**Context.** Logs are huge, append-only and come from many places (files, SSH,
containers, journald). Loading into memory does not scale; `tail -f` semantics
and rotation must work.

**Decision.** `tool-logs` builds a line-offset index (memory-mapped for local
files, incrementally for streams), keeps a bounded in-memory window of parsed
records, pages backward on demand, and follows via `notify` (local), `tail -F`
over an SSH exec channel (remote, SFTP range read as fallback), the Docker/k8s
log APIs (Phase 2). Parsers are pluggable; filters run on a background task
and publish matching line indices to the UI.

**Consequences.** Multi-GB files open quickly; filtering is asynchronous and
cancellable; the same UI serves every source.

---

## ADR-010 · HTTP: `reqwest` + `rustls`, own OAuth2 flows, Rhai for scripts

**Decision.** `reqwest` (rustls, platform verifier, HTTP/2, gzip/brotli/zstd),
`cookie_store` for the jar, `tokio-tungstenite` for WebSocket, `tonic` later
for gRPC, `oauth2` crate for flows with a local redirect listener. Scripts use
`rhai` with sandbox limits. Postman's JavaScript scripts are translated to
Rhai on import where possible, with the original kept as a comment.

**Consequences.** No JavaScript engine (no `deno_core`), smaller binary, safer
sandbox; some Postman scripts will need manual porting.

---

## ADR-011 · Object storage: our own small SigV4 client, not the AWS SDK

**Context.** `aws-sdk-s3` is large, pulls many crates and is AWS-shaped;
users also target MinIO, R2, B2, Spaces, Wasabi. Eden Explorer showed that a
hand-written SigV4 client of a few hundred lines is enough for browsing.

**Decision.** Write `hs-core::objstore` on async `reqwest` with our own SigV4
signer (`hmac` + `sha2`, tested against the AWS signature test vectors): list
v2 with pagination, multipart upload, range download, copy, delete batch,
presign, object metadata/tags, versions. The same signer serves DynamoDB and
the API client's AWS auth. An `ObjectStore` trait allows Azure Blob and GCS
later.

**Consequences.** A small, auditable client we fully understand; we implement
new S3 features ourselves as needed.

---

## ADR-012 · Storage: files for shareable state, SQLite for history, encrypted vault for secrets

**Decision.** As described in [05](05-data-model-and-storage.md). TOML for
hand-editable objects, JSON for the layout blob, `.sql` with a header for
queries, one object per file, ULID ids, `.local.toml` overrides.

**Consequences.** Workspaces diff and merge well in git and are readable
without the app; a team can share connections and collections. History stays
local and fast in SQLite.

---

## ADR-013 · Async: one tokio runtime, bounded channels, Jobs for anything slow

**Decision.** One multi-thread tokio runtime started before the window; tools
spawn through `Jobs` or `Services::rt`; results arrive via bounded `mpsc` into
per-tool receivers drained at frame start; `UiWaker` triggers repaint. No
`block_on` on the UI thread, ever (a clippy lint config + a debug assertion
enforce it).

---

## ADR-014 · Eden Explorer is a reference, never a code source

**Context.** The sibling project solved several of the same problems in the
same toolkit. Copying would be faster in the short term.

**Options.** Copy modules · extract shared crates both apps depend on · read
for reference and write fresh.

**Decision.** Read for reference, write fresh. No file, function or snippet is
copied from Eden Explorer into this repository's **product code**, and
HyperStack never depends on an Eden crate. Contributors may read Eden's source
to learn behaviour, pitfalls and crate choices, and the architecture doc keeps
a table of which Eden files are worth reading for which problem. The single
exception is delivery tooling (`.forgejo/workflows/`, `scripts/*.ps1`), which
targets the same forge and runner and was adapted from Eden's scripts
(ADR-018); it is not part of the application.

**Consequences.** Phase 0 and Phase 1 take longer than a port would. In
exchange: every module is designed for HyperStack's own `Tool`/`Services`
model, portable data folder and cross-platform core from the first line; no
Windows-only assumptions or file-manager-shaped abstractions leak in; the two
projects can evolve and be licensed independently; there is no shared-crate
coordination cost. The architecture doc's reference table replaces the
"shared crates later" plan entirely.

---

## ADR-017 · Portable by default: data lives beside the executable

**Context.** The app must run from a USB stick or a tools folder on Windows
with its settings next to the executable, with no installer and nothing left
behind on the machine.

**Options.** Per-user data folder (`%APPDATA%`) with an optional portable flag
· portable by default with a fallback · portable only.

**Decision.** Portable by default on every platform, with a safe fallback:

1. At startup `hs-core::storage::paths` resolves the data directory in this
   order: `--data-dir <path>` flag → `HYPERSTACK_DATA` environment variable →
   `HyperStackData/` beside the executable **if the executable's folder is writable**
   (probe by creating and deleting a temp file) → per-user fallback
   (`%LOCALAPPDATA%\HyperStack`, `$XDG_DATA_HOME/hyperstack`,
   `~/Library/Application Support/HyperStack`) with a one-time notice in the
   UI saying where data went and why.
2. Everything the app writes goes under that single directory: settings,
   shortcuts, themes, vault, history, cache, logs, known hosts, the built-in
   `default` workspace, update staging. Nothing is written to the registry,
   `%APPDATA%`, `%TEMP%` (temp files go to `HyperStackData/tmp/`), or the user's home,
   except files the user explicitly exports.
3. All paths stored in settings are **relative to the data directory** when
   they point inside it, so the folder can be moved or renamed. External
   paths (a project folder, a key file) are stored as given; a "portable
   path" helper also accepts `${EXE_DIR}` and `${DATA_DIR}` tokens so users
   can keep SSH keys on the same stick.
4. Secrets use the encrypted vault file (ADR in [06-security.md](06-security.md))
   so they travel with the folder; OS keyrings are opt-in.
5. The updater replaces only the executable. Deleting `HyperStackData/` is the
   documented factory reset. A `HyperStack.exe --data-dir X` shortcut supports
   several isolated profiles side by side.
6. SQLite databases run in WAL mode with `synchronous=NORMAL` and checkpoint on
   exit so removable media stays consistent; the app detects well-known
   cloud-sync folders (OneDrive, Dropbox, Google Drive paths) and warns once
   about possible sync conflicts.
7. Single-instance lock is a file in `HyperStackData/` (`instance.lock`) with the PID,
   never a named mutex or registry key, so a second copy on another drive
   works independently.

**Consequences.** Zero-footprint on the host machine, trivial backup and
migration, several isolated installs possible. Users in `Program Files`-style
read-only locations get the per-user fallback automatically. The vault's
master-password prompt is the price of portability; the Windows DPAPI
"remember on this PC" option softens it without weakening the travelling copy.

---

## ADR-018 · Delivery: Forgejo Actions, commit-driven SemVer, signed manifest, rename-and-relaunch updater

**Context.** The code lives on a self-hosted Forgejo (`git.zacx.net`) with one
Windows runner that cannot use published actions. Users run a portable
executable and must be able to update it from inside the app without an
installer. Eden Explorer's pipeline on the same forge showed two failure modes:
releases published with missing assets, and release metadata clobbered by the
forge's asynchronous tag-to-release derivation.

**Options considered.**

| Topic | Options | Chosen |
|---|---|---|
| CI system | Forgejo Actions on the existing runner · GitHub mirror + Actions · none | **Forgejo Actions**, PowerShell steps, no `uses:` |
| Versioning | manual bump in `Cargo.toml` · `cargo-release` · derive from Conventional Commits | **derive from commits** via `scripts/next-release.ps1` (Conventional types first, plain verbs as fallback); manual override by `release:` trailer |
| Release scripting | PowerShell scripts · Rust `xtask` crate | **PowerShell scripts in `scripts/`**, rewritten from Eden Explorer's release tooling (the one deliberate exception to ADR-014: delivery tooling for the same forge and runner, not product code); a Rust `xtask` can replace them later if Linux/macOS runners make PowerShell awkward |
| Release trust | TLS only · `SHA256SUMS.txt` only · Authenticode only · signed manifest | **Ed25519-signed `manifest.json`** (minisign) as the mandatory check, sha256 inside it, Authenticode added when a certificate exists, `SHA256SUMS.txt` kept for humans |
| Update source | forge releases API · static manifest URL · both | **forge releases API** for discovery, manifest asset for truth; `source` override for mirrors |
| Install mechanism | installer (MSI/Inno) · helper updater exe · rename the running exe and relaunch | **rename-and-relaunch**: Windows allows renaming a running executable, so no helper, no elevation, works on a USB stick |
| Rollback | none · keep previous exe · keep N versions | **keep one previous** with a Revert button and automatic offer after a crash before first frame |
| Update check default | off · on | **on**, daily, single anonymous GET, switchable; install always user-initiated unless "install on exit" chosen |

**Decision.** As in the table; full mechanics in
[09-ci-cd-and-updates.md](09-ci-cd-and-updates.md). The asset names and the
manifest schema are a versioned contract (`schema`, `min_supported_version`).
The release job must verify its own published release as an anonymous client
before it may succeed.

**Consequences.** Releases are frequent, small and reproducible from tags.
Users of portable copies update in two clicks and can revert in one. The
signing key is a single point of trust and is protected as a forge secret with
a documented rotation path (the app embeds a list of accepted keys). The forge
is a hard dependency for updates; a mirror option exists but still requires the
signed manifest. Linux and macOS delivery wait for cross-compilation (Phase 2)
and a Mac runner (Phase 3).

---

## ADR-015 · Terminal emulation: `alacritty_terminal` grid + `portable-pty`

**Decision.** Build `hs-term` on `alacritty_terminal`'s `Term` for parsing
and the grid (the same choice Eden Explorer validated), with our own listener,
rendering and key-encoding code; `portable-pty` for cross-platform PTYs; SSH
shells feed the same grid through a `Transport` enum (`Pty`, `Ssh`,
`DockerExec`, `KubectlExec`).

---

## ADR-016 · Icons and fonts

**Decision.** Phosphor icons via `egui-phosphor`, a bundled Nerd Font variant
for terminal glyphs, system font enumeration for UI/editor font pickers via
`fontdb`. Fonts are embedded in the executable (`rust-embed`/`include_bytes!`)
so the portable exe has no loose asset files.

## ADR-019 · Optional AI assistant in the editor (bring your own service)

**Context.** Q6 in [01](01-vision-and-scope.md) deferred an AI assistant
past v1. On 2026-10-11 the owner asked for one in the editor: chat about the
open file or a selected fragment, review it, and let the model change the
code directly, iterating like an agent ("cascade"). The owner uses 1min.AI,
and wants self-hosted LM Studio with several models as well.

**Decision.**
- `hs-core::ai` holds a small streaming client with two provider kinds:
  **1min.AI** (its own API: `POST /api/chat-with-ai?isStreaming=true`, type
  `UNIFY_CHAT_WITH_AI`, `API-KEY` header, SSE events `content`/`result`/
  `done`/`error`; it takes one prompt, so the conversation is folded into a
  transcript) and **OpenAI-compatible** (`POST {base}/chat/completions`,
  bearer token optional, `GET {base}/models` for the model list). The second
  covers OpenAI, LM Studio, Ollama, OpenRouter, vLLM and similar servers.
  ChatPlayground AI publishes no developer API, so it cannot be a provider.
- Several named providers live in `settings.toml` (`[ai]`), each with a
  default model; keys are vault references (`secret:<ulid>`). A chat picks
  any provider and model, so one LM Studio server with JIT loading serves
  every downloaded model.
- Models change code only through **SEARCH/REPLACE edit blocks** that the
  editor parses, shows as diffs and applies on request (or automatically
  in Cascade), each as one undo step. No tool calls are needed, so the same
  flow works with 1min.AI, which has none. Cascade sends the updated file
  back after applying and stops when the model answers DONE, when no edit
  applies, or after `max_rounds`.
- Nothing is sent until the user asks; the request runs on the runtime.

**Consequences.** Code leaves the machine when a remote provider is used
(the settings page says so and suggests a local server). Edits are applied
to the buffer, never saved without the user. Other tools (SQL "explain this
query") can reuse `hs-core::ai` later.

**Amended 2026-10-14.** Terminal, SSH, SQL and S3 use a shared
`hs-ui::ai_assistant::AssistantPanel` for review-only help. Context is
prepared locally and shown in a collapsed preview; nothing is sent until the
user submits a question. The assistant cannot edit files, execute SQL, run
shell commands, or invoke storage actions. API assistance will be added when
the API client exists; that tool is not implemented yet.

**Amended 2026-10-15.** Every assistant answer renders fenced code blocks
with **Copy** and, where the tool has a place for it, **Insert**: the
terminal and SSH shell receive the block as typed input (the user presses
Enter), the SQL editor and the API client's body or script take it at the
cursor. Insert never runs anything. The API client and the graphics tool
use the same panel (graphics with Insert disabled).

**Amended 2026-10-16** (owner's request). Two changes to the above:

- Every assistant offers the tool's own **quick actions** under the chat,
  the way the editor offers Explain / Review / Improve: the terminal and
  SSH explain output or an error and suggest a command, SQL writes a
  select, a count or an ordered select and reviews the open query, the API
  client writes pre-request and post-response scripts (including one that
  stores response values as environment, collection or global variables),
  tests and docs, S3 explains a selection and writes a CLI command or a
  policy, graphics suggests edits. A quick action fills the input and
  sends it; nothing is sent before that click.
- A block can also be **Insert and Run** where the tool has a Run of its
  own: the terminal and SSH add the Return the user would press, and the
  SQL editor sends exactly the inserted text through the same
  classify-and-confirm path as the Run button, so a protected
  environment, a dangerous statement or a read-only profile still stops
  it. Insert on its own still runs nothing, and the API client keeps
  Apply for its `hs-api` action blocks. The owner asked for this
  explicitly; the panel is no longer review-only for tools that execute.

**Amended 2026-10-16** (owner's request, services that are not
OpenAI-compatible). `hs-core::ai` now carries **six** provider kinds
instead of two, chosen by `AiProvider::kind`:

| Kind | Endpoint and shape |
|---|---|
| **OpenAI-Compatible** | `POST {base}/chat/completions`, bearer key, `GET {base}/models`. Covers OpenAI, Mistral, Moonshot (Kimi), Tencent Hunyuan, OpenRouter, 1min.AI's adapter, LM Studio, Ollama and vLLM, which all copy that API |
| **1min.AI** | its own `chat-with-ai` API, unchanged |
| **Anthropic** | `POST {base}/v1/messages`, `x-api-key` and `anthropic-version` headers, the system prompt in its own field, turns that must alternate and start with the user, SSE `content_block_delta` text deltas ending at `message_stop` |
| **Google Gemini** | `POST {base}/v1beta/models/{model}:streamGenerateContent?alt=sse`, `x-goog-api-key`, `contents`/`parts`, and no end marker: the stream simply stops |
| **Azure OpenAI** | `POST {resource}/openai/deployments/{deployment}/chat/completions?api-version=…`, `api-key` header; the model field names the *deployment*, and an API version is part of the contract |
| **AWS Bedrock** | `POST /model/{id}/converse` on `bedrock-runtime.{region}.amazonaws.com`, signed with SigV4 (`hs_core::objstore::sigv4`, service `bedrock`) from an access key *and* a secret key |

- A provider therefore has three more fields (`secret_key`, `region`,
  `api_version`); both key fields are vault references, and
  `Services::ai_credentials` is the one place that resolves them, so a
  locked vault is an error rather than an empty key.
- **Bedrock answers in one piece.** Its streaming form is an
  application-level binary event stream (`vnd.amazon.eventstream`), which
  this client does not speak, so the Converse call is made without
  streaming and the whole answer arrives at once; the settings page says
  so. Bedrock also has no model list without a second permission, so a
  **Known Models** button offers the well-known ids instead of Fetch
  Models.
- Settings → AI Assistant adds a provider from a **gallery** of fifteen
  services in three groups (Hosted Services, Gateways, On This Machine):
  picking one fills in its kind, base URL and default model, and the form
  then shows only the fields that kind needs. The catalogue is a
  convenience, not a constraint: every field stays editable and any other
  server that copies OpenAI's API works under OpenAI-Compatible.

**Consequences.** Two services the owner named are reached through the
OpenAI-compatible kind rather than a kind of their own (Mistral, Moonshot,
Hunyuan); if one of them diverges, it needs its own arm. Bedrock's
non-streaming answer feels slower than the others even when it is not.

## ADR-020 · API client scripts run JavaScript on Boa with a `pm` shim

**Context.** [tools/api-client.md](tools/api-client.md) planned Rhai for
pre-request and test scripts. On 2026-10-15 the owner asked for a client
"almost exactly like Postman" with **custom JavaScript** to store variables
in the environment, pre/post request scripts and pasted library code, and
for Postman import/export, which carries `pm.*` scripts verbatim.

**Decision.**
- Scripts are JavaScript, executed by the pure-Rust **Boa** engine
  (`boa_engine`, default features off) inside the send pipeline on the
  runtime's blocking pool, with a loop-iteration and recursion limit and
  no host I/O: there is no `fetch`, no timers, no file access.
- The `pm` object is written in JavaScript (`tool_api::script::PRELUDE`)
  over four host functions (`__hs_get/__hs_set/__hs_unset/__hs_test` plus
  `__hs_log`) that read and write the variable scopes through a
  thread-local host record. It covers what day-to-day scripts use:
  `pm.environment / globals / collectionVariables / variables`,
  `pm.request` (editable before sending), `pm.response` with
  `json()/text()/to.have.status()`, `pm.test`, `pm.expect` with a small
  chai subset, `console.log`, and the legacy `postman.*` setters.
- Scripts never see secrets: a value that is a `secret:` reference stays a
  reference in the scopes and is resolved by the vault only when the
  request is built. Variable changes are written where they belong
  (globals file, collection file, the active HyperStack environment).
- Collection **libraries** (pasted JavaScript) are evaluated before every
  script of the collection, which is how `require`-less helper code and
  pure-JS libraries are shared.

**Consequences.** Boa adds a few minutes to a clean build and about 10 MB
to the executable; in exchange Postman collections run unchanged for the
common patterns. `pm.sendRequest` and the collection runner are not there
yet (they need the runtime inside scripts and a Job) and throw a clear
error. Rhai is not used.

## ADR-021 · The browser tool uses a native child web view owned by the shell

**Context.** egui cannot render HTML. The owner asked (2026-10-15) for a
multi-tab browser with ad blocking, a JavaScript switch, inspect element and
forced dark mode, with tabs restored per workspace and links from other
tools opening in it.

**Decision.**
- `tool-browser` is a normal tool that draws only the chrome and persists
  the pages; the page itself is a **WebView2 child window** created by
  `wry` from the window handle `eframe::Frame` exposes, owned by
  `hyperstack::browser_host`. The tool and the host talk through a shared
  hub (desired rectangle, pages and commands one way; titles, URLs,
  loading, blocked navigations and new-window requests the other way).
- The host positions the view over the tool's page area every frame and
  hides it whenever the tab is not visible or a modal is open, since a
  native window always paints above egui.
- Blocking is a navigation blocklist (bundled list plus settings) and
  cosmetic hiding by an initialization script; forced dark is a CSS
  inversion injected the same way; JavaScript off rebuilds the view.
- `wry` is a Windows-only dependency of the binary for now; the tool
  crate has no platform code and compiles everywhere, showing a notice
  where no native view exists.

**Consequences.** The page cannot be split or detached like egui content,
drop-down menus over the page area are covered by it, and subresource ads
are hidden rather than blocked. The rest of the application stays pure
egui, and removing the feature is deleting one module and one dependency.

## ADR-022 · Home tab, theme modes, Read Aloud and Snip/Print live in the shell

**Context.** Owner's requests of 2026-10-15: a pinned welcome/dashboard
surface in the activity rail, a dark/light/system mode that survives a
restart on Windows 10, text-to-speech, picture or print export of every
tool's content, settings import/export behind the master password, and a
configurable activity rail.

**Decision.**
- **Home** (`hyperstack::tools::home`) is a mandatory pinned tab first in
  every workspace, like Settings; it talks to the shell through a hub
  because it needs what only the shell knows (recently closed tabs, the
  registry). Settings → Welcome is gone.
- **Theme mode**: `appearance.mode` (`system`/`dark`/`light`) with a dark
  and a light scheme. The shell pins egui's theme preference and fills
  *both* of egui's visuals slots with the chosen palette, so a late or
  contradicting system-theme report (Windows 10) can no longer swap our
  palette for egui's default one; System mode gives egui both palettes.
- **Read Aloud** uses the operating system's voice through a child
  process (`hs_core::tts`); tools offer texts through `Tool::speakable`.
- **Snip** uses egui's own screenshot (cropped to the tab's rectangle),
  **Print…** writes an HTML page (`Tool::printable`) under `tmp/` and opens
  the browser, whose print dialog does paper and PDF.
- Settings and shortcuts export as one TOML bundle with no secrets;
  import merges providers by id and sets shortcuts one by one; both
  re-ask the master password.

**Consequences.** Two mandatory tabs per workspace; the status bar counts
only work tabs. Printing depends on an installed browser.

## ADR-023 · Language features through installed language servers (LSP client in `hs-lsp`)

**Status.** Accepted, 2026-10-15.

**Context.** The owner asked for Zed-like coding features (intellisense,
navigation) in the editor. Zed bundles and downloads language servers per
language and wraps each in an extension; its code is GPL-licensed and is a
reference only here (project rule). HyperStack is a portable single exe
that must not write outside its folder, and bundling one server per
language (rust-analyzer alone is 40 MB) would not fit the app.

**Decision.**
- `hs-lsp` is a small client written here: JSON-RPC 2.0 over the server's
  stdio with `Content-Length` framing, one reader thread per server,
  callbacks for replies and a channel of events the editor drains once per
  frame. Only the slice of the protocol the editor uses is typed; the rest
  stays `serde_json::Value`. No `lsp-types`/`url` dependency: the types the
  editor needs fit in one file, and the client controls its own
  compatibility.
- Servers are **not bundled or downloaded**. A registry maps each editor
  language to the conventional command and its install line; the command
  is looked up on `PATH` (with `PATHEXT`, so npm `.cmd` shims count). The
  user can replace any language's command in Settings, which is the
  "extension" mechanism: any server that speaks LSP over stdio.
- Documents are synced as full text, debounced, because every server
  supports it and the editor's buffers are small enough; the client asks
  for UTF-8 positions and converts UTF-16 (the default) itself.
- Replies never block the UI thread: requests carry a sequence number and
  stale answers are dropped.

**Consequences.** Features depend on what the user installed, and the
status bar says what is missing and how to get it. One server process per
project root and language per editor tab (tabs are projects), stopped when
the tab closes. Incremental sync, code actions and semantic tokens are
later additions behind the same client.

## ADR-024 · Debugging through installed debug adapters (DAP client in `hs-dap`)

**Status.** Accepted, 2026-10-16.

**Context.** The same owner request as ADR-023 asked for debugging. Zed
implements the Debug Adapter Protocol and ships or downloads adapters per
language; HyperStack must stay a portable exe and cannot carry CodeLLDB
(tens of megabytes) or a Python.

**Decision.**
- `hs-dap` mirrors `hs-lsp`: `Content-Length` framing, a reader thread,
  callbacks for responses and a channel of events drained per frame, only
  the protocol slice the panel shows typed. Adapters that listen on TCP
  (CodeLLDB, delve) are started with a free port and the client polls the
  port until it answers, all on a thread.
- Adapters are installed by the user; a registry maps each to its command
  and install line, Settings can replace the command, and `launch.json`
  `type` names map onto the same registry so VS Code configurations work
  unchanged. `.hyperstack/debug.json` uses Zed's shape so examples from
  Zed's documentation apply.
- The client does not implement `runInTerminal`: generated configurations
  keep the debuggee's console inside the editor, which every supported
  adapter offers, and a configuration that insists on a terminal gets a
  clear message.
- Breakpoints are plain line breakpoints saved with the tab's layout;
  conditions, logpoints and watches wait for a request.

**Consequences.** Debugging works where an adapter is installed and says
what is missing otherwise. One session per editor tab. The build step is
a child process with its output in the console; nothing runs in the
shell's terminal tool.

## ADR-025 · Native diagram document, scene/export pipeline and an Archify-adapted IR

**Status.** Accepted, 2026-10-19.

**Context.** The owner asked for a diagram generator and a draw.io-like
editor inside the Graphics activity, with diagrams saved into a project
folder, unsaved work surviving a restart, and PNG/PDF export. Archify was
named as a reference. Archify is an MIT-licensed Node.js agent skill that
turns a typed JSON IR into standalone HTML; it has no WYSIWYG editor and no
general auto-layout, and its renderer is browser-oriented. HyperStack is a
portable Rust/egui binary whose CI runner has no Node.

**Decision.**
- Build a native diagram document and editor. `hs-diagram` owns the
  editor-native `.hdiag` format, a separate semantic IR, deterministic
  layout, a resolved `Scene`, and SVG → PNG (`resvg`) and SVG → PDF
  (`svg2pdf`) export. The renderer is one pipeline for screen and files; no
  Archify HTML/CSS/SVG/JS is copied.
- Adapt Archify's JSON Schema and validation rules only, pinned to v3.2.0
  (commit `208acba8d412335185b2056fedf54b3405df43fb`), as a semantic IR for
  the generator and (in Release 2) Archify JSON import. The adapted files
  carry the MIT notice and both copyright lines in
  `THIRD_PARTY_NOTICES.md`, on the About page and in the release zip. Brand
  marks, fonts, the viewer and the generated validators are not copied.
- Keep `.hdiag` editor-native (absolute geometry, styles, page) and the IR
  semantic (lanes/columns/rows, no coordinates). Storing the IR in the file
  would drag renderer-oriented fields into every save and complicate
  editing; importing Archify JSON maps the IR to the document instead.
- Release 1 ships flowchart and architecture, the Graphics activity shell,
  the Image/Icon split, the generator and the four AI assistants. Release 2
  adds ERD, sequence, draw.io XML import and Archify JSON import.
- Drafts and recents live under `HyperStackData/graphics/`, not inside the
  workspace, because a workspace can be an external `.hyperstack/` folder in
  a git repository.

**Consequences.** The editor is the expensive part, not the file format or
the export; the IR and schema adaptation are bounded. PDF export is vector
with a subset font and the same scene as the screen. A future Archify upgrade
requires a deliberate re-pin and a notice update. Full draw.io parity is
explicitly out of scope.

## ADR-026 · A Container activity built on the connection store, with CLI-where-honest drivers

**Date** 2026-10-24 · **Status** accepted (specified; see
`docs/tools/containers.md`) · **Owner's request**, pulled forward from
Phase 2 ahead of M6.

**Context.** Docker (single container, Compose, Swarm), Podman,
Kubernetes and Windows containers belong in the workspace that already
holds the connections, environments and secrets they need. The owner
asked for a Portainer-shaped Docker pane and a Lens-shaped Kubernetes
pane, and for every credential to live in the vault.

**Decision.**

- **A container host is a `ConnectionProfile`**, not a new store.
  `kind` already reserved `docker` and `k8s` and nothing consumed them;
  `podman` and `wincontainer` join them. This inherits the vault,
  environments, read-only/protected handling, folders, tags, pinning
  and ordering, and it means Settings → Containers → Container List is a
  kind-filtered view of one store rather than a second list that can
  disagree with the first.
- **kubeconfig is referenced by path and context, not copied into the
  vault**, with a Paste option for a static or portable case. A copy
  would go stale on re-provisioning, duplicate a secret that already
  exists on disk, and break the `exec` credential plugins that resolve
  relative to the real file. Tokens, passwords and TLS keys are
  vault-bound unconditionally.
- **The Docker/Podman driver is the CLI** (`docs/tools/containers.md`
  §10.3a, revised 2026-10-24 while phase 2 was built). `bollard` reaches
  a local socket and a TCP host; it cannot reach an engine inside a WSL
  distribution - where it usually is on Windows - nor one over SSH,
  without first exposing or forwarding a socket. The CLI reaches all
  four transports by prefixing, and `docker` and `podman` accept the
  same `--format '{{json .}}'`, so one parser serves both. `bollard` is
  **deferred, not rejected**: streaming `/events` and `/stats` is the
  one thing the CLI cannot do, so it arrives in phase 4 for the Local
  and Tcp transports, behind the same `Engine` interface. Kubernetes
  stays `kube` + `k8s-openapi`. Typed watches are what make a live pane possible, and
  needing no external binary matches the portable promise. A profile
  may be marked **Use kubectl** as an explicit escape hatch where a
  cluster's auth cannot be satisfied in-process. **Compose and Swarm
  are CLI-only surfaces** and are shelled out to for fidelity, through
  `hs_core::paths::background_command` so no console appears. Docker
  inside WSL reuses the `wsl.exe -d <d> --` prefixing proven in
  `tool_logs::services`.
- **Logs and shells are not rebuilt.** Viewing a container's or pod's
  log opens a **Logs tab** through `OpenRequest` with the follow
  command pre-filled; Exec opens a shell through `hs-term`'s
  `Transport`, as `hs-ssh` does. Containers owns the inventory and the
  verbs, not a second log viewer to fix twice.
- **Applying YAML dry-runs and diffs first**
  (`kubectl apply --dry-run=server`), and is refused on a protected
  environment unless the profile is explicitly not read-only.
- **`hs_ui::table::DataTable` is fixed to scroll before the panes are
  built.** It divides the width it is given and then clips, so a narrow
  pane hides columns unreachably; `tool-db::grid` already has the
  working pattern. S3 and the SFTP pane get the fix too.
- **Unhealthy objects post to `hs_core::problems`**, so a crash loop is
  visible in the dock without watching the pane.

**Alternatives rejected.** A separate container store (a second
credential path and a second ordering that would drift from the first).
A log viewer inside the activity (duplicates `tool-logs`, including its
filters, levels, time strip and assistant). Copying kubeconfig into the
vault by default (stale on re-provisioning, and breaks the `exec`
plugins that resolve relative to the real file). Driving Kubernetes
through `kubectl` as the primary path was considered and kept only as
the escape hatch: it would trade live watches and the portable promise
for auth convenience the `kube` crate largely already provides.

**Consequences.** Kubernetes works without any external binary;
`kubectl`, `helm` and `docker compose` are detected and reported like a
language server when they are wanted, never bundled. Windows container
support is whatever the Windows engine reports; no Hyper-V
management. New assistant prompt buttons need no
migration, because `prompts::resolve` already appends shipped defaults
that a saved list does not mention. Eight phases, each releasable, with
the `DataTable` fix first because nothing is readable without it.

---

## ADR-027 · Queue activity: one driver per broker, pure-Rust clients, RabbitMQ over its management API

**Date** 2026-10-31 · **Status** accepted (built; see
`docs/tools/queue.md`) · **Owner's request**: all five broker kinds in
one phase.

**Context.** Phase L of the depth programme adds a Queue activity for five
broker kinds — RabbitMQ, Kafka, Redis Streams, NATS and MQTT
([docs/tools/queue.md](tools/queue.md)). Each speaks its own protocol, and the
workspace's rules are pure Rust, rustls with the `ring` provider, nothing that
needs a C toolchain at build time, and licences `deny.toml` allows. Kafka has a
further problem: the activity must show consumer-group lag, which needs the
group coordinator's committed offsets.

**Options.**

| Broker | Option | For | Against |
|---|---|---|---|
| RabbitMQ | **management HTTP API through `reqwest`** | already a dependency; it alone lists queues with depth, rates and consumers, exchanges and bindings, and has get (requeue), publish and purge | needs the management plugin, which almost every install has; peek requeues and sets `redelivered` |
| RabbitMQ | `lapin` (AMQP 0-9-1) | consuming is native AMQP | cannot list queues or exchanges — the management API would be needed anyway; a second client for the same broker |
| Kafka | **`rskafka` 0.6** (MIT / Apache-2.0) for topics, partitions, offsets, fetch and produce | pure Rust, `transport-tls` uses rustls, SASL PLAIN / SCRAM / OAUTHBEARER | **no consumer-group API**: `Client` has `list_topics`, `partition_client`, `controller_client`, and a partition client only `produce`, `fetch_records`, `get_offset`, `delete_records` (checked against the 0.6.0 docs, 2026-10-31) |
| Kafka | **`kafka-protocol` 0.18** (MIT / Apache-2.0) for consumer groups | generated messages for `ListGroups`, `DescribeGroups`, `FindCoordinator`, `OffsetFetch`, `ListOffsets` | messages only — no transport; we write the framing, TLS and SASL for those calls |
| Kafka | `rdkafka` | complete, including groups | binds librdkafka (C); rejected by the programme |
| NATS | **`async-nats` 0.50** (Apache-2.0) with `ring` | the official client; JetStream streams, consumers and direct get | MSRV 1.89, inside the workspace's toolchain |
| MQTT | **`rumqttc` 0.25** (Apache-2.0) with `use-rustls-no-provider` | tokio, MQTT 3.1.1 and 5 | `use-rustls` would pull `tokio-rustls/default`, i.e. `aws-lc-rs` and a C build; the no-provider feature plus our `ring` avoids it |
| Redis Streams | **the workspace's `redis` crate**, directly | no new dependency; `XINFO`, `XRANGE`, `XADD`, `XTRIM` | — |
| Redis Streams | `tool-redis`'s client | already written | one tool may not depend on another (docs/03 §2) |

**Decision.** One `Driver` trait in `tool-queue`, one module per kind, the
clients in bold above. RabbitMQ through its management API only; no AMQP
client in this phase. Kafka data through `rskafka`, Kafka consumer groups
through `kafka-protocol` messages on a small client of our own
(`kafka_groups.rs`): `Metadata` for the brokers, `ListGroups` on each,
`FindCoordinator` and `OffsetFetch` per group, over the same TLS and SASL
settings the connection uses.

**Consequences.**
- Four new crates (`rskafka`, `kafka-protocol`, `async-nats`, `rumqttc`) and
  their trees, each to pass `cargo deny`; the CI build grows by their compile
  time. Measured when they land, and recorded here.
- `kafka_groups.rs` is protocol code we own: the size-prefixed framing, the
  request header, API-version negotiation and SASL for four requests. It is the
  riskiest part of the phase and gets its own tests against a live broker.
- A RabbitMQ without the management plugin cannot be browsed at all. The
  connection test says so instead of failing obscurely.
- RabbitMQ peek has the side effect the RabbitMQ UI has (requeued, marked
  redelivered); the spec makes the pane say it.
- The live tail into the Logs activity, if it needs to *consume* from
  RabbitMQ, may later need an AMQP client after all; that would be a new ADR,
  not an amendment to this one.
- *As built (2026-10-31).* `async-nats` is pinned to **0.50**: 0.51 had been
  out five days when the crate was added, inside the two-week wait the
  workspace keeps for new releases. `rskafka` is built without its default
  `lz4` and `zstd` codecs, which bind C libraries; records compressed with
  either cannot be peeked, and the error says so. gzip and snappy (pure Rust)
  are kept. `kafka_groups.rs` negotiates each request's version with
  `ApiVersions` rather than fixing one, because Kafka 4 removed many old
  versions (KIP-896), and caps `OffsetFetch` at v9, the last that names topics
  rather than giving their ids. Its SASL covers PLAIN, SCRAM-SHA-256/512
  (written against RFC 5802 and tested with RFC 7677's example exchange) and
  OAUTHBEARER.
- *As built: no `rumqttc`.* Its latest release (0.25.1) pins
  `rustls-webpki` 0.102, which has five open advisories (RUSTSEC-2026-0049,
  -0098, -0099, -0104, -0382), and the unmaintained `rustls-pemfile`;
  `cargo deny` fails on them. Rather than ignore vulnerability advisories,
  MQTT is a small client of our own (`mqtt_wire.rs`, about 400 lines with its
  tests): CONNECT, SUBSCRIBE, PUBLISH at QoS 0/1/2 and DISCONNECT for 3.1.1
  and 5, over TCP or the workspace's rustls. The Queue activity holds no MQTT
  session between calls, so it needs no reconnect logic, in-flight store or
  keep-alive timer, which is most of what a full client is.

## ADR-028 · Automation activity: REST only, one driver per kind, a shared service credential

**Date** 2026-10-31 · **Status** accepted (built; see
`docs/tools/automation.md`) · **Owner's request**: every kind the
programme names, Automation before Tracker.

**Context.** Phase K adds an Automation activity for six kinds - Jenkins,
TeamCity, GitHub Actions, GitLab CI, Forgejo Actions and AWX (Puppet, in
the programme's list, is deferred: owner, 2026-10-31)
([docs/tools/automation.md](tools/automation.md)). Every one of them has an
HTTP API; none needs a wire protocol of its own. The Tracker activity
(phase N) comes next and talks to the same kind of services with the same
three credential kinds the Queue activity introduced (password, token,
API key).

**Options.**

| Question | Option | For | Against |
|---|---|---|---|
| Clients | **`reqwest` and our own request code per kind** | already in the workspace; each API is a handful of JSON calls; no new dependency to `cargo deny` | we model each API's few types ourselves |
| Clients | the per-service SDK crates (`octocrab`, `gitlab`, `jenkins_api`) | typed | five new dependency trees for a few calls each; several pull `aws-lc-rs` or native TLS; uneven maintenance |
| Credential code | **move it to `hs_core::service_auth`** and use it here and in Tracker | written once, tested once; the fourth activity to need it | the Queue activity has its own copy |
| Credential code | a copy per tool crate | no shared change | three copies of the code that moves secrets |
| Run logs into Logs | **a snapshot through `OpenRequest::Text`**; the tab follows a running log itself | no new cross-tool plumbing | the Logs tab does not keep following |
| Run logs into Logs | a new Logs source fed through `Services` | a live tail in Logs | a registry of log providers in `hs-core`; its own design |

**Decision.** REST through `reqwest`, one module per kind behind one `Driver`
trait, as in ADR-027. The credential fields and their resolution move to
`hs_core::service_auth`; Automation and Tracker use it from the start, and the
Queue activity moves to it when it is next touched (no refactor of working
code in this phase). Logs go to the Logs activity as a snapshot.

**Consequences.**
- No new crate for this phase.
- Six API shapes are ours to keep up with. Each driver is tested against
  recorded responses, and against a live server where one runs here (Jenkins,
  TeamCity and Forgejo in containers); GitLab and AWX are too heavy for
  this machine and are tested against recorded responses only, which
  `TASKS.md` records.

## ADR-029 · Tracker activity: REST per kind, markup converted at the edges, shared HTTP plumbing

**Date** 2026-10-31 · **Status** accepted (built; see
`docs/tools/tracker.md`) · **Owner's request**: every kind the programme
names, after Automation.

**Context.** Phase N adds a Tracker activity for Jira, Redmine, GitHub,
GitLab and Forgejo issues and Confluence pages
([docs/tools/tracker.md](tools/tracker.md)). All have REST APIs; the hard
part is the text: Jira Cloud stores descriptions as Atlassian Document
Format (JSON), Jira Data Center as wiki markup, Redmine as Textile or
Markdown, Confluence as XHTML "storage format". The tab shows and edits
Markdown.

**Options.**

| Question | Option | For | Against |
|---|---|---|---|
| Clients | **`reqwest` and our own calls per kind**, as ADR-028 | no new dependency; each API is a dozen calls | we model the types |
| HTTP plumbing | **move `tool-automation`'s `Http` (credential on each request, refusals in words) to `hs_core::service_http`** | one copy for two activities | a refactor of code shipped the same day |
| HTTP plumbing | copy it into `tool-tracker` | no change to Automation | two copies |
| Markup | **convert at the edges in `markup.rs`, for the subset each format shares with Markdown**, and refuse to write back what it cannot round-trip | edits never silently drop content | rich content (Jira panels, Confluence macros) is read-only |
| Markup | send Markdown and let the server convert | simple | Jira and Confluence do not accept Markdown on their REST APIs |
| Markup | an HTML / ADF library crate | complete | none is maintained for ADF; heavy for what is needed |

**Decision.** REST through `reqwest`, one module per kind behind one
`Driver` trait; `Http` moves to `hs_core::service_http` and both activities
use it. Markup is converted in `markup.rs`: ADF ⇄ Markdown and Confluence
storage ⇄ Markdown for paragraphs, headings, lists, code, links, emphasis and
tables; Jira wiki and Textile → Markdown for reading. An item or page holding
anything else is shown, and edited only with a warning that names what
would be lost (Jira) or not at all (Confluence).

**Consequences.**
- No new crate. The markup converters are ours and are tested both ways.
- Jira and Confluence cannot run here (Atlassian's images need a licence
  key): they are tested against a mock server with answers written from the
  API references; Redmine and Forgejo run in containers; GitHub and GitLab
  are read on public projects.

## ADR-030 · Five more SQL engines: SQL Server, ClickHouse, DuckDB natively; Oracle and DB2 through ODBC

**Date** 2026-11-01 · **Status** accepted (see `docs/tools/database.md`
§4) · **Owner's request** (FEAT-0068, 2026-11-01): Oracle, DB2, SQL Server,
ClickHouse and DuckDB, each tested against a container.

**Context.** ADR-007 put every engine behind `DbSession` and named the
crates; phase C of the depth programme planned SQL Server, ClickHouse and
DuckDB, and left Oracle and DB2 to ODBC. The exe is one static binary that
must stay portable, and every crate must pass `cargo deny` (MIT, Apache,
BSD… only).

**Decision, per engine.**

| Engine | Client | Licence | Why this one | Cost |
|---|---|---|---|---|
| SQL Server | `tiberius` (rustls, TDS 7.3+) | MIT / Apache-2.0 | pure Rust, async, the only maintained TDS client | no statement cancel in TDS through `tiberius`: Cancel runs `KILL <spid>` from a second connection, which ends the session; the tab reconnects on its next statement |
| ClickHouse | its HTTP interface through `reqwest` (already a dependency) | — | no new crate; `default_format=JSONCompactEachRowWithNamesAndTypes` streams one row a line | no transactions; Cancel is `KILL QUERY WHERE query_id = …` |
| DuckDB | `duckdb` with `bundled` | MIT | the engine is embedded, like SQLite; reads CSV and Parquet in place | measured 2026-11-01: the release exe grows from 131.7 MB (v0.113.0) to 171.5 MB with all five engines, nearly all of it DuckDB, and a clean release build of DuckDB's C++ takes about 20 minutes on the CI machine; accepted, because the owner asked for DuckDB in the shipped app |
| Oracle | `odbc-api` + Oracle's ODBC driver (Instant Client) | MIT (the driver is Oracle's, installed by the user) | no pure-Rust Oracle client exists; the OCI crates need Instant Client anyway | the vendor driver must be installed on the machine; the form picks it from the drivers ODBC lists |
| DB2 | `odbc-api` + IBM Data Server Driver for ODBC/CLI | MIT (driver IBM's, installed by the user) | DB2 has no other client | as Oracle |

- **One ODBC session** (`driver::odbc`) serves Oracle and DB2; what differs
  between them - the catalog queries, the identifier rules, the version
  query - is a small dialect table, not a second driver.
- ODBC calls block, so an ODBC session owns a thread of its own and the tab
  talks to it through a channel; the UI thread never waits on it (ADR-013).
- `odbc-api` links the platform's driver manager (`odbc32` on Windows,
  unixODBC elsewhere). The tool crates must still build on Linux and macOS,
  where unixODBC is a build dependency - recorded in the README's
  requirements.

**Consequences.**
- Five `Engine` variants, each answering the same questions the existing
  three do: quoting, statement splitting, the destructive classifier, the
  default schema, DDL, the ER diagram, completion, explain.
- Oracle and DB2 do nothing until their driver is installed; the form says
  which drivers ODBC found and the connection error names the missing one.
- Containers on the bench: `mcr.microsoft.com/mssql/server:2022-latest`,
  `clickhouse/clickhouse-server`, `gvenzl/oracle-free`, `icr.io/db2_community/db2`;
  DuckDB needs none. Each `drivers` test runs only when its `HS_*` variable
  names a server.
- 2026-11-01: SQL Server, ClickHouse, DuckDB and Oracle pass
  `tests/engines.rs`. Db2 does not yet: IBM's driver (v12.1.4 and v11.5.9)
  failed on the test machine for every ODBC client, so the Db2 dialect is
  written but unverified (`docs/GOTCHAS.md`, Databases).

## ADR-031 · fal.ai as an image provider: the REST queue, a model per purpose, inline data URIs

**Date** 2026-11-05 · **Status** accepted (see `docs/tools/graphics.md`,
addendum 2026-11-05) · **Owner's request** (FEAT-0099): fal.ai as an AI
image provider that can generate, edit, enhance, upscale and describe a
picture, with the models fetched from fal.ai and chosen per purpose.

**Context.** ADR-019 gave the app one `Provider` enum behind a
`Capability` (chat or image); the image kinds so far were 1min.AI and the
self-hosted servers. fal.ai is different in shape: an account with a
key, no chat, and a catalogue of thousands of endpoints rather than one
model with modes, each endpoint with its own input schema. The app's
HTTP goes through `reqwest` (no `query` or `multipart` feature), its
long work through `hs_core::jobs`, and no new dependency is wanted for
one provider.

**Decision.**

- **No SDK, no new crate.** The REST surface is enough and is the
  documented one: the queue API on `queue.fal.run` (submit, status,
  result, cancel), the catalogue on `api.fal.ai/v1/models`, and
  `Authorization: Key`. The queue rather than the synchronous `fal.run`
  host, because it is cancellable and a hosted job may queue for
  minutes; `fal.run` is kept out so there is one path to test.
- **One model per purpose**, saved on the provider (`FalModels`), with
  the catalogue filtered per purpose by fal.ai's own `category` and `q`
  parameters. The app does not ship a model list of its own: the
  catalogue changes weekly and every call is billed, so the user picks,
  after the key has passed its test. An empty choice is reported, not
  guessed.
- **Common request spellings sent together.** Endpoints differ in their
  input fields and fal ignores the ones a model lacks, so a body carries
  `image_size` and `aspect_ratio`, `image_url` and `image_urls`,
  `upscale_factor` and `scale`. This is the same bet 1min.AI already
  relies on. Enhance runs the upscaling family at a ratio of 1, so it
  never resizes.
- **Pictures go inline as data URIs.** fal documents base64 data URIs as
  an accepted `image_url` and documents its CDN upload only for the
  SDKs; the Graphics attachment is at most 1024 px, far under the 64 MiB
  body limit. If a model refuses the inline form, an upload through the
  CDN is the next step, not a change of design.
- **The status, result and cancel URLs come from the submit answer**,
  and are built from the endpoint's owner and app only when it has none -
  the full endpoint id answers 405 there.

**Consequences.** `Provider::self_hosted()` is no longer `!chats()`: Fal
is hosted and does not chat, so the three predicates are explicit.
Graphics generations are Jobs with a Stop button for every provider,
which fal.ai honours on the server. The mocks prove the protocol; the
first live run with a real key is the owner's.

## ADR-032 · IDM activity: one provider trait, Keycloak's Admin REST first

**Date** 2026-11-08 · **Status** accepted, built 2026-11-14 (see `docs/tools/idm.md`) ·
**Owner's request** (2026-11-08): *"add IDM as new Activity… For
starter, Keycloak. If provide keycloak admin credentials, can the work
pane resemble keycloak web interface (using APIs, etc)?"*, then
*"continue to plan, document and implement"*.

**Context.** A new activity for identity servers, Keycloak first, with
the others a team is likely to run (Authentik, Zitadel, Okta, Microsoft
Entra ID, plain LDAP) to follow. The owner wants the work pane to feel
like Keycloak's admin console, driven by the server's APIs with admin
credentials. The data is sensitive: client secrets, passwords, sessions
of real people, and changes that lock users out. Realms can hold
hundreds of thousands of users, so nothing may load a whole collection.
The workspace already has the REST plumbing (`hs_core::service_http`,
ADR-029) and the credential kinds (`hs_core::service_auth`, ADR-028).

**Options.**

| Question | Option | For | Against |
|---|---|---|---|
| Shape | **one `tool-idm` activity with an `IdmProvider` trait**; shared screens (realm, users, groups, roles, clients, sessions, events), provider-specific parts behind `Caps` | one rail entry, one Settings page, one UI to learn; a new provider is a module, not an activity | the trait must stay general; products whose model differs (Entra's directory roles, LDAP's lack of sessions) show fewer sections |
| Shape | an activity per product (`tool-keycloak`, `tool-okta` …) | each can mirror its product exactly | five rail entries for one job; the screens, guards and audit written five times |
| Shape | the Browser activity on the admin console, nothing native | everything Keycloak offers, at once | not the app's UI language; no protected-environment guard, no typed confirmations, no audit, no assistant; credentials typed into a web page |
| Keycloak client | **its Admin REST API (`/admin/realms/…`) through `reqwest` and our own calls** | documented and stable across 22-26; no new dependency; the console itself uses it | we model the types (serde, unknown fields ignored) |
| Keycloak client | a Keycloak admin client crate | typed | thin maintenance, generated against one version, its own HTTP stack |
| Keycloak client | the console's internal `ui-ext` endpoints | fewer calls for some pages | undocumented, change between releases |
| Auth | **a confidential client with a service account (client credentials) preferred; the admin's password through `admin-cli` (password grant) as the "admin credentials" the owner named**; an offline token as a third kind | least privilege and no human password for the first; the second is what the owner asked for | the password grant cannot pass OTP and is discouraged by OAuth 2.1 - the form says to prefer a service account |

**Decision.**

- One `tool-idm` crate (rail after Tracker, category Infra) with an
  `IdmProvider` trait (connect and token refresh, server info and
  capabilities, realms, users, groups, roles, clients, sessions, events,
  export) and a `Guarded` wrapper that refuses every write on a
  read-only tab. Keycloak is the first provider, in
  `provider/keycloak/`.
- Keycloak through its **Admin REST API** with `reqwest` via
  `hs_core::service_http` and serde types of our own. Supported: 22-26,
  gated from `GET /admin/serverinfo` (version and features): the
  declarative user profile from 24, sub-group paging from 23,
  organizations from 25 (preview) / 26, fine-grained admin permissions
  v2 from 26.2. Outside the range the tab connects with a warning.
- Tokens from the realm's OpenID Connect token endpoint, held in memory
  only, renewed before expiry (Keycloak's default access token lives
  60 s), one refresh at a time, a 401 retried once after a refresh. The
  secret (client secret, password or offline token) lives in the vault
  as `secret:<ulid>`.
- Server-side paging (`first` / `max`, `briefRepresentation`) and the
  count endpoints everywhere.
- Safety: protected environments open read-only; typed confirmations for
  deleting a user, group, client or role, regenerating a secret and
  logging out a realm; a field-by-field review before a multi-field
  save; HyperStack's own audit log (`idm/audit.jsonl` in the workspace,
  no secret values); secrets masked by default, never logged or given to
  the assistant.
- Anything the activity does not cover (themes, the account console,
  impersonation) opens in the admin console through the Browser activity
  (`OpenRequest::Url`).

**Consequences.**
- No new crate. `reqwest`'s `form` feature is turned on for the token
  request (`serde_urlencoded`, already in `Cargo.lock`); `cargo deny`
  checks it. `hs_core::service_http::Http` gains a per-request bearer
  token and a Verify TLS switch.
- The typed-confirmation modal `tool-queue` draws moves to
  `hs_ui::dialog`, since IDM is its second user.
- Keycloak's API shape is ours to follow across releases: model types
  ignore unknown fields, and the live test (`HS_KEYCLOAK`, the bench's
  `hs-demo` realm and `hs-admin` client) is re-run on each Keycloak the
  bench moves to.
- A vendored Keycloak logo is needed (CR-0079); until then a tinted
  glyph.
- Later providers each need their own ADR only when they bring a new
  protocol or dependency (LDAP will: an LDAP client crate).
- Interacts with ADR-019 (the assistant, told only masked data),
  ADR-026 (the rail order), ADR-028 (credential kinds) and ADR-029 (the
  shared HTTP plumbing).

## ADR-033 · IDM: LDAP and Active Directory through `ldap3`

**Date** 2026-11-19 · **Status** accepted (FEAT-0117, FEAT-0118; see
`docs/tools/idm.md` §4.12) · **Owner's request** (2026-11-08): *"add LDAP
and AD in the list"*; chosen as the next open item on 2026-11-19.

**Context.** The Identity activity's second provider speaks LDAP v3 to any
directory (OpenLDAP, 389 DS / FreeIPA, OpenDJ, Samba AD, Microsoft AD DS),
with an Active Directory mode on top. LDAP is a binary protocol (BER over
TCP, with StartTLS or LDAPS), not REST, so ADR-032's `reqwest` plumbing does
not carry it: the provider needs an LDAP client. Directories hold many
thousands of entries, so every search must page (RFC 2696), and nothing may
block the UI thread.

**Options.**

| Option | For | Against |
|---|---|---|
| **`ldap3` (0.12) on tokio, `tls-rustls-ring`, default features off** | pure Rust, async on the runtime we have; Simple Paged Results, StartTLS, LDAPS, the Password Modify extended operation and `modrdn`; MIT/Apache-2.0; rustls with ring, the TLS stack the workspace already builds | one more crate family (`lber`, `x509-parser` for its rustls verifier hook); its API is search-and-stream, so paging is ours to drive |
| `ldap3` with its default `tls-native` | default features | a second TLS stack (`native-tls`, SChannel on Windows) beside rustls |
| OpenLDAP's `libldap` through FFI | the reference client | a C library to build or ship, against the single static exe (ADR-004) |
| Shelling out to `ldapsearch` / `ldapmodify` | no Rust dependency | not on Windows by default; passwords on command lines; output parsing |

**Decision.**

- `ldap3 = { version = "0.12", default-features = false, features =
  ["tls-rustls-ring"] }` in `[workspace.dependencies]`, used by `tool-idm`
  only, behind `provider/ldap/`. No screen imports it.
- Connections on the tokio runtime (`LdapConnAsync` driven by a spawned
  task); every search uses the Simple Paged Results control with the
  profile's page size; a cancelled page abandons its search.
- TLS: `ldaps://` or StartTLS through rustls with the system roots plus the
  profile's CA File (as Keycloak's, §5.1); Verify TLS off is the same red
  badge. A plain `ldap://` connection never sends a password reset in AD
  mode (`unicodePwd` needs TLS).
- Membership is read by searching groups for the member's DN, so it works
  without the `memberOf` overlay; AD mode adds the in-chain rule
  (`1.2.840.113556.1.4.1941`) for nested groups.

**Consequences.**
- `cargo deny` covers the new crates (`ldap3`, `lber`, `x509-parser` and
  its `asn1-rs` / `der-parser` family); all MIT or Apache-2.0.
- The bench gains `hs-openldap` (`osixia/openldap:1.5.0`, profile `idm`)
  seeded from `bench/seed/data/ldap/seed.ldif`; live tests are gated on
  `HS_LDAP`.
- Kerberos / GSSAPI (Windows integrated sign-in) stays a later step: it
  would turn on `ldap3`'s `gssapi` feature and its own ADR.

## ADR-034 · Analytics activity: one provider trait, Metabase's REST API drawn natively, charts with `egui_plot`

**Date** 2026-11-20 · **Status** accepted, built from FEAT-0126; `egui_plot` 0.36 added by FEAT-0128 (the release for egui 0.35; `cargo deny` passes) (see `docs/tools/analytics.md`) ·
**Owner's request** (2026-11-20): *"add Business Intelligent / Analytic as
new Activity … For starter, i want to add metabase and tableau. If provide
credentials, can the work pane resemble both the activity web interface
(using APIs, etc)?"*, then *"Yes, Metabase first"*.

**Context.** BI servers keep a team's saved questions and dashboards. The
owner wants a tab per server that looks like the product's web interface,
driven by its API with the user's credentials. Metabase's REST API returns
a question's rows together with its chart type and settings, and a
dashboard's grid, so its screens can be drawn natively. Tableau's REST API
returns a view's rendered picture and its summary data; the interactive
chart is drawn by Tableau's servers only. The workspace has no charting
crate: the Logs time strip and Redis sparklines are hand-painted.

**Options.**

| Question | Option | For | Against |
|---|---|---|---|
| Shape | **one `tool-analytics` activity with a `BiProvider` trait**, Metabase and Tableau as modules | one rail entry, one Settings page, one UI; Superset or Power BI later as modules | the trait must stay general; Tableau offers fewer sections |
| Shape | an activity per product | each mirrors its product | two rail entries for one job |
| Shape | the Browser activity on the products' web pages | every feature at once | not the app's UI language; no guards, no Open in Database, no assistant context |
| Metabase client | **its REST API through `hs_core::service_http`** | no new dependency; the web interface uses it | documented as internal: version-gated (§8.3) |
| Charts | **`egui_plot`** (the egui project's plot crate, the release for egui 0.35) for line, area, bar, scatter; pie, gauge, progress and funnel hand-painted | MIT/Apache-2.0, pure Rust, no new rendering stack, follows the theme | its pie and funnel do not exist; a release per egui version to track |
| Charts | `plotters` with an egui backend | many chart kinds | a second drawing model and font stack; the backend crate lags egui |
| Charts | everything hand-painted | no dependency | axes, ticks, zoom and hover written again |
| Tableau charts | **the view's PNG plus its data, and Open Interactive in the Browser activity** (owner, 2026-11-20) | what the API gives; honest | not interactive inside the tab |
| Tableau charts | the Embedding API in a web view inside the tab | interactive | a second embedded browser inside a work pane; the user signs in there anyway |
| More providers | **Power BI Report Server (on-premises), Apache Superset and Grafana** as the fourth to sixth (owner, 2026-11-26); Superset and Grafana run for real on the bench, Power BI Report Server is a mock; **Grafana also feeds Logs** from one connection kind, the client living in `hs-core::grafana` so no tool depends on another | one rail entry; Superset's charts reuse Metabase's drawing; Grafana's data frames serve dashboards and log lines | Power BI Service (cloud) not covered; a .pbix has no server-side picture or data API |
| SAS | **SAS Viya as a third provider** (owner, 2026-11-26): folders and reports as pictures from the Report Images service, CAS tables and a row preview, jobs; read-only | the same trait and screens; Viya's services are REST | licensed, no container: a bench mock; SAS 9.4 BI has no REST surface and is not covered |

**Decision.**

- `tool-analytics`, rail after Database, category Data; the provider trait
  and `Caps` as Identity's (ADR-032). Metabase first (FEAT-0126 to
  FEAT-0130), Tableau second (FEAT-0131).
- Metabase through `/api/…` with an API key (`x-api-key`, v0.49+) or a
  session from `/api/session`; supported v0.48 to current, gated from
  `/api/session/properties`.
- `egui_plot` in `[workspace.dependencies]`, used by `tool-analytics` only
  (since 2026-12-29 by `hs-ui`, whose `chart` draws for Analytics and
  Database, FEAT-0240);
  `cargo deny` before it lands.
- Read-only for both providers (owner, 2026-11-20): no write at all,
  Tableau's extract Refresh Now included.
- Tableau means **Tableau Server** (owner): username and password or a
  Personal Access Token, the REST version read from `/serverinfo`.
- Open in Database picks the saved connection matching the question's
  database (owner); Tableau's interactive views open in the Browser
  activity (owner).

**Consequences.**

- A Metabase dashboard is drawn on its own 24-column grid with its filters;
  displays not drawn (map, pivot, sankey) show their table with Open in
  Browser.
- The bench gains a `metabase` service in a new `bi` profile with the
  bundled Sample Database; live tests are gated on `HS_METABASE`. Tableau
  Server has no container: a mock, and a read-only live test against the
  owner's Server when `HS_TABLEAU` names it.
- With no write, the activity keeps no audit log.

## ADR-035 · ETL activity: Apache Hop alone, its design files drawn as the canvas, and no provider trait

**Date** 2026-11-26 · **Status** proposed (see `docs/tools/etl.md`) ·
**Owner's request** (2026-11-26): *"I plan to add ETL as new Activity …
For starter, i want to add apache airflow, talend, etc. If provide
credentials, can the work pane resemble both the activity web interface
(using APIs, etc)?"*, narrowed over that conversation to *"ditch all,
except hop and nifi"* and then *"ditch nifi, only hop remain"*.

**Context.** The owner asked for an ETL activity whose work pane
resembles each product's own interface. Five products were assessed
against two tests: can the pane be drawn from what the product exposes,
and can it be tested here.

- **Talend** — Open Studio was retired on 31 January 2024 and never had a
  server API; Talend Administration Center and Qlik Talend Cloud are
  licensed with no container, and the Studio design canvas is not
  reachable from any API.
- **Pentaho** — its community edition has been withdrawn, leaving no
  testable path.
- **Airbyte** — its public API returns only aggregate job figures;
  per-stream statistics, attempt logs and stream configuration need the
  internal Config API, and its OSS deployment left Docker Compose for a
  `kind` cluster, which the bench is not built for.
- **NiFi** — the best API of the five: `PositionDTO` gives each node's
  `x`/`y`, `ConnectionDTO` gives `source`, `destination`,
  `selectedRelationships` and `bends`, the status snapshots give live
  per-component figures, and `DtoFactory.SENSITIVE_VALUE_MASK` masks
  sensitive properties. Dropped for scope; its model — continuous flow
  with no runs — also shares least with any other product.
- **Airflow** — a good API, but DAG → runs → log → trigger → cancel maps
  almost one-to-one onto `tool-automation`'s `Driver` trait, so it
  belongs there rather than in a new activity.
- **Apache Hop** — Apache-2.0, actively released (2.20.0 on 2 November
  2026), an official container, and the one product of the five whose
  **design format is open and carries each node's own coordinates**.

**Decision.**

- **Apache Hop alone**, as an activity (`tool-etl`, id `etl`, category
  Data, rail after Analytics), depth-programme phase R.
- **No provider trait.** One product needs no abstraction (CLAUDE.md §2,
  `.claude/rules/rust.md`): the parsers, the graph and the pages are
  Hop's. `BiProvider` and `IdmProvider` each span two backends that are
  asked the same questions; a single product spans nothing. If a second
  ETL product is ever added, the trait is extracted then, from two
  working implementations. The crate keeps the domain name `tool-etl`
  (as `tool-redis` does for one product) so adding one later is
  additive.
- **The canvas is rebuilt from the file**, not laid out and not fetched:
  `.hpl` carries `<transform>` with `<GUI><xloc>`/`<yloc>` and `<order>`
  hops; `.hwf` carries `<actions><action>` with the coordinates on the
  action and `<hops><hop>` with `enabled`, `evaluation` and
  `unconditional`. One `FlowGraph` model and one renderer; each file kind
  converts into it.
- **`hs-diagram` and `roxmltree` as dependencies.** `hs-diagram`'s
  `model` (its `Edge::via` is already a waypoint list), `layout_approx`
  for files with missing coordinates, `export::svg` for Export SVG, and
  its kind colours. `hs-diagram` is not on `.claude/rules/rust.md`'s
  list of crates a tool may depend on; `tool-db` and `tool-graphics`
  already depend on it, and this ADR records the dependency and amends
  that list. It has **no egui painter** — `tool-db`'s ERD goes
  `model` → `layout_approx` → `export::svg` — so the interactive
  canvas's painting, hit-testing, pan, zoom and keyboard navigation are
  new code in `tool-etl`.
- **Files only in phase 1**, with no server and no credential (owner).
  Hop Server is phase 2. This keeps phase 1 off Hop's weakest surface:
  the released manual documents the older `/hop/...` web services, which
  a Hop developer has said were never designed to be used without Hop
  GUI or Hop Run, while the `/hop/api/v1/` JSON API appears only in the
  pre-release manual.
- **Read-only, entirely** (owner). Nothing is ever written to a `.hpl`,
  a `.hwf`, a metadata file or `project-config.json`.
- **Hop's stored passwords are never decoded.** `metadata/rdbms/*.json`
  holds the prefix `Encrypted ` followed by hex, produced by
  `HopTwoWayPasswordEncoder` and reversible by design. The value is
  never decoded, never shown, never cached, and is redacted from logs
  and errors on the pattern `Encrypted\s+[0-9a-fA-F]{8,}` — the same one
  Hop's own `CredentialRedactor` uses. **Open in Database** passes
  engine, host, port and database to match a saved `db` connection and
  an `OpenRequest` carrying that connection's id, never a credential.

**Consequences.**

- Phase 1 needs **no bench container**: the fixtures are Hop's own
  sample `.hpl`/`.hwf` files, vendored with their ASF headers. Phase 2
  adds `apache/hop` to a new `etl` profile, started on demand, with
  `HS_HOP` gating the live test.
- The activity's value rests on the file formats, which are stable and
  open, rather than on Hop Server's older web services.
- Hop's own environments map onto HyperStack's environment tiers in
  phase 2, so a Hop `prod` environment takes the protected-environment
  guard before any run verb exists.
- `hop-import` converts Pentaho / Kettle `.ktr` and `.kjb` into Hop's
  format, so a PDI shop gets partial coverage if they run the import
  themselves; reading those formats directly is not planned.
- With no write, the activity keeps no audit log.

## ADR-036 · NTLM sign-in for HTTP services, with negotiate-auth and a two-request handshake

**Date** 2026-11-30 · **Status** accepted (owner: "i want ntlm") ·
**Owner's request** (2026-11-30): finish FEAT-0137's unbuilt sign-in by adding NTLM.

**Context.** Power BI Report Server and most on-premises Microsoft HTTP
services offer Basic only when an administrator enables it; their default is
Negotiate and NTLM. FEAT-0137 shipped Basic alone, and the ledger holds the
item open for that reason. NTLM is a three-message challenge/response bound to
a connection (MS-NLMP §3.1.5), so it cannot be a header computed before the
first request: the client must send a Type 1 message, read the server's Type 2
challenge from WWW-Authenticate, and answer with Type 3.

**Decision.**

- **negotiate-auth 0.4** (MIT OR Apache-2.0) does the NTLMv2 state machine and
  the SPNEGO wrapping, with no I/O of its own. It brings md4/aes, which the
  cargo deny pass accepts (the same licences the tree already carries).
- **Auth::Ntlm { user, password }** joins service_auth; the user is
  DOMAIN\user or user@domain as it was typed. Credential's auth kind ntlm
  resolves to it, and the password still comes from the vault.
- **Http::send drives the handshake** when the auth is NTLM: it clones the
  request builder (RequestBuilder::try_clone), sends it with the Type 1 header,
  and on a 401 with an NTLM challenge sends the clone with Type 3. The body is
  sent twice; the read-only providers that use NTLM issue GETs, so nothing is
  written twice. A Basic-only server that ignores the handshake keeps its
  ordinary 401 sentence.
- **Only NTLM.** (2026-11-30, later the same day: the owner dropped SSPI
  from scope, so no further ADR follows; docs/tools/analytics.md §10.11.)
  The current Windows user (SSPI) was a separate decision and
  a separate ADR: it needs the operating system's credentials, which is why it
  is not part of this client. The ledger keeps that half open.

**Consequences.**

- A Power BI (or any) profile can sign in against a default-configured Report
  Server without touching its Basic setting.
- The bench mock learns the same three-message dance (accepting any Type 3), so
  HS_POWERBIRS_NTLM exercises the client end to end without a domain.
- No server certificate name is checked against the SPN: the crate's NTLMv2
  path needs no SPN, and Kerberos stays out of scope.
- A service that insists on Extended Protection with channel binding will
  refuse NTLM over plain HTTP; TLS with tls-server-end-point is what the crate
  offers, and the profile's CA/TLS settings already reach it.

## ADR-037 · Colour emoji everywhere, from two bundled emoji fonts painted over the text

**Date** 2026-11-30 · **Status** accepted (owner: "allow also emoji icon can
have color", then "add both; twemoji and noto color. Those emoji will reflect
in editor, markdown, scratchpad, terminal, data field, etc", scope
"Everywhere text is drawn") · **Ledger** FEAT-0147.

**Context.** egui 0.35 cannot draw a colour glyph. `epaint` takes a glyph's
outline from the font (`skrifa`), fills it in white with `vello_cpu` and
stores that coverage in the font atlas; the text colour then tints it
(`epaint/src/text/font.rs`). A COLR, SVG or bitmap emoji font is therefore
drawn as one flat shape, or not at all, and emoji in HyperStack are the
single-colour outlines of the bundled `NotoEmoji-Regular`. No font setting
can change that. The owner wants emoji in colour, in two styles, in every
place text is drawn.

**Decision.**

- **Two emoji fonts are bundled**, beside the three text fonts in
  `assets/fonts/`: **Twemoji** (Mozilla's COLR build; the graphics are
  CC-BY 4.0, so an attribution line goes in About and the README) and
  **Noto Color Emoji** (Google's, SIL OFL 1.1, like the text fonts). Fonts
  rather than thousands of loose pictures: one file each, and the font's
  own tables say which sequence is which picture.
- **One place paints them: an egui plugin's `output_hook`** (`hs_ui::emoji`),
  which is handed every shape of the frame before the backend sees it. It
  walks the text shapes, finds the glyphs that are emoji, makes the
  outline glyph under each transparent, and adds a textured rectangle with
  the colour picture at the same place and clip. Nothing is written per
  surface: the editor, the terminal, tables, form fields, labels and
  rendered Markdown all draw text through these shapes, so all of them
  follow.
- **The pictures are rasterised from the bundled font on demand** at the
  size they are drawn, and packed into one atlas texture (1024 x 1024), so
  every emoji of a frame shares a texture and the meshes batch. **Only an
  emoji that is on screen gets a picture**: a text field's galley holds its
  whole document, and making a picture for each emoji of a long one would
  stall the frame and overfill the atlas. What is remembered per galley is
  where each emoji is and which glyph it is, not a place in the atlas. A
  full atlas is emptied and built again, at most once every 120 frames;
  until then an emoji with no room keeps its outline, and the text it is
  in is drawn exactly as it came, so an emoji is never a hole and the
  window never redraws for ever. `skrifa` reads the font: Twemoji's
  colour layers (COLR version 0, each an outline in one palette colour,
  filled with `tiny-skia`) and Noto's PNG strikes (decoded and scaled with
  `image`, premultiplied first so no dark fringe forms). `harfrust`, the
  shaper egui's own layout uses, applies the font's substitution tables,
  which is what says that a flag, a skin tone or a joined family is one
  glyph. `skrifa` and `harfrust` are already in the tree through `epaint`
  and `tiny-skia` through `resvg`; they become direct dependencies of
  `hs-ui` at the versions the tree already pins, so nothing new is
  downloaded or audited. (`vello_cpu`, first written here, is what epaint
  fills its own glyphs with; `tiny-skia` does the same job behind an API
  this code base already knows.)
- **What counts as an emoji** follows Unicode: a pictograph is one by
  itself; an older text symbol (a check mark, a heart, an arrow, a warning
  sign) only when U+FE0F follows it. Colouring those unasked would repaint
  a terminal's own ticks and arrows.
- **A setting chooses the style:** Settings → Appearance → *Emoji*:
  **Twemoji**, **Noto Color**, or **Single Colour** (today's outlines, and
  the fallback for an emoji the chosen font lacks). **Noto Color is the
  default** (owner, 2026-11-30: "default to noto color").
- **Sequences** (a flag, a skin tone, a keycap, a family joined with
  zero-width joiners) are one picture when the chosen font has one glyph
  for the whole; otherwise each joined part is drawn by itself. egui keeps
  one glyph per character, so the picture is centred over the characters
  it replaces and their width is left as it was laid out.

**Consequences.**

- The exe grows by the two fonts: 1,474,284 bytes (Twemoji) and
  10,730,124 bytes (Noto Color Emoji). If that is too much the Noto file
  can be dropped without touching the code path.
- Work is done every frame for text that holds emoji and none for text
  that does not; the cache bounds the textures. The item measures a
  terminal full of emoji before it is called done.
- An emoji keeps its own colours whatever the text colour, so it no longer
  dims with muted text or reddens in an error line. That is the point of
  the change, and it is the one visible difference outside the emoji
  themselves.
- Copy, selection, the caret and width are untouched: the text and its
  layout are egui's own, only the paint over each emoji changes.
- If a later egui draws colour glyphs itself, the plugin is removed and
  the two fonts move into the ordinary font fallback list.

## ADR-038 · An Email activity for SMTP catchers, five products behind one provider trait

**Date** 2026-12-01 · **Status** accepted (owner: "plan to add Email
activity where user can read email from mailpit, mailcatcher, etc.";
then the scope: all five products, delete and mark read, a text preview
with Open in Browser, the rail after Queue) · **Ledger** FEAT-0148 to
FEAT-0152 · **Spec** `docs/tools/email.md`.

**Context.** A developer's application "sends" mail to a local SMTP
catcher, and reading it means leaving for the catcher's web page. Five
catchers are in common use, each with its own HTTP API, read from their
own documentation and source on 2026-12-01: Mailpit (`/api/v1`, OpenAPI,
search syntax, read flag, tags, v1.34.1 of 2026-11-30), MailCatcher
(unversioned, lists everything, no search, no read flag), MailHog (v1
and v2, an undecoded MIME body, no release since 2020), smtp4dev
(`/api`, mailboxes and folders, read flag) and Inbucket (`/api/v1`, per
mailbox only, cannot list its mailboxes). All five list, read, give
HTML, text and raw source, download attachments, delete one and all,
and push new mail; nothing else is common.

**Decision.**

- **A new activity, `tool-email`** (id `email`, category Infra, the rail
  after Queue, depth-programme phase S), one tab per server.
- **A provider trait, `MailProvider`, from the first item.** ETL has
  none because it has one product (ADR-035); five products with five
  APIs is what a trait is for. The trait's required half is what all
  five share; the rest is a capability table (`Caps`) - paging, search,
  the read flag, parsed Cc and Bcc, tags, mailboxes, a version, a
  rendered-HTML address - and a verb a server lacks is drawn disabled
  with the reason. Mailpit is built first.
- **It reads catchers, not mailboxes.** No IMAP, POP3 or hosted service;
  no compose, reply, release or relay. What it may change is to delete
  messages and to mark them read or unread (owner), each guarded, and
  refused on a protected environment until Allow Writes.
- **HTML is not rendered in the activity.** HyperStack has no HTML
  renderer. The message's HTML is shown as sanitised text, its links and
  its source; **Open in Browser** opens the server's own rendering in
  the Browser activity through an `OpenRequest`. The preview therefore
  never fetches a remote image or runs a script.
- **Polling before push.** Live re-lists on a timer. The five push
  channels are five wire formats - two websockets with their own event
  shapes, an EventSource, a SignalR hub and one its vendor calls
  unofficial - and one list call on a timer does the same job. Push is a
  later item.
- **Mail is treated as private.** A caught message can hold a reset
  link or a one-time code: nothing of a message is logged or cached on
  disk, and the AI context carries header facts only, a body only while
  the user has turned Share Body with AI on for that message.
- **Two additions to shared code.** The API Client's `strip_tags` moves
  from `tool-api` to `hs-core`, since two tools now need it and a tool
  may not depend on another. And a **MIME decoder** is needed - MailHog
  returns an undecoded body, and every product's raw source is MIME -
  for which a parsing crate is added with FEAT-0151, the first code that
  uses it, after `cargo deny` has passed on its licence and advisories.
  The crate is chosen then, not named here: a dependency nothing uses
  fails the gate, and its advisories are a fact of the day it is added.

**Consequences.**

- Five connection kinds (`mailpit`, `mailcatcher`, `mailhog`,
  `smtp4dev`, `inbucket`) and a Settings → Email page; credentials
  through `hs_core::service_auth` (none by default, basic auth, and a
  token or an API key for a catcher behind a gateway).
- A new `mail` profile in the bench: five small containers and a seed
  script, with `HS_MAILPIT`, `HS_MAILCATCHER`, `HS_MAILHOG`,
  `HS_SMTP4DEV` and `HS_INBUCKET` for the live tests.
- Reading a message in Mailpit marks it read on the server by Mailpit's
  own design, so "read-only" on a protected Mailpit is not quite free of
  effect; the tab says so once.
- A server with basic auth is answered by the Browser's own sign-in
  prompt on Open in Browser: the password is never put in a URL.
- Release and Send Test Email, which Mailpit, MailHog and smtp4dev
  offer, stay out until the owner asks: one wrong click on Release
  delivers test mail to real people.

**Addendum 2026-12-04 (FEAT-0151): the MIME decoder is `mail-parser`.**
`mail-parser` 1.0.4 (Stalwart Labs, Apache-2.0 OR MIT), with its
`full_encoding` feature so the legacy charsets (Shift_JIS, ISO-2022-JP,
GB18030 …) decode through `encoding_rs`, which the tree already had. It
is pure Rust (no OpenSSL, no C), parses multipart bodies, encoded words,
attachment names and Content-IDs, and is lenient with broken mail, which
is what a catcher holds. `cargo tree -p mail-parser` showed three crates
new to the lock - `mail-parser`, `encodify` 1.0.3 and the `hashify` 0.3.2
proc-macro - the rest (`encoding_rs`, `memchr`, `simdutf8`, `syn`)
already present; `cargo deny check` passed (advisories, bans, licences,
sources). `mailparse` was the alternative: it needs `charset` and
`quoted_printable` and gives no part tree, so attachments and inline
images would have been walked by hand. The parser's own conversions
(text from HTML, HTML from text) are not used: `mime.rs` takes the parts
the message has, and the screens derive and say so themselves.

## ADR-039 · QR codes in Devtools: the `qrcode` encoder with its renderers off, and `rqrr` as a test-only decoder

**Date** 2026-12-01 (written up 2026-12-02) · **Status** accepted ·
**Ledger** FEAT-0155 · **Spec** `docs/tools/devtools.md` (addendum
2026-12-01).

**Context.** The owner asked for a "QR Code generator for different
type" in Devtools. Making a QR code is Reed-Solomon coding, masking and
format bits: a standard, not something to write again here. Nothing in
the workspace did it. A test that only compares a picture with itself
proves nothing about whether a phone reads the code.

**Decision.**

- **`qrcode` 0.14 encodes, with `default-features = false`.** Its
  `image` and `svg` renderers are off: the tab takes the matrix of
  modules and draws it itself, on screen through egui and to PNG and SVG
  through code that sets the quiet zone and the module size, black on
  white. No second copy of an image crate comes in through it.
- **`rqrr` 0.11 is a dev-dependency of `tool-devtools` only**, also with
  default features off. It is an independent decoder: the tests render a
  code, hand the pixels to `rqrr`, and assert that the text that comes
  back is the text that went in, for every kind the tab makes (text,
  URL, Wi-Fi, contact, email, SMS, phone, place). It is not in the
  shipped exe.
- Both passed `cargo deny check` (licences and advisories) on the day
  they were added; the gate runs it on every batch since.
- In the same batch `sqlformat`, already in the workspace for Database →
  Prettify, became a dependency of `hs-core` (`hs_core::fmt`), so the
  Database activity and Devtools → Format lay SQL out with the same code
  and neither tool depends on the other. No new crate came with that.

**Consequences.**

- A QR code is made locally and nothing is sent anywhere; a typed Wi-Fi
  password is never saved with the tab's state.
- If `qrcode` is ever replaced, the round-trip tests through `rqrr` say
  whether the replacement still makes codes that scan.

## ADR-040 · Cassandra and ScyllaDB through the `scylla` driver, TLS through the workspace's own rustls configuration

**Date** 2026-12-04 · **Status** accepted · **Ledger** FEAT-0172 (with
FEAT-0173 and FEAT-0174 built on it) · **Spec** `docs/tools/nosql.md`
(*Cassandra / ScyllaDB*).

**Context.** Depth phase I opens Apache Cassandra (3.11 and later) and
ScyllaDB in the NoSQL activity. Both speak CQL over the native binary
protocol, which neither `reqwest` nor any crate in the workspace speaks.
ADR-008b named `scylla` for it; the driver criteria on record are those
of ADR-027, ADR-030 and ADR-033 - pure Rust, rustls with the **ring**
provider, no C toolchain at build time (the exe is `+crt-static`,
ADR-004), and every crate passing `cargo deny`.

**Options.**

| Option | For | Against |
|---|---|---|
| **`scylla` 1.10, `default-features = false`, feature `rustls-023`** | pure Rust on tokio; the driver ScyllaDB maintains, which also tests against Cassandra; paging by paging state (`query_single_page` / `PagingState`), cluster metadata (keyspaces, tables, partition and clustering keys), datacenter-aware load balancing; MIT or Apache-2.0; TLS opt-in, taking the application's own `rustls::ClientConfig` | a large crate family (four crates of its own); its `rustls` dependency line does not turn rustls's default features off |
| `scylla` with `openssl-010` | the driver's other TLS backend | OpenSSL: a C library to build or ship, against the single static exe |
| `cdrs-tokio` | pure Rust, async | a community driver with no database vendor behind it, where `scylla` is maintained by ScyllaDB and already named by ADR-008b; nothing this phase needs that `scylla` lacks (judged from the documentation; no build was tried) |
| The DataStax C/C++ driver (`cassandra-cpp` bindings) | the reference client | a C++ library and its libuv to build or ship, and a C toolchain at build time |

**Decision.**

- `scylla = { version = "1.10", default-features = false, features =
  ["rustls-023"] }` in `[workspace.dependencies]`, used by `tool-nosql`
  only, behind `cassandra.rs`. No screen imports it. `openssl-010` is
  never enabled; the value features (`chrono-04`, `num-bigint-04`,
  `bigdecimal-04`) are left to FEAT-0173, which maps the CQL types.
- **TLS goes through `hs_core::tls::client_config`** - ring named
  explicitly with `builder_with_provider`, the platform's roots plus the
  profile's CA file - and the `Arc<ClientConfig>` becomes the driver's
  `TlsContext`. The driver's source has no `get_default`,
  `install_default` or `ClientConfig::builder()` call, so nothing asks
  for a process-default provider and the double-provider panic of
  GOTCHAS ("mysql_async + rustls") cannot happen on this path; a unit
  test builds the context both ways, and the live test runs TLS against
  a plaintext port and gets a sentence back.
- The configuration is built inside the connect future, on the runtime,
  because it reads the CA file (GOTCHAS, "Building an HTTP client reads
  the CA file").
- ScyllaDB is the same connection kind, `cassandra`: it is told apart at
  connect by `system.versions`, a table only ScyllaDB has, and named in
  Test Connection's line.

**What the checks showed (2026-12-04).**

- `Cargo.lock` gained six packages and moved no version: `scylla`
  1.10.0, `scylla-cql` 3.0.0, `scylla-cql-core` 1.10.0, `scylla-macros`
  1.10.0, `lz4_flex` 0.14.2 (pure-Rust LZ4, its one dependency
  `twox-hash` already present - so this LZ4 is not the C codec the
  Kafka crates were trimmed of) and a second `rand_pcg` (0.9.0 beside
  0.10.2).
- `cargo deny check`: licences, bans and sources ok with no new
  exception; advisories reported only `pin-project-lite` 0.2.17 as
  yanked, which is not from this crate (the lock diff does not touch it)
  and fails the same way on `main` at 513d550.
- `cargo tree -i openssl-sys`: no such package. `cargo tree -p
  tool-nosql -i aws-lc-rs` and `-i ring`: the same two providers as
  before (both were already in `tool-nosql`'s tree through `reqwest`,
  `mongodb` and `hs-core`), with `scylla` as one more dependent of
  `rustls` and `tokio-rustls`; rustls's `aws_lc_rs` feature was already
  on through `reqwest`, so the driver's default features add no provider.
- Cost: the first `cargo check -p tool-nosql` with the crate took 47 s,
  the first `cargo test -p tool-nosql` build 311 s (`-j 4`, this
  machine).

**Consequences.**

- The driver queries each node at the address the node advertises
  (`broadcast_rpc_address`), not at the contact point it was found
  through. A node in a container advertises its container address: the
  session opens and every query then fails. The connect error names the
  advertised addresses when they are not the contact points, and the
  server has to advertise an address this machine reaches (found on the
  bench, whose node advertises `172.19.0.9`).
- The tab's runner had no cancel; FEAT-0173 added one for its reads (the
  tree, a page, Count, Indexes), and FEAT-0174 is to use it for a
  statement in flight. FEAT-0173 added no `scylla` feature: CQL values
  are mapped from `CqlValue` by the tool's own code (dates through
  `hs_ui::datefield`, decimals and varints from their bytes), so
  `chrono-04`, `num-bigint-04` and `bigdecimal-04` stay off.

## ADR-041 · The API Client's cookie jar: reqwest's cookie hook with `cookie_store`, stored as one vault entry per environment

**Date** 2026-12-26 · **Status** accepted · **Ledger** FEAT-0202 ·
**Spec** `docs/tools/api-client.md` (the cookie jar addendum).

**Context.** The API Client is to keep the cookies responses set and
send them with later requests they match, per workspace and
environment, across restarts, with no value in plaintext on disk
(docs/06). A send follows redirects inside `reqwest`, so a cookie set by
a redirect's response is never seen by the code that sent the request.

**Options.**

| Option | For | Against |
|---|---|---|
| **`reqwest`'s `cookies` feature with our own `CookieStore` provider over the `cookie_store` crate** | the client asks the jar on every hop, so a redirect's cookie is kept and sent on to where it leads; `cookie_store` is the RFC 6265 matching `reqwest`'s own default jar uses (domain, path, Secure, expiry) and reads and writes JSON; MIT or Apache-2.0 | three crates new to the tree (`cookie_store`, `publicsuffix`, `psl-types`); feature unification turns `cookies` on for every `reqwest` in the build |
| `reqwest`'s default jar (`cookie_store(true)`) | no code of ours | it cannot be listed, cleared or saved: no manager, nothing across a restart |
| Our own matching, adding `Cookie` before a send and reading `Set-Cookie` after it | no new crate | it never sees a redirect hop, and it is the RFC's matching rules written again |

**Decision.**

- `cookie_store = "0.22"` in `[workspace.dependencies]`, the version
  `reqwest` 0.13 itself depends on, so one copy is built; `tool-api`
  alone names it and turns `reqwest`'s `cookies` feature on. A client
  sends and keeps cookies only when it was built with a provider, and
  only the API Client's clients are (`tool_api::client::build`); every
  other `reqwest` client in the app behaves as before.
- `tool_api::cookies::Jar` implements `reqwest::cookie::CookieStore`.
  There is one per workspace and environment, and it is part of the
  `ClientSpec` (the spec's proxy addendum), so requests of one
  environment share a client and a jar.
- **Storage is the vault.** `cookie_store`'s JSON of the persistent,
  unexpired cookies is one vault entry per jar; the workspace's
  `api/cookies.json` maps environment to `secret:<ulid>`. It is written
  after a send and once after a run, only when it differs from what was
  last written, and never while the vault is locked.
- No public suffix list is loaded (`publicsuffix` comes with
  `cookie_store`'s defaults, which `reqwest` asks for): a response may
  set a cookie for a public suffix such as `com`. The jar belongs to
  one user's own requests in one environment, so the cross-site
  tracking that the list prevents in a browser does not arise; the
  Cookies tab shows every cookie and its domain.

**Checked.** `cargo deny check` with the three crates: advisories, bans,
licences and sources ok (2026-12-26). `cargo tree -i cookie_store`:
`reqwest` and `tool-api` only.

**Consequences.**

- A cookie without an expiry is not stored and ends with the app, as in
  a browser: a sign-in that rests on one is made again after a restart.
- Deleting an environment leaves its jar's vault entry behind.
- The order of the cookies in a `Cookie` header is not fixed (the jar is
  a hash map); tests compare them sorted.

## ADR-042 · Client certificates in the API Client: `p12-keystore` for PKCS#12 and `pkcs8` for encrypted keys

**Date** 2026-12-26 · **Status** accepted · **Ledger** FEAT-0203 ·
**Spec** `docs/tools/api-client.md` (the certificates addendum).

**Context.** `reqwest` on rustls takes an identity as unencrypted PEM.
Client certificates are handed out as PKCS#12 files or as PEM with an
encrypted key, so both have to be opened first, with no C toolchain
(ADR-004) and every crate passing `cargo deny`.

**Options.**

| Option | For | Against |
|---|---|---|
| **`p12-keystore` 0.4 and `pkcs8` 0.11 with `encryption`** | pure Rust; reads both what OpenSSL 3 writes and the older RC2/3DES files; `pkcs8` was already in the tree through `russh`; MIT or Apache-2.0 | six crates new to the tree, two of them (`cms`, `pkcs12`) release candidates |
| `reqwest`'s `native-tls` identity | opens PKCS#12 itself | a second TLS stack in the exe, and OpenSSL on Linux |
| PEM only, asking the user to convert | no new crate | the file most people are given does not work |

**Decision.** `tool_api::tls` opens the files and hands `reqwest` one PEM
text. Both crates are used there only. The old PEM encryption
(`Proc-Type: 4,ENCRYPTED`) is refused with the command that converts it:
its key derivation is MD5, and reading it would need more code or a
crate for a format OpenSSL itself no longer writes by default.

**Checked.** `cargo deny check`: advisories, bans, licences and sources
ok (2026-12-26). Unit tests open every form `openssl` 3.5 wrote,
`-legacy` included; a socket test runs them against a rustls server that
requires a certificate.

**Consequences.** New in the lock file: `p12-keystore`, `pkcs12`, `cms`,
`x509-cert` 0.3, `der_derive` 0.8, `rc2`. The two release candidates are
to be moved to their releases when those come.

## ADR-043 · Tree-sitter in the editor: the grammars' own crates, our own walk of the tree

**Date** 2026-12-27 · **Status** accepted · **Ledger** FEAT-0216 ·
**Spec** `docs/tools/editor.md` §4.4. Carries out what ADR-005 left for
later.

**Context.** `syntect` colours a line at a time by regular expressions.
Folding, and colours that tell a call from a field, need the text's
structure. The owner picked thirteen languages (2026-12-26): Rust, Java,
JavaScript, TypeScript, Python, Go, SQL, JSON, YAML, TOML, HTML, CSS and
Bash.

**Options.**

| Option | For | Against |
|---|---|---|
| **`tree-sitter` 0.27 with each grammar's crate, asking the tree for the lines in sight** | an edit re-parses only its surroundings (0.6 ms in a 6,000-line Rust file, 2 ms in 36,000 lines, optimised build here); the same tree serves folding | C code, built by the `cc` the build already uses; a larger exe |
| `tree-sitter-highlight` on top | embedded languages and local names done for us | it works through the whole file on every edit |
| Grammars as WASM files | nothing in the exe until used | a WASM runtime in the exe, and files beside a portable app |
| `syntect` alone | nothing new | no structure, so no folding by syntax |

**Decision.**

- `hs-editor` alone depends on them. `highlight::Colours` is the trait;
  `highlight::colours(language)` gives the tree's highlighter where there
  is a grammar and `syntect`'s, unchanged, everywhere else.
- The queries are the ones the crates ship. Where one names two things
  for the same text the later rule wins. A few rules are added after them
  in `syntax.rs`, where a crate's general rule comes last and would win
  (Go and Python method calls, Rust constants) or a thing had no name of
  its own (the keys of JSON, YAML and TOML, the quotes in HTML).
- One table maps a capture to a scope of the bundled themes; a test fails
  when a grammar uses a name that is not in it.
- A grammar and its query are made on first use, in the parse's thread.

**Checked.** Licences: all MIT; `cargo deny check` ok (2026-12-27). Size,
the debug build here: +20 MB on 218 MB. SQL is 13.5 MB of it, TypeScript
with TSX 3.2 MB, the other eleven and the library 7 MB together before
linking. The owner asked for SQL by name, so it stays; leaving it to
`syntect` is the one change that would win most of the size back.

**Consequences.** New in the lock file: `tree-sitter`,
`tree-sitter-language`, `streaming-iterator` and the thirteen grammars. A
grammar's update can rename its nodes or captures: the tests open every
query and look at the colours of a keyword, a string and a comment.

## ADR-044 · The API Client's mock server: `hyper` used directly

**Date** 2026-12-28 · **Status** accepted · **Ledger** FEAT-0226 ·
**Spec** `docs/tools/api-client.md` §13.

**Context.** The mock server answers any path from a table that is made
while the app runs, over plain HTTP/1.1, on the app's own runtime, and has
to stop when it is told to.

**Options.**

| Option | For | Against |
|---|---|---|
| **`hyper` 1 with `hyper-util` and `http-body-util`** | all three are in the lock file through `reqwest`, at the same versions; the accept loop is ours, so Stop drops the listener and every connection | the accept loop, the body limit and the matching are written here |
| `axum` | routing, extractors, limits | its router is built from routes known when it is compiled; ours are data, ranked by rules of our own, so the router would be bypassed |
| Our own HTTP over `tokio` | no feature added | parsing HTTP by hand for a server other programs talk to |

**Decision.** `tool_api::mock` uses `hyper`'s HTTP/1 server with the tokio
adapter of `hyper-util`, and `http-body-util` for the body and its limit.
HTTP/2 and TLS are left out.

**Checked.** `cargo deny check` ok (2026-12-28). New in the
lock file: `httpdate`, which writes the `Date` header (MIT or Apache-2.0).

**Consequences.** The app listens on one more port, only while a mock is
started and on 127.0.0.1 unless the user says otherwise (docs/06).

## ADR-045 · gRPC: `prost-reflect` and `protox` over the app's `reqwest`

**Date** 2026-12-28 · **Status** accepted · **Ledger** FEAT-0227 ·
**Spec** `docs/tools/api-client.md` §12.

**Context.** The API Client calls services it learns of while it runs, so
no code can be generated for their messages. A call has to use what the
other requests use: the host's client certificate and authority, the
authentication, the proxy rules. `.proto` files have to be read on a
machine without `protoc`.

**Options for the call.**

| Option | For | Against |
|---|---|---|
| **The app's `reqwest` client**, with the five-byte frames and the status read here | nothing new for the transport; certificates, sign-in and the client cache apply as they are; its response body hands over the trailers | about 150 lines of framing and status here; no client streaming yet |
| `tonic` | the known client; streaming both ways, compression | a second HTTP stack with its own TLS setup, to which certificates, authorities and proxies would have to be carried over a second time; a codec of our own is still needed for messages without generated code |

**Options for the messages.** `prost-reflect` has descriptors, dynamic
messages and protobuf's JSON mapping, and `protox` compiles `.proto` files
to the same descriptors in Rust. `protobuf` with `protobuf-json-mapping`
does the first; its parser is meant for build scripts. Calling `protoc`
would need it installed.

**Decision.** `tool_api::grpc` sends over `reqwest` with HTTP/2 only
(`ClientSpec::http2`), and uses `prost`, `prost-reflect` (feature `serde`)
and `protox`.

**Checked.** `cargo deny check` ok (2026-12-28). All are MIT or Apache-2.0
and pure Rust, so the build stays static on MSVC and needs nothing on
Linux and macOS, where it has not been built here.

**Consequences.** New in the lock file: `prost`, `prost-derive`,
`prost-types`, `prost-reflect`, `protox`, `protox-parse`, `logos` with its
two macro crates, `miette` with its own, and a second `unicode-width`.
Client streaming, when it is asked for, needs a request body that is
written as it goes, which `reqwest` has.

## ADR-046 · A mail's own HTML is drawn in a locked web view of its own

**Date** 2026-12-30 · **Status** accepted (owner: "Build it, all blocked")
· **Ledger** FEAT-0241 · **Spec** `docs/tools/email.md`, addendum of that
day.

**Context.** How a mail looks at a phone's width cannot be told from
cleaned text. egui draws no HTML, and a mail is a page by a stranger: it
may hold scripts, forms, pictures that report it was opened, and links
with tokens.

| Option | For | Against |
|---|---|---|
| **A second WebView2 view, locked** | the engine is there already (ADR-021); no new dependency; its rendering is what many readers see | a browser process more while it is open; Windows only |
| A view of the Browser activity | nothing new | shares cookies, scripts and network with the pages of the web |
| An HTML renderer in Rust | the same on every platform | a new crate family, and not how a mail reader draws a mail |

**Decision.** `hyperstack::mail_view` owns one `wry` view with its own
profile folder, private mode, no scripts and a browser process without a
network. The page is served from memory by a scheme of our own, with a
policy header that allows only its own styles and pictures.
`tool_email::width` holds the policy, so it is tested on every platform.

**Consequences.** Remote pictures are never in this view. Three layers
each stop what the others miss; none may be loosened without the owner.
