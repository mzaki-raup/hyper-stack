<p align="center"><img src="assets/icon/hyperstack-128.png" width="128" height="128" alt="HyperStack icon: a stack of code layers ringed by coloured tool tiles"></p>

# HyperStack

**One workspace for everyone who ships software.**

<p align="center">
  <a href="https://github.com/mzaki-raup/hyper-stack/releases"><img src="https://img.shields.io/github/downloads/mzaki-raup/hyper-stack/total?style=for-the-badge&color=5F4B87&labelColor=14161A" alt="Downloads" /></a>
  <a href="https://github.com/mzaki-raup/hyper-stack/releases/latest"><img src="https://img.shields.io/github/v/release/mzaki-raup/hyper-stack?style=for-the-badge&color=5F4B87&labelColor=14161A" alt="Latest release" /></a>
  <a href="LICENSE"><img src="https://img.shields.io/github/license/mzaki-raup/hyper-stack?style=for-the-badge&color=5F4B87&labelColor=14161A" alt="License" /></a>
  <a href="https://github.com/mzaki-raup/hyper-stack/actions/workflows/ci.yml"><img src="https://img.shields.io/github/actions/workflow/status/mzaki-raup/hyper-stack/ci.yml?branch=main&label=build&style=for-the-badge&color=5F4B87&labelColor=14161A" alt="Build (CI on main)" /></a>
  <a href="https://github.com/mzaki-raup/hyper-stack/stargazers"><img src="https://img.shields.io/github/stars/mzaki-raup/hyper-stack?style=for-the-badge&color=5F4B87&labelColor=14161A" alt="Stars" /></a>
</p>

<p align="center"><img src="docs/screenshots/hyperstack-demo.gif" alt="HyperStack walkthrough: unlock the vault, open a terminal from the launcher, search the output and Ctrl+click a compiler location to open it in the editor, preview Markdown with a Mermaid diagram, connect over SSH and start a port-forward tunnel, browse an S3 bucket and create a presigned URL, switch to the protected Production environment, then tour the Git activity (dashboard, File Status, conflict editor, History graph, blame, Git Flow, menus, AI Assistant, Settings → Git), an activity dashboard and the global variables" width="960"></p>

HyperStack is a desktop application for full-stack developers, DevOps engineers,
database administrators, testers and integration engineers. It brings the tools
those people switch between all day — code editor, SQL database client, NoSQL
document-store client, Redis cache viewer, API client, SSH/SFTP, S3 browser,
Git, terminal, log tail viewer and a drawer of developer utilities — into a
single window organised as a **multi-row, multi-tab workspace**, where every tool
shares the same connection profiles, environments, secrets store, command palette
and theme.

> **Status:** Phase 0 (foundation), M1 and M2 implemented, M3 under way and
> the first parts of M4 and M5 landed (2026-10-15): the workspace shell with
> workspaces as projects (create with a logo, clone, rename, switch, delete),
> a pinned **Home** dashboard and a pinned Settings tab in every workspace,
> portable data folder, vault, environments, theme modes (System / Dark /
> Light with a scheme for each), accessibility (Read Aloud), settings
> import/export, a terminal with scrollback search and Ctrl+click links, a
> code editor holding several projects (each with its own row of file tabs,
> the file's full path under them, Run with F5, Git status, diffs and
> history) and Markdown preview with native Mermaid diagrams, an SSH + SFTP
> tool with a synced dual pane, port forwarding and a file pane that copies
> files and folders to and from the system clipboard, an S3 browser for AWS
> and S3-compatible stores, a SQL client for PostgreSQL, MySQL/MariaDB,
> SQLite, SQL Server, ClickHouse, DuckDB, Oracle and Db2 with a cell viewer that previews pictures and documents, a **Redis**
> key browser with type-aware viewers, a console and guards, a **NoSQL**
> client for MongoDB and CouchDB, an **API
> client** with collections, JavaScript scripts (`pm` API) and Postman
> import/export, **Devtools** (Base64, URL encoding, hashes, JWT, Firebase
> tokens, Jasypt, PKI messages; one tab per utility, inputs persisted, secrets
> saved to the environment vault and used as `{{variables}}`), a **Graphics** tool (convert, resize, extend,
> adjust, icons), an embedded **Browser** (WebView2, ad and script> blocking, forced dark, inspect, print), **Snip** and **Print…** for every
> tab, an optional AI assistant in the editor (Anthropic, Gemini, Azure
> OpenAI, AWS Bedrock, 1min.AI, LM Studio, Ollama or any OpenAI-compatible
> service; pictures from fal.ai, 1min.AI or a self-hosted AUTOMATIC1111, ComfyUI,
> SwarmUI, InvokeAI or Fooocus server) and a review-only assistant in
> Terminal, SSH, SQL, Redis, NoSQL, S3, API client and Graphics whose code blocks can be
> inserted but never run, and the in-app updater with signed releases.
> Since then: the **Logs** activity (2026-10-22: local, SSH, command and
> pasted sources, parsers for plain/JSON/logfmt/syslog/Nginx/PostgreSQL
> and JVM thread dumps, filters, find, bookmarks), the **Containers**
> activity (2026-10-24: Docker, Podman, Kubernetes and Windows
> containers; images, Compose, pod logs into Logs, a shell in a pod),
> a **dashboard home tab** for every activity (2026-10-27: summaries,
> Start Here, the saved things, what is open), **global variables** and
> collection variables compared and synced across workspaces
> (2026-10-29), Scratchpad notes that resolve `{{variables}}` and open
> their links in the Browser, and the **Git activity** (2026-10-29/30,
> v0.98 to v0.103): saved repositories, a SourceTree-style work pane
> with History graph, blame and a three-way merge editor, every branch / merge /
> rebase / stash / tag / Git Flow verb, hosts (Fetch Project, Clone and
> Save, tokens in the vault) and an AI Assistant. Then the **depth
> programme** (2026-10-30 to 2026-11-01, [docs/10-depth-programme.md](docs/10-depth-programme.md)):
> Redis Info, Slowlog, Pub/Sub, Streams, big keys and bulk ops; SQL explain,
> inline editing, CSV import, Excel export, ER diagram, DDL and schema / data
> compare; SQL Server, ClickHouse, DuckDB and Oracle; journald and Event Log
> sources, merged logs, statistics and alerts; SSH tunnels, broadcast and a
> server monitor; S3 tags, versions, sync and policies; network tools, ports,
> snippets and a `.env` editor; Scratchpad folders; and three new activities,
> **Automation**, **Queue** and **Tracker** (2026-10-31). Since then: Git
> hosts with a tab per host and a Files view (2026-11-05), Puppet and Kafka
> SASL (2026-11-05), and a **table designer** in the Database activity
> (v0.127.0, 2026-11-06). Then a UI pass (2026-11-06/07): one layout
> standard for every pane, table and Settings form, products' real logos
> and coloured marks wherever an item is drawn, **29 colour schemes**,
> **environment tiers** with their own marks, and lettered tiles for
> workspaces without a logo. Since then four more activities: **Identity**
> (Keycloak, then LDAP, v0.133 to v0.138, 2026-11-15 to 2026-11-20),
> **Analytics** (Metabase, Tableau Server, SAS Viya, Superset, Power BI
> Report Server and Grafana, read-only, v0.139 to v0.153), **ETL** (Apache
> Hop projects: the tree, search and the canvas, v0.154 to v0.157) and
> **Email** (five SMTP catchers, v0.165.0, 2026-12-05); colour emoji
> (v0.155.0), five more Devtools tools (v0.158.0), keys for tabs and
> activities with a stall watch (v0.159.0); and, from the depth programme,
> pull requests, issues and CI status in the Git activity (v0.161.0,
> 2026-12-03), Elasticsearch / OpenSearch as a Logs source and a NoSQL
> Search tab with Kibana links (v0.162.0, 2026-12-04) and Cassandra /
> ScyllaDB in the NoSQL activity (v0.163.0, 2026-12-04) and Active
> Directory mode in Identity (2026-12-07) and ETL's node detail, metadata
> and variables, and its Hop Server tab (2026-12-08).
> The remaining
> milestones are in [docs/07-roadmap.md](docs/07-roadmap.md). Sibling project:
> `../eden-explorer` (Rust + egui file manager) serves as a **reference
> only**: HyperStack studies how it solved the multi-row tab strip,
> terminal, SSH/SFTP, S3 and Git status, then writes its own
> implementation. No code is copied or shared.

