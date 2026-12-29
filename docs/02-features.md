# 02 — Feature catalogue

**Status:** draft · **Last updated:** 2026-11-06

Priorities: **P0** = must ship in v1.0 · **P1** = first releases after 1.0 ·
**P2** = planned, not scheduled · **Idea** = worth keeping, not committed.
Effort: **S** = a day or two · **M** = about a week · **L** = several weeks.
"(requested)" marks features from the original brief; everything else is a
suggestion.

## 1. Workspace shell

| Feature | Priority | Effort | Notes |
|---|---|---|---|
| Multi-tab, **multi-row** tab space that wraps instead of scrolling (requested) | P0 | M | Same behaviour as Eden Explorer's strip (reference: its `compute_tab_layout` / `tab_row_count`), written fresh; min tab width and tab gap configurable |
| Tab = one tool instance; mixed tools in one strip | P0 | M | See `Tool` trait in architecture |
| **Launcher** page on new tab: tool grid, recent items, pinned connections | P0 | S | Where the user picks what to do |
| ~~Split panes (vertical/horizontal), drag tab into a split~~ | Dropped | — | Built, then removed on 2026-10-23: it spanned activities, could not take a chosen tab, and went unused (docs/04 §2.4) |
| Pin tabs, close others / left / right, duplicate, reorder by drag | P0 | S | Same semantics as Eden Explorer |
| **Tab groups** (saved named sets) and **workspaces** (whole layout + environment) | P0 | M | Workspace restores on launch |
| Colour-coded **environment banner** per tab and per workspace | P0 | S | Red border for production, read-only badge |
| Command palette (Ctrl+Shift+P) with tool-provided commands | P0 | M | Provider-based; includes "connect to…", "open recent…", "switch environment…" |
| Global quick-open (Ctrl+P): files, connections, saved queries, requests | P0 | M | Fuzzy ranking shared with palette |
| Bottom dock: Output, Jobs, Problems, Terminal | P0 | M | Collapsible, per-workspace |
| Left activity rail: tool icons + per-tool sidebar (project tree, schema, collections, hosts, buckets) | P0 | M | |
| Jobs panel: every background task with progress, cancel, log | P0 | M | Transfers, long queries, pushes, uploads |
| Notifications / toasts with history | P0 | S | Done: the title-bar bell opens the retained history |
| **Home tab**: pinned dashboard first in every workspace (get-started cards, workspaces, tools, recent tabs, pinned connections, keys) | P0 | S | Done 2026-10-15; replaced the Welcome tab |
| Theme **mode** System / Dark / Light with a dark and a light scheme, persisted across restarts (Windows 10 included) | P0 | S | Done 2026-10-15 (ADR-022) |
| Activity rail: tool order and optional labels under the icons; sidebar toggle and Settings at the bottom | P1 | S | Done 2026-10-15 |
| **Accessibility**: Read Aloud through the OS voice (title-bar button lists what the active tab can read), reduce motion | P1 | S | Done 2026-10-15 |
| **Snip** (tab or window to PNG and clipboard) and **Print…** (HTML export of code, Markdown, query and result, console, listing, response; opens in the browser for paper/PDF) | P1 | S | Done 2026-10-15 |
| Settings and shortcuts **export/import** as one bundle, master password required, providers merged by id | P1 | S | Done 2026-10-15 |
| Workspace settings page: rename, logo, compare environments with another workspace and copy the missing ones | P1 | S | Done 2026-10-15 |
| Settings window with categories, search, import/export | P0 | M | |
| Themes: dark/light, prebuilt, custom palette editor, live preview | P0 | M | |
| Rebindable shortcuts with a shortcuts page | P0 | S | TOML keymap |
| i18n with Fluent, OS-locale detection | P0 | S | Start with `en` |
| **Portable by default** (requested): all settings and data in `HyperStackData/` beside the executable, no registry, no `%APPDATA%`; read-only location detection with fallback; "Reset all data" = delete folder | P0 | S | See ADR-017 |
| **In-app updates** (requested): Settings → Updates shows the installed version (SemVer + git sha + build date + channel), checks the forge for a newer release (daily, switchable), shows release notes, downloads with progress, verifies size + sha256 + Ed25519-signed manifest, installs by rename-and-relaunch leaving `HyperStackData/` untouched, keeps the previous executable for a one-click revert, "install from file" for offline machines | P0 | M | See [09](09-ci-cd-and-updates.md) |
| Stable and beta update channels; "security" releases notify with a toast | P1 | S | |
| `--version`, `--self-test`, `--data-dir`, `--finish-update` command-line flags | P0 | S | CI smoke test and updater depend on them |
| Drag and drop between tools (file → editor, file → SFTP, result → request) | P1 | M | |
| Detach tab to its own OS window | Deferred | L | egui viewports. Not needed beside the other tab features (owner, 2026-12-29) |
| Session audit log of commands run (local only) (built 2026-12-28, FEAT-0228: writes and destructive commands) | P2 | M | Useful for DBAs and SREs |
| Material icons inside each activity's work pane, switched on per activity in Settings → Appearance | P1 | S | Done 2026-11-02 (FEAT-0084) |
| Keys that turn the tabs and the activities: Ctrl+Tab / Ctrl+Shift+Tab over the tabs of the activity in front, Alt+PageDown / Alt+PageUp over the rail (Home, the workspace's visible activities, Settings), all rebindable | P1 | S | Done 2026-12-02 (FEAT-0158); Alt+Tab is the operating system's own |
| A **stall watch**: the shell times every call it makes into a tool on the UI thread and logs one that holds the window for 100 ms or more, by name | P1 | S | Done 2026-12-02 (FEAT-0160); the holds it finds are bug items (v0.14.0, v0.15.0) |
| The status bar says what is loading: the running job's title, its percentage where the job reports one, and how many more are running | P1 | S | Done 2026-12-02 (FEAT-0160) |

## 2. Code editor (requested) — [spec](tools/editor.md)

| Feature | Priority | Effort |
|---|---|---|
| Rope-based buffer, multi-cursor, undo/redo, large-file safe | P0 | L |
| Syntax highlighting (tree-sitter for thirteen languages, syntect for the rest) for ~40 languages incl. SQL, YAML, TOML, Dockerfile, HCL, shell, Rust, TS/JS, Python, Go, Java, C# | P0 | M |
| Find / replace with regex, in file and in project | P0 | M |
| Project tree (local folder) with file watch | P0 | M |
| Open/save over SFTP and S3 transparently | P0 | M |
| Auto-indent, bracket matching, comment toggle, line ops, column selection | P0 | M |
| Encoding and line-ending detection and conversion | P0 | S |
| Minimap (done, FEAT-0218), word wrap, rulers, whitespace rendering | P1 | S |
| Markdown preview with Mermaid flowcharts and sequence diagrams rendered natively | P1 | M |
| Tree-sitter for better highlighting (done, FEAT-0216), folding (done, FEAT-0217), structural selection | P1 | L |
| Snippets with tab stops, the language server's and one's own (FEAT-0219); an external formatter per language and Format on Save (FEAT-0220) | P1 | M |
| Diff editor (two-way, and three-way for merges) | P1 | L |
| LSP client: completion, hover, diagnostics with a Problems panel, go to definition, references, rename, formatting; servers installed by the user, any stdio server configurable per language (done 2026-10-15, `hs-lsp`) | P1 | L |
| Debugger: DAP client with breakpoints, stepping, variables, call stack and console; CodeLLDB/lldb-dap/GDB, debugpy, delve, netcoredbg installed by the user; `.hyperstack/debug.json` and `.vscode/launch.json` (done 2026-10-16, `hs-dap`) | P1 | L |
| Hex editor mode | P2 | M |

## 3. Database client (requested) — [spec](tools/database.md)

| Feature | Priority | Effort |
|---|---|---|
| Drivers: SQLite, PostgreSQL, MySQL/MariaDB | P0 | L |
| Driver: SQL Server (tiberius) — done 2026-11-01 (depth phase C, FEAT-0068) | P1 | M |
| Drivers: ClickHouse, DuckDB, Oracle (via ODBC) — done 2026-11-01 (FEAT-0068); Db2 through ODBC is built but not yet verified against a server | P2 | M–L |
| Redis and document/NoSQL stores: see their own tools below (sections 3b, 3d) | — | — |
| Schema browser: databases, schemas, tables, views, columns, indexes, foreign keys, routines | P0 | M |
| SQL editor with keyword/table/column completion, multi-statement, run selection | P0 | M |
| Result grid: virtualised, sortable, filterable, copy as CSV/JSON/Markdown/INSERT, cell viewer for JSON/blob/long text | P0 | M |
| Inline editing with generated statements and preview before commit — done 2026-10-30 (depth phase B); double-click a cell to edit, and each query tab keeps its own results, 2026-11-05 (FEAT-0096) | P1 | M |
| Explain / explain analyze with visual plan tree — done 2026-10-30 (depth phase B) | P1 | M |
| Export (CSV, JSON, SQL, Excel) and import (CSV) with column mapping — done 2026-10-30 (depth phase B) | P1 | M |
| Query history and saved queries per connection, parameterised with `{{var}}` | P0 | S |
| Transactions toggle (auto-commit off), read-only connections | P0 | S |
| Destructive statement guard (UPDATE/DELETE without WHERE, DROP, TRUNCATE) naming the environment | P0 | S |
| SSH tunnel for any connection (reuses SSH tool) | P0 | M |
| ER diagram, DDL generation, schema compare, data compare — done 2026-10-31 (depth phase H) | P2 | L |
| Table designer: Design Table… / New Table… open a tab with columns, indexes and foreign keys as a form, the ALTER or CREATE script per engine underneath, what the engine cannot do in place refused in the script, Apply through the guarded run path — done 2026-11-06 (FEAT-0103, app v0.127.0). Schema- and database-level DDL from the tree: create, rename and drop a schema or a database per engine, a Databases group on PostgreSQL and SQL Server, the statement shown before it runs — done 2026-12-06 (FEAT-0104) | P1 | M |

## 3b. Redis cache viewer (requested) — [spec](tools/redis.md)

| Feature | Priority | Effort | Notes |
|---|---|---|---|
| Connections: standalone, TLS, ACL users, Sentinel, Cluster; SSH tunnel; import from `redis://` URI | P0 | M | standalone/TLS/ACL/tunnel/URI done 2026-10-16; Sentinel and Cluster stored, not opened |
| Key browser: `SCAN`-based lazy tree grouped by delimiter (`user:123:session` → `user` › `123`), per-db selector, pattern filter, key count estimate | P0 | M | done 2026-10-16 |
| Type-aware value viewers and editors: string (JSON/text/hex/MessagePack decode), hash, list, set, sorted set, stream, HyperLogLog, bitmap | P0 | L | done 2026-10-16 for string (JSON/text/hex/gzip), hash, list, set, sorted set and stream reads; HyperLogLog, bitmap and MessagePack pending |
| TTL display with countdown, set/persist TTL, rename, delete, copy key, duplicate | P0 | S | done 2026-10-16 (duplicate pending) |
| Memory usage per key (`MEMORY USAGE`), encoding, idle time, big-key finder (sampled) | P1 | M | big-key finder done 2026-10-30 (depth phase A) |
| Command console with completion and history (RESP2/RESP3), raw command tab | P0 | M | done 2026-10-16; completion from `COMMAND DOCS` pending |
| Pub/Sub subscriber and publisher tab | P1 | S | done 2026-10-30 (depth phase A) |
| Stream viewer with consumer groups, pending entries, ack | P1 | M | groups, consumers, entries and pending done 2026-10-30 (depth phase A); ack pending |
| Server info dashboard: memory, clients, hit rate, ops/sec, keyspace, replication, slowlog, `CLIENT LIST` | P1 | M | done 2026-10-30 (depth phase A) |
| Real-time `MONITOR` tail with filter (guarded: warns about production impact) | P1 | S | |
| Bulk operations: delete by pattern (SCAN + UNLINK batches, dry run first), export/import keys as JSON or RDB-like dump | P1 | M | delete / expire / persist / rename-prefix by pattern with a preview done 2026-10-30 (depth phase A); export/import pending |
| Lua script runner, `EVAL` with keys/args | P2 | S | |
| Guards: `FLUSHALL`/`FLUSHDB`/`KEYS *` blocked on protected environments; `SCAN` always preferred over `KEYS` | P0 | S | |

## 3c. Log tail viewer (requested) — [spec](tools/logs.md)

| Feature | Priority | Effort |
|---|---|---|
| Sources: local file, remote file over SSH (`tail -F` or SFTP range reads), Docker container logs, Kubernetes pod logs, `journalctl`, Windows Event Log, command stdout — done (local, SSH and command 2026-10-22; Docker and Kubernetes 2026-10-24; journald and Event Log 2026-10-30, depth phase D) | P0 (local, SSH) / P1 (others) | L |
| Live tail with follow, pause, scroll-lock indicator, "new lines" badge, auto-reconnect after rotation (`tail -F` semantics, inode change detection) | P0 | M |
| Large-file engine: open multi-GB files by index, backward paging, no full load | P0 | L |
| Filters: include/exclude text, regex, level, time range; multiple filter chips combined; highlight rules with colours | P0 | M |
| Format detection: plain, JSON lines, logfmt, syslog, Apache/Nginx combined, Java/.NET stack traces (multi-line grouping) | P0 | M |
| Structured view for JSON/logfmt: columns from fields, pin fields, expand record, copy as JSON | P0 | M |
| Level colouring (TRACE…FATAL), timestamp normalisation to local or UTC, relative time | P0 | S |
| Multi-source merge: tail several hosts/containers into one timeline, source colour tag (e.g. web-01 + web-02) — done 2026-10-30 (depth phase D) | P1 | M |
| Bookmarks, "jump to time", find (Ctrl+F) with match count, context lines | P0 | S |
| Statistics: lines per level per minute sparkline, top messages, error rate — done 2026-10-30 (depth phase D) | P1 | M |
| Save filtered output, copy selection, open line's file:line in editor if path detected | P1 | S |
| Alerts: pattern seen → toast / sound / badge on tab (e.g. "ERROR" appears) — done 2026-10-30 (depth phase D) | P1 | S |
| Saved log sources and filter presets per environment | P0 | S |
| A web server's log files as a source (owner's request, 2026-12-02): the server's folders in a browse column, a file's tail by a byte-range request, Follow and Load Older; a record's JSON trailer as its fields, for every source — built 2026-12-03 (FEAT-0161), not yet tried on the owner's server | P2 | M |