The Graphics activity was expanded (owner's request, 2026-10-19) into four
tools — Image, Icon, Diagram Editor and Diagram Generator — in two releases.
Release 1 (2026-10-19/20) brought the activity sidebar, the dashboard with
Recent and screenshots, the separate Image and Icon tabs, Convert to Icon, the
flowchart/architecture editor and the prompt generator, with an AI assistant
in every tool. Release 2 (2026-10-20/22) added ERD and sequence diagrams plus
Archify JSON and draw.io XML import; a Mermaid flowchart import is still to
come. The
requirements and design are in [docs/tools/diagrams.md](docs/tools/diagrams.md);
the pinned Archify schema adaptation is recorded in
[THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md).

---

## Screenshots

Every feature built today, captured from a real `HyperStack` build on
Windows 11 (HyperStack Dark, activity rail labels on). See
[docs/screenshots/](docs/screenshots/README.md) for how they were made and
the fixtures behind them.

| Category | What the shots cover |
|---|---|
| [Shell and workspaces](#shell-and-workspaces) | Home, launcher, palette, tabs, dock, workspaces, environments |
| [Vault and connections](#vault-and-connections) | First-run vault, unlock, profiles and secrets |
| [Editor](#editor) | Projects, files, Markdown and Mermaid, LSP, debugger, AI assistant |
| [Git](#git) | Git in the editor, and the **Git activity**: dashboard, File Status, History graph, blame, conflicts, Git Flow, hosts with a tab per host and its repositories, pull / merge requests, issues and CI checks for GitHub, GitLab and Forgejo / Gitea, assistant |
| [Terminal](#terminal) | Shells, search, links |
| [SSH and SFTP](#ssh-and-sftp) | Host keys, dual pane, tunnels kept per host, broadcast input, server monitor, remote editing |
| [S3](#s3-and-s3-compatible-storage) | Buckets, profiles, object details with tags and versions, folder sync, presigned URLs, guards; **WebDAV** and **Nexus** too |
| [Containers](#containers-docker-podman-kubernetes) | Docker, Podman, Kubernetes and Windows containers: engines and clusters, containers, images, volumes, networks, Compose and Swarm, pods and workloads, logs into Logs, a shell in a container or pod, saved commands and Compose files |
| [SQL databases](#sql-databases-postgresql-mysql--mariadb-sqlite) | Browser, completion, results, transactions, guards |
| [Redis](#redis) | Key tree, type viewers, console, Info dashboard, Slowlog / clients / big keys / bulk ops, Pub/Sub, Streams; **Valkey** too |
| [NoSQL](#nosql-mongodb-and-couchdb) | Containers, find, aggregate, indexes, documents; **Qdrant** too; **Cassandra / ScyllaDB** keyspaces, tables and rows with reviewed writes and a CQL console; an **Elasticsearch / OpenSearch** cluster's Search tab with Kibana's saved objects, and its health on the dashboard |
| [Logs](#logs) | Local, SSH, command, journald, Windows Event Log, Grafana, **Elasticsearch / OpenSearch**, web-server (HTTP) and pasted sources; merge, statistics, alerts; parsers, filters, find, bookmarks; Open in Kibana |
| [Queue](#queue) | RabbitMQ, Kafka, Redis Streams, NATS and MQTT: destinations with depth, peek without consuming, publish, consumer lag, guarded purge |
| [Email](#email) | The test mail a local SMTP catcher holds - **Mailpit**, **MailCatcher**, **MailHog**, **smtp4dev** and **Inbucket**: the list with search and Live, the message beside it, delete and mark read, guarded; it never sends mail |
| [Automation](#automation) | Jenkins, TeamCity, GitHub Actions, GitLab CI, Forgejo Actions, AWX and Puppet: jobs and runs, run with parameters, follow the log, guarded cancel |
| [Tracker](#tracker) | Jira, Redmine, GitHub, GitLab and Forgejo issues and Confluence pages: queries, read, change status, edit with a review, comment, file new items |
| [Identity](#identity) | Keycloak: users, groups, realm and client roles, clients, sessions, login and admin events, realm settings, realm export; LDAP directories and Active Directory: users and groups; every write guarded and audited |
| [Analytics](#analytics) | Business intelligence servers, read-only: **Metabase** collections, questions drawn as charts, dashboards with their filters, and SQL; **Tableau Server**, **SAS Viya**, **Apache Superset**, **Power BI Report Server** and **Grafana** too |
| [ETL](#etl) | Apache **Hop** projects, read-only: the project tree with a filter, Search and Recent, pipelines and workflows drawn as their real canvas with each node's detail, metadata with Open in Database, variables, secrets masked, Export SVG; **Hop Server**: status, runs with their transforms and logs, Run and Stop behind the protected-environment guard |
| [API client](#api-client) | Requests, scripts, assistant |
| [Devtools](#devtools) | JWT, hashes, Jasypt, PKI, regex, diff, Base64, URL, YAML and JSON, generators with Lorem Ipsum, QR codes, delimited text, Format (JSON, XML, SQL), cron, units, network checks, listening ports, snippets, .env editor; the utility toolbar row |
| [Graphics](#graphics) | Activity dashboard, image and icon tabs, operations, crop |
| [Scratchpad and assistant](#scratchpad-and-assistant) | Notes, pinning, dictation |
| [Browser](#browser) | WebView2 pages, favourites, passwords |
| [Settings](#settings) | Every page, including Git and the Collection / Global Variables cards |

### Shell and workspaces

| | |
|---|---|
| ![Home tab](docs/screenshots/home.png) | ![Launcher](docs/screenshots/launcher.png) |
| **Home** — the pinned first tab of every workspace: a toolbar of activity icons across the top, Get Started cards with an icon in a colour of its own each, the workspace switcher and the What do you want to do? tool grid; recent and pinned items live in the sidebar | **Launcher** (Ctrl+T; a new page in the Browser) — tools by category plus pinned connections, filtered as you type |
| ![Command palette](docs/screenshots/command-palette.png) | ![Multi-row tab strip](docs/screenshots/tabs-multi-row.png) |
| **Command palette** (Ctrl+Shift+P) — every action, fuzzy-matched, with its shortcut. **Ctrl+Tab** / **Ctrl+Shift+Tab** turn the tabs of the activity in front (the pages, in the Browser) and **Alt+PageDown** / **Alt+PageUp** walk the activities on the rail; all rebindable | **Multi-row tab strip** — tabs wrap onto more rows instead of scrolling; here eighteen Devtools tabs on three rows |
| ![Search Everywhere](docs/screenshots/search-everywhere.png) | |
| **Search Everywhere** (Shift, Shift or Ctrl+Alt+A) — files, saved items and actions in one list from any activity, with All, Files, Saved and Actions tabs that Tab turns. Saved queries, API requests, notes, snippets and log sources are found with their tools closed; Settings → General turns the double Shift off | |
| ![Bottom dock](docs/screenshots/dock.png) | ![Loading in the status bar](docs/screenshots/status-loading.png) |
| **Bottom dock** (Ctrl+J) — Output, Jobs and Problems | **Loading in the status bar** — while a job runs the bar names it, with its percentage when the job reports one and how many more are running; here a Hop project of 20,000 files being read. A call that holds the window for 100 ms or more is written to the log by name (`stall`), so a freeze can be traced to the activity that caused it |
| ![Workspace menu](docs/screenshots/workspace-menu.png) | ![New workspace](docs/screenshots/workspace-new.png) |
| **Workspace switcher** in the title bar, with the selected workspace logo | **New workspace** — name, logo, and copy environments/connections from another |
| ![Environment switcher](docs/screenshots/environment-switcher.png) | ![Production environment](docs/screenshots/environment-production.png) |
| **Environment switcher** — colour-coded, protected ones marked | **Protected Production** — red banner and frame on every tab |

**Files dropped on the window** go to the tab in front: on an S3 listing or
a connected SSH host they upload into the folder on screen, after a question
that names the files and the place (a protected environment refuses them).
Anywhere else they open - a folder as a project, a picture in Graphics, the
rest in the Editor. While they hover, an outline says which it will be.

**Items are dragged between tools** too: a file of the Editor's project tree
onto an S3 listing or an SSH host's folder uploads it, a remote file onto an
Editor tab opens it for editing, and a Database cell, a row (by its number)
or all rows (by the `#`) onto an API request becomes its body. Rest on an
activity in the rail or on a tab and it comes forward under the drag.

A **protected environment** is read-only in every activity until **Allow
Writes** is given for the tab. Allow Writes asks first, in every activity:
a question that names the environment, and only its Allow Writes unlocks
the tab. A tab follows its environment where it is
used, not only when it connects: one that was open before its environment
became protected - the active environment switched, Protected ticked in
Settings → Environments, a profile bound to another environment, or the
tab restored at start - is locked from then on, and Allow Writes given for
one environment or connection does not carry to another.

Every activity opens on a **permanent tab of its own** - named after the
activity, with its icon, and it cannot be closed, pinned or duplicated.
Since 2026-10-27 that tab is a **dashboard laid out the same way in every
activity** (Editor, Git, Terminal, SSH, Containers, Database, NoSQL,
Redis, S3, API client, Graphics, Devtools, Logs, Scratchpad): a header
band, equal-width summary boxes whose icons are each a colour of their
own (the kind's Material picture where Material icons are on, else a
colour from a rotating palette), **Start Here** buttons that open the
right Settings form with the kind already chosen, a grid of the saved
things (shells, hosts, databases, collections, repositories, notes…) and
**Open Here**, the activity's open tabs each carrying the last picture
taken of its pane and the tab's own coloured icon beside its title and
subtitle. Opening a connection, a note or a shell always makes a
tab beside it. Pinning a tab puts it directly after the permanent one.

Across every activity (2026-11-06/07):

- **Environment tiers** - each environment wears its tier's icon and
  colour (Local, Development, Integration, Testing, Training, Acceptance,
  Staging, Production Support, Production), matched from its name or set
  by hand in Settings → Environments; a protected one always shows the red
  shield, and Production and Production Support start out protected.
- **Workspace tiles** - a workspace without a logo shows a lettered tile
  (one or two initials) in a colour of its own, in the title bar, Home and
  Settings.
- **Real marks, in colour** - saved shells and CLIs, Git hosts, SSH hosts
  and S3 stores wear their products' logos in their list row, tab,
  dashboard card, Home's Recent and Settings; dropdown items (workspace,
  environment, shell, connection, engine, AI provider…) show their kind's
  mark in colour; every work-pane header wears its tab's mark; Quick Open
  and the command palette colour their icons by kind.
- **Lists** - History and Recent lists clear from a right-click (Clear
  History, Remove) and saved items have Delete there, behind a
  confirmation; menu items carry glyphs; list rows wear Material pictures
  when Material icons are on.
- **Layout** - one standard for margins, field heights, tables (an accent
  header band, centred cells) and button rows that wrap at a narrow
  window; a pane holding tabs is never narrower than its tabs; show/hide
  toggles for a pane's columns sit first in the activity's toolbar;
  hovering a control highlights it without making it grow.
- **Log colours** - log lines outside the Logs activity (the Output dock,
  Automation run logs, the API console, the debug console) colour the
  level word with the Logs activity's colours.

| | |
|---|---|
| ![Terminal dashboard](docs/screenshots/terminal-dashboard.png) | ![Database dashboard](docs/screenshots/db-dashboard.png) |
| **Terminal dashboard** - shells detected on the machine, Add CLI, Saved Shells, Open Here with a picture of the open session | **Database dashboard** - saved connections, Add Database, Open Here |

### Vault and connections

| | |
|---|---|
| ![Create vault](docs/screenshots/vault-create.png) | ![Unlock vault](docs/screenshots/vault-unlock.png) |
| **Create the vault** on first run (Argon2id + XChaCha20-Poly1305) | **Unlock** on start; the title-bar padlock locks it again |
| ![SSH connection form](docs/screenshots/connection-ssh-form.png) | ![Saved connection](docs/screenshots/connection-saved.png) |
| **Connection profile** (kind SSH) — host, user, start folder, auth | **Saved** — every tool sees the profile at once; typed secrets go to the vault and the profile keeps a `secret:` reference |

### Editor

| | |
|---|---|
| ![Editor](docs/screenshots/editor.png) | ![Markdown preview](docs/screenshots/editor-markdown-preview.png) |
| **Editor** — project tree with file icons, highlighting from a syntax tree for thirteen languages (Rust, Java, JavaScript, TypeScript, Python, Go, SQL, JSON, YAML, TOML, HTML, CSS, Bash) and by rules for the others, code folding (arrows beside the line numbers, or Ctrl+Shift+[ and ]; Ctrl+Alt+[ and ] for the whole file), a minimap to scroll by (Alt+Shift+M shows or hides it), status bar (indent, encoding, EOL, language) | **Markdown preview** side by side (Ctrl+Shift+M); a `json` code block that parses, and a file that is only JSON, are laid out in every preview, and **Format Document** (Shift+Alt+F) lays out a JSON file with no language server - only white space changes, key order is kept. A **formatter command** can be switched on per language (rustfmt, prettier, black, gofmt, sqlfluff … or your own; Settings → Editor → Formatters), and **Format on Save** runs it before a save |
| ![Find and replace](docs/screenshots/editor-find-replace.png) | ![Mermaid flowchart](docs/screenshots/editor-mermaid-flowchart.png) |
| **Find and replace** — case, whole word and regex, match count | **Mermaid flowcharts** drawn natively in the preview — subgraphs, shapes, wrapped wide ranks |
| ![Several projects](docs/screenshots/editor-projects.png) | ![AI model picker](docs/screenshots/editor-ai-models.png) |
| **Projects as tabs** — each project root has one window tab; opening the same root again focuses it. Inside it, files are a second strip of tabs; both strips wrap onto more rows instead of hiding tabs. Files from outside the projects collect in an **Other Files** tab | **Model picker** — the models the provider lists (LM Studio: every downloaded model; 1min.AI: a built-in list), or type any other id |
| ![Mermaid sequence diagram](docs/screenshots/editor-mermaid-sequence.png) | ![AI review](docs/screenshots/editor-ai-review.png) |
| **Mermaid sequence diagrams** — participants, messages, notes, loop/alt blocks | **AI Assistant** (Ctrl+Shift+I) — chat about the file or the selection; Explain, Review, Improve, Add Comments as a grid of prompt cards you can rename, rewrite or add to in Settings → Prompt Buttons, like every activity's; answers are review-only, with Insert for a code block and nothing run automatically |
| ![Completion from rust-analyzer](docs/screenshots/editor-lsp-completion.png) | ![Problems panel](docs/screenshots/editor-lsp-problems.png) |
| **Language server features** — completion as you type with documentation, hover, go to definition, references, rename and format through any installed LSP server (Settings → Editor → Language Servers shows which are found); its snippets go in with their places to fill in | **Problems panel** (Ctrl+Shift+J) — diagnostics as underlines in the text, listed with file and line; the status bar counts errors and warnings |
| ![Maven tool window](docs/screenshots/editor-maven.png) | ![Module marks in the project tree](docs/screenshots/editor-modules.png) |
| **IntelliJ-style workbench** — a stripe of tool windows left of the file list (Project, Commit, Structure, Maven or Gradle; Terminal, Problems and Debug below), IntelliJ's keys while an Editor tab is in front (Ctrl+B, Ctrl+Alt+I, Ctrl+E, Ctrl+F12, Ctrl+Alt+Left/Right, Alt+1 …), **Search Everywhere** on Shift, Shift from any activity, Go to Implementation and Type Declaration, Back / Forward and Recent Files | **Maven and Gradle modules** — a multi-module build is read from its POMs (or `settings.gradle`): module folders wear a package badge and their `artifactId`, source, test and resource folders their colour, **Expand All** and **Collapse All** open or close the whole tree (Ctrl+Alt+= / Ctrl+Alt+-), and the build window runs a lifecycle phase for one module in the editor's terminal, with Skip Tests and Offline - or several as one command: click the names to pick them (clean, compile) and press **Run Selected** |
| ![Java debugging](docs/screenshots/editor-java-debug.png) | ![Snippets in Settings](docs/screenshots/editor-snippets.png) |
| **Java debugging** — a generated **Debug** for a Maven or Gradle module, picked from the Debug button's list, starts the built-in debugger through the Java language server: here paused after a Step Over in `Nightly.java`, with the frame's variables. It needs Microsoft's java-debug plugin in a `bundles` folder beside the server; Settings → Editor → Debug Adapters says whether it is found. When the language server has nothing for a word, or a language has no server, the completion list offers the file's own words | **Snippets** — your own, for one language each, made in Settings → Editor → Snippets: the word to type, a description, and a text with places to fill in (`$1`, `${1:name}`, `$0`). They are offered in completion, with a language server or without; Tab and Shift+Tab go from place to place, and a name used in several is typed once |
| ![The Debug button's list](docs/screenshots/editor-debug-list.png) | ![Edit Debug Configurations](docs/screenshots/editor-debug-configs.png) |
| **Debug list** — the toolbar's **Debug** button lists your own debug configurations first, then the ones made from the build files (here a Maven build's modules), each starting the built-in debugger; **Edit Configurations…** and **Edit debug.json…** end the list | **Edit Debug Configurations** (Alt+Shift+F9) — add your own: a name, the adapter, Launch or Attach, the program (a Java configuration's main class), arguments and folder; delete them, and drag your own and the generated ones into the order the list shows. Yours are saved as the project's `.hyperstack/debug.json`; **Copy to Edit** makes one of yours from a generated one |
| ![Formatters in Settings](docs/screenshots/editor-formatters.png) | |
| **Formatters** — a command per language, off until you switch it on, with what is on PATH and an Install button for what is not. Format Document changes only the lines that differ; an error is shown in Problems at its line. **Format on Save** formats before a save |  |
| ![The run toolbar and its configurations](docs/screenshots/editor-run-toolbar.png) | ![Edit Configurations](docs/screenshots/editor-run-configs.png) |
| **Run toolbar** — a second row under the Editor's own, like IntelliJ's: the Git branch with **Update**, **Commit** and **Push**; a **Configuration** dropdown with **Run** (F5), **Debug**, **Stop** (Ctrl+F2) and **Build**; and **Search Everywhere**. A Maven or Gradle build with modules gets its configurations by itself: a Run for every module with a Spring Boot application or a `main`, a Build for every module and for the whole build, grouped in the dropdown under a **Run** and a **Build** sub menu. The **Debug** button has a list of its own: everything that has a generated Run (a Maven or Gradle module, a Cargo package, a Go module, a Python file) has a Debug there that starts the built-in debugger (a module whose `main` is a Kotlin file has a Run only: the Java language server cannot debug it), after the debug configurations you added yourself, and its **Edit Configurations** (Alt+Shift+F9) adds your own through a form - adapter, launch or attach, program or main class, arguments, folder - and drags both lists into order. Java is debugged through its language server, with Microsoft's java-debug plugin in a `bundles` folder beside it | **Edit Configurations** (Alt+Shift+F10) — your own run configurations, saved with the project: a name, Run or Build, the folder (a module can be picked), the whole command, its **Maven or Gradle profiles** (`-P`), **Spring profiles**, JVM arguments, Skip Tests and environment. The profile fields list what the build names: the POMs' profiles and the `application-<profile>` files. The configurations made from the build files are listed in **Run** and **Build** groups that fold (Expand All, Collapse All); drag a row by its grip to reorder it - a generated one among its own kind, your own into any order - and the dropdown follows. **Project Defaults** sets the same for Run and every generated configuration. Copy Current starts from the one the toolbar shows; saved ones are listed first, and under them, **From the Build Files**, every Run and Build made from the build files: read its command, choose it for the toolbar, or **Copy to Edit** to change a copy |
| ![A repository of several projects](docs/screenshots/editor-subprojects.png) | |
| **Projects in subfolders** — a repository with a `flutter` and a `java` folder is a Dart and a Java project: each folder wears its language in the tree, the header lists them, and every Maven or Gradle build found below gets its **Run**, **Build** and **Debug** by itself, run in its own folder |  |
| ![Go to Implementation](docs/screenshots/editor-implementations.png) | ![Show Usages and the implementations arrows](docs/screenshots/editor-usages.png) |
| **Go to Implementation** (Ctrl+Alt+I, or Ctrl+Alt+click on the name) — as in IntelliJ, **Ctrl+click** goes to the declaration and, on the declaration itself, lists its usages; the name is underlined while Ctrl is held — one answer jumps, opening the file in a new tab when it is not open yet, several are listed at the foot of the pane; here a trait's method and its two implementations, with the **Structure** view (Alt+7) showing the file's outline from the language server. An **arrow in the gutter** marks a class, interface, trait or method that has implementations - a click goes there - and **Show Usages** (Ctrl+Alt+F7) lists the usages of the name at the cursor beside it, each with its line of code. Go to Type Declaration (Ctrl+Shift+B), Navigate Back / Forward (Ctrl+Alt+Left / Right) and Recent Files (Ctrl+E) work the same way | **Show Usages** (Ctrl+Alt+F7) — the usages of the name at the cursor in a list beside it, each with its line of code, file and line; Up, Down and Enter go there. The blue **arrows in the gutter** mark the traits and methods that have implementations. **File Structure** (Ctrl+F12) lists the open file's symbols over the editor: type to narrow it, Enter to go there |
| ![Debugger paused at a breakpoint](docs/screenshots/editor-debug.png) | ![Call stack](docs/screenshots/editor-debug-stack.png) |
| **Debugger** — breakpoints in the gutter (F9), the stopped line with an arrow, Continue/Step controls (F5, F10, F11), and the Variables tab of the debug panel; adapters (CodeLLDB, lldb-dap, debugpy, delve, netcoredbg) are installed by you, configurations come from `.hyperstack/debug.json`, `.vscode/launch.json` or are generated; with the Log Level at Debug, every request, response and event of a session is written to the log by its name and numbers, never its values | **Call Stack** — frames of the paused thread; clicking one shows its variables and line |
| ![AI Cascade](docs/screenshots/editor-ai-cascade.png) | |
| **Cascade** — toggle it beside the scope to keep the assistant working on the updated file, one reviewable step at a time | **Terminal in the editor** (Ctrl+`) — a shell at the foot of the pane, started in the project's folder, several side by side; Run (F5) and Build go there, and a web app opens in the Browser at the address it prints |
| ![Local History](docs/screenshots/editor-local-history.png) | ![One test class run from the gutter](docs/screenshots/editor-tests.png) |
| **Local History** (Ctrl+Alt+Shift+5) — earlier versions of a file, kept on each save without Git: pick one to see what changed since, and Restore puts it back as one undo step. 30 days and 200 MB by default, set or turned off in Settings → Editor; `.env`, key and credential files are never kept | **Run a test** (Ctrl+Shift+F10) — an arrow beside each Rust and Java test, module and class runs just that, with Cargo, Maven or Gradle; the Tests panel (Alt+4) lists what failed first, with its output, and a click goes to the line it failed on |

### Git

| | |
|---|---|
| ![Git in the project tree](docs/screenshots/editor-git-tree.png) | ![Git diff](docs/screenshots/editor-git-diff.png) |
| **Git in the editor** — the branch on the project, change letters and colours in the tree, change markers in the gutter as you type | **Source Control** (Ctrl+Shift+G) — staged, changed and untracked files; diffs inline or side by side; Up/Down steps through them |
| ![Git history](docs/screenshots/editor-git-history.png) | |
| **History** (Ctrl+Shift+H) — commits with branch and tag chips; each commit's message, files and diffs | **Commit, push, pull, stash, branches, tags** — stage and unstage from the list, discard with a question, commit (and push) with a Conventional Commit prefix, fetch/pull/push as jobs, stashes, branches, remotes and lightweight or annotated tags; a protected remote asks before a push and never gets a force |
| ![Merge editor](docs/screenshots/editor-git-conflict.png) | ![Interactive rebase](docs/screenshots/editor-git-rebase.png) |
| **Merge editor** — a conflicted file opens three ways: ours, base and theirs over a result you can edit. Changes of one side are already in it; each conflict takes Ours, Theirs, Both, Base or your own text, with Previous and Next between them; **Save** keeps Git's markers for what is still open, and **Save and Mark Resolved** stages the file | **Interactive Rebase** — commits oldest first with Pick / Squash / Fixup / Drop and move arrows; merge, rebase and cherry-pick offer Continue / Skip / Abort when Git pauses |
| ![Tags](docs/screenshots/editor-git-tags.png) | ![Commit prefix](docs/screenshots/editor-git-prefix.png) |
| **Tags** - lightweight or annotated, created from their own menu and pushed or deleted per tag | **Commit prefixes** - pick a Conventional Commit type; it is inserted once with its meaning, and Clear Prefix removes it |
| ![Bisect](docs/screenshots/git-bisect.png) | |
| **Bisect** (Ctrl+Alt+B) - give the last good commit and a bad one, try what Git checks out and press Good, Bad or Skip: the bar says how many tries are left and in the end names the first bad commit; Stop goes back to your branch | |

**The Git activity** (2026-10-29/30, v0.98 to v0.103, spec
[docs/tools/git-activity.md](docs/tools/git-activity.md)) sits right after
Editor in the rail and manages repositories SourceTree-style, apart from
whatever the editor has open.

**A repository's own commands wait for you**: when a repository brings
commands for git to run - filters (as git-crypt and LFS set up), hook
scripts, an ssh command, a credential helper, a signing program, a merge
or diff driver - the Git activity and the Editor's Commit column show a
bar. Until you press Review Commands and Trust Repository they are off:
reading and comparing work, and everything else waits. A changed command
or hook asks again. What your own global git config names is never asked
about.

<p align="center"><img src="docs/screenshots/git-walkthrough.gif" alt="Git activity walkthrough: the dashboard, File Status with a hunk's Stage and Discard under a paused merge, the conflict editor, the History graph with a commit's files, blame, the Git Flow panel, a branch's menu, the AI Assistant with the repository as context, Settings → Git and a credential form" width="960"></p>

| | |
|---|---|
| ![Git dashboard](docs/screenshots/git-dashboard.png) | ![File Status](docs/screenshots/git-repository.png) |
| **Dashboard** - Repositories, With Changes, Ahead / Behind, Credentials and Open Tabs; Start Here (Add Repository, Clone From Host, Git Credentials, Manage Repositories); Saved Repositories with their icons; Open Here | **Repository tab** - header band (icon, name, language, toolchain version, URL, path), the toolbar (branch, Refresh, Fetch, Pull, Push, Branch, Merge, Rebase, Stash, Tag, Git Flow, Terminal, AI Assistant), the tree (File Status / History, Branches with ahead/behind, Remotes, Tags, Stashes), unstaged and staged lists with Stage / Unstage / Discard, the diff with **Stage / Discard per hunk**, the commit box with Amend and Push After Commit - here under the bar a paused merge shows, with Continue and Abort |
| ![History](docs/screenshots/git-history.png) | ![Merge editor](docs/screenshots/git-conflict.png) |
| **History** - the commit graph of every branch with lanes, branch / tag / stash chips, author and date, a search over message, author, hash and ref, Load More; the selected commit's message, hash, parents and changed files, each opening its diff or its blame | **Merge editor** - the same three-way merge editor as in the Editor: ours, base and theirs over an editable result, a choice per conflict, All Ours / All Theirs, and **Save and Mark Resolved**; a file one side deleted is kept or deleted |
| ![Blame](docs/screenshots/git-blame.png) | ![Git Flow](docs/screenshots/git-flow.png) |
| **Blame** - every line with its commit, author and date in a gutter coloured by age; clicking a line finds its commit in History | **Git Flow** - Feature / Release / Hotfix, Start or Finish, built from plain git with the exact commands shown before Apply (a finish merges with `--no-ff`, tags production and merges back into develop); the names live in Settings → Git |
| ![Branch menu](docs/screenshots/git-branch-menu.png) | ![AI Assistant](docs/screenshots/git-assistant.png) |
| **Right-click menus** - a branch: Check Out, Merge into Current, Rebase Current onto, Push, Set Upstream, Rename, Delete; a remote branch, a remote, a tag, a stash and a History row have theirs (cherry-pick, create branch here, tag here…); deletions and pushes onto a protected branch ask first | **AI Assistant** - the repository as context (branch, upstream, remote, status, a bounded staged diff, recent commits) and six prompt buttons; a `commit` block's Insert fills the commit box, a command block's Insert and Run runs it in a terminal opened in the repository root |
| ![Settings → Git](docs/screenshots/settings-git.png) | ![Credential](docs/screenshots/settings-git-credential.png) |
| **Settings → Git** - the repository list (drag to reorder) and a master/detail form: Local Folder, Localhost or Remote Host source, name, an **uploaded icon** or a glyph, URL, credential, **Fetch Project** (a fuzzy-searchable list of everything the token can see; the host's avatar becomes the icon), path and language; **Clone and Save** clones a folder that does not exist yet as a cancellable Job; Save stays disabled until the mandatory fields hold | **Git Credentials** - GitHub, GitLab, Forgejo, Gitea, Bitbucket, Azure DevOps or generic; host URL, username and a token that goes to the **vault** and reaches git for one command at a time through a helper file deleted afterwards; a saved credential is the one git is given for Fetch, Pull, Push, Clone and Check Out - the machine's own credential helper (Git Credential Manager on Windows) is not asked for that command - and a repository tab restored at start-up has its credential without its row being clicked; **Test** asks the host who the token belongs to. The General card below holds protected patterns, pull with rebase, sign-off, stash untracked, the default clone folder, the terminal profile and the Git Flow names |

Removing a repository from the list closes its tabs and **never touches
the folder**; every verb is also a palette command, and Up / Down walk
the lists.

**Git hosts** (2026-11-05/06): each saved host opens a tab of its
repositories (an anonymous credential lists the public ones), and a
repository opens beside it; one not cloned yet asks for a parent folder
(remembered per host), clones there (shallow if Settings → Git says so)
and is registered as an Editor project too. A repository's **Files** view reads, edits, adds, renames,
deletes and uploads files, with a branch picker; the dashboard has a
Saved Hosts card and Add Host. Hosts wear their forge's logo (GitHub,
GitLab, Forgejo, Gitea, Bitbucket, Azure DevOps), and the tag target, the
rebase base and the merge source are picked from the repository's own
refs.

![The Forge section in a repository's tree - Pull Requests, Issues and Checks - with the Issues view open beside it](docs/screenshots/git-forge.png)

**Forge** (2026-12-03, depth phase J) - pull / merge requests, issues and
CI checks inside a repository's tab. A saved repository has a **Forge**
section in its tree, under Stashes, when it names a Git credential of
kind GitHub, GitLab, Forgejo or Gitea and its `origin` is on that
credential's host; a repository with no credential, a Bitbucket, Azure
DevOps or generic one, or an origin on another host has no section. The
section's head has Refresh, and its three rows each open a view in the
work pane: **Pull Requests** (**Merge Requests** on GitLab) and
**Issues** with the count of open ones, and **Checks** with a coloured
dot for the head commit, which the current branch's row in Branches
wears too. The dot is green for success, red for failed, amber while a
check is pending or running, the warning colour when the checks ended
with warnings, and muted when nothing ran; when the server refused the
read, a warning mark stands in its place with the refusal in its tooltip.

The **Pull Requests** view is a table of number, title, author, branches
(`head → base`), state and last update, with a State dropdown (Open,
Closed, All), a filter over the rows read and **Load More**, 50 rows at
a time. A row's right-click menu has **Open in Browser** (the Browser
activity; a double-click does the same), **Check Out** and **Copy
Link**. Check Out fetches a branch of the same repository and checks it
out as a local branch tracking it; a fork's head comes through the
host's own ref into `pr-<n>` (GitHub, Forgejo, Gitea) or `mr-<n>`
(GitLab). When local changes are in the way, git's own refusal is the
sentence shown, and nothing is stashed or discarded. **Create Pull
Request** opens a panel under the view's toolbar: the title starts as
the branch's last commit subject, the base is picked from the remote's
branches with the repository's default branch chosen, and **Draft** is
GitHub's own flag, a `Draft:` title on GitLab and a `WIP:` title on
Forgejo and Gitea. The head is the current branch, and Create stays
disabled, with the reason under it, while that branch is the base or is
not on the remote.

The **Issues** view is the same kind of table with labels and comment
counts, Open in Browser and Copy Link on a row, and **Create Issue**
with a title, a description and labels picked from the repository's own.
Editing, commenting and status changes stay in the [Tracker](#tracker)
activity. The **Checks** view names the head commit by short hash and
subject and lists its checks - name, state in its colour, detail - with
**Open Log in Browser** and Copy Link for a check: GitHub's check runs
and commit statuses together, GitLab's newest pipeline for the commit
and its jobs, Forgejo's and Gitea's commit statuses. A commit that was
never pushed is not asked about, and the view says so.

The forge is read when the tab is first shown, on Refresh, after a push
from the app that succeeded and when the head becomes another commit.
While a check is pending or running and the tab is in front, Checks is
read again every 15 seconds, every 60 seconds once the checks have not
changed for ten minutes, and not at all once an hour has passed without
a change; it stops when every check has ended, and a tab that is not in
front reads nothing. The token comes from the vault and is sent only as
a request header - in no address and no log line. A create says where it
will be created (`owner/repo` on the host) and asks first when the base
branch or the remote matches one of Settings → Git's protected patterns;
nothing here merges, closes or deletes. The views, Refresh and the two
creates are palette commands, with no default shortcut yet. Exercised
against a Forgejo server; GitHub and GitLab are verified from recorded
answers only.

### Terminal

| | |
|---|---|
| ![Terminal](docs/screenshots/terminal.png) | ![Terminal search](docs/screenshots/terminal-search.png) |
| **Terminal** — shell profiles in the sidebar, colours, restart/clear, opened here from the editor with "Open Terminal Here" | **Search** (Ctrl+Shift+F) — plain or regex, match case, every hit highlighted, "n of m" |
| ![Shell list](docs/screenshots/terminal-shells.png) | ![Ctrl+click a file location](docs/screenshots/terminal-links.png) |
| **Shell list** - the shells found on the machine, ordered by preference: here PowerShell 7, Windows PowerShell, Command Prompt, Nushell, Git Bash and a WSL distro (Ubuntu 24.04) | **Links** - hold Ctrl to underline a URL or `path:line:col`; Ctrl+click opens it in the browser or the editor |
| ![CLI tools](docs/screenshots/terminal-cli.png) | ![Commands with their time and exit code](docs/screenshots/terminal-commands.png) |
| **CLI tools** (Settings → Terminal) - a profile such as `cmd /k echo Hello from CLI`, `mysql`, `psql`, `claude` or `opencode` opens a terminal tab and types its command line once the shell is ready | **Commands** - in PowerShell, bash and zsh each command has a bar (green, or red where it failed), its time and its exit code; Ctrl+Shift+Up and Down go from one to the next, Copy Output (Ctrl+Shift+Y) takes what one printed. Your own prompt and profile stay as they are; Settings → Terminal → Shell Integration turns it off |

Shells and CLIs wear their products' logos - PowerShell, Command Prompt,
Git Bash, WSL distros, Nushell, and Claude Code, OpenCode, Kilo Code and
Cursor for the AI CLIs - in the sidebar, the tab and the dashboard. Click a
shell's tab and the keyboard goes straight to the shell.

### SSH and SFTP

| | |
|---|---|
| ![Host key prompt](docs/screenshots/ssh-host-key.png) | ![SSH with SFTP pane](docs/screenshots/ssh-sftp.png) |
| **Host key check** — new keys are shown by fingerprint before trusting | **Dual pane** — remote files (SFTP) on the left, the shell on the right |
| ![File pane follows the shell](docs/screenshots/ssh-follow-shell-folder.png) | ![Remote file in the editor](docs/screenshots/ssh-remote-edit.png) |
| **Follow Shell Folder** — `cd` in the shell moves the file pane | **Edit remote files** — double-click downloads into the editor; saving uploads; files up to 50 MB, larger ones are saved with Download |
| ![SFTP on a protected environment](docs/screenshots/ssh-allow-writes.png) | |
| **Protected environment** — the file pane is read-only until Allow Writes; a refused change names the environment | |
| ![SSH tunnels](docs/screenshots/ssh-tunnels.png) | ![Monitor strip and broadcast](docs/screenshots/ssh-monitor.png) |
| **Tunnels** — local port forwards (`ssh -L`); New Tunnel form in the sidebar; a Tunnels pane above the shell with forwards **kept on the host** that start on connect | **Monitor and Broadcast** — CPU, load, memory, disk, uptime and top processes read every five seconds over the exec channel; Broadcast sends what is typed to every other open shell of the host |
| ![One command on many hosts](docs/screenshots/ssh-many-hosts.png) | |
| **Run on Many Hosts** (Ctrl+Alt+Shift+1) — one command on the saved hosts you tick, five at a time: a row per host with exit code, time and output, and the ones that answer differently from most marked. A protected environment asks first, a read-only host cannot be ticked, and Stop ends the command on the hosts | |
| | |
| **Clipboard** — Copy puts a remote entry (a folder with everything in it) on the system clipboard; paste uploads what the clipboard holds (Windows) | |

Hosts wear their operating system's mark (Ubuntu, Alpine, FreeBSD,
macOS…), and so does each host's group in the Tunnels list, where every
tunnel has a coloured tunnel picture; the **Monitor** lays its figures out
as a grid with a process table under it, and the Kept Forwards list
scrolls. Bringing a host's tab to the front puts the caret in its shell.

On a **protected environment** the file pane is read-only until **Allow
Writes** - its toolbar button, shown while the tab is locked
(palette: SSH: Allow Writes): Upload, Paste, saving an edited file back,
Rename, New Folder, New File, Permissions and Delete are refused with a
toast naming the environment, and a change of environment locks the tab
again. Allow Writes, from the button or the palette, asks first, naming
the environment. Downloads, Copy and the shell itself are not held back; the
overwrite and delete confirmations stay on top.

### S3 and S3-compatible storage

| | |
|---|---|
| ![S3 browser](docs/screenshots/s3-browser.png) | ![S3 profile](docs/screenshots/connection-s3-form.png) |
| **Browser** — profiles in the sidebar; buckets and the open bucket's folders in the pane's left column, breadcrumb, size / modified / class / ETag, Load More | **Profile** — provider presets (AWS, MinIO, R2, B2, Spaces, Wasabi), keys stored in the vault |
| ![Object details](docs/screenshots/s3-details.png) | ![Sync dry run](docs/screenshots/s3-sync.png) |
| **Details** - the selected object's metadata and `x-amz-meta-*` headers; its tags (editable) and, on a versioned bucket, its versions with Restore and Delete sit below them | **Sync** - compare a local folder with the prefix by size either way, see what would move, then apply it as a Job; **Bucket Policy…** shows the policy and CORS rules read-only |
| ![Import AWS profiles](docs/screenshots/s3-import-aws.png) | ![Presigned URL](docs/screenshots/s3-presign.png) |
| **Import** profiles from `~/.aws/credentials` and `~/.aws/config` | **Presigned URLs** — GET or PUT, 15 minutes to 7 days |
| ![Guarded delete](docs/screenshots/s3-delete-guard.png) | ![Edit an object](docs/screenshots/s3-edit.png) |
| **Guarded delete** — prefixes and protected environments need the bucket name typed; shows versioning | **Edit objects** — double-click opens it in the editor; saving puts it back |
| ![S3 preview column](docs/screenshots/s3-preview.png) | ![S3 on a protected environment](docs/screenshots/s3-allow-writes.png) |
| **Preview** - the clicked object in a column of its own: a Preview heading, the file with its kind's icon, and its content | **Protected environment** - writes are refused with the environment's name until Allow Writes |
| ![Storage map of a bucket](docs/screenshots/s3-map.png) | |
| **Storage Map** (Ctrl+Alt+Shift+F1) - which folders use the space: the areas by size, the same as a table, and a click into a folder; it reads the listing only, with progress and Cancel | |

Stores wear their provider's logo (AWS, MinIO…) in the sidebar, the tab
and the dashboard. Click an object and a **preview** column beside its
details shows it - text (a `.json` object laid out), an image or rendered
Markdown - from a capped
read of at most 2 MiB that can be cancelled; the bucket and preview
columns can be hidden from the toolbar and every column resized.

On a **protected environment** the store is read-only until **Allow
Writes** - its toolbar button, shown while the tab is locked
(palette: S3: Allow Writes): Upload, New Folder, saving an edited object
back, Delete, saving tags, restoring or deleting a version and a Sync that
uploads are refused with a toast naming the environment, and a change of
environment locks the tab again. Allow Writes, from the button or the
palette, asks first, naming the environment. Downloads, a Sync that
downloads and presigned URLs are not held back; the typed delete stays on top.

### Containers (Docker, Podman, Kubernetes)

| | |
|---|---|
| ![Containers dashboard](docs/screenshots/containers-dashboard.png) | ![A Docker engine: containers](docs/screenshots/containers-docker.png) |
| **Dashboard** — every engine and cluster the workspace knows (Docker and Podman engines, Kubernetes contexts, Windows containers), **Scan Local** to find the ones on this machine and in WSL, the saved commands and Compose files, and the open tabs with their last picture | **An engine's tab** — the host's figures (running, stopped, images, volumes, networks), then Containers, Projects (Compose), Images, Volumes, Networks and the Swarm stacks, services and nodes as tables with a filter; a selected container's row offers start, stop, restart, remove, its logs (streamed into the Logs activity) and a shell in it |
| ![Images](docs/screenshots/containers-images.png) | ![Why did it restart](docs/screenshots/containers-why.png) |
| **Images and the rest** — images with size, age and id (pull, remove, prune), volumes and networks; a Kubernetes context shows namespaces, pods, workloads, services, config, nodes, events and custom resources, with YAML, pod logs, restart / scale / delete, `apply` behind a server-side dry-run diff, and port forwards; destructive verbs are guarded and read-only on a protected environment | **Why Did It Restart** (Ctrl+Alt+Shift+3) — how the last run of a pod or a container ended, in a sentence: out of memory with its limit, a failed probe, a command that failed or could not start, or stopped from outside; then the exit code, the times, the log of that run and the events |

The column of item kinds (Containers, Projects, Images, Volumes, Networks,
Swarm…) uses larger pictures, each kind in its own colour, and a
container's Ports offer **Open in Browser**.

### SQL databases (PostgreSQL, MySQL / MariaDB, SQLite)

Also SQL Server, ClickHouse and DuckDB, and Oracle and Db2 through the
vendor's ODBC driver, which you install (Oracle Instant Client ODBC, IBM Data
Server Driver for ODBC and CLI); the connection form lists the drivers ODBC
finds. Db2 is not yet verified against a server.

**Query tabs keep their text**: every query tab comes back after a restart
with what was typed in it, saved or not (up to 1 MiB a tab).

<p align="center"><img src="docs/screenshots/database-walkthrough.gif" alt="Database tool walkthrough: expand the schema tree and open a table's rows, write a join with completion, run it, run a script whose last statement fails with the error underlined in the editor, then on the protected Production connection see a DELETE refused, allow writes, and get asked to type the table name" width="960"></p>

| | |
|---|---|
| ![Schema browser and rows](docs/screenshots/db-browse.png) | ![Completion](docs/screenshots/db-completion.png) |
| **Schema browser** — schemas, tables, views and columns with types, indexes (functions and PK/FK/NOT NULL badges where the engine reports them); double-click a table for its rows | **Completion** from the schema cache — tables after FROM/JOIN, columns after an alias |
| ![Query and result grid](docs/screenshots/db-query.png) | ![Script with an error](docs/screenshots/db-script-error.png) |
| **Result grid** — streamed rows, NULL shown as NULL, numbers right-aligned, sort, filter, Copy As, Export | **Scripts** — one result tab per statement; the failing one is selected and the server's error position underlined |
| ![Refused on a protected environment](docs/screenshots/db-refused.png) | ![Guarded statement](docs/screenshots/db-guard.png) |
| **Protected environments** open read-only — writes are refused until **Allow Writes** | **Guards** — UPDATE/DELETE without WHERE, DROP, TRUNCATE ask first; on production the table name must be typed |
| ![Manual commit](docs/screenshots/db-manual-tx.png) | ![Cell viewer](docs/screenshots/db-cell-viewer.png) |
| **Transactions** — Auto-Commit or Manual Commit with Commit / Rollback and an open-transaction badge | **Cell viewer** — JSON pretty-printed, binary as a hex dump |
| ![Explain plan tree](docs/screenshots/db-explain.png) | ![Inline editing](docs/screenshots/db-edit.png) |
| **Explain** — the plan as a tree (JSON on PostgreSQL / MySQL, QUERY PLAN on SQLite) with cost, rows and times per node, the hottest nodes coloured, Explain Analyze for reads | **Inline editing** — a result from one keyed table edits in place (F2, Set NULL, Delete Row); Review & Apply shows the generated UPDATE / DELETE and runs them in one transaction through the guards |
| ![CSV import](docs/screenshots/db-import.png) | ![DB connection form](docs/screenshots/connection-db-form.png) |
| **Import CSV** into a table — delimiter, header and NULL options, a preview and a column mapping, then batched INSERTs in one transaction as a Job; **Export** adds Excel (.xlsx) | **Connection** — paste a `postgres://` / `mysql://` / `sqlite:` URL; the password goes into the vault; TLS modes and an SSH tunnel through any SSH profile |
| ![ER diagram from the catalog](docs/screenshots/db-erd.png) | ![Generated DDL](docs/screenshots/db-ddl.png) |
| **ER diagram** — the schema's tables and their foreign keys drawn as an ERD and opened in the Diagram Editor, columns badged PK / FK / UQ and the relationship's cardinality read from whether the key's own columns are unique; **Export** writes it as an SVG | **Generate DDL** — CREATE TABLE, CREATE INDEX and ALTER TABLE … FOREIGN KEY for a whole schema in any of the three dialects, whichever the source is, with IF NOT EXISTS, DROP first, indexes and keys each optional |
| ![Table designer](docs/screenshots/db-designer.png) | ![Schemas and databases](docs/screenshots/db-schema-ddl.png) |
| **Table designer** — Design Table… or New Table… opens a tab beside the queries: columns, indexes and foreign keys as a form (index and key columns picked from the table's and the referenced table's columns), the ALTER or CREATE script underneath, what the engine cannot do in place said in the script, and Apply through the same guards as a typed script; New Query or a history entry brings its own tab back to the front | **Schemas and databases** — right-click the tree to create, rename or drop a schema (a database on MySQL and ClickHouse), and on PostgreSQL and SQL Server a Databases group does the same for whole databases; a dialog shows the statement first, a drop asks for the name to be typed, CASCADE is an option that starts off, and what an engine cannot do is disabled with the reason |
| ![Schema compare and migration](docs/screenshots/db-compare.png) | ![Data compare](docs/screenshots/db-data-compare.png) |
| **Compare Schema** against another saved connection — tables, columns, keys and indexes as New / Missing / Differs with both spellings side by side, and a generated migration whose additive steps are SQL and whose drops are commented out | **Compare Table Data** — one table sampled on both sides by primary key under a row bound, the rows that are new, missing or differ (with the columns that differ named), and generated INSERT / UPDATE with deletes left commented |
| ![A result as a chart](docs/screenshots/db-chart.png) | ![A result compared with a pinned one](docs/screenshots/db-pin.png) |
| **Chart** (Ctrl+Alt+Shift+F11) - the rows shown as bars or lines: which column is the axis and which are the values is picked for you and can be changed; series of a far smaller scale get an axis of their own at the right | **Pin** (Ctrl+Alt+Shift+F2) and **Compare to Pinned** (Ctrl+Alt+Shift+F3) - keep a result, run the query again, and see the rows added, removed and changed by the table's key or by the columns picked |

### Redis

| | |
|---|---|
| ![Redis key tree and hash viewer](docs/screenshots/redis-browser.png) | ![Slow Log](docs/screenshots/redis-slowlog.png) |
| **Keys** — SCAN-backed tree grouped by prefix with each key's type, a filter, and a type-aware viewer: hashes, strings, lists, sets, sorted sets and streams, with TTL and inline editing behind a confirmation. **Console** runs guarded commands; **Info** shows the server. Protected environments default to read-only | **Slow Log** - the server's slow commands as a table, each duration in its log-level colour, and the clicked entry's detail below |
| ![Console](docs/screenshots/redis-console.png) | ![Info dashboard](docs/screenshots/redis-info.png) |
| **Console** - raw commands with history and completion, numbered replies and guards on a protected environment, whose tab is read-only until its unlock is confirmed (it asks first, naming the environment) | **Info** - memory, clients, ops/s, hit rate, keys and uptime as cards with five-minute sparklines, role and persistence, and every raw INFO section folded under them |
| ![Tools: big keys](docs/screenshots/redis-tools.png) | ![Streams](docs/screenshots/redis-streams.png) |
| **Tools** - **Slow Log** as a table with the clicked entry's detail below and each duration coloured from DEBUG to ERROR by how slow it was, Client List table (kill is guarded), the **big-key finder** (SCAN + MEMORY USAGE, top N with type, length and TTL, cancellable) and **Bulk Ops** that preview the keys a pattern matches before delete / expire / persist / rename-prefix, with the pattern typed back on a protected environment | **Streams** - length, consumer groups with pending counts, last id and the newest entries; **Pub/Sub** subscribes to channels and patterns on a second connection and publishes |
| ![Watching a key](docs/screenshots/redis-watch.png) | |
| **Watch** (Ctrl+Alt+Shift+Z) - the open key read again every 1 to 30 seconds while its tab is in front, with what changed, was added or removed told and coloured | |

### Logs

| | |
|---|---|
| ![Logs activity following a file](docs/screenshots/logs.png) | ![Record detail](docs/screenshots/logs-detail.png) |
| **Sources** — a local file followed like `tail -F` (rotation noticed, multi-gigabyte files opened at their tail), a file on an SSH host through `tail -F` on an exec channel, any command's output (local or remote), a Kubernetes pod's log, pasted text and a **Grafana** data source (Loki or Elasticsearch, read through the server's own query API with the logs' labels as fields, Follow polling for new lines, Load Older, and the server's own mark on its row and tab); saved sources grouped by environment in the sidebar, filter presets beside them | **Detail pane** — the record's fields with filter-by, exclude and pin-as-column actions, the raw line, Copy as JSON, bookmark and Open in Editor for `path:line` |
| ![Filter chips](docs/screenshots/logs-filter.png) | ![Logs tab in the dock](docs/screenshots/dock.png) |
| **Parsers and filters** — plain, JSON lines, logfmt, syslog, Nginx/Apache, PostgreSQL and JVM thread dumps detected from the first lines, levels normalised, terminal colour codes stripped at ingest so a coloured container log is readable *and* parsable, stack traces glued to their line; a thread dump becomes one record per thread with its state, locks and top frame as filterable fields (**Open Thread Dump…**, or paste one); filter chips (text, regex, level ≥, field, time; negatable), highlight rules, Follow and Pause, Find, Jump to Time, bookmarks, Save Filtered… | **App log in the dock** — the bottom dock's Logs tab shows HyperStack's own log at the level set in Settings → General → Behaviour, with a level picker, search, Copy and Clear; every error a tool reports lands there too |
| ![Merged sources with statistics](docs/screenshots/logs-merge.png) | ![Windows Event Log](docs/screenshots/logs-eventlog.png) |
| **Merge and statistics** — several saved sources in one view in time order, each record tagged with its source; the Statistics panel counts the filtered window by level, rate per minute, commonest messages and field values; highlight rules can **Alert** (a toast in front, a bell count on the tab behind, with a cooldown) | **journald and the Windows Event Log** — `journalctl -o json` on this machine or an SSH host with the unit's fields kept, and the Event Log followed through `Get-WinEvent` with levels mapped |
| ![Patterns](docs/screenshots/logs-patterns.png) | |
| **Patterns** (Ctrl+Alt+Shift+2) — every kind of message as one row, its numbers, names and ids left out: how often, the worst level, first and last seen, and **New** when it was first seen after a time you give. A click filters the list to it; counted in the background, so a large file stays usable | |

Each saved source wears a colour of its own, picked by its place in the
list so it is stable across restarts, on its sidebar row, its tab and its
dashboard card.

![A web server's folders on the left, the log it serves on the right](docs/screenshots/logs-http.png)

**HTTP Server** — for an application whose folder is published through a
web server and nowhere else (a static file server with a directory
listing; no SSH, no agent). Add Source → HTTP Server takes a URL — the
server, a folder on it or one log file, any host and port — and the tab
is two columns: the server's folders and files as a tree on the left
(folders first, size and date where the listing gives them, Refresh, a
toggle that hides the column), the picked file's log on the right.
Listings from Apache, nginx, Python's `http.server` or a hand-written
index page are read alike. The first read is the file's tail (History
Lines, 2,000 by default), fetched as a byte range rather than the whole
file; **Follow** polls for the bytes added since and notices a rotated
file; **Load Older** goes back a History Lines at a time to the file's
start. A server without byte ranges still works, by whole-file reads that
are skipped while the file is unchanged. Only text is read (a `.jar` is
refused with a sentence), the source only sends `GET` and `HEAD`, and a
URL carrying a sign-in is refused because a saved source is plain text.
Test Connection says what answered.

A log whose records end in a **JSON trailer** — a Spring Boot line, then
a JSON object on the next line with the following record running straight
on from its closing brace — is read as one record per line with the
object's keys as its fields, from any source.

![Following an Elasticsearch index pattern](docs/screenshots/logs-elasticsearch.png)

**Elasticsearch / OpenSearch** — Add Source → Elasticsearch (Index
Pattern) follows an index, a pattern or a data stream on a saved
`elasticsearch` connection: the Index Pattern and the Time Field are
picked from the cluster (typed when it cannot be reached), the Query is a
Lucene query string or, starting with a brace, Query DSL, and History
Lines goes up to 10,000. Test Connection says how many documents match
and how many of them the first read covers. The first read is the last
24 hours, newest last; each hit is a record with its time, its level and
the document's fields flattened to dotted paths, plus `_index` and `_id`.
**Follow** polls, reading the last 30 seconds again each time so a
document that becomes searchable late is still shown, once; **Load
Older** pages back inside a point in time where the server has one. A
partial answer (shards that did not answer) is said in the status line,
and a bad query or a missing index is the tab's error in the server's
own words. With a Kibana URL on the connection, **Open in Kibana** opens
Discover in the Browser on the pattern's data view with the same query
and the time range the tab has read; it is drawn disabled with its
reason while it cannot act. The source only reads; OpenSearch has not
been tried against a server here.

### Automation

One tab per build server or automation controller: **Jenkins**, **TeamCity**, **GitHub Actions**, **GitLab CI**, **Forgejo Actions**, **AWX** (Ansible Automation Platform) and **Puppet** (PuppetDB, with a Puppet Enterprise orchestrator for runs). The home tab is a dashboard of the saved servers with what the open ones are running and what failed today; Settings → Automation holds the servers and the limits.

| | |
|---|---|
| ![Automation dashboard](docs/screenshots/automation.png) | ![Following a Jenkins log](docs/screenshots/automation-jenkins-log.png) |
| **Dashboard** - saved servers with their products' marks, and totals from the servers open in tabs | **Runs and the log** - a job's runs with state, ref, duration and who, and the selected run's log followed while it runs |
| ![Cancel a run](docs/screenshots/automation-cancel.png) | ![Settings → Automation](docs/screenshots/automation-settings.png) |
| **Guards** - Cancel asks first; a protected environment's tab is read-only and the driver refuses Run and Cancel too, until the toolbar's unlock is confirmed: it asks first, naming the environment | **Settings → Automation** - a button per kind, and the credential the server takes (a Jenkins user and API token here), kept in the vault |
| ![A failed run beside the last good one](docs/screenshots/automation-compare.png) | |
| **Compare with Last Good Run** (Ctrl+Alt+Shift+4) - a failed run beside the last one that passed: the first line of its log that the good one does not have, times and ids left out, the parameters that differ and the commits between them; what a server does not give is said | |

- **Jobs** - Jenkins jobs (folders flattened), TeamCity build configurations, workflows, a GitLab project's refs with pipelines, AWX job templates, Puppet nodes with their latest report, each with its last run.
- **Projects** - a searchable column beside the jobs, hidden from the toolbar's first button: Jenkins folders, TeamCity and AWX projects, the connection's repository; pick one and the jobs list shows only its jobs.
- **Run** opens a form of the job's parameters - Jenkins parameters, `workflow_dispatch` inputs read from the workflow file, GitLab pipeline variables, AWX survey and extra vars - and sends nothing until it is filled in; a secret parameter is typed for one run and never kept.
- **Log** follows a running build every 2 s from where it got to; **Open in Logs** hands it to the Logs activity; **Open in Browser** opens the run on the server's own page.
- **Credentials** - username and password, token or API key, whichever the server takes, in the vault.
- **Older TeamCity** - a 9.x server signs in with a password (a Windows domain login as `DOMAIN\user`) under its `/httpAuth` path, tried by itself; tokens need TeamCity 2019.1 or later.
- **TeamCity behind single sign-on** - when TeamCity signs you in through Keycloak, Microsoft or similar, choose **Browser Session** and paste the `TCSESSIONID` cookie from a signed-in browser; when the session ends the tab says so and asks for a fresh one.

### Tracker

One tab per issue tracker or wiki: **Jira** (Cloud and Data Center), **Redmine**, **GitHub Issues**, **GitLab Issues**, **Forgejo Issues** and **Confluence** pages. The home tab is a dashboard of the saved trackers with what is assigned to you and due this week in the open ones; Settings → Tracker holds the trackers and how often they are read.

| | |
|---|---|
| ![Tracker dashboard](docs/screenshots/tracker.png) | ![A Redmine issue](docs/screenshots/tracker-redmine.png) |
| **Dashboard** - saved trackers with their products' marks, and totals from the trackers open in tabs | **Query and item** - the tracker's own query language with saved queries, the items with More, and the selected item's fields, description and comments as Markdown |
| ![Review an edit](docs/screenshots/tracker-review.png) | ![Settings → Tracker](docs/screenshots/tracker-settings.png) |
| **Guards** - Edit shows what will change, field by field, before it is sent; a read-only or protected connection disables every write and the driver refuses them too; a protected one's unlock asks first, naming the environment | **Settings → Tracker** - a button per kind, Cloud or Data Center for Atlassian's, and the credential the tracker takes (a Redmine API key here), kept in the vault |

- **Start Work** (Ctrl+Alt+S) - from an issue in one step: a branch named after it in the project you pick, its status moved and the project opened in the Editor. The branch comes first; when Git refuses, nothing else is done.

![Start Work on an issue](docs/screenshots/tracker-start-work.png)

- **Query** - JQL for Jira, CQL for Confluence, and for the others the words GitHub uses (`is:open label:bug assignee:ada`); saved queries are kept with the tracker.
- **Projects and Search Builder** (Redmine and Jira) - a searchable projects column, hidden from the toolbar's first button, runs the list for the picked project; the Search Builder's dropdowns (status, assignee, author, type, priority, from the server) write the query into the bar and run it.
- **Sub-tickets** - a ticket's page shows its parent and its sub-tickets (Redmine's, nested ones indented, and Jira's), each opening its own page.
- **Change Status** offers what the tracker's workflow allows - Jira transitions, Redmine's allowed statuses, open and closed on the forges.
- **Text** - Jira's Atlassian Document Format and wiki markup, Confluence's storage format and Redmine's Textile are shown and edited as Markdown; content Markdown cannot keep is named, and a Confluence page holding it is read-only.
- **Assistant** - Summarise This Ticket, Draft a Reply (Insert puts it in the comment box; nothing is sent by it), Suggest a Status.
- **Credentials** - username and password, token or API key, whichever the tracker takes, in the vault.

### Analytics

One tab per BI server, **Metabase** first (v0.48 and newer), through its REST API and read-only everywhere. The home tab is a dashboard of the saved servers; Settings → Analytics holds the servers (a password or an API key kept in the vault, Verify TLS or a CA file, Test Connection) and the limits. A server's tab signs in, shows the product, version, who is signed in and whether the version is a tested one, and can open the server's own page in the Browser. The **browse column** is Metabase's collection tree, a level at a time (collections first, each item in its kind's picture), with a filter over what is loaded and **Search** (`Ctrl+Alt+B`) over the whole server: kind filters for questions, models, metrics, dashboards and collections, and More for long result lists. Picking an item shows its page with Open in Browser and Copy Link. Picking a **question, model or metric** runs it (a job you can cancel) and shows it as a chart drawn natively with `egui_plot` (line, area, bar, row, combo with a right-hand axis when its series' scales differ, scatter, pie, number, progress), in the card's own series colours where it sets them, as a table that sorts and filters, or as the SQL behind it; its parameters are fields above the result (a parameter with a server value list is a picker), a value is written as its column settings ask (a currency's symbol, percentages, thousands separators) while the table still sorts it as a number, and Export saves CSV, JSON or Excel. A **dashboard** opens on Metabase's own 24-column grid (one column in a narrow pane): its tiles run as jobs a few at a time and draw as charts or tables, text, heading and link tiles are drawn from the dashboard, its tabs are a strip, its filters are fields with Apply (a text filter lists the server's values) and reach only the tiles they are mapped to, a tile's title opens its question, and Auto-Refresh reruns it while it is on screen. The tree's **Databases** section lists the server's databases, their tables and columns; picking one opens an **SQL page** (Run is a job you can cancel) whose editor has SQL colours and completion from the database's tables and columns and whose result is a table or a quick chart, off on a protected environment and where the account may not run SQL; **Open in Database** (here and on a question's SQL view) opens the query in a Database tab on the saved connection that is the same server. **Tableau Server** is the second provider (a username and password, or a Personal Access Token, into one site; the REST API version is detected and gated): the tree is projects, workbooks (opening to their views) and data sources; a **view** shows its picture and its data with filter fields typed as `Field=Value`, saves as PNG, CSV or PDF, and **Open Interactive** leads to the Browser, where Tableau draws it; **Extracts and Jobs** lists the extract refresh tasks and recent jobs, read-only. **SAS Viya** is the third (SAS Logon through a registered OAuth client, or an access token; each service probed once, since Viya has no one version call): folders and reports with Search, a **report**'s picture from the Report Images service with Open Interactive, **CAS libraries** with their tables and a row preview, and the recent **Jobs**, read-only. **Apache Superset** is the fourth (a username and password with the security provider, or an access token): the tree is Dashboards, Charts and Databases; a **chart** is drawn natively from its saved query context like a Metabase question; a **dashboard** opens on its grid with its tabs and its select filters; **SQL Lab** runs a read-only statement (anything but SELECT, WITH, SHOW, DESCRIBE or EXPLAIN is refused before it is sent) with **Open in Database**. **Power BI Report Server** is the fifth (a username and password, sent as HTTP Basic or by the NTLM handshake): the catalogue is a tree, a **paginated report** shows its picture and its data, a **Power BI report** its details with Open in Browser, a **KPI** its value against its goal with its trend, a **data source** its connection string with the password hidden, and **Refresh Plans** the cache refresh plans with their last run, read-only. **Grafana** is the sixth (a service-account token, or a username and password, with an optional organisation id): the tree is folders, nested folders included, and dashboards, then a **Data Sources** section; a **dashboard** opens on Grafana's 24-column grid with its panels drawn from data frames (time series, bars, a bar gauge, a stat, a gauge, a table, a pie, and logs as a list), its template variables as pick fields, a **time-range picker** in the toolbar (the relative ranges, or an absolute pair of ends) and Auto-Refresh; a drawn panel's **Open Picture** shows the server's own rendering of it beside the drawing where the server has the Image Renderer, and a panel type the tab does not draw shows its title with Open in Browser; **Explore** runs an ad-hoc query against a data source over a time range. The same `grafana` connection kind is the Logs activity's Grafana source (`docs/tools/logs.md` §21).

| | |
|---|---|
| ![Analytics dashboard](docs/screenshots/analytics.png) | ![A collection tree and an item](docs/screenshots/analytics-tree.png) |
| **Dashboard** - the saved servers, the open tabs and Start Here | **Browse** - Metabase's collections a level at a time, the picked item's page with Open in Browser and Copy Link |
| ![Search with kind filters](docs/screenshots/analytics-search.png) | ![Settings → Analytics](docs/screenshots/analytics-settings.png) |
| **Search** - the whole server, narrowed by kind, each result with its collection | **Settings → Analytics** - an API key or a password kept in the vault, Verify TLS or a CA file, Test Connection |
| ![A question as a chart](docs/screenshots/analytics-question.png) | ![A native question with its parameter](docs/screenshots/analytics-parameters.png) |
| **Chart** - a question runs when opened and is drawn natively (here a line over months); Run, Open in Browser, Copy Link and Export sit above it | **Parameters** - a native question's template tag as a field above its table; Chart, Table and SQL views |
| ![A dashboard](docs/screenshots/analytics-dashboard.png) | ![A dashboard with a filter applied](docs/screenshots/analytics-dashboard-filter.png) |
| **Dashboard** - Metabase's grid with its tabs and filter: a number and a line over the first row, each tile its own job | **Filter** - Category set to Gadget and applied: the bar and pie tiles it is mapped to narrow, the line chart does not |
| ![Databases and SQL](docs/screenshots/analytics-sql.png) | |
| **Databases and SQL** - the tree's Databases section down to a table's typed columns, a statement run as a job, and its result as a bar chart through the View picker | |

### ETL

Apache **Hop** projects, read from their folder and read-only, and **Hop Servers**, where runs are started, followed and stopped. Settings → ETL holds the projects (a name, a folder and an optional environment) and two limits. The same folder added as a project in the Editor is found to be a Hop project by its `project-config.json` and wears the Hop logo there too. The home tab is a dashboard of the saved projects; a project's tab reads its `project-config.json` (with `${PROJECT_HOME}` resolved; a folder with none still opens) and walks the folder as a job you can cancel, then shows what it found in a browse column you can hide and resize: **Pipelines** and **Workflows** with the project's folders beneath them (folders first, then files, each by name), **Metadata** with a row per kind and its count, and **Variables**. A **filter** field narrows the tree by name, and the arrow keys, Enter and Space walk it. **Search** (`Ctrl+Alt+H`) looks through the file names and the names of the transforms and actions inside them, from an index read once per Refresh; a result opens its file with that transform selected. Picking a file draws its **canvas**: the pipeline or workflow as its designer laid it out in Hop, rebuilt from the file - each transform or action a square with a picture for what it does at the file's own coordinates, its name under it, the hops between them and the notes around them. A disabled hop is dashed; a workflow's success and failure paths and a pipeline's error-handling hop each have their own colour, and a hop's tooltip says how it is followed. Drag or scroll to pan, Ctrl and scroll to zoom, `Home` to fit; click a node, or walk the nodes with the arrow keys and press Enter, to select it - the list of transforms or actions under the canvas follows, and the other way round. A file with no positions is laid out for you, and one with more nodes than Settings → ETL allows is listed instead of drawn. **Export SVG** saves the canvas as a file drawn for a white page. The dashboard's **Recent** lists the files you opened, with Remove and Clear History on right-click. Selecting a transform or an action opens its **detail** in a column beside the canvas and the list: its name, type and description, then every field its type carries, read generically so a type the app has never heard of still shows everything - an SQL statement in the read-only editor with SQL colours, a long value in a well, and a `${VARIABLE}` showing its value on hover. **Metadata** is a table per kind with the clicked row's detail under it - Connections (engine, host, port, database, username), Pipeline and Workflow Run Configurations, Datasets and Unit Tests - and a connection's **Open in Database** opens a Database tab on the saved connection that matches it by engine, host, port and database (a toast says so when none or several match; only the saved connection's id travels, never a credential). **Variables** lists what `project-config.json` sets. **Secrets stay out of sight:** a field or a variable whose key holds a secret word by whole words (`SMTP_PASS`, `dbPassword`, not `AUTH_LOCKOUT_THRESHOLD`) is masked until you press Show Secrets, and a password in Hop's own `Encrypted …` form is never decoded, never shown and never kept - it reads *Not shown*, and the pattern is redacted from every error and log line. **File Facts** (path, size, when it changed, counts) open under a file's title; **Copy Path** copies the picked file's path and **Open in Editor** opens it in the Editor. A **Hop Server** is a connection of its own (Settings → ETL, under the projects: URL, Username and Password kept in the vault or a saved credential, Verify TLS, an environment and the Hop environment the server was started with), with Test Connection. It opens in its own tab: the server's status, uptime, memory, load and whether its JSON API answered; its pipelines and workflows in one table, newest first, with a filter; and, beside the list, the picked run's facts, its transforms with their row counts, and its **log**, coloured by level, fetched from the last line held, with Copy and Follow. **Run…** runs the server's own copy of a file - a path inside the server's project, nothing is uploaded - with a run configuration picked from the server's own, a log level and parameters; it is a job, and cancelling it stops the run on the server. **Stop** stops the picked run after a confirmation, and Auto-Refresh re-reads the status every five seconds. A project's tab has **Run on Server…** for the picked pipeline or workflow, which hands the run to the server's tab. A server whose environment is protected, or whose Hop environment is named for production, refuses Run and Stop until **Allow Writes**; a connection marked read-only refuses them always. Hop Server has no call that runs a unit test, reports its version or lists its environments, so none of those is offered (`docs/tools/etl.md` §4.9).

| | |
|---|---|
| ![ETL dashboard](docs/screenshots/etl.png) | ![A Hop project's tab](docs/screenshots/etl-project.png) |
| **Dashboard** - the saved Hop projects with the Hop mark, the pipelines and workflows of the open ones, and Recent: the files opened here, each with its kind's picture | **A pipeline's canvas** - the tree (Pipelines and Workflows with their folders, Metadata by kind, Variables) with its filter, and the picked pipeline drawn where its designer put each transform, with the hops between them; the list of its transforms under the canvas |
| ![A workflow's canvas](docs/screenshots/etl-workflow.png) | ![Search in a Hop project](docs/screenshots/etl-search.png) |
| **A workflow's canvas** - each action with a picture for what it does, the success path and the failure path in their own colours, and an action selected | **Search** - file names and the transforms and actions inside them, each result with its type and its file's path; the picked result's transform is selected on the canvas |
| ![A transform's detail](docs/screenshots/etl-detail.png) | ![A Hop project's connections](docs/screenshots/etl-connections.png) |
| **A transform's detail** - beside the canvas and the list: its facts and its type's own fields, the SQL statement in the read-only editor | **Metadata → Connections** - the project's connections with the clicked one's detail, its password *Not shown*, and Open in Database |
| ![A Hop project's variables](docs/screenshots/etl-variables.png) | ![A Hop Server's tab](docs/screenshots/etl-server.png) |
| **Variables** - what `project-config.json` sets, a value masked when its name is a secret by whole words | **A Hop Server** - its status figures, its pipelines and workflows newest first, and the picked run beside them: its facts, its transforms with their row counts and its log, coloured by level |
| ![Settings → ETL](docs/screenshots/etl-settings.png) | ![The tables a Hop project reads and writes](docs/screenshots/etl-tables.png) |
| **Settings → ETL** - the Hop projects and the Hop Servers, and the picked server's form: its name, URL, credential, TLS and environments, with Test Connection | **Tables** - every database table the project names, how many transforms and actions read and write it, and which ones |

### Identity

One tab per identity server, **Keycloak** first (22 to 26), through its Admin REST API. The home tab is a dashboard of the saved servers, the realms and users of the open ones and this workspace's Recent Changes; Settings → Identity holds the servers, the page size and the request timeout.

| | |
|---|---|
| ![Identity dashboard](docs/screenshots/identity.png) | ![A user in a Keycloak realm](docs/screenshots/identity-users.png) |
| **Dashboard** - saved servers with the Keycloak mark, figures from the open tabs, and every change this workspace sent, with its outcome | **Users** - search with Exact and a status filter, paged with the server's count; the user's Details, Attributes, Credentials, Groups, Role Mapping and Sessions beside the list |
| ![Delete with a typed confirmation](docs/screenshots/identity-delete.png) | ![Settings → Identity](docs/screenshots/identity-settings.png) |
| **Guards** - deleting, regenerating a secret or logging out a realm asks for the name to be typed; a save shows each changed field before → after | **Settings → Identity** - Client Credentials, Admin Password or an Offline Token, the secret in the vault, Verify TLS or a CA file, and Test Connection filling the realm lists |
| ![Why a user has a role](docs/screenshots/identity-why.png) | |
| **Why?** - each way a user comes to a role: assigned to them, or through a group and the composite roles that hold it | |

- **Sections** - Users, Groups (a tree loaded a level at a time), Realm Roles, Client Roles, Clients (settings, secret shown for 30 s and copied with the clipboard cleared after 60 s, regenerate, service-account roles), Sessions, Login Events and Admin Events (filters, the level word in the log colours), Realm Settings, and Export Realm as a cancellable job.
- **Writes** - add users, groups, sub-groups, roles and clients; edit through read-merge-write so fields not on the form are kept; enable, disable, reset a password (temporary by default, with the realm's password policy shown), log out, join groups, assign roles.
- **Looking deeper** - Show Effective lists the realm and client roles a user holds through composites and groups, and **Why?** on a role lists every way they come to it; Include Sub-Group Users lists a group's members across its whole subtree; the realm export and admin events open as JSON in the read-only editor (colours, search).
- **Version** - Keycloak shows its version only to master-realm admins; a realm-scoped account can add an optional Version Lookup account in Settings → Identity, used once on connect to read it for the tab's header.
- **LDAP directories** - OpenLDAP, 389 Directory Server, FreeIPA, OpenDJ and any LDAP v3 directory through the same Users and Groups pages: `ldap://`, `ldaps://` or StartTLS, a bind DN with its password in the vault (or an anonymous, read-only bind), the users and groups bases and filters; search, create, edit attributes, rename, reset a password, nested and posix groups, join and leave. A directory's naming contexts are its realms; the **Directory** section shows the tree a level at a time, with every attribute of an entry in a raw editor (reviewed before save), Move To and Delete; the sections a directory has no use for are shown disabled with the reason.
- **Active Directory** - a domain controller (Active Directory or Samba AD) as its own connection kind, bound with a user principal name over `ldaps://` or StartTLS. Accounts are listed by logon name with their Enabled state; a user's page has Enable / Disable, a Locked Out chip with **Unlock**, Change Password at Next Logon and an **Account Expires** date. Reset Password is sent only over an encrypted connection and refused in words on a plain one. A new account starts disabled until it has a password. Groups show their kind (Security or Distribution) and scope; a user's Groups tab lists the effective membership, with the groups reached through another group marked Inherited.

  ![An Active Directory account that is locked out](docs/screenshots/identity-active-directory.png)

  ![Settings → Identity: Version Lookup](docs/screenshots/identity-version-lookup.png)

- **Palette and assistant** - each verb (Enable User, Reset Password…, Delete…, Assign Role…, Show / Copy / Regenerate Client Secret …) is a palette command on the selected object; the AI assistant on the toolbar's right explains a user's roles, a failing login or the events, with secrets masked.
- **Safety** - a production-tier connection opens read-only until Allow Writes; the realm's own clients and built-in roles are never offered for deletion; every write is logged to the workspace's `idm/audit.jsonl` by field name, never value; secrets are masked wherever server JSON is shown.
- **Credentials** - a confidential client's secret (preferred), an admin password through `admin-cli`, or an offline token, in the vault; tokens live only in memory.

### Queue

One tab per message broker: **RabbitMQ** (through its management API), **Kafka**, **Redis Streams**, **NATS** JetStream and **MQTT** 3.1.1 / 5. The home tab is a dashboard of the saved brokers with totals from the open ones; Settings → Queue holds the brokers and the limits.

| | |
|---|---|
| ![Queue dashboard](docs/screenshots/queue.png) | ![RabbitMQ peek](docs/screenshots/queue-rabbitmq.png) |
| **Dashboard** - saved brokers, and totals of queues, topics and ready messages from the brokers open in tabs | **Peek** - a RabbitMQ queue read without losing its messages: the requeue is stated first, then headers, properties and the body |
| ![Kafka consumer lag](docs/screenshots/queue-kafka-lag.png) | ![Settings → Queue](docs/screenshots/queue-settings.png) |
| **Consumer lag** - a Kafka group's committed offset, latest offset and lag per partition, beside the topic list | **Settings → Queue** - one button per broker kind, the brokers list, and a credential of whichever kind the broker takes, kept in the vault |
| ![Publish with broker picks](docs/screenshots/queue-publish-picks.png) | ![Sending dead letters back](docs/screenshots/queue-send-back.png) |
| **Publish** - a RabbitMQ message's Exchange and Routing Key filled from what the broker lists, the exchange list open | **Send Back** - where the messages of a RabbitMQ dead-letter queue came from and why, before any of them is moved |

- **Destinations** - queues, topics or streams with the figures their kind has (RabbitMQ ready / unacked / consumers / rates per vhost, Kafka partitions and offsets, a stream's length and groups, NATS messages and consumers, and for MQTT the topics seen during a bounded look at `#`), refreshed while the tab is on screen.
- **Peek** reads up to 50 messages (1 MB) without consuming them, JSON pretty-printed and binary shown as hex with its headers; RabbitMQ can only read by requeueing, and the pane says so before the first peek.
- **Publish** to a destination picked from the broker's list, with headers, a routing key or record key, a partition, or QoS and retain; the RabbitMQ exchange and routing key, the NATS subject and the Kafka partition are picked from what the broker lists, or typed.
- **Consumers** - Kafka groups with lag per partition (cancellable, with progress), Redis stream groups with pending and lag, NATS consumers, RabbitMQ consumers; **Bindings** for a RabbitMQ queue.
- **Send Back** (RabbitMQ, Ctrl+Alt+Shift+F4) returns the messages of a dead-letter queue to the queues they came from, or to one you pick: each is copied first and taken off only when the broker has it there; the first that cannot be sent ends the run with the reason, and the queue's name is typed to confirm. Classic and quorum queues both; before RabbitMQ 4.3 a quorum queue with a delivery limit is not read, by Peek or Send Back, because each read there counts towards dropping the message.
- **Guards** - Purge asks first, Delete asks for the name to be typed, and a protected environment's tab is read-only with the driver refusing writes too, until the toolbar's unlock is confirmed for that tab: it asks first, naming the environment.
- **Credentials** - username and password, token or API key, whichever the broker takes, in the vault; Kafka SASL PLAIN, SCRAM-SHA-256/512 and OAUTHBEARER.

### Email

One tab per **SMTP catcher** - the server a developer's application "sends" its test mail to: **Mailpit**, **MailCatcher**, **MailHog**, **smtp4dev** and **Inbucket**, each through its own HTTP API behind one provider. The home tab is a dashboard of the saved servers with the messages and unread mail of the open ones; Settings → Email holds the servers (the URL, a credential that is None by default or a username and password, token or API key kept in the vault, Verify TLS and a CA file, Test Connection with the product and its version) and three settings: **Live Refresh Every** (5 s), **Messages per Page** (50) and **Largest Attachment Previewed** (5 MB). It is not a mail client: it reads catchers, never a real mailbox, and **it never sends mail** - no compose, reply, release or relay.

| | |
|---|---|
| ![Email dashboard](docs/screenshots/email-dashboard.png) | ![A MailCatcher tab](docs/screenshots/email-mailcatcher.png) |
| **Dashboard** - five saved servers, each with its product's coloured mark, and the messages and unread mail of the servers open in tabs | **A server's tab** - the list (subject first) beside the picked message, here MailCatcher's weekly report on its HTML tab: the sanitised preview in blocks (its links and its source scroll under it), with the action row below |
| ![An Inbucket mailbox](docs/screenshots/email-inbucket-mailbox.png) | ![A Mailpit tab](docs/screenshots/email-mailpit.png) |
| **Mailboxes** - Inbucket's `ada` mailbox picked above the search field, the weekly report on its HTML tab | **Mailpit** - the unread and attachment marks beside the subject, the weekly report's HTML preview and the action row |
| ![Two mails compared](docs/screenshots/email-compare.png) | ![A mail at the width of a phone](docs/screenshots/email-width.png) |
| **Compare** (Ctrl+Alt+Shift+F12) - a mail beside another of the list: the headers, the links and the text that differ. Nothing the mails link to is loaded | **Width View** (Ctrl+Alt+Shift+W) - the mail itself as a phone (375 px) or a desktop (1024 px) draws it, with scripts, forms, links and everything remote blocked. Windows only |

- **The list** - the unread mark (where the server keeps the flag) and the attachment mark, then Subject, From, Received, Size and To, newest first, with the status line and paging. The search goes to the server where it searches (Mailpit's `from:`, `to:`, `subject:`, `is:unread`, `has:attachment` …; MailHog's sender, recipient or content; smtp4dev's terms) and is done in HyperStack elsewhere, which the status line says. Click, Ctrl+click and Shift+click select several; the arrow keys walk the list.
- **Mailboxes** - smtp4dev's are listed by the server; Inbucket cannot list its own, so the connection names the ones to watch (Settings → Email → **Mailboxes**). The Mailbox field above the search picks or types one.
- **The message** beside the list - its facts (From, To, Cc, Bcc, Reply-To, Date, Size), then **Text**, **HTML** (a sanitised preview that runs nothing, with the message's pictures where the sender put them - inline and embedded ones at once, pictures from the web only after **Load Remote Images** for that message, which is never remembered - the message's links with Copy and Open in Browser, and the source), **Headers**, **Raw** and **Attachments** (save one, preview an image). **Open in Browser** shows the server's own rendering in the Browser activity, never with a password in the address; **Save .eml**, **Copy Link** and **Copy Message ID**. Every product's raw source is read by one MIME decoder, and a message that will not decode is shown by its headers and source.
- **Delete** asks first, naming the message or the count; **Delete All** wants the server's name typed back; **Mark Read** and **Mark Unread** where the server keeps the flag. A verb the server cannot do is drawn disabled with the reason, and a protected environment's tab refuses every write until **Allow Writes**.
- **Live** lists the page again every few seconds while the tab is shown, new mail at the top and the selection kept.
- **Private by design** - nothing of a message is logged or written to disk unless you save it, and the AI assistant sees a message's header facts only, its body only while **Share Body with AI** is on for that message.

### NoSQL (MongoDB and CouchDB)

| | |
|---|---|
| ![MongoDB find view](docs/screenshots/nosql-browser.png) | ![Document JSON column](docs/screenshots/nosql-document-json.png) |
| **Containers** — databases and collections (MongoDB) or databases and document counts (CouchDB); a collection opens in **Find** with filter, projection and sort, the documents as a table and a JSON editor with delete/update guards; **Aggregate** and **Indexes** are beside it | **Document** - the clicked document's JSON in the right column, with Save, Delete and Cancel |
| ![Aggregate](docs/screenshots/nosql-aggregate.png) | ![New Index](docs/screenshots/nosql-index.png) |
| **Aggregate** - a JSON pipeline with a page limit, previewed as a table or JSON | **Indexes** - each collection's indexes, with **New Index** (MongoDB: order, unique, sparse, expiry, a partial filter; CouchDB: a Mango index; Cassandra: one column), which shows its command before it runs, and **Drop Index**, which asks for the index's name; both are off on a protected environment |
| ![Explain](docs/screenshots/nosql-explain.png) | ![Schema](docs/screenshots/nosql-schema.png) |
| **Explain** (Ctrl+Shift+Q; MongoDB and CouchDB) - the index that finds the documents or that every one is read, what was examined for what was returned, and the plan's steps with the server's JSON | **Schema** (Ctrl+Shift+I) - the fields a sample of the collection has, their types with their share, how often each is there and an example; **Export JSON Schema** writes it as draft 2020-12 |
| ![Import](docs/screenshots/nosql-import.png) | ![Copy To](docs/screenshots/nosql-copy.png) |
| **Export** and **Import** (Ctrl+Alt+E, Ctrl+Alt+I) - a collection, or what the filter matches, to a JSON array, JSON Lines, MongoDB Extended JSON or CSV; and a file into MongoDB or CouchDB with a preview, a type per CSV column, new documents or replace what matches, and a dry run | **Copy To** (Ctrl+Alt+O; MongoDB and CouchDB) - to another connection, database or name, with fields masked, left out or renamed; one that was stopped goes on from there, and a protected target asks for its environment's name |
| ![Views](docs/screenshots/nosql-views.png) | ![Replication](docs/screenshots/nosql-replication.png) |
| **Views** (Ctrl+Alt+W; CouchDB) - a database's views in the browse column, asked by key, start and end key, reduced and grouped, with the document of a row beside it; **New View**, **Edit View** and **Delete View**, where a function CouchDB refuses shows the server's own error and a design document changed meanwhile is not overwritten | **Replication** (Ctrl+Alt+Y; CouchDB) - what the server replicates, with its state, the documents copied and its reason when it fails; **New Replication** from one saved connection to another, once or continuously, and **Cancel** or **Remove**, which ask first |
| ![Two documents compared](docs/screenshots/nosql-compare.png) | |
| **Compare** (Ctrl+Alt+Shift+F8) - the open document beside another of the results or a pasted one, field by field; the order of fields is no difference | |

Click a document in Find or Aggregate and its JSON opens in a resizable
column to the right of the results; the database column can be hidden
from the toolbar and resized.

| | |
|---|---|
| ![The Search tab on an Elasticsearch cluster](docs/screenshots/nosql-elastic-search.png) | ![The cluster's health on the dashboard](docs/screenshots/nosql-elastic-health.png) |
| **Elasticsearch / OpenSearch** - a cluster opens in a **Search** tab: the header names the product, version, cluster and health; the browse column lists indices with their health, aliases, data streams and Kibana's saved objects, with a filter and **Show Hidden**; the views are Overview, Search, Mappings, Aliases and Lifecycle | **Health on the dashboard** - each cluster's card says its health, nodes and unassigned shards (`Green · 1 node · 0 unassigned`), asked when the dashboard is shown and on **Refresh Cluster Health** |

An `elasticsearch` connection is set up in Settings → Connections: the
**URL** of a node or load balancer, a credential of None, Username and
Password, Token or **API Key** (sent as `Authorization: ApiKey`), the
secret kept in the vault, **Verify TLS** and a **CA File**, an optional
**Kibana URL** (with its space path; one pasted from Kibana's address bar
is cut back to its base) and an optional **Default Index Pattern**, which
the Search tab and the Logs source start with. Test Connection names the
product, its version and the cluster. In the Search tab, **Search** takes
a Query DSL body (Run on Ctrl+Enter, a job you can cancel) or a Lucene
line in the quick bar with a Size; the hits are a table, a tree or JSON
with `_id` and `_score` first, the picked hit's JSON beside them, **Load
More** up to 10,000 hits, the aggregations, and the total and time in
the status line. **Mappings** lists each field's type, analyzer and
options beside the raw JSON; **Aliases** and **Lifecycle** (ILM, or ISM
on OpenSearch) are tables. The tab reads: a body goes to `_search` and
nowhere else. With a Kibana URL, **Saved Objects** in the browse column
lists Kibana's dashboards, saved searches and data views, each opened in
the Browser, and **Open in Kibana** opens Discover on the target with
the body's query. OpenSearch and OpenSearch Dashboards have not been
tried against a server here.

| | |
|---|---|
| ![Cassandra rows, paged by state](docs/screenshots/nosql-cassandra-rows.png) | ![The CQL console](docs/screenshots/nosql-cassandra-console.png) |
| **Cassandra / ScyllaDB** - keyspaces (the `system` ones last, muted) and their tables and views, each table's key in its tooltip; a table's rows a page at a time by the driver's paging state (**Next**, **Previous**, **Page n**), the key columns first with a key glyph, and the filter box taking what follows `WHERE` in CQL | **CQL Console** - one statement with completion from the schema (Ctrl+Space), **Run** on Ctrl+Enter, the rows in the grid a page at a time, **Cancel**, and **History** of the statements and their row counts |

A `cassandra` connection (Apache Cassandra 3.11 and later, and ScyllaDB)
is set up in Settings → Connections: **Contact Points** (one or several
`host` or `host:port`, separated by commas), **Port** (9042 for the points
that name none), **Keyspace** and **Datacenter** (both pick fields filled
by the last Test Connection), **User** and **Password** (in the vault),
and **TLS** with **Verify TLS** and a **CA File**; no URL import and no
SSH tunnel. Test Connection runs a CQL query and says the product, its
release, the cluster and the datacenter (`Cassandra 5.0.9 · hs-bench ·
dc1`); a datacenter the cluster lacks is refused naming the ones it has.
Each row is a document (decimals and varints whole, nanosecond times,
`NaN` and `Infinity` as strings); **Save**, **New Row** and **Delete**
show the CQL in **Review the Statement** and run exactly that text - an
`UPDATE` of only what changed on the whole primary key, an `INSERT` that
says it overwrites a row with the same key, a `DELETE` on the whole key;
key columns, counters and shortened blobs are refused in words. A filter
the server refuses (one that needs `ALLOW FILTERING`, which the pane
never adds) is said in the pane; **Count** warns that it is a full scan;
**Delete Matching** is not offered; **Indexes** lists the primary key and
the secondary indexes. In the console a statement is classified before
it is sent: reads run, `INSERT` / `UPDATE` / `DELETE` / `BATCH` are asked
first, and `TRUNCATE`, `DROP`, `ALTER`, `CREATE`, `GRANT` and `REVOKE`
ask for the object's name to be typed. A read-only profile, and a
protected environment until Allow Writes, refuse every write; there
`TRUNCATE` and `DROP` are refused outright. ScyllaDB is the same kind,
named in Test Connection, but has not been tried against a server here.

| | |
|---|---|
| ![Address Translation](docs/screenshots/nosql-cassandra-translation.png) | **Address Translation** - a node in a container or behind NAT advertises an address this machine may not reach. Under Server, rows of **Advertised Address** (an IP, as the node reports it) and **Reachable Address** (a host or IP, resolved when the session opens; `{{variables}}` allowed; a port left out is the Port above) send that node elsewhere; a node not in the list is reached as it advertises. A row that does not parse is said under the table and Save waits for it. When a node does not answer, the error names it (and where a translation sent it), and Test Connection and the tab offer **Add a Translation**, a row from that address to the first contact point, for you to check and save |

| | |
|---|---|
| ![DynamoDB items](docs/screenshots/nosql-dynamodb.png) | **DynamoDB** (AWS and DynamoDB Local) - a region's tables in the browse column and their items a page at a time, the key columns first. The filter is JSON: when it gives a partition key, of the table or of an index that can answer it, it becomes a Query, and else a Scan; the status line says which, on what index, and the capacity units it took |

A `dynamodb` connection is set up in Settings → Connections: **Region**,
an **Endpoint** for DynamoDB Local (empty for AWS), **Access Key**,
**Secret Key** and, for temporary keys, **Session Token**, typed or filled
by **Import From AWS Profile**; the secrets are kept in the vault. A
filtered Scan or a Count of a table over 10 MB asks first, with the
table's size and about what it costs. A click opens an item as JSON, with
sets, binary and long numbers marked by their type; **Save**, **New Item**
and **Delete** write one item at a time, and a save is refused when the
item has changed since it was read. **Indexes** lists the global and local
ones, **Schema** and **Export** read as they do for the other stores;
Import, Copy To, Delete Matching, and making or deleting a table are not
offered. It has not been tried against AWS itself.

For every store, a failed Find is said in the pane, each table or
collection keeps its own filter, and a read in flight can be cancelled
(**Cancel** beside the spinner, or **NoSQL: Cancel the Read**).

### API client

| | |
|---|---|
| ![API client](docs/screenshots/api-client.png) | ![API client scripts](docs/screenshots/api-client-scripts.png) |
| **Requests** — method, URL with `{{variables}}`, params, headers, body (JSON, text, XML, form, multipart, binary), auth (inherit, basic, bearer, API key); response as pretty, raw or preview with headers, cookies, tests and console; Copy as curl, Import curl; history | **Scripts** — pre-request and post-response JavaScript with the `pm` API (`pm.environment`, `pm.globals`, `pm.collectionVariables`, `pm.request`, `pm.response`, `pm.test`, `pm.expect`, `console`), snippets, collection libraries; **Assertions** - a table of checks on the response (status, header, JSON path, body, time, size) that needs no script, with its results in the Tests tab; Postman v2.1 collections and environments import and export; **Export as OpenAPI** writes a collection or a folder as an OpenAPI 3 document, with the responses kept by Save as Example |
| ![API client AI assistant](docs/screenshots/api-client-ai.png) | ![Manage Collection: Variables](docs/screenshots/api-manage-variables.png) |
| **Assistant that fills the client** — ask for a collection, a request, headers, a body, auth, scripts or docs; the answer's `hs-api` block gets **Apply**, which edits the open request and the collections exactly as the sidebar would. Nothing is sent until you press Send | **Manage Collection** — one tab per concern: General, Variables (edit key and value in place), Globals, Authentication, Script, Package Library and Documentation; changes save as you type |
| ![Manage Collection: Authentication](docs/screenshots/api-manage-auth.png) | ![Manage Collection: Documentation](docs/screenshots/api-manage-docs.png) |
| **Authentication** — inherit, none, Basic, Bearer, API key, **OAuth 2.0** (client credentials, password and refresh-token grants, token cached until it expires) or **AWS Signature V4** at the collection, folder or request level | **Documentation** — the collection's Markdown source in the Documentation tab, saved with the collection |
| ![Variable tooltip](docs/screenshots/api-variable-tooltip.png) | ![Open Here cards](docs/screenshots/api-open-here.png) |
| **Variable tooltips** - hover a `{{variable}}` in the endpoint to see its value, or that it is not set | **Open Here** - the dashboard's cards for the open tabs, each with the tab's icon and the request's method in its colour |
| ![Assertions](docs/screenshots/api-assertions.png) | ![Collection runner](docs/screenshots/api-runner.png) |
| **Assertions** - checks on the response without a script: the status, a header, a JSON path, the body, the time or the size, compared with an expected value; the results are in the Tests tab with the scripts' own | **Collection runner** - Run… on a collection or folder sends its requests in order, each with its scripts and assertions: iterations, a delay, a CSV or JSON data file whose rows become variables, stop on the first failure, cancel at any time. Results fill a table with the picked request's tests, console and response beside it; every run's report is kept under the workspace's `reports/`, opens again from Past Runs and exports as an HTML page |
| ![API Client proxy settings](docs/screenshots/api-proxy.png) | ![Cookie jar](docs/screenshots/api-cookies.png) |
| **Proxy** - Settings → API Client chooses the proxy every request goes through: the system's, none, or one of your own with a user, a password kept in the vault and a list of hosts that are reached directly. A request's Settings tab can choose another proxy, or none, for itself | **Cookie jar** - a cookie a response sets (a redirect's too) is kept for the active environment and sent with the requests it matches; cookies with an expiry outlive a restart, stored in the vault and in no file. The sidebar's **Cookies** opens the jar: Domain, Name, Value (covered until Show Values), Path, Expires and Flags, with Remove and Clear Cookies. Settings → API Client turns cookies off for every request, a request's Settings tab for itself |
| ![Client certificates](docs/screenshots/api-certificates.png) | ![WebSocket](docs/screenshots/api-websocket.png) |
| **Client certificates** - Settings → API Client names, per host, the certificate a server that asks for one (mutual TLS) is shown: a PEM certificate and key or a PKCS#12 file, the passphrase in the vault, and a CA file to trust for that host | **WebSocket** - choose WS and Connect: send text, JSON or binary, keep messages with the request, and read the conversation as a table with the picked message beside it |
| ![Server-Sent Events](docs/screenshots/api-events.png) | ![GraphQL](docs/screenshots/api-graphql.png) |
| **Server-Sent Events** - send a request that is answered with an event stream and its events are listed as they arrive; a dropped stream is asked for again from the last event, until Stop | **GraphQL** - a query with its variables; Fetch Schema lists the server's types, fields and arguments beside it, and a server's errors stand above the response |
| ![Saved examples](docs/screenshots/api-examples.png) | ![Mock server](docs/screenshots/api-mock.png) |
| **Saved examples** - Save as Example keeps a response with its request, secrets in a JSON body masked; the Examples tab edits its name, status, headers and body, and Export as OpenAPI writes it into the document | **Mock server** - answers on this computer with a collection's saved examples, or an OpenAPI file's: matched by path, method, query and headers, with parts of the request filled in, and every request listed; other computers only when asked for |
| ![gRPC](docs/screenshots/api-grpc.png) | ![A response compared](docs/screenshots/api-compare.png) |
| **gRPC** - choose GRPC, or type a `grpc://` or `grpcs://` URL: the services come from the server's reflection or from `.proto` files (no `protoc` needed), picking a method fills in an example message, and the message, the metadata, each answer and the status are listed as they come. Unary and server-streaming calls, with Cancel, the request's authentication and the host's client certificate | **Compare** (Ctrl+Alt+Shift+U) - a response beside the one before it or a saved example: status, headers and body, JSON field by field. **More → Copy as Code** writes the request as Java, JavaScript, Python or Go, beside Copy as curl |

Collections are JSON files in the workspace; variables resolve through the
collection, the active environment (vault secrets only when sending) and
globals. Hover a `{{variable}}` in the URL, Params, Headers or Body - or in
any other activity's field - to see its value; a secret stays masked. A non-GET request to a protected environment asks first.

### Devtools

| | |
|---|---|
| ![JWT](docs/screenshots/devtools-jwt.png) | ![Hashes](docs/screenshots/devtools-hashes.png) |
| **JWT** — decode with claim explanations and expiry, verify with a secret or public key, sign for testing (HS256/384/512, RS256/384/512, ES256); the secret can be saved to the environment (vault) | **Hashes** — MD5, SHA-1/2/3, BLAKE3, CRC32 of text or a file, HMAC, hex or Base64, compare field |
| ![Jasypt](docs/screenshots/devtools-jasypt.png) | ![PKI messages](docs/screenshots/devtools-pki.png) |
| **Jasypt** — `PBEWithMD5AndDES` and `PBEWITHHMACSHA512ANDAES_256` property encryption with jasypt's salt/IV layout and `ENC(…)`, plus the legacy DES/AES/MD5 DataEncryptor | **PKI messages** — sign with RSA and encrypt with AES-256-GCM under a shared key derived from a device id, then decrypt and verify, for both request and response flows |
| ![Network Check](docs/screenshots/devtools-net.png) | ![Listening ports](docs/screenshots/devtools-ports.png) |
| **Network Check** - a DNS lookup (A, AAAA, CNAME, MX, TXT, NS), a TCP connect check with its timing, an HTTP check with status, timing and headers, and a TLS certificate viewer with the chain, validity and alternative names | **Listening Ports** - what is listening here with the owning process and PID, filtered, with a guarded Kill Process; **Snippets** keeps code, SQL and shell with the workspace, and the **.env editor** masks secret-looking keys |
| ![Regex Tester](docs/screenshots/devtools-regex.png) | ![Text Diff](docs/screenshots/devtools-diff.png) |
| **Regex Tester** — a pattern with flags, every match with its groups and positions, and the text with matches marked; the same engine as the app's filters | **Text Diff** — two texts side by side, changed lines marked, whitespace-insensitive mode, copy as a unified diff |
| ![Base64](docs/screenshots/devtools-base64.png) | ![URL](docs/screenshots/devtools-url.png) |
| **Base64** - auto-detected text, pictures and documents, data URIs and Basic auth headers; the decoded text with a hex dump | **URL** - Component, Full URL or Form encoding, a parts table and strict mode |
| ![YAML](docs/screenshots/devtools-yaml.png) | ![Generators](docs/screenshots/devtools-generators.png) |
| **YAML** - check with line-numbered problems, convert to and from Java `.properties`, and to and from JSON with the key order kept (all of YAML read: anchors, flow maps, several documents) | **Generators** - UUID v4/v7/Nil, numbers, passwords and passphrases with a seed and entropy, and Lorem Ipsum by paragraphs, sentences, words or exact characters |
| ![Cron](docs/screenshots/devtools-cron.png) | ![Unit conversion](docs/screenshots/devtools-units.png) |
| **Cron** - build a schedule and read it in Unix, Spring and Quartz dialects, with an expression checker | **Units** - time, epochs, number bases, data sizes, durations and bandwidth, with every unit listed |
| ![QR Code](docs/screenshots/devtools-qr.png) | ![Delimited Text](docs/screenshots/devtools-delimited.png) |
| **QR Code** - a code for a text, a link, a Wi-Fi network, a contact, an email, an SMS, a phone number or a place, with error correction, module size and quiet zone; saved as PNG or SVG | **Delimited Text** - CSV, tab-separated or any one-character delimiter (detected, or chosen) as a table, with another delimiter, as a Markdown table or as JSON |
| ![Format](docs/screenshots/devtools-format.png) | ![Utility toolbar](docs/screenshots/devtools-toolbar.png) |
| **Format** - prettify or minify JSON, XML and SQL: indent of 2, 4 or a tab, SQL keywords upper, lower or as written; only white space changes, so key order and numbers stay | **Utility tabs** (2026-10-29) - every utility opens in its own tab under a toolbar row that names it and keeps the hard-right corner for an AI Assistant control; the activity's dashboard lists all twenty-three |
| ![Chains](docs/screenshots/devtools-chain.png) | |
| **Chains** - the output of one tool into the next, such as Base64 to gzip to JSON: seventeen steps to order by dragging, each with the size it gave, and one that fails names itself. Saved under a name and found by Go to Anything; the input is never saved | |

Also **TOML** and **XML** (check, format, convert) and **Firebase tokens**;
keys typed into a utility are never saved. Each utility wears its own
coloured picture, the same in the sidebar, the dashboard and its tab, and
its tab shows the utility's whole name. Every utility's form follows the
app's layout standard - fields on one middle line, standard buttons with
an icon and a label, results in proper tables that say when they are
empty, and Listening Ports' Kill asking before it acts.

### Graphics

| | |
|---|---|
| ![Graphics activity](docs/screenshots/graphics-dashboard.png) | ![Image tab](docs/screenshots/graphics-image-tab.png) |
| **Graphics activity** — the sidebar lists Image, Icon, Diagram Editor and Diagram Generator plus a scrollable Recent section; the permanent first tab is a dashboard with “What To Do”, the function list and a screenshot grid of the open Graphics tabs | **Image tab** — the picture keeps the tab, the operations and settings sit on the left and the preview on the right; **Convert to Icon** opens the result in a new Icon tab |
| ![Icon tab](docs/screenshots/graphics-icon-tab.png) | ![Crop placeholder](docs/screenshots/graphics-crop.png) |
| **Icon tab** — the same operations plus ICO frame selection, sizes and colour-key transparency; here the blue background was picked on the canvas and cleared, leaving the label | **Crop placeholder** — Select on Canvas shows a rectangle with grips; move it, resize it by an edge or corner, or draw a new one, and the X/Y/W/H boxes follow |
| ![Diagram Editor](docs/screenshots/graphics-diagram-editor.png) | ![Architecture in the editor](docs/screenshots/graphics-diagram-architecture-editor.png) |
| **Diagram Editor** — the flowchart template on the canvas with the Diagram panel, Outline, shape picker and undo/redo; nodes can be selected, moved and connected, and the same scene exports as SVG, PNG or PDF | **Architecture template** — the grid with a VPC boundary, database cylinder and labelled async links; the properties panel shows the selected component |
| ![Diagram Generator](docs/screenshots/graphics-diagram-generator.png) | ![Rendered flowchart](docs/screenshots/graphics-diagram-flow.png) |
| **Diagram Generator** — type picker, prompt, examples, Use Template and Generate; with no AI provider the offline template is a real result and the message says so | **Same scene, exported** — the generator’s preview is the editor’s scene and the SVG/PNG/PDF writer, so the export matches the screen |
| ![AI column and title frame](docs/screenshots/graphics-ai-column.png) | ![Source and preview](docs/screenshots/graphics-source-preview.png) |
| **AI Assistant column** — a fixed right pane, with the title frame around the diagram and a frame resize grip | **Source and Preview** — Split puts the live JSON to the right of the canvas |
| ![Node shapes](docs/screenshots/graphics-node-shapes.png) | ![Save to Project](docs/screenshots/graphics-save-project.png) |
| **Proper node shapes** — the database is a cylinder, decisions are diamonds and the Outline carries a shape icon for every node | **Save to Project** — pick an open Editor project, keep `docs/diagrams`, name the file |
| ![Edge properties](docs/screenshots/graphics-edge-properties.png) | ![Sequence](docs/screenshots/graphics-sequence.png) |
| **Edge editing** — select an edge from the Outline to edit its label, arrow, route, dashed or dotted line, waypoints and deletion | **Sequence template** — Client, API and Database with labelled request and insert messages |
| ![A Kubernetes namespace drawn](docs/screenshots/graphics-from-namespace.png) | |
| **From Compose or a namespace** — Draw Diagram (Ctrl+Alt+D) in Containers, or Import → Compose File…: services with their images and ports, networks as frames, `depends_on`, ingresses and what each service leads to, as an architecture diagram to edit. Values of the environment are never drawn | |

**Implemented (2026-10-20):** the activity shell, the dashboard and Recent
list, the separate Image and Icon tabs, Convert to Icon and icon colour-key
transparency. The `hs-diagram` core is in place: the `.hdiag` model and strict
Archify-adapted IR, validation, deterministic flow/architecture layout,
routing, a shared scene, and SVG/PNG/PDF export. The **Diagram Editor** renders
that scene on a pannable/zoomable canvas, with selection, node dragging, adding
shapes, connecting, undo/redo, the properties panel, templates and save/export.
The editor saves into an open project's `docs/diagrams/` folder through a
Save to Project dialog and autosaves a draft while typing. The canvas has
resize grips, Shift-click multi-select align/distribute, edge label and
waypoint editing, and Import for Archify JSON and plain or compressed draw.io XML. The **Diagram
Generator** turns a prompt into the strict IR through the
configured AI provider, falls back to the offline template, validates the
result, previews it and opens it in the editor. The review-only **AI
Assistant** is available in all four tools with four quick actions each,
More Suggestions and text-only context for the diagram and generator. The
repair round and drafts follow in the same release; ERD, sequence, Archify JSON
and draw.io XML import follow in Release 2. About → Third-Party Notices
lists the bundled third-party work, including the Archify schema adaptation.
See [docs/tools/diagrams.md](docs/tools/diagrams.md).

The picture operations are resize, scale, extend canvas, crop, rotate, flip,
brightness, contrast, hue, saturation, grayscale, invert, blur and sharpen,
each removable; the AI assistant is review-only. Image, Icon, Diagram
Editor and Diagram Generator each wear their own picture in the sidebar,
the dashboard and the tab, and the Image and Icon editors have a
Properties toggle that hides the settings column.

### Scratchpad and assistant

| | |
|---|---|
| ![Scratchpad](docs/screenshots/scratchpad.png) | ![Scratchpad AI assistant](docs/screenshots/scratchpad-ai.png) |
| **Notes** — a collection of Markdown notes per workspace: the sidebar lists them newest first with pinned notes on top, one tab per note, source and preview side by side, saved 1.5 s after typing stops; the note is typed in a built-in font of your choice (Settings → Appearance → Scratchpad Font: Fira Code Nerd Font Mono by default, JetBrainsMono, BitstromWera or Ubuntu) | **Assistant** — drafts checklists, tables, Mermaid diagrams and command fences; each block inserts at the cursor |
| ![Pinned note](docs/screenshots/scratchpad-pin.png) | ![Folders of notes](docs/screenshots/scratchpad-folders.png) |
| **Pinned notes** - right-click a note to pin it above the rest; source and preview share the pane and save a moment after typing stops | **Folders** — notes filed in folders and subfolders at any depth, each a real directory; drag a note by its grip to reorder it or onto a folder to move it in, a taken name gets ` 001`, folders stay collapsed across a restart, and search and Ctrl+P show the folder a note is in |
| ![Dictation into an assistant](docs/screenshots/ai-dictation.png) | ![Scratchpad Font](docs/screenshots/scratchpad-font.png) |
| **Dictate to any assistant** — the microphone beside Send runs the operating system's own speech recognition (offline); phrases are typed into the box, a stop keeps the phrase in flight, the session ends on its own after a set time, and nothing is sent until you press Send | **Scratchpad Font** - Settings → Appearance picks the built-in font a note is typed in: Fira Code Nerd Font Mono (the default), JetBrainsMono, BitstromWera or Ubuntu, each with the emoji and icon fonts behind it |
| ![A note about an issue](docs/screenshots/scratchpad-links.png) | |
| **What a note is about** - link a note to a connection, an issue or a saved query: the note shows it in its About row, and a tab on it lists the notes about it under **Notes**, where a new one is made (Ctrl+Alt+Shift+F5) | |

### Browser

| | |
|---|---|
| ![Browser](docs/screenshots/browser.png) | |
| **Browser** — WebView2 pages in multi-row tabs, with favourites and saved logins in the sidebar: address bar with search fallback, back/forward/reload/home, per-page ad and tracker blocking, JavaScript switch, forced dark rendering, zoom, Inspect, Print; pages restored per workspace; Shift+click a terminal link to open it here (Windows). **Ctrl+T** and **Ctrl+N** open a new page and **Ctrl+Tab** / **Ctrl+Shift+Tab** turn the pages - also while a web page has the keyboard, as do the keys that turn the activities | |
| ![Favourites](docs/screenshots/browser-favourites.png) | ![Passwords](docs/screenshots/browser-passwords.png) |
| **Favourites** - a per-workspace tree with folders and a bar under the address bar, Chrome's click rules; the star adds the open page | **Passwords** - per-workspace logins; username, password, passkey and API key live in the vault, and Fill in Password is in the toolbar |
| ![The requests of a page](docs/screenshots/browser-requests.png) | |
| **Requests** (Ctrl+Alt+R) - what the page in front asks its servers for, from when the panel is opened: pick one to see its headers and body, and **Open in API Client** makes the same request there, its token in Auth. Kept in memory only, and forgotten when the panel closes | |

### Settings

| | |
|---|---|
| ![General](docs/screenshots/settings-general.png) | ![Appearance](docs/screenshots/settings-appearance.png) |
| **General** — startup workspace, restore tabs (the app opens on Home with every activity's tabs behind it), language; export and import settings and shortcuts behind the master password | **Appearance** — System / Dark / Light mode with a scheme for each (clickable swatches), interface font and size, the emoji style (colour emoji from Noto Color Emoji, the default, or Twemoji, drawn everywhere text is - the editor, the terminal, tables, fields and notes - or Single Colour outlines), UI zoom, plain or coloured activity icons, tab widths, rail labels, and the rail's order and visibility per workspace (pick the workspace, the change applies to it at once) |
| ![Colour emoji](docs/screenshots/emoji.png) | |
| **Colour emoji** — Settings → Appearance → Emoji draws emoji in colour everywhere text is (here a Scratchpad note and its preview; the editor, the terminal, result grids and fields follow) from Noto Color Emoji, the default, or Twemoji; flags, skin tones, keycaps and joined emoji are one picture, and a text symbol such as ✔ stays text unless U+FE0F follows it | |
| ![Accessibility](docs/screenshots/settings-accessibility.png) | ![Workspace](docs/screenshots/settings-workspace.png) |
| **Accessibility** — Read Aloud through the OS voice, speech rate, reduce motion | **Workspace** — rename, logo, folder, compare environments with another workspace and copy the missing ones |
| ![Environments](docs/screenshots/settings-environments.png) | ![Security](docs/screenshots/settings-security.png) |
| **Environments** — colour, inheritance, protected flag; variables edited in place; **Import…** merges Postman/Insomnia/Bruno JSON and **Export…** writes Postman, Insomnia, Bruno or Flat JSON (secrets omitted) | **Security** — unlocked vault, relock and clipboard timers, and the credentials table: masked passwords, **Reveal Secret** and **Edit Secret** in the Action column |
| ![Edit Secret](docs/screenshots/settings-credential-edit.png) | ![Connections](docs/screenshots/settings-connections.png) |
| **Edit Secret** — after the master password, the password and key are editable; typed values move into the vault, an empty field clears the secret | **Connections** — every profile by kind, folder and tags, drag to reorder, Test Connection and **Connect**, which saves and opens the profile in its own activity. Right-click a connection in any activity sidebar for **Edit This Connection…**, which opens its form here. **Use Saved Credential** on every connection form lists the other connections by name, user and kind - never the secret - and copies the picked one's user and secret into this connection as a new vault entry, so the two stay independent |
| ![Terminal settings](docs/screenshots/settings-terminal.png) | ![Editor settings](docs/screenshots/settings-editor.png) |
| **Terminal** — default shell, font, right-click copy/paste, link detection; the Terminal List with its CLI editor beside it | **Editor** — the Project List with its form beside it (list left, form right, as every list on a Settings page is laid out since 2026-10-30), then font, right-click, trim and final newline on save, auto reload, language servers and debug adapters |
| ![Terminal List](docs/screenshots/settings-terminal-list.png) | ![Git settings](docs/screenshots/settings-git.png) |
| **Terminal List** - shells and CLI profiles in order, with Add CLI, Edit, Remove and suggestions for the CLI tools found on PATH; a disabled CLI stays in the list and leaves the sidebar | **Git** (2026-10-29) - Repositories (master/detail, Fetch Project, Clone and Save, uploaded icons), Git Credentials (tokens in the vault, Test) and General (protected patterns, pull / sign-off / stash options, clone folder, terminal profile, Git Flow names) |
| ![Variables cards](docs/screenshots/settings-variables.png) | ![Globals](docs/screenshots/settings-globals.png) |
| **Collection Variables and Global Variables** (2026-10-29) - beside the environments, every API collection's variables and the one application-wide global set, edited in place; a collection's **Compare With…** shows New / Same / Differs against another collection in this or any other workspace, with Copy Selected and **Sync All** | **Globals** - one set for the whole application, read wherever a `{{name}}` is accepted (API client, Scratchpad, Browser, connection forms); an environment variable of the same name wins |
| ![Browser settings](docs/screenshots/settings-browser.png) | ![Shortcuts](docs/screenshots/settings-shortcuts.png) |
| **Browser** — home page, blocking and script defaults, extra blocked hosts | **Shortcuts** — every action rebindable; conflicts listed |
| ![AI settings](docs/screenshots/settings-ai.png) | ![About](docs/screenshots/settings-about.png) |
| **AI providers** — the provider list and the gallery to add one from, grouped by capability (chat and image services, hosted or self-hosted); keys in the vault | **About** — installed version, update channel, Check Now, release notes, data folder |

Every tab can be **snipped** to a PNG (Ctrl+Alt+S, camera menu) or
**printed** (Ctrl+Alt+P) as an HTML page with a Light/Dark switch that
opens in your browser: code with its highlighting, the Markdown preview,
a query with its result table, a console screen, an S3 listing, a request
with its response, a picture.

An **inner tab** - an Editor file, a Database query, a Browser page, a
Git host's repository - can be **maximized to the window**: double-click
it, choose Maximize Tab in its menu or press Ctrl+Alt+F11. Only the logo,
Snip, Read Aloud and a Restore button stay in the title bar, over the row
of inner tabs and the tab's content; Restore, the same double-click or
the shortcut brings the window back. On such a tab the camera menu also
has **Snip Work Pane** (Ctrl+Alt+Shift+S), which takes the tab in front
and its work alone: the other open inner tabs and the pane's own side
columns and panels are left out of the picture.

| A maximized inner tab | Snip Work Pane |
|---|---|
| ![A maximized Editor tab](docs/screenshots/shell-maximized-tab.png) | ![Snip Work Pane: the tab in front alone](docs/screenshots/shell-snip-work-pane.png) |

**Environment Health** on Home shows which connections of the active
environment are up, slow or down, with the time each took. Check Now
(Ctrl+Alt+Shift+L) signs in to each once; Repeat asks again every 1, 5 or
15 minutes while Home is open, and leaves out what failed, so a wrong
password never locks an account. A click opens the connection.

**Runbooks** (Scratchpad) are notes with steps that run. Write
` ```sql run on="Shop Postgres" ` (or `bash`, `http`, `restart`), or pick
one from **Add Step**, and the preview gives the block a **Run** button and
shows its result under it, with the time and how it went. Any other Markdown
reader shows plain code. Steps run one at a time and only by hand
(Ctrl+Alt+Shift+Enter runs the next one); one that can change something asks
first with what will be sent, a protected environment or a read-only
connection refuses it, and each write is in the audit log.

![A runbook: steps with their results under them](docs/screenshots/scratchpad-runbook.png)

**Scrolling by hand**: press and drag inside any page, list, table or open
dropdown to scroll it, up and down or sideways, and turn the mouse wheel over
a slider or a number field to change it.

**Row Density** (Settings → Appearance, or Toggle Row Density, Ctrl+Alt+Q):
Comfortable rows, or Compact ones that fit more of a table, a tree or a list
in the same pane.

![The same table in Compact rows](docs/screenshots/shell-compact.png)

**Bring Your Work In**: in a new workspace, Home starts with a guide to what
can be imported: a settings file, the hosts of an OpenSSH config, a database
from its URL, Postman, Insomnia, Bruno and OpenAPI collections, an
environment, AWS profiles, and the database connections of DBeaver (its
`data-sources.json`; passwords are not in that file and are not imported).
Nothing is looked for or read until you pick
it. Hide it when you are done; Show the First-Run Guide in the palette brings
it back. SSH hosts come in with their host name, user, port and identity
file, never a password.

![Home's first-run guide](docs/screenshots/home-guide.png)

![Importing connections from DBeaver](docs/screenshots/home-dbeaver.png)

**Undo a delete**: after you delete a connection, a note or an API request,
folder or collection, the toast offers Undo for eight seconds (Ctrl+Alt+Z
does the same) and the item goes back where it was. A removed connection's
credentials are deleted from the vault only once that toast is gone, and so
are the secrets a deleted API request, folder or collection had saved, unless
another request still uses them.

![A toast with Undo after a connection was deleted](docs/screenshots/undo-delete.png)

**Incident Timeline** (Timeline on Home, Ctrl+Alt+Shift+I, or **Open
Timeline Here** on a log record) puts a window of time on one line: the
errors in the open logs, builds, commits, pod and container events, and your
own writes from the audit log. What is on this computer shows at once;
**Read Servers** asks the active environment's servers. Pick a moment on the
strip, filter by source or by errors and warnings, and open an event in its
tool. It is read-only and keeps nothing.

![Incident Timeline: errors, a build, commits and container events of three hours](docs/screenshots/home-timeline.png)

**Compare Environments** (Compare on Home, Ctrl+Alt+Shift+T) puts two
environments side by side and lists what differs: variables, connections
and, after Read Servers, the images that run, Redis keys and their types,
and queues, topics and streams and how they are set up. Pairs are found by
kind and name (`Shop DB dev` and `Shop DB (Production)`). A secret only says
whether it is the same, and everything is read-only.

![Compare Environments: what differs between Shop Dev and Shop Production](docs/screenshots/home-compare.png)

**Notify When Long Work Is Done** (Settings → General): when a query, an
export or another job of ten seconds or more ends while you are in another
window, the taskbar button flashes and the bell lists what ended and how it
went; a click there opens it. A long command in a terminal counts too, and a
terminal or SSH tab that rings its bell does the same.

**Presentation mode** (Ctrl+Alt+Shift+P) is for sharing the window: host
names, user names and IP addresses in the tabs, headers, lists, cards,
palette, toasts and status bar read as `host-1` and `user-1`, the same one
for the same name, until it is turned off or the app closes. A mark in the
title bar says it is on. What a terminal, a query result or a log shows is
not masked.

The **audit log** (Settings → Audit Log, Ctrl+Alt+Shift+A) keeps, on this
computer, what the app changed on your servers: every write and
destructive command of every activity with its time, connection,
environment, target and outcome, and every one that a read-only profile or
a protected environment refused. A statement is kept with its values
replaced by `?`, and no record holds a value or a secret. Filter it by
activity, connection, environment, outcome and time, export it as CSV or
JSON lines, clear it, and choose how many months to keep (twelve unless
you change it).

| The audit log | Presentation mode |
|---|---|
| ![The audit log: records, filters and one record's detail](docs/screenshots/settings-audit.png) | ![Presentation mode: masked tabs, rows and header](docs/screenshots/shell-presentation.png) |

**Appearance** offers 29 colour schemes, each checked for readable
contrast: HyperStack Dark and Light, Ayu, Catppuccin (Mocha, Macchiato,
Latte), Dracula, Everforest, GitHub, Gruvbox, Kanagawa, Material
Palenight, Monokai, Night Owl and Light Owl, Nord, One Dark and One Light,
Rosé Pine and Rosé Pine Dawn, Solarized, Tokyo Night and Tokyo Night Day,
and Tomorrow. **Environments** has a Tier dropdown beside the protected
flag. Every Settings page is laid out as two columns - labels
left-aligned, sub-settings indented under their parent, every control
starting at the same x - with even spacing and one button size; About
keeps the data folder on one row and the update policy and Check for
Updates share one Updates card; Settings → Workspace has a Switch button per workspace.

**Chinese, Japanese and Korean text** is drawn through fonts already
installed on the machine, added as the last fallback of every font family
(interface, monospace, terminal, editor, Scratchpad) after the bundled and
emoji fonts: the first CJK font found - Microsoft YaHei, Yu Gothic, Meiryo
or MS Gothic on Windows, PingFang or Hiragino on macOS, Noto Sans CJK on
Linux - and, where that font has no Hangul (Microsoft YaHei has none), a
Korean one after it: Malgun Gothic on Windows, Apple SD Gothic Neo on
macOS, Noto Sans CJK KR or NanumGothic on Linux. They are read once at
start, off the UI thread; nothing is bundled or copied into the data
folder, and a machine with none of them installed draws such text as boxes.

## Why

A typical day for a backend developer touches VS Code, DBeaver, Postman, WinSCP,
PuTTY, Cyberduck, a Git GUI, Docker Desktop and three browser tabs of JWT /
JSON / cron utilities. Each tool keeps its own connection list, its own secrets,
its own idea of "staging vs production", its own theme and its own update
nagging. HyperStack's bet: **the connections, environments and secrets are the
product**, and the tools are views over them.

## Stack (decided)

| Layer | Choice | Why |
|---|---|---|
| Language | **Rust** (edition 2024) | Native speed, single portable binary, same ecosystem the author already knows from Eden Explorer |
| GUI | **egui / eframe 0.35** | Immediate-mode, proven by Eden Explorer for this kind of UI, fast tables and custom widgets, no web runtime |
| Async | **tokio** runtime on background threads, channels to the UI thread | Network tools (HTTP, SSH, DB drivers) are async-first |
| Distribution | **Portable by default on Windows**: one `HyperStack.exe`, all settings and data in a `HyperStackData/` folder beside it; no installer, no registry, no `%APPDATA%` | Run from a USB stick or a tools folder, move or back up by copying the folder |
| Storage | Human-readable TOML/JSON files for shareable things + SQLite for history/cache | Collections and profiles can live in git; history stays local |
| Secrets | Encrypted vault file beside the executable (master password, Argon2id + XChaCha20-Poly1305); OS keyring optional | Portable and never a plaintext password on disk |
| Platforms | Windows first-class, Linux and macOS supported from day one | DevOps and DBAs are often not on Windows |
| Delivery | Forgejo Actions on `git.zacx.net` plus a public GitHub mirror that shares the same history and version numbers: CI on every branch, automatic SemVer release on `main`, signed `manifest.json`; each copy updates itself from the forge it was downloaded from (Settings → Updates) and can revert once | Portable copies stay current without an installer, from either source |

Full reasoning in [docs/08-decisions.md](docs/08-decisions.md).

## Documents

| # | Document | What it covers |
|---|---|---|
| 01 | [Vision and scope](docs/01-vision-and-scope.md) | Problem, personas, principles, non-goals, success criteria |
| 02 | [Feature catalogue](docs/02-features.md) | Every feature, requested or suggested, with priority and effort |
| 03 | [Architecture](docs/03-architecture.md) | Crate layout, runtime model, the `Tool` trait, services, events, persistence |
| 04 | [UI design](docs/04-ui-design.md) | Window layout, multi-row tab space, launcher, command palette, keyboard, theming |
| 05 | [Data model and storage](docs/05-data-model-and-storage.md) | Workspaces, connection profiles, environments and variables, file formats, history DB |
| 06 | [Security](docs/06-security.md) | Threat model, secrets, host keys, TLS, destructive-action guards |
| 07 | [Roadmap](docs/07-roadmap.md) | Phases, milestones, checklists, effort estimates |
| 08 | [Decisions (ADRs)](docs/08-decisions.md) | Why egui and not Tauri, why hybrid Git, why not sqlx, portable-first, and so on |
| 09 | [CI/CD, releases and in-app updates](docs/09-ci-cd-and-updates.md) | Forgejo workflows, automatic versioning, signed release manifest, Settings → Updates (check, download, verify, install, revert), the public GitHub mirror (§10) |
| 10 | [Depth programme](docs/10-depth-programme.md) | The Phase 2 / 3 items re-planned on 2026-10-30 as fifteen phases: Redis, SQL, SQL engines, Logs, SSH, S3, Devtools, SQL compare / ERD, Cassandra, forge integration, an Automation activity, a Queue activity (RabbitMQ, Kafka, …), ELK (Elasticsearch / Kibana), a Tracker activity (Jira, Redmine, GitLab, Confluence, …), Scratchpad folders |
| — | [Workflows](.forgejo/workflows/) and [release scripts](scripts/) | Active Forgejo Actions (`ci.yml`, `release.yml`), their GitHub counterparts in [.github/workflows/](.github/workflows/) and the PowerShell scripts both run; [keys/](keys/) holds the release-signing public key |
| — | [Tool specs](docs/tools/) | One design document per tool or activity, twenty-five in all; the table below lists them |

## Tool specs

| Tool | Spec | MVP? |
|---|---|---|
| Code editor | [tools/editor.md](docs/tools/editor.md) | Yes |
| Database client | [tools/database.md](docs/tools/database.md) | Yes |
| Redis cache viewer | [tools/redis.md](docs/tools/redis.md) | Yes |
| NoSQL / document DB client (MongoDB, CouchDB, Elasticsearch, DynamoDB, …) | [tools/nosql.md](docs/tools/nosql.md), [tools/elk.md](docs/tools/elk.md) | Yes (MongoDB, CouchDB, Qdrant, Cassandra / ScyllaDB, DynamoDB, Elasticsearch / OpenSearch) |
| Log tail viewer | [tools/logs.md](docs/tools/logs.md) | Yes (local + SSH sources) |
| API client (REST / WebSocket / GraphQL / gRPC) | [tools/api-client.md](docs/tools/api-client.md) | Yes (REST) |
| SSH + SFTP | [tools/ssh-sftp.md](docs/tools/ssh-sftp.md) | Yes |
| S3 browser | [tools/s3.md](docs/tools/s3.md) | Yes |
| Git | [tools/git.md](docs/tools/git.md) | Yes |
| Terminal | [tools/terminal.md](docs/tools/terminal.md) | Yes |
| Containers (Docker / Podman / Kubernetes) | [tools/containers.md](docs/tools/containers.md) | Yes (Docker/Podman with Compose and Swarm, local, over TCP, in WSL or over SSH - with **Run with Sudo** and a vault-kept Sudo Password for a host where the engine needs root; Kubernetes: pods, workloads, services, config, nodes, events, custom resources, YAML, pod logs, restart/scale/delete, apply with a server-side dry-run diff, port forward); an AI assistant with twelve prompt buttons, manifest and action blocks, and unhealthy objects in the Problems inbox |
| Devtools drawer (JSON, JWT, regex, cron, diff, …) | [tools/devtools.md](docs/tools/devtools.md) | Completed (core set; JSON query and the P1 extras remain) |
| Graphics | [tools/graphics.md](docs/tools/graphics.md) | Yes |
| Graphics diagrams (editor and generator) | [tools/diagrams.md](docs/tools/diagrams.md) | Planned (R1: flowchart, architecture) |
| Scratchpad | [tools/scratchpad.md](docs/tools/scratchpad.md) | Yes |
| Browser | [tools/browser.md](docs/tools/browser.md) | Windows |
| Git activity (dashboard, File Status, History, Files, hosts, the Forge section) | [tools/git-activity.md](docs/tools/git-activity.md) | Built; the Forge section's row menus not yet seen on screen |
| Queue (RabbitMQ, Kafka, Redis Streams, NATS, MQTT) | [tools/queue.md](docs/tools/queue.md) | Built (Kafka TLS and OAUTHBEARER open) |
| Automation (Jenkins, TeamCity, GitHub Actions, GitLab CI, Forgejo Actions, AWX, Puppet) | [tools/automation.md](docs/tools/automation.md) | Built (AWX not yet against a live server) |
| Tracker (Jira, Redmine, GitHub, GitLab, Forgejo, Confluence) | [tools/tracker.md](docs/tools/tracker.md) | Built (Jira and Confluence against a mock only) |
| Identity (Keycloak, LDAP, Active Directory) | [tools/idm.md](docs/tools/idm.md) | Built |
| Analytics (Metabase, Tableau Server, SAS Viya, Superset, Power BI Report Server, Grafana) | [tools/analytics.md](docs/tools/analytics.md) | Built, read-only |
| ETL (Apache Hop) | [tools/etl.md](docs/tools/etl.md) | Built: tree, search, canvas, node detail, metadata and variables; Hop Server status, runs and logs |
| Email (Mailpit, MailCatcher, MailHog, smtp4dev, Inbucket) | [tools/email.md](docs/tools/email.md) | Built (part of the on-screen check open) |

## Build and run

```bash
cargo build --release -p hyperstack          # target/release/HyperStack.exe (static MSVC build)
./target/release/HyperStack.exe --version
./target/release/HyperStack.exe --self-test --data-dir ./tmp-data
./target/release/HyperStack.exe --data-dir ./tmp-data   # run against a scratch data folder
cargo clippy --workspace --all-targets --locked -- -D warnings && cargo test --workspace --locked
HS_S3_ENDPOINT=http://127.0.0.1:5055 cargo test -p hs-core --test s3_live   # S3 client against moto_server or MinIO
# SQL drivers: SQLite always; PostgreSQL / MySQL when given host:port:user:password:database
HS_PG=127.0.0.1:5432:postgres:pg:postgres HS_MYSQL=127.0.0.1:3306:dev:dev:shop cargo test -p tool-db --test drivers
# The newer engines, each when its variable is set (DuckDB always, in process)
HS_MSSQL=127.0.0.1:1433:sa:pw:master HS_CLICKHOUSE=127.0.0.1:8123:default:pw:default HS_ORACLE=127.0.0.1:1521:app:pw:FREEPDB1 cargo test -p tool-db --test engines
```

On Linux, `cargo clippy --workspace` also needs `libwayland-dev`,
`libxkbcommon-dev` and `pkg-config` (the UI test harness builds the Wayland
backend), and linking needs unixODBC (`unixodbc-dev`) for the Oracle and Db2
connections.

### Test bench

The live tests and the on-screen checks run against the servers of
[`bench/`](bench/), a Docker Compose kit of fifty-one services in twelve
profiles - databases, brokers, forges, CI servers, identity, analytics,
ELK, Cassandra, Apache Hop with a Hop Server, the five mail catchers and a
small Kubernetes - started a profile at a time. Each service has a seed
script that fills it with known data, and each live test reads its
server's address from an environment variable and skips itself without
it. The kit's `.env.example` holds placeholders only; copy it to `.env`
and set your own values. [bench/README.md](bench/README.md) lists every
service, what its seed holds and the variable its live test takes.

### Running on a Mac via Parallels (beta testing)

There is no macOS build yet, but the Windows build runs in a Windows VM on
a Mac and that is enough to try the product. The UI renders through
**wgpu**, so it uses Direct3D, which Parallels accelerates properly — an
OpenGL-only app would be the awkward case here and this is not one.

- **Intel Mac**: Parallels runs x64 Windows natively. Nothing special.
- **Apple Silicon**: Parallels can only run **Windows 11 ARM**, so
  `HyperStack.exe` (x86-64) runs under Windows' x64 emulation. That works,
  with one caveat worth knowing before you report it as a bug: the
  **Browser activity needs the x64 Edge WebView2 Runtime**. ARM Windows
  ships the ARM64 one, which an emulated x64 process will not load, so the
  browser tab comes up blank until the x64 runtime is installed. Every
  other activity is pure Rust and emulates without help. Expect perhaps
  20–40% less CPU speed, which is invisible in the UI.

**This tests the Windows build on Mac hardware, not the Mac port.** None of
the platform code a port needs — `hs-core::secrets` (Keychain rather than
DPAPI), `storage::paths`, `clipboard_files` (`CF_HDROP` has no macOS
equivalent), `env_path`, `hs-term::pty` — is exercised by running the
Windows binary in a VM. Use it to find UX and feature bugs, not to judge
whether the port will work.

## Repository layout

```
hyper-stack/
├── Cargo.toml                 # workspace
├── crates/
│   ├── hyperstack/            # the binary: eframe shell, tab space, launcher, settings
│   ├── hs-core/               # services: workspace model, jobs, events, settings, secrets, env vars
│   ├── hs-ui/                 # shared widgets: tab strip, data table, tree, palette, theme
│   ├── hs-editor/             # text buffer + highlighting + editor widget (used by several tools)
│   ├── hs-term/               # terminal grid, PTY, SSH shell transport
│   ├── hs-git/, hs-ssh/, hs-container/   # the Git read side, SSH/SFTP sessions, container engines and clusters
│   ├── hs-lsp/, hs-dap/       # language-server and debug-adapter clients
│   ├── hs-diagram/            # diagram document, layout and SVG/PNG/PDF export
│   └── tools/
│       ├── tool-editor/
│       ├── tool-db/           # SQL: driver/ (postgres, mysql, sqlite, mssql, clickhouse, duckdb, odbc), splitter + classifier, grid
│       ├── tool-nosql/        # documents: + drivers/ (mongodb, couchdb, elasticsearch, dynamodb, …)
│       ├── tool-redis/
│       ├── tool-logs/
│       ├── tool-api/
│       ├── tool-ssh/
│       ├── tool-s3/
│       ├── tool-git/
│       ├── tool-terminal/
│       ├── tool-containers/
│       ├── tool-devtools/
│       ├── tool-browser/      # browser chrome and page model (the native web views live in the binary)
│       ├── tool-graphics/     # image and icon editing, diagram editor and generator
│       ├── tool-queue/        # RabbitMQ, Kafka, Redis Streams, NATS, MQTT
│       ├── tool-automation/   # Jenkins, TeamCity, GitHub Actions, GitLab CI, Forgejo Actions, AWX, Puppet
│       ├── tool-tracker/      # Jira, Redmine, GitHub / GitLab / Forgejo issues, Confluence
│       ├── tool-idm/          # Keycloak and LDAP behind one provider trait
│       ├── tool-analytics/    # Metabase, Tableau Server, SAS Viya, Superset, Power BI Report Server, Grafana
│       └── tool-etl/          # Apache Hop projects: tree, search, canvas, detail, metadata
├── assets/
│   └── icon/                  # hyperstack.png (512 master), hyperstack.ico, PNG sizes — regenerate with scripts/make-icons.ps1
├── locales/                   # Fluent .ftl files
└── docs/
```

## Portable layout on disk (Windows)

```
HyperStack\
├── HyperStack.exe
├── HyperStackData\            # everything the app writes; delete it for a factory reset
│   ├── settings.toml
│   ├── vault.hsv              # encrypted secrets
│   ├── history.sqlite
│   ├── workspaces\default\    # built-in workspace (connections, environments, collections …)
│   └── themes\  shortcuts.toml  known_hosts  cache\  logs\
└── (optional) README.txt
```

See [docs/05-data-model-and-storage.md](docs/05-data-model-and-storage.md) for
the full layout and the rules for non-writable locations.

## License

MIT. See [LICENSE](LICENSE).

Bundled third-party work is listed in [THIRD_PARTY_NOTICES.md](THIRD_PARTY_NOTICES.md) and in
[assets/fonts/](assets/fonts/README.md). The colour emoji are **Noto Color Emoji** (Google, SIL OFL 1.1) and
**Twemoji** (graphics © Twitter, Inc and other contributors, [CC-BY 4.0](https://creativecommons.org/licenses/by/4.0/),
in Mozilla's font build), both unchanged.