## 3d. NoSQL / document database client (requested) — [spec](tools/nosql.md)

| Feature | Priority | Effort | Notes |
|---|---|---|---|
| MongoDB: connection (URI, SRV, replica set, TLS, auth sources, Atlas), SSH tunnel | P0 | M | done 2026-10-16; SRV keeps the URI form, Atlas untested |
| MongoDB: databases › collections tree with counts, indexes, validators, stats | P0 | M | tree, counts and indexes done 2026-10-16; validators and stats pending |
| Document browser: paged results as tree / table (auto-flattened) / raw JSON, filter + projection + sort form, aggregation pipeline editor with stage-by-stage preview | P0 | L | done 2026-10-16; the pipeline runs whole rather than stage by stage |
| Document editing: edit as JSON (Extended JSON v2 with type preservation), insert, duplicate, delete, bulk update via query (dry-run count), field-level edit in tree | P0 | M | edit, insert, delete and a dry-run delete-many done 2026-10-16; duplicate, bulk update and field-level edit pending |
| Index management (create/drop, TTL, unique, text, compound), explain plan for find/aggregate | P1 | M | |
| Schema inference: sample documents → field names, types, frequency; export as JSON Schema | P1 | M | |
| Import/export: JSON, JSON lines, CSV (mongoimport-compatible), copy collection between connections/environments (streamed) | P1 | M | |
| CouchDB / PouchDB-compatible: databases, documents with `_rev` conflict handling, Mango queries, views (design docs, map/reduce), attachments, replication status | P0 (browse/edit) / P1 (views, replication) | L | databases, `_rev` conflicts, Mango and bulk delete done 2026-10-16; views, attachments and replication pending |
| Elasticsearch / OpenSearch: indices, mappings, aliases, Query DSL editor with completion, hits as table/tree, `_cat` dashboards, index lifecycle | P1 | L | built 2026-12-04 as the Search tab (FEAT-0169, [tools/elk.md](tools/elk.md) §6): indices with their health, mappings, aliases, lifecycle, a Query DSL body and a Lucene quick bar, hits as table / tree / JSON with Load More, aggregations; completion in the body editor pending; OpenSearch untested here; with it Open in Kibana and Saved Objects (FEAT-0170) and the cluster health card on the dashboard (FEAT-0171) |
| DynamoDB (AWS and DynamoDB Local): tables, scan/query builder with key conditions, item editor, GSI/LSI listing, PartiQL console | P1 | L | |
| Cassandra / ScyllaDB: keyspaces, tables, CQL console with completion, paged results | P2 | L | built 2026-12-04 (FEAT-0172 to FEAT-0174, [tools/nosql.md](tools/nosql.md) *Cassandra / ScyllaDB*): the connection, keyspaces → tables → rows paged by state, reviewed writes, Count, Indexes, the CQL console with completion and a statement classifier; Cassandra 5.0.9 on the bench; ScyllaDB untested |
| Firestore (service account), Cosmos DB (Mongo/SQL APIs), Neo4j (Cypher) | Idea | L | |
| Common: saved queries per connection, history, result export, "send to API client / editor", protected-environment guards (no `drop`, `deleteMany({})`, `DELETE /_all`) | P0 | S–M | guards done 2026-10-16; saved queries, history and export pending |

## 4. API client (requested) — [spec](tools/api-client.md)

| Feature | Priority | Effort |
|---|---|---|
| REST: methods, params, headers, body (JSON/form/multipart/raw/binary), auth (basic, bearer, API key, OAuth2 flows, AWS SigV4, digest) | P0 | L |
| Collections and folders saved as files; environments and variables with `{{var}}` | P0 | M |
| Response viewer: pretty/raw/preview, headers, cookies, timing waterfall, size | P0 | M |
| History, duplicate, "copy as curl", import from curl | P0 | S |
| Import Postman v2.1, Insomnia, Bruno, OpenAPI 3; export OpenAPI/Postman | P0 | M | Postman v2.1 collections and environments import, Postman export: done 2026-10-15; OpenAPI export: FEAT-0225, 2026-12-28 |
| JavaScript pre-request and test scripts with the `pm` API, collection libraries, snippets | P1 | L | Done 2026-10-15 (ADR-020) |
| Tests/assertions per request (status, JSON path, header, time) without a script; the scripts themselves are the JavaScript row above (ADR-020 replaced Rhai) | P1 | L | The Assertions table: FEAT-0199, built 2026-12-26 |
| Collection runner with data files and a report (built 2026-12-26, FEAT-0200; the command-line `hyperstack run` is not) | P1 | M |
| WebSocket and Server-Sent Events client | P1 | M |
| GraphQL with schema introspection and query completion | P1 | M |
| gRPC with reflection or .proto import (built 2026-12-28, FEAT-0227: unary and server streaming) | P2 | L |
| Mock server from a collection or OpenAPI spec (built 2026-12-28, FEAT-0226) | P2 | M |
| Cookie jar, proxy settings, client certificates, TLS inspection | P1 | M |

## 5. SSH + SFTP (requested) — [spec](tools/ssh-sftp.md)

| Feature | Priority | Effort |
|---|---|---|
| Host profiles: password, key, agent, jump hosts, import `~/.ssh/config` | P0 | M |
| Shell tab with full terminal emulation (reuse `hs-term`) | P0 | M |
| SFTP pane: dual-pane local/remote, drag transfer, queue with progress, resume | P0 | L |
| Edit remote file in editor, save back; permissions dialog (chmod/chown) | P0 | M |
| Host key verification and known hosts (OpenSSH format, stored in `HyperStackData/`) | P0 | S |
| Port forwarding (local, remote, dynamic/SOCKS) managed in Jobs — local forwards in a Tunnels pane, saved per profile and started with the connection, done 2026-10-30 (depth phase E), named 2026-11-05 (FEAT-0098); remote and dynamic pending | P1 | M |
| Multiple shells per host, broadcast input to several hosts — done 2026-10-30 (depth phase E) | P1 | M |
| Server monitor widget: CPU, memory, disk, load, top processes via SSH — done 2026-10-30 (depth phase E) | P1 | M |
| Snippets / saved commands, sudo password prompt handling | P1 | S |
| Mosh / serial / telnet | Idea | M |

## 6. S3 browser (requested) — [spec](tools/s3.md)

| Feature | Priority | Effort |
|---|---|---|
| Profiles for AWS, MinIO, Cloudflare R2, Backblaze B2, DigitalOcean Spaces, Wasabi (any SigV4 endpoint); import AWS credentials file | P0 | S |
| Bucket list, prefix navigation, virtualised listing with paging, search by prefix — the folder column is a tree that expands in place, 2026-11-05 (FEAT-0097) | P0 | M |
| Upload/download (multipart, resume), delete, copy/move, rename, folder create | P0 | M |
| Object details: metadata, tags, storage class, ETag, versions — done 2026-10-30 (depth phase F) | P1 | M |
| Presigned URL generator, public URL, copy ARN/URI | P0 | S |
| Edit small objects in the editor and save back | P0 | S |
| Sync folder ↔ prefix (dry run first), bucket policy / CORS viewer — done 2026-10-30 (depth phase F) | P1 | M |
| Lifecycle rules viewer, bucket size estimate | P2 | M |
| Azure Blob and Google Cloud Storage drivers behind the same object-store trait | P2 | L |

## 7. Git (requested) — [spec](tools/git.md)

| Feature | Priority | Effort |
|---|---|---|
| Status, stage/unstage (file and hunk), commit with message templates and sign-off — done in the editor 2026-10-12/18 and in the Git activity 2026-10-29 | P0 | M |
| Diff viewer (side by side / inline) using the editor engine — done 2026-10-12 (editor); the Git activity draws its own inline diff with per-hunk verbs 2026-10-29 | P0 | M |
| Branches: create, checkout, rename, delete; stash list — done 2026-10-18 (editor), 2026-10-29 (activity: tree, menus, panels) | P0 | M |
| Fetch, pull, push with upstream tracking and credential helper integration — done 2026-10-18; the activity hands a vault token to git through a one-command credential helper 2026-10-29 | P0 | M |
| Merge with conflict list; conflict resolution in the three-way editor — a block-by-block picker 2026-10-18 (editor) and 2026-10-29 (activity, with the Continue / Skip / Abort bar), the three-way editor in both 2026-12-27 (FEAT-0221) | P1 | L |
| Log graph with search, blame, file history — done 2026-10-29 in the Git activity (`hs_git::graph` lanes, `hs_git::blame`, File History) | P1 | M |
| Rebase (interactive list), cherry-pick, revert, tags — rebase, interactive rebase, cherry-pick and tags done 2026-10-18 (editor) / 2026-10-29 (activity); revert pending | P1 | M |
| **Git activity** (owner's request 2026-10-29, [spec](tools/git-activity.md)): rail entry after Editor, dashboard with figures, saved repositories per workspace with uploaded icons, SourceTree work pane, Git Flow start/finish from plain git, hosts (Fetch Project for GitHub / GitLab / Forgejo / Gitea / Bitbucket, Clone and Save as a Job, credential Test, avatars as icons), AI Assistant with git prompt buttons, a palette command per verb — done in six phases 2026-10-29/30 (v0.98–v0.103) | P0 | L |
| Submodules, worktrees, LFS awareness | P2 | M |
| **Git hosts** (owner's request 2026-11-05): a tab per host with its repositories (anonymous credentials list public ones), the Files view (read, edit, add, rename, delete, upload, a branch picker), shallow clones, clone into a folder the user picks registered as an Editor project, a Saved Hosts card and Add Host on the dashboard — done 2026-11-05/06 (FEAT-0100 to FEAT-0102, CR-0053, CR-0056) | P1 | L |
| GitHub / GitLab / Forgejo integration: PRs, issues, CI status (token in the vault) — project listing, clone and avatars done 2026-10-29; PRs, issues and CI status in a Forge section of a repository's tree (lists, Create Pull Request, Create Issue, Check Out, the head commit's checks) — built 2026-12-03 (FEAT-0162 to FEAT-0166, depth phase J), on-screen checks of the row menus open | P2 | L |

## 8. Terminal (suggested) — [spec](tools/terminal.md)

| Feature | Priority | Effort |
|---|---|---|
| Local shells: PowerShell, cmd, Git Bash, WSL, bash/zsh/fish; profiles | P0 | M |
| Terminal grid shared with SSH (alacritty_terminal), true colour, scrollback, search, selection, clickable links | P0 | M |
| Tabs, "open terminal here" from project tree / SFTP / Git | P0 | S |
| Task runner: detect `package.json` scripts, `Cargo.toml`, `Makefile`, `justfile`, `docker-compose.yml` and run with one click | P1 | M |
| Command history search across sessions | P2 | S |

## 9. Containers (suggested) — [spec](tools/containers.md)

| Feature | Priority | Effort |
|---|---|---|
| Docker/Podman: containers, images, volumes, networks; start/stop/logs/exec/inspect — done 2026-10-24 (the Container activity, ADR-026) | P1 | L |
| Compose projects: up/down/logs per service — done 2026-10-24, with Swarm | P1 | M |
| Kubernetes: contexts, namespaces, pods, logs, exec, port-forward, describe, apply YAML — done 2026-10-24 (apply with a dry-run diff) | P2 | L |
| Remote Docker over SSH — done 2026-10-24 | P1 | S |

## 9b. Browser (requested) — [spec](tools/browser.md)

| Feature | Priority | Effort |
|---|---|---|
| Multi-row page tabs, address bar with search fallback, back/forward/reload/home, zoom — done 2026-10-15 | P1 | M |
| Ad and tracker blocking (navigation blocklist + cosmetic hiding), per-page JavaScript switch, forced dark rendering — done | P1 | M |
| Inspect (developer tools), Print, Clear Browsing Data — done | P1 | S |
| Pages restored per workspace; Shift+click on a terminal link opens it here — done | P1 | S |
| Favourites (a per-workspace tree with folders and a bar) and saved logins whose secrets live in the vault, with Fill in Password — done | P1 | M |
| Ctrl+T and Ctrl+N open a new page and Ctrl+Tab / Ctrl+Shift+Tab turn the pages, also while a web page has the keyboard — done 2026-12-02 (FEAT-0159) | P1 | S |
| Platforms other than Windows (webkit2gtk / WKWebView through `wry`) | P2 | M |

## 9c. Graphics (requested) — [spec](tools/graphics.md)

| Feature | Priority | Effort |
|---|---|---|
| Open pictures from the editor tree or a dialog; view with zoom on a checkerboard — done 2026-10-15 | P1 | S |
| Resize, scale, extend canvas, crop, rotate, flip; brightness, contrast, hue, saturation, grayscale, invert, blur, sharpen — as a removable operation list — done 2026-10-15 | P1 | M |
| Convert between PNG, JPEG, WebP, BMP, GIF, ICO; multi-size ICO export; icon frame extraction — done 2026-10-15 | P1 | S |
| Review-only AI assistant on the picture's metadata and operations — done 2026-10-15 | P1 | S |
| AI enhancement/outpainting through a provider — generation, editing and enhancement done 2026-10-22 (1min.AI and self-hosted servers) and 2026-11-05 (fal.ai); outpainting pending | P2 | M |
| fal.ai as a hosted image provider: a key in the vault, Test Connection, Fetch Models per purpose (generate, edit, enhance, upscale, describe) from fal.ai's catalogue, one chosen model per purpose on the provider; the Graphics form runs each as a cancellable Job through fal.ai's queue, and Describe turns the picture into text (FEAT-0099, ADR-031, 2026-11-05) | P1 | M |
| Graphics activity: permanent dashboard home tab, sidebar with Image / Icon / Diagram Editor / Diagram Generator and a scrollable Recent section, right-click menus, drafts kept in Recent (R1) — done 2026-10-19 | P1 | M |
| Separate Image and Icon tabs: in-pane settings left, preview right; icon colour-key transparency with an eyedropper and tolerance; image → icon (R1) — done 2026-10-19 | P1 | M |
| Diagram Editor: flowchart and architecture, shapes, connectors, labels, align, grid/snap, undo/redo, zoom/pan, save/open `.hdiag`, drafts, PNG/SVG/PDF export, templates, Mermaid flowchart import (R1) — done 2026-10-20 except the Mermaid flowchart import | P1 | L |
| Diagram Generator: prompt + examples + preview, existing AI providers, offline templates, semantic IR, validation/repair, open in editor, export (R1) — done 2026-10-20 | P1 | L |
| AI assistant with four quick actions and More Suggestions in all four Graphics tools, review-only (R1) — done 2026-10-20 | P1 | M |
| Diagram types: ERD and sequence, with the editor and generator support (R2) — done 2026-10-22 | P1 | L |
| Archify JSON import and draw.io XML import (plain and compressed, first page) (R2) — done 2026-10-20; a page picker for multi-page draw.io files 2026-10-22 | P1 | L |
| `.diagram.json` alias of `.hdiag`, schema migration (R2) — done | P1 | S |

## 9d. Automation (owner's request, 2026-10-30) — [spec](tools/automation.md)

| Feature | Priority | Effort |
|---|---|---|
| Activity shell: rail entry, dashboard, saved servers, Settings → Automation, credentials as password, token or API key in the vault — done 2026-10-31 (depth phase K, FEAT-0077) | P1 | M |
| Jenkins, TeamCity, GitHub Actions, GitLab CI and Forgejo Actions: jobs or workflows with their last run, run with parameters, the log followed, open in Logs or the Browser, guarded cancel — done 2026-10-31 (FEAT-0078 to FEAT-0082); TeamCity verified against a live server 2026-11-06 | P1 | L |
| AWX / Ansible Automation Platform: job templates, survey and extra vars, launch, cancel, stdout — built 2026-10-31 (FEAT-0083), checked against a mock server only (AWX cannot run here) | P1 | M |
| Puppet: PuppetDB nodes, reports and their logs; a deploy through the Puppet Enterprise orchestrator — done 2026-11-05 (FEAT-0092) | P1 | M |
| Fields the server fills (a ref picker on the Run form) and a run's log laid out in steps — done 2026-11-05 (FEAT-0095) | P1 | S |

## 9e. Queue (owner's request, 2026-10-30) — [spec](tools/queue.md)

| Feature | Priority | Effort |
|---|---|---|
| Activity shell: rail entry, dashboard, saved brokers, Settings → Queue, credentials as password, token or API key in the vault, read-only and protected guards — done 2026-10-31 (depth phase L, FEAT-0069) | P1 | M |
| RabbitMQ through the management API: queues per vhost with rates, peek with requeue, publish, exchanges and bindings, guarded purge and delete — done 2026-10-31 (FEAT-0070) | P1 | M |
| Kafka: topics with partitions and offsets, peek, publish by partition or key, purge, consumer groups with lag per partition; SASL PLAIN and SCRAM verified 2026-11-06, TLS and OAUTHBEARER built but not run against a broker (FEAT-0071, FEAT-0072) | P1 | L |
| Redis Streams, NATS JetStream and MQTT 3.1.1 / 5: list, peek, publish, guarded purge — done 2026-10-31 (FEAT-0073 to FEAT-0075) | P1 | M |
| Live tail into the Logs activity; an "explain this backlog" assistant | P2 | M |

## 9f. Tracker (owner's request, 2026-10-30) — [spec](tools/tracker.md)

| Feature | Priority | Effort |
|---|---|---|
| Activity shell: rail entry, dashboard, saved trackers, Settings → Tracker, credentials as password, token or API key in the vault — done 2026-10-31 (depth phase N, FEAT-0085) | P1 | M |
| Redmine, GitHub Issues, GitLab Issues and Forgejo Issues: query, item pane rendered as Markdown, edit with a review, change status, comment, create — done 2026-10-31 (FEAT-0087 to FEAT-0090) | P1 | L |
| Jira (Cloud v3, Data Center v2) and Confluence (Cloud v2, Data Center v1): JQL / CQL, ADF, wiki and storage format as Markdown, transitions, page tree and publish — built 2026-10-31 (FEAT-0086, FEAT-0091), checked against a mock server only (they need a licence key) | P1 | L |
| Server-fed Assignee and Priority pickers and a Due Date calendar — done 2026-11-05 (FEAT-0095) | P1 | S |
| AI assistant: Summarise This Ticket, Draft a Reply, Suggest a Status — done 2026-10-31 | P1 | S |

## 9g. Identity (owner's request, 2026-11-08) — [spec](tools/idm.md)

| Feature | Priority | Effort |
|---|---|---|
| Keycloak through its Admin REST API: realms, users, groups, realm and client roles, clients, sessions, login and admin events, realm settings and export — done 2026-11-16 (FEAT-0109 to FEAT-0116) | P1 | L |
| Every write guarded: a review of the change, a typed confirmation for delete, a local audit log, read-only on a protected environment until Allow Writes — done | P1 | M |
| LDAP directories: users, groups and the directory tree with an attribute editor — done 2026-11-20 (FEAT-0117) | P1 | M |
| Active Directory mode: account flags, lockout and Unlock, password reset over TLS, account expiry, group kind and scope, nested membership — done 2026-12-07 (FEAT-0118) | P2 | M |

## 9h. Analytics (owner's request, 2026-11-20) — [spec](tools/analytics.md)

| Feature | Priority | Effort |
|---|---|---|
| Metabase through its REST API, read-only: collections, search, questions drawn natively as charts, dashboards with filters, databases and SQL — done 2026-11-27 (FEAT-0126 to FEAT-0130) | P1 | L |
| Tableau Server, SAS Viya, Apache Superset, Power BI Report Server (Basic or NTLM) and Grafana behind the same provider trait — built 2026-11-27 to 2026-11-30 (FEAT-0131, FEAT-0133 to FEAT-0137, FEAT-0145, FEAT-0146); the on-screen checks of Tableau, SAS Viya and Power BI against real servers are open | P1 | L |
| Grafana also as a source in the Logs activity — done 2026-11-29 | P1 | M |

## 9i. ETL (owner's request, 2026-11-26) — [spec](tools/etl.md)

| Feature | Priority | Effort |
|---|---|---|
| Apache Hop projects read from their folder, read-only: project list, Settings → ETL, the tree with a filter, Search and Recent — done 2026-12-01 (FEAT-0138, FEAT-0139) | P1 | M |
| Pipelines and workflows drawn as their real canvas, with Export SVG — done 2026-12-01 (FEAT-0140) | P1 | L |
| Node detail, metadata (connections with Open in Database, run configurations, datasets, unit tests) and variables, secrets masked (FEAT-0141) | P1 | M |
| Hop Server: runs and their logs (FEAT-0142) | P2 | L |

## 9j. Email (owner's request, 2026-12-01) — [spec](tools/email.md)

| Feature | Priority | Effort |
|---|---|---|
| The test mail a local SMTP catcher holds, a tab per server: Mailpit, MailCatcher, MailHog, smtp4dev and Inbucket behind one provider trait; list with search and Live, the message with text, HTML as sanitised text, headers, raw source and attachments, Open in Browser; delete and mark read, guarded; never sends — built 2026-12-04/05 (FEAT-0148 to FEAT-0152), the gate and part of the on-screen check open | P1 | L |

## 10. Devtools drawer (suggested) — [spec](tools/devtools.md)

| Utility | Priority | Effort |
|---|---|---|
| JSON / YAML / TOML / XML format, validate, convert, query (JSONPath / jq-like) — YAML ↔ JSON with key order kept (FEAT-0153) and Format, which lays out or minifies JSON, XML and SQL (FEAT-0157), done 2026-12-01; TOML and the query remain | P0 | M |
| JWT decode and verify, Base64 / URL / HTML encode, hex | P0 | S |
| Regex tester with highlighting and explanation | P0 | S |
| Cron expression builder and next-runs preview | P0 | S |
| UUID / ULID / random / password generator, hash (MD5/SHA/CRC/BLAKE3) | P0 | S |
| Timestamp / timezone converter, duration calculator | P0 | S |
| Text diff (reuses editor diff), Markdown preview, number base converter | P1 | S |
| Colour picker/converter, fake data generator, SQL formatter, case converter — Lorem Ipsum by paragraphs, sentences, words or characters in Generators (FEAT-0154) and the SQL formatter in Format (FEAT-0157) done 2026-12-01; names, emails and other fake data remain | P1 | S |
| QR codes: text, URL, Wi-Fi, contact, email, SMS, phone and place, four correction levels, saved as PNG or SVG — done 2026-12-01 (FEAT-0155) | P1 | S |
| Delimited text: CSV, TSV or any delimiter read into a table and written out with another delimiter, as a Markdown table or as JSON — done 2026-12-01 (FEAT-0156) | P1 | S |
| Network tools: DNS lookup, TCP/HTTP ping, port check, whois, TLS certificate viewer — done 2026-10-30 (depth phase G) | P1 | M |
| Local process and port viewer (what is listening on :8080) — done 2026-10-30 (depth phase G) | P1 | M |
| Snippet manager (code, SQL, shell) with tags — done 2026-10-30 (depth phase G) | P1 | M |
| `.env` file editor with secret masking and environment linking — done 2026-10-30 (depth phase G) | P1 | S |
| Scratchpad notes (Markdown) per workspace — done 2026-10-15: notes collection, pinning, dual pane, AI assistant ([tools/scratchpad.md](tools/scratchpad.md)); folders and subfolders with drag to move 2026-10-31 (depth phase O), a folder count on the dashboard (FEAT-0076) | P1 | S |

## 11. Shared services (enablers)

| Feature | Priority | Effort |
|---|---|---|
| Connection profiles with kinds (db, ssh, s3, api base, docker, k8s), tags, colour, folders | P0 | M |
| Add buttons land on that kind's Settings form and Save opens the new connection; Remove From List deletes a saved profile and its vault credential — done 2026-11-03 (FEAT-0093, FEAT-0094) | P1 | S |
| Environments: named sets of variables + default connection per kind; `{{var}}` substitution everywhere | P0 | M |
| Secrets in an encrypted vault file beside the executable (master password), referenced by id from profiles; OS keyring as an opt-in alternative for installed, non-portable use | P0 | M |
| Import/export of everything except secrets as a folder of files; put `.hyperstack/` in a repo to share with a team | P0 | S |
| Global search across saved queries, requests, hosts, buckets, snippets | P1 | M |
| **Global variables**: one application-wide set read wherever `{{name}}` is accepted, after the environment chain; Settings → Environments cards for collection variables and globals — done 2026-10-29 | P1 | S |
| **Collection variables compared and synced** with another collection in this or any workspace (New / Same / Differs, Copy Selected, Sync All) — done 2026-10-29 | P1 | S |
| **Activity dashboards**: one shared layout (header band, summaries, Start Here, saved things, Open Here) for every activity's permanent tab — done 2026-10-27 | P1 | M |
| Scratchpad preview resolves `{{variables}}` and opens `http(s)` links as Browser pages — done 2026-10-29 | P2 | S |
| Plugin API (WASM, limited to devtools and importers first) | P2 | L |
| Optional AI assistant (bring your own service: Anthropic, Gemini, Azure OpenAI, AWS Bedrock, 1min.AI, OpenAI-compatible, local LM Studio/Ollama): editor chat, review, edit blocks applied as diffs, Cascade rounds (ADR-019); assistant in terminal, SSH, SQL, S3, API client and graphics uses explicitly shared context, offers per-tool quick actions, and can Insert or Insert and Run a block through the tool's own guarded Run (ADR-019, amended 2026-10-16) | P1 | M |
