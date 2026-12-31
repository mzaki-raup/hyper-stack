# Tool spec — ETL

**Status:** draft, decisions recorded (§10) · **Last updated:** 2026-12-01 · **Phase:** R
(`docs/10-depth-programme.md`) · **Decisions:** ADR-035

## 1. Purpose

Read a team's **Apache Hop** work inside HyperStack: open a Hop project,
walk its pipelines and workflows, and see each one drawn as the canvas
Hop GUI draws — the real transforms at the real positions, with the real
hops between them — beside the project's metadata, its variables and its
unit tests.

Hop's design files are an open format that carries each node's own
coordinates, so the canvas is not a re-layout or a picture fetched from a
server: it is the designer's own drawing, rebuilt from the file. That is
what this activity is for.

It is **not** an authoring tool. It never writes a `.hpl` or a `.hwf`, it
does not create or edit transforms, hops, metadata or variables, and it
does not replace Hop GUI for designing. Every item has **Open in Editor**
for the file itself.

**Phase 1 reads files only** and needs no server and no credential at all
(§5). Hop Server — run a pipeline, read its log — is phase 2 (§4.9).

## 2. User stories

- As a data engineer, I want to open a teammate's pipeline and see its
  canvas without launching Hop GUI, so that I can follow what it does
  while reading the ticket beside it.
- As a developer, I want a workflow's actions and the success and failure
  paths between them, so that I can see what happens when a step fails.
- As a reviewer, I want a transform's own fields listed, so that I can
  check a changed SQL statement or file path in a pull request.
- As a data engineer, I want the project's database connections with
  their host and database, so that I can open one in the Database
  activity and query it directly.
- As anyone, I want the project's variables and unit tests listed, so
  that I can see what the pipelines are parameterised by and what is
  covered.
- As a lead, I want to export a pipeline's canvas as an SVG, so that I
  can put it in a design document.

## 3. Layout

### 3.1 Dashboard (the permanent home tab)

Through `hs_ui::dashboard`, like the other activities: the band; the
summaries *Projects*, *Pipelines*, *Workflows*, *Open Tabs* (figures from
the projects open in tabs); **Start Here** with **Add Hop Project**;
**Saved Projects** (a grid, each with the Hop mark); **Recent** (the
files opened in this workspace, with Clear History and Remove behind a
confirmation, CR-0067); **Open Here**.

### 3.2 Sidebar

The saved Hop projects, one list, each row the Hop mark, the project's
name and its path; the grip to reorder (`hs_ui::reorder`); right-click
Open, Edit, Delete (confirmed, CR-0067).

### 3.3 A tab per project

```
┌ header band: [Hop mark] Sales ETL · D:\work\sales-etl · 14 pipelines · 3 workflows ┐
│ [⇤ Browse] [⟳ Refresh] [🔍 Search] [⤓ Export SVG] [✎ Open in Editor]      [✦ AI] │
├──────────────────────┬────────────────────────────────────────────────────────────┤
│ [Filter…          ]  │ 🔀 load-customers.hpl                                      │
│ ▾ 📁 Pipelines       │ Pipeline · 7 transforms · 6 hops                           │
│   ▾ 📁 staging       │ ┌────────────────────────────────────────────────────────┐ │
│      🔀 load-cust…   │ │   ▭ Table input ──▶ ▭ Filter rows ──▶ ▭ Table output   │ │
│      🔀 load-orders  │ │                           ╲                            │ │
│   🔀 build-marts     │ │                            ╌▶ ▭ Write to log (disabled)│ │
│ ▾ 📁 Workflows       │ └────────────────────────────────────────────────────────┘ │
│      ⛭ nightly.hwf   │ ── Transform: Filter rows ──────────────────────────────── │
│ ▾ 📁 Metadata        │ Type        FilterRows                                     │
│   🗄 Connections (4) │ Condition   amount > 0                                      │
│   ⚙ Run Configs (2) │ Send true   Table output                                    │
│   🧪 Unit Tests (6)  │ Send false  Write to log                                    │
│ 📋 Variables (9)     │                                                            │
└──────────────────────┴────────────────────────────────────────────────────────────┘
```

- **Header band** (`hs_core::tool::ToolHeader`): the Hop mark and colour,
  the project's name, its path, and its pipeline and workflow counts. The
  band wears the same mark as the tab's icon and the sidebar row (owner,
  2026-11-06).
- **Toolbar** (main size): the **Browse** toggle first (CR-0073), then
  **Refresh**, **Search**, **Export SVG**, **Open in Editor**; the AI
  assistant hard right through `toolbar::hard_right`.
- **Left browse column** — resizable, hideable, keyboard-navigable, never
  narrower than its widest section name: a filter field, then the tree of
  §4.2 (Pipelines, Workflows, Metadata, Variables, Tables), folders first then
  items by name, each with its kind's coloured picture (Material pictures
  when on, CR-0068).
- **Right: the item page** — a structured header (the item's picture and
  name; its kind and counts), then the canvas (§4.3) with the selected
  node's detail below it (§4.4). With nothing selected it says so ("Pick
  a pipeline or a workflow to see it here.").
- `hs_ui::env_banner` and the 2 px frame when the project's environment
  is protected. Phase 1 writes nothing, so the banner is informational;
  the guard bites in phase 2 (§6).

### 3.4 Settings → ETL

The saved projects listed left and the form right, like Settings →
Tracker; the form is a name, a path with a Browse button
(`form::centred_row_wrapped`, the field leaving the button room —
BUG-0069) and an optional environment. Below the list, the limits of §7
(the largest file parsed, the most nodes drawn).

### 3.5 Every screen keeps the layout standard

`.claude/rules/ui.md`'s *Layout and controls standard* applies to each
screen here: field heights and middle lines, `PANE_MARGIN`, `PANE_GAP`,
`ROW_GAP`, `DataTable` for every read-only table, `form::detail_table`
for item facts, the empty / loading / error states through the shared
helpers, Title Case labels and sentence-case hints from Fluent, and the
*Checking a screen* list before a screen is reported done.

## 4. The sections

### 4.1 The project model

A Hop project is a folder. What this activity reads from it:

| File | Holds |
|---|---|
| `project-config.json` | `metadataBaseFolder`, `unitTestsBasePath`, `dataSetsCsvFolder`, `enforcingExecutionInHome`, and `config.variables` (name, value, description) |
| `*.hpl` | a pipeline (§4.3) |
| `*.hwf` | a workflow (§4.3) |
| `<metadataBaseFolder>/rdbms/*.json` | database connections (§4.5) |
| `<metadataBaseFolder>/pipeline-run-configuration/*.json` | how a pipeline runs (local, remote, Beam) |
| `<metadataBaseFolder>/workflow-run-configuration/*.json` | how a workflow runs |
| `<metadataBaseFolder>/dataset/*.json` | the datasets unit tests use |
| `<metadataBaseFolder>/unit-test/*.json` | Hop's own unit tests (§4.5) |

`metadataBaseFolder` is read from `project-config.json` and may contain
`${PROJECT_HOME}`, which resolves to the project's folder. A project
folder with no `project-config.json` is still opened: the files are
listed and `metadata/` is assumed, with a hint saying so.

A project is added by path; there is no server and no credential (§5).

### 4.2 The tree

- **Pipelines** and **Workflows** are two sections, each the project's
  folder structure beneath it, **folders first, then items, each by
  name** (CR-0038) — the Redis key tree is the model.
- **Metadata** has a child per kind that exists (Connections, Run
  Configurations, Datasets, Unit Tests) with its count; **Variables** is
  a leaf with its count, and so is **Tables** (§4.6a).
- Each row carries its kind's coloured picture from `hs_ui::fileicons`
  when `material_icons(etl)` is on, else a coloured glyph (CR-0065,
  CR-0068). A pipeline and a workflow have distinct pictures, the same
  ones their tabs wear.
- **The filter field** above the tree keeps the items whose name holds
  the text, without case, under their folders, all of them open; a folder
  is kept for what is in it, not for its own name. Nothing matching says
  so.
- **The keyboard:** the tree is one Tab stop. Up, Down, Home and End move
  the row the keyboard is on; Right opens a folder and Left closes it or
  goes to its parent; Enter and Space open a folder or pick an item. A
  row's click does the same and gives the tree the keyboard.
- **Search** (toolbar, `Ctrl+Alt+H`): a field over the project's file
  names **and** the transform and action names inside them, results in
  the left column with their file path. The index is built once per
  Refresh, not per keystroke (§7). Search is a mode of the column: the
  toolbar's toggle swaps the tree for the field and its results and back.
  The files whose name matches come first, then the transforms and
  actions, each with its type and its file's path; at most 500 are listed
  and more than that says so. With the keyboard in the field, Up and Down
  walk the results and Enter opens the one they are on. A result for a
  transform or an action opens its file with that row selected.
- **Both lists draw only the rows on screen**, so a project at the walk's
  limit of files costs a frame no more than a small one.
- **What a pick shows:** a file's header (its picture and name; its
  kind, its count of transforms or actions and of hops), its path, its
  canvas (§4.3), and under the canvas its transforms or actions as a
  table of name and type, the edge between the two dragged to give
  either more room. A node selected on the canvas is the table's
  selected row and the other way round, and its own detail (§4.4)
  opens in a column beside the two. A file that could not be read
  says why (too large for the limit, unreadable, not valid XML - with
  the line) and is still listed and found by its name. A metadata kind
  shows its folder, its count of entries and their table (§4.5), and
  Variables their count and their table (§4.6).
- **Recent** (§3.1) is the files picked in a tree or opened from a search
  result, newest first, at most 20, kept in `etl-recent.json` beside the
  project list. A card opens the file in its project's tab - the one that
  is open, else a new one. Deleting a project takes its files out of the
  stored list.

### 4.3 The canvas

The centre of the activity. One model, `FlowGraph`, holds what both file
kinds reduce to, and one renderer draws it:

- a **node**: its name, its kind (the Hop type as written) and its
  position. Hop names a node once, so the name is both its id - hops
  point at it - and its label. A status overlay comes with phase 2;
- an **edge**: from, to, `via` waypoints, a label, a style, whether it is
  enabled, and a workflow hop's raw flags (§4.3.2). Hop's files carry
  neither waypoints nor hop labels, so the two parsers leave both empty;
  the drawing and the export honour them when they are set.

Each file kind converts into it, so neither parser knows the renderer and
the renderer knows neither parser. The graph's geometry (`Drawing`: each
node's square, each name's place, each hop's line, each notepad's box,
the bounds and the reading order) is worked out from it once and is what
both the canvas and Export SVG draw.

#### 4.3.1 A pipeline (`.hpl`)

XML with a `<pipeline>` root:

- `<transform>` per node — `<name>`, `<type>` (for example
  `RowGenerator`, `FilterRows`, `TableInput`), `<description>`,
  `<distribute>`, the type's own fields, and `<GUI><xloc>`/`<yloc>` for
  the position.
- `<order>` holds the hops: `<hop>` with `<from>`, `<to>` and
  `<enabled>`.
- `<transform_error_handling>` holds the error handling: an enabled
  `<error>` names a `<source_transform>` and a `<target_transform>`, and
  the hop of `<order>` that joins those two is the error hop, drawn apart
  (§4.3.3). An entry with no target, or one that is off, marks nothing.
- `<notepads>` become boxed notes on the canvas, at their `<xloc>` and
  `<yloc>` with their `<width>` and `<height>` (older files spell it
  `<heigth>`), grown where the text needs more room in this font. A
  note's lines are its designer's own: Hop does not wrap a note, and
  neither does the canvas.

#### 4.3.2 A workflow (`.hwf`)

XML with a `<workflow>` root, and a slightly different shape — the
coordinates sit directly on the action, not inside a `<GUI>` element:

- `<actions><action>` per node — `<name>`, `<description>`, `<type>`
  (for example `SPECIAL`, `JOIN`, `SUCCESS`, `DELAY`, `FILE_EXISTS`),
  `<parallel>`, the type's own fields, and `<xloc>`/`<yloc>`.
- `<hops><hop>` with `<from>`, `<to>`, `<enabled>`, `<evaluation>` and
  `<unconditional>`.

The edge style follows those two flags:

| `unconditional` | `evaluation` | Drawn as |
|---|---|---|
| `Y` | — | unconditional (plain) |
| `N` | `Y` | the success path |
| `N` | `N` | the failure path |

This mapping is read from Hop's sample workflows, not from a documented
table; the parser keeps both raw flags on the edge so the drawing can be
corrected without reparsing, and an unexpected combination - a flag that
is missing, or one that is neither `Y` nor `N` while `unconditional` is
not `Y` - draws as unconditional with the flags shown in the edge's
tooltip. A missing `<enabled>` is Hop's default: on.

#### 4.3.3 Drawing

- **A node** is a 32 px square - the size of Hop's own icons, whose
  top-left corner is what the file's coordinates give - with its picture
  inside and its name on one line centred under it, as Hop GUI draws it.
- Positions come from the file. A node with no coordinates (a
  hand-edited file) falls back to `hs_diagram::layout_approx` for the
  whole graph, with a hint saying the layout is computed. That layout
  ranks downwards; a pipeline reads from left to right and its pane is
  wide, so the two axes are swapped and a rank is a column.
- **A hop** is a straight line from the side of one square that faces
  the other to the facing side of that one, with an arrowhead where it
  arrives (`hs_diagram::route`).
- **Edge styles:** plain for a normal hop, **dashed** for `enabled=N`,
  the success and failure paths of §4.3.2 apart from each other, and
  error-handling hops apart again. Colours come from `hs_ui::theme` and
  the shared palette: a plain hop is the muted text colour, the success
  path the theme's success colour, the failure path the shared
  log-level colour of ERROR and an error-handling hop that of WARN
  (CR-0077), never a local palette. A hop's tooltip names its two ends
  and says how it is followed.
- **Node kinds:** a picture per transform or action type where one is
  known, else the generic node picture in the kind's colour. A picture
  is a Phosphor glyph in the colour of the node's class - input, output,
  transform, flow, scripting, lookup, utility, another product - one
  colour each from the shared palette of eight. About 130 transform
  types and 60 action types are named, and what reads and what writes
  the same thing wear different glyphs, so a node's meaning is never
  carried by its colour alone; the families Hop names by a product's prefix (`Neo4j…`,
  `Beam…`) or by a suffix (`…Input`, `…Output`, `…BulkLoader`,
  `…Lookup`) are told by it. Hop ships about 250 transform types; an
  unknown type is drawn, named and listed, never dropped.
- **Interaction:** drag to pan, the wheel to pan, Ctrl+wheel or a pinch
  to zoom about the pointer, click a node to select it (the detail
  below, §4.4). The canvas is one Tab stop: with the keyboard in it the
  arrow keys move between nodes in reading order (by row, then left to
  right), Enter selects the node they are on - which is what opens its
  detail - and `Home` fits. Fit shows the whole drawing and never
  enlarges it past its own size; it holds as the pane is resized until
  the user zooms or pans. The zoom runs from 5% to 400%. Hover highlights a node's fill or draws a
  border — it never grows it or scales its picture (`ui.md`;
  `Theme::apply` zeroes widget expansion). Each node on screen is a
  widget with its name, so a screen reader finds it. A selection made
  elsewhere - a search result, a row of the list under the canvas - is
  brought into view.
- **Export SVG** writes the canvas through `hs_diagram::export::svg`,
  saved with the shared download dialog (`hs_core::download`). The file
  is drawn for a white page whatever the app's theme, from the same
  geometry as the screen; a node is its square in its class's colour
  with its name, without the picture, which an `hs-diagram` scene cannot
  carry.
- The graph is converted and laid out **once per file change**, keyed on
  a hash of the file's bytes, and drawn from the cached geometry — never
  reparsed or re-laid-out inside `ui()` (`.claude/rules/rust.md`).

### 4.4 Transform and action detail

Beside the canvas and the list, in a column of its own whose edge is
dragged (owner, 2026-12-08: a detail under the canvas had one row's
height; the list stays where it is and a pick shows beside it, as
`.claude/rules/ui.md` asks): the selected node's facts as a table with
no header (`hs_ui::form::detail_grid`, the grid `detail_table` is built
on, CR-0028) - its name, type, description, and the type's own fields
as name and value pairs, read generically from the XML so a type this
activity has never heard of still shows everything it carries. A nested
element is a dotted key (`fields.field[2].name`); at most 400 fields are
shown and more than that says how many were left out. With no node
selected there is no column.

- A field holding a `${variable}` reference shows its value from the
  project's variables on hover, as `varfield` does elsewhere (owner,
  2026-11-07); an unset one says so. The hover is this activity's own:
  the shared `varfield` reads `{{name}}` from the active environment,
  and Hop's `${NAME}` comes from the project.
- A field whose key is a secret by the **whole-word** rule (§6) is
  masked, with one **Show Secrets** / **Hide Secrets** button over the
  table to reveal them (shown only when a field is masked) — and nothing
  is revealed that came from Hop's encoded password form, which is never
  decoded (§6): such a field reads *Not shown*, whatever its key.
- Long values (an SQL statement, a path) go in a `form::well`; SQL is
  shown through the read-only editor engine with SQL colours.

### 4.5 Metadata and unit tests

Each metadata kind is a `DataTable` with the clicked row's detail below
it:

- **Connections** (`rdbms`): name, engine (`pluginId`), host, port,
  database, username. The `password` field is **never shown and never
  decoded** (§6). **Open in Database** matches the connection against the
  saved `db` connections on engine, host, port and database — host
  compared without case, `localhost` equal to `127.0.0.1` — and opens a
  new Database tab on the match, exactly as Analytics does
  (`analytics.md` §4.3), through the one matcher both share
  (`hs_core::connections::matching_db`). A host or a port written as a
  `${variable}` is resolved from the project's variables first. No match
  or several opens a Database tab with no connection chosen - its
  sidebar is the picker - and a toast saying why, as Analytics does;
  the Database activity has no picker narrowed to candidates. The
  `OpenRequest` carries the saved connection's id, **never a credential**.
  A metadata file that is not valid JSON is still a row, with the reason
  as a note in its detail.
- **Run Configurations** (pipeline and workflow): name, engine type, and
  its fields in the detail table.
- **Datasets:** name, the CSV folder's file, and its columns.
- **Unit Tests:** name, the pipeline it covers, its type (unit test or
  golden data set), and its tweaks and golden rows. Listed in phase 1;
  **running** one is phase 2 (§4.9).

An empty kind shows its header and a one-line sentence-case hint ("This
project has no datasets yet."), never a bare header (CR-0061).

### 4.6 Variables

The project's variables in a `DataTable`: name, value, description, and
where it came from. The source is always `project-config.json`: a Hop
environment file lives wherever `hop-config.json` on the user's machine
says, the project folder does not name it, and this activity reads the
project folder alone (owner, 2026-12-08). A value whose **name** is a
secret by the whole-word rule is masked (§6), in the table and in the
clicked row's detail below it. A value in Hop's encoded form is dropped
when the file is read, whatever the variable's name: the table and the
detail say *Not shown*, a field's hover says so too, and nothing puts it
into a host or a port for Open in Database.

### 4.6a Tables (FEAT-0247, 2026-12-30)

**Tables**, the last section of the tree (and *ETL: Tables*), lists every
database table the project's files name: the table, the connection, how many
transforms and actions read it and how many write it. A clicked table lists
them below with their file and whether each reads, writes or does both; a
double-click opens the file on its canvas with that one selected.

- **Where a name comes from:** the tags Hop's own classes write, by type.
  Schema and table: Table Output, the bulk loaders, Dimension and
  Combination Lookup, and inside `<lookup>` Insert/Update, Update, Delete,
  Synchronize After Merge and Database Lookup; the actions Truncate Tables,
  Table Exists, Columns Exist, Wait for SQL and Evaluate Table Content.
  SQL: Table Input, Database Join, Execute SQL, the SQL action, and the last
  two actions' own SQL.
- **SQL** is not parsed as a language: the names after `FROM`, `JOIN`,
  `INTO`, `UPDATE`, `TRUNCATE`, `CREATE TABLE` and the like are taken,
  outside comments, texts and calls; a `WITH` query's own name is no table.
- **Variables** the project sets are put in; one it does not set stays as
  `${NAME}`, and a secret one is never put in (§6).
- **What is not known is said:** *Not Read (n)* lists each transform, action
  or file whose tables could not be told, with why: the name comes from a
  row's field, the SQL from a file, the tables from an earlier result, the
  type has a connection but is not one read here, or the file is unreadable.
- A name is one table whatever its case; the same name on two connections
  is two, and `orders` and `sales.orders` are two, as only the server knows
  the default schema.
- It is worked out in the walk's Job from the same reading as the outline,
  and nothing is asked of a database.

### 4.7 What every page has

**Open in Editor** (the file in the Editor activity through
`OpenRequest`; with no file picked, the project's folder), **Copy Path**
(the picked file's, a metadata kind's folder, else the project's), and
the item's facts (path, size, when it changed, transform or action
count, hops) in a `form::detail_table` under a **File Facts**
disclosure, closed at first. The AI assistant's context is the file's name, kind, the node
names and types, and the selected node's fields — never a masked value
and never an encoded password. Its prompt buttons (docs/04 §9.2) are
**Explain This**, **Why Did It Fail**, **Improve It** and **Document It**
(FEAT-0179).

### 4.8 Phase 1 needs no server

Stated plainly because it shapes everything above: phase 1 opens a folder
and reads files. There is no connection to test, no credential to store,
no token to refresh, no network error state, and no container in the
bench (§8.4). The whole activity's phase 1 is exercised against Hop's own
sample files.

### 4.9 Hop Server (phase 2, FEAT-0142)

Decided with the owner on 2026-12-08 after the bench server (Apache Hop
2.20.0) was questioned directly: a server has **its own tab**, Run sends
**the server's own copy** of a file, and the guard reads **both** the
connection's environment and a Hop environment's name.

#### 4.9.1 The connection

Connection kind `hop-server` in `hs_core::connections`, the ETL
activity's only kind (`ETL_KINDS`), added in **Settings → ETL** under the
projects:

| Field | Notes |
|---|---|
| Name | |
| URL | the server's root, `http://host:8182`; `/hop/...` is added by the client. A URL with a user name or a password in it is not saved (the reason is said), and is refused at connect before any message repeats it |
| Credential | **Username and Password**, the password a `secret:<ulid>` through `hs_core::service_auth`; Use Saved Credential (FEAT-0125). Hop Server's authentication is on by default and answers 401 without it |
| Verify TLS, CA File | `hs_core::service_http::Tls` |
| Environment | the usual connection environment |
| Hop Environment | optional: the name the server was started with (`--environment`). Hop Server has no call that lists environments, so it is typed |

**Test Connection** asks `/hop/status` and says the server's status, how
many pipelines and workflows it holds, and - when it did not - that the
JSON API did not answer. A 401 says the sign-in was refused; an answer
that is not JSON is said in the server's own words.

#### 4.9.2 What the server answers, and what it does not

Read from the 2.20.0 bench server and the manual; the client treats a
missing or differently-shaped answer as a fact about the version, never
as a crash:

| Call | Used for | 2.20.0 |
|---|---|---|
| `GET /hop/status/?json=Y` | the server's state, its pipelines and workflows | JSON |
| `GET /hop/pipelineStatus/?name=&id=&from=&json=Y` | a run's transforms and its log | JSON; the log is gzip, base64-encoded, from line `from` |
| `GET /hop/workflowStatus/?name=&id=&from=&json=Y` | a workflow run and its log | JSON |
| `GET /hop/execPipeline/?pipeline=&runConfig=&level=&json=Y` and parameters | Run a pipeline | answers when the run has ended, with no run id; a run that failed answers the same JSON object with HTTP 500 and a Java stack trace in `message`, of which the first sentence is shown |
| `GET /hop/execWorkflow/?workflow=&runConfig=&level=&json=Y` | Run a workflow | the same |
| `GET /hop/stopPipeline/?name=&id=&json=Y`, `stopWorkflow` | Stop | JSON |
| `GET /hop/api/v1/metadata/types` | whether the JSON API is there (the tab's API fact, Test Connection) | JSON; anything else is recorded as "web services only" |
| `GET /hop/api/v1/metadata/list/pipeline-run-configuration`, `.../workflow-run-configuration` | the Run Configuration pick | a JSON list of names; an empty pick is a plain text field |

In `pipelineStatus` and `workflowStatus`, `from` is **exclusive**: the
answer's `lastLoggingLineNr` is sent back as the next `from`, and a run
with nothing new answers an empty log. The rest of the pre-release
manual's JSON API (run, status and stop under `/hop/api/v1`) is not on
2.20.0, so those stay on the web services above. A name the server does
not know answers an HTML page with 200, and a missing credential an HTML
page with 401; both are read as what they are, not as a broken server.

Three things §4.9 once asked for have **no server call** and are drawn
disabled with that reason rather than faked:

- **Run a unit test.** The manual has no endpoint for it; Hop runs unit
  tests from Hop GUI or a workflow action. Unit Tests stay a metadata
  table (§4.5), and no Run Test is offered.
- **The server's version.** No call reports it. The tab's facts say
  which API answered (web services; JSON API yes or no), not a version
  number.
- **Hop's environments.** Not listable; see the Hop Environment field.

A status answer that is not JSON (an older server answering HTML) is
shown in the server's own words with **Retry** and **Edit Connection**;
the tab stays open.

#### 4.9.3 The server's tab

The sidebar gains **Hop Servers** under the projects (the Hop mark in
the server's colour, name, host), with Add, Open, Edit and Delete
(confirmed) like the projects; the dashboard gains a **Hop Servers**
grid and a *Servers* figure. A server opens in its own tab, one per
server; the tab's header wears the same mark. Asked for while a
project's tab is in front, it opens beside that tab, never in its place.

- **Toolbar:** Refresh (`F5`), Auto-Refresh (a toggle, every 5 s while
  the tab is in front), **Run…**, Stop (the selected run), Allow Writes
  (only on a protected tab), the AI Assistant hard-right.
- **Facts:** the header band carries the server's address and its
  operating system; under the toolbar a row of six labelled figures:
  status, uptime, memory free of total, load ("Load on 8 Cores"),
  threads, JSON API. Six, because eight ran past a usual pane.
- **Runs:** one `DataTable` of the server's pipelines and workflows
  together - Kind (Pipeline or Workflow), Name, Status (Running, Finished,
  Stopped, Finished with errors … in the log-level colours: an error
  red, a stop amber, running accent), Started, Ended, Errors - sorted
  newest first, with a filter. An empty server says "This server holds
  no pipelines or workflows yet." A run that ends, fails or is stopped
  is said in a toast, and a failed run with the server's first sentence.
- **Picking a run** shows it beside the list (a resizable column, with
  the structured header of the preview rule): its facts, its
  **transforms** as a table (Name, Copy, Read, Written, Input, Output,
  Updated, Rejected, Errors, Status, Seconds, Speed) for a pipeline -
  a workflow's actions the same way when the server lists them - and
  its **log** below in a scroll well, monospace, the level word coloured
  by the shared function (CR-0077), with Copy and Follow. The log is
  fetched from the line after the last one held, never whole again, and
  is capped at 20,000 lines; older lines drop with a note. The column
  scrolls as a whole: the transforms table is as tall as its rows and
  the log takes the rest of the view, never less than 240 px.
- **Stop** asks first; the server answers at once and the run shows
  *Halting*, then *Finished*, on the next refreshes.

#### 4.9.4 Run

**Run…** opens a dialog: Kind (Pipeline or Workflow), **File** - a path
inside the server's project, sent as `${PROJECT_HOME}/<path>` - Run
Configuration (a `pick_field` of the server's own run configurations of
that kind, plain text when the server lists none), Log Level (a
dropdown of Hop's seven levels, Basic by default) and Parameters
(`KvEditor`, typed; only the ticked ones are sent). From a server tab
the file is typed; one that starts with `${` or `/` is sent as typed.

A **project tab's** toolbar gains **Run on Server…** when a pipeline or
workflow is picked and at least one Hop Server is saved: the same
dialog with the file filled from the picked file's path in the project,
the Run Configuration a pick from the project's own run configurations
of that kind, and a Server dropdown. Parameters are typed here too: the
ones a file declares are not read yet. It opens the server's tab and
starts the run there. The server runs **its own copy**: when it has no
such file, its error is shown as the run's error; nothing is uploaded.

A run is a **Job** with cancel. `execPipeline` answers only when the run
has ended and gives no id, so the job notes the ids the server holds,
sends the call, and meanwhile asks `/hop/status` until an id of that
name appears that was not there before: that is the run, its log is
followed, and **Cancel or Stop sends `stopPipeline`** for it and waits
for the server to say Stopped - it does not merely drop the connection.
A cancel before the run's id is known drops the call and says so,
because there is nothing yet to stop.

#### 4.9.5 The guard

A server tab is **protected** when its connection's environment (or,
with none, the active one) is protected, **or** its Hop Environment's
name matches a production tier (`environments::matched_tier`:
production and production support). On a protected tab Run… and Stop
are refused until **Allow Writes** is switched on for that tab; the
banner says which of the two made it protected. A connection marked
Read-Only refuses both always. Run on Server… from a project tab is
judged by the project's own environment first (§6): in a protected one
it is refused there, with "run it from the server's own tab", since a
project tab has no Allow Writes. Otherwise the run is handed to the
server's tab and judged by that server's guard; one it refuses opens the
Run dialog there with the reason, and nothing is sent. Stop asks first
(a confirmation naming the run). Status, transforms and logs are always
readable.

### 4.10 Later (not specified further now)

Hop's `hop-import`, which converts Pentaho / Kettle `.ktr` and `.kjb`
files into Hop's format, gives a PDI shop partial coverage here if they
run the import themselves; reading `.ktr`/`.kjb` directly is not planned.
Beam, Spark and Flink run configurations are listed in phase 1 but their
remote runs are not driven. Hop Web (`apache/hop-web`) as an **Open in
Browser** target, where a team runs it.

## 5. Connections and credentials

**Phase 1 stores no credential.** A project is an entry in the ETL
activity's own list — a name, a folder path and an optional environment —
not in `hs_core::connections` and not in the vault.

The list reuses the **type** `hs_core::projects::Projects` for its shape,
storage and reordering, loaded from the activity's **own file**
(`etl-projects.toml`) with `Projects::load`. It is deliberately **not**
`Services.projects`, the shared list the Editor and Git read: putting a
Hop project there would make it appear in the Editor's and Git's project
sidebars, which is a cross-tool side effect nobody asked for. Adding a
Hop project changes nothing outside this activity.

Phase 2 adds connection kind `hop-server` to `hs_core::connections`
(§4.9) with its secret as a `secret:<ulid>` through
`hs_core::service_auth`, Use Saved Credential (FEAT-0125) and Test
Connection, like every other connection form.

## 6. Guards

- **Read-only, entirely** (owner, 2026-11-26). Nothing this activity does
  writes a `.hpl`, a `.hwf`, a metadata file or `project-config.json`.
  Editing, creating, renaming and deleting a pipeline, a workflow, a
  transform, a hop, a connection or a variable are **never offered**.
  Export SVG writes only the file the user picks. With no write there is
  no audit log here.
- **Hop's stored passwords are never decoded.** A connection's
  `password` field in `metadata/rdbms/*.json` holds Hop's encoded form —
  the prefix `Encrypted ` followed by hex, produced by Hop's
  `HopTwoWayPasswordEncoder`, which is reversible by design. This
  activity:
  - never decodes one, although it could;
  - never shows one, not even encoded, and never offers an eye button
    for it;
  - never caches one — the field is dropped at the end of parsing and
    never reaches a cache, the AI context or the clipboard;
  - redacts the pattern `Encrypted\s+[0-9a-fA-F]{8,}` from every log
    line and error message, which is the same pattern Hop's own
    `CredentialRedactor` uses.
- **A variable can be a secret too.** A password field may hold
  `${DB_PASSWORD}` instead of an encoded value, and variables carry real
  values. A variable or field is masked when its **key** holds a secret
  word by whole words — `SMTP_PASS` and `dbPassword` masked,
  `AUTH_LOCKOUT_THRESHOLD` not (owner, 2026-11-07) — through the shared
  function, never a substring match.
- **Open in Database passes identity, not credentials:** engine, host,
  port and database to match a saved `db` connection, and the
  `OpenRequest` carries that connection's id. A Hop connection's own
  username and password never travel (§4.5).
- **Protected environments** matter in phase 2: a project whose
  environment is protected refuses every run verb, as other activities'
  query editors do.
- **Portability:** the activity stores only the project list
  (`etl-projects.toml`) and the recent files (`etl-recent.json`, a
  project's id and a path, nothing of a file's content), under
  `HyperStackData/`. It never writes inside the user's Hop project folder.

## 7. Work and progress

- Parsing and the file walk run on the tokio runtime
  (`hs_core::runtime`); results reach the UI through **bounded** channels
  drained at frame start; nothing blocks the UI thread.
- Opening a project (the walk, `project-config.json`, the metadata, then
  every file's outline for the search index) and parsing a large file are
  **Jobs** (`hs_core::jobs`) with progress and **cancel**; cancel stops
  the walk, or the index between two files, rather than hiding it, and
  closing the tab cancels it too.
- Bounds, in Settings (§3.4): the largest file parsed (default 16 MB,
  refused above with the reason), the most nodes drawn (default 2,000,
  beyond which the canvas says so and offers the node list instead), and
  the search index capped at the project's files.
- A tab keeps the graph of the file it shows, cached by a hash of its
  bytes and dropped when another file is picked or the tab closes.
  Picking a file and Refresh each read it in a Job; bytes that hash the
  same, under the same node limit, keep the graph and the view on it
  (zoom, pan, the keyboard's node), and changed bytes are built and
  fitted again. Refresh re-walks the project and rebuilds the search
  index. A read still running when another file is picked or the tab
  closes is cancelled, and a late answer is dropped.
- The canvas is drawn from cached geometry. Nothing is parsed, laid out
  or measured inside `ui()`.

## 8. Implementation notes

### 8.1 Crate and files

`crates/tools/tool-etl/` (`EtlFactory`, descriptor id `etl`, category
Data, rail after Analytics):

```
project.rs              project-config.json, the folder walk, metadata, variables
hopfile/mod.rs          the shared XML helpers, the file kind, a file's outline
hopfile/pipeline.rs     .hpl → nodes, hops, notepads
hopfile/workflow.rs     .hwf → actions, hops with their flags
graph.rs                FlowGraph, the conversion from either file kind, and
                        Drawing: the geometry the canvas and the export draw
search.rs               the index over every file's outline, and Search
tree.rs                 the tree's model: sections, folders first, the filter
recent.rs               the files opened in this workspace
secrets.rs              Hop's Encrypted redaction; the whole-word mask on a key's leaf
fields.rs               a node's or an entry's fields, read generically, secrets marked
vars.rs                 ${NAME} references and their values
metadata.rs             the metadata kinds, their columns and entries
open_db.rs              a Hop connection matched against the saved db connections
context.rs              the AI assistant's context, with no secret in it
ui/{mod,tab,dashboard,sidebar,tree,page,canvas,picture,export,detail,
    metadata,variables}.rs
```

Depends on `hs-core`, `hs-ui`, `hs-diagram`, `hs-editor` (the read-only
SQL view), `roxmltree`, `regex` and `chrono`; **no other tool crate**. **Open in Editor** and **Open in Database** go through
`Services` and `OpenRequest`.

**There is no provider trait** (ADR-035). One product needs no
abstraction (CLAUDE.md §2, `.claude/rules/rust.md`): the parsers, the
graph and the pages are Hop's. If a second ETL product is ever added, the
trait is extracted then, from two working implementations.

### 8.2 Shared pieces reused

`hs_core::projects::Projects` as the list's type, loaded from the
activity's own `etl-projects.toml` and **not** from `Services.projects`
(§5), `hs_core::jobs`, `hs_core::runtime`, `hs_ui::{dashboard, tree,
table::DataTable, form, toolbar, reorder, env_banner, fileicons,
ai_assistant, varfield}`, the read-only editor engine (`hs-editor`) for
SQL and long values, `hs_core::download` for Export SVG.

From `hs-diagram`: `model` (`Node`, `Edge`, `Point`) and `layout_approx`
for the missing-coordinates fallback, `route` for a hop's line between
two squares, and `Scene` with `export::svg` for Export SVG. A name's and
a note's size are a deterministic measure of their own, as
`hs-diagram`'s is, calibrated to the app's font: the geometry never
depends on a window's fonts. A plain
hop and a notepad keep the SVG writer's own default colours; a node's
square is written in its class's colour.

**`hs-diagram` has no egui painter.** `tool-db`'s ERD goes
`model` → `layout_approx` → `export::svg`, and the interactive painter
lives inside `tool-graphics`. So the canvas's egui drawing, hit-testing,
pan, zoom and keyboard navigation are **new code in `tool-etl`**, not
inherited. `hs-diagram` is not on `.claude/rules/rust.md`'s list of
crates a tool may depend on; `tool-db` and `tool-graphics` already depend
on it, and ADR-035 records the dependency and amends that list.

### 8.3 Reading files tolerantly

The formats change between Hop versions and a project may be older than
the reader:

- an unknown element or attribute is ignored, never an error;
- an unknown `<type>` is kept, named and drawn with the generic picture;
- a missing `<GUI>`, `<xloc>` or `<yloc>` falls back to
  `layout_approx` for the whole graph;
- a hop naming a transform that does not exist is dropped and counted,
  and the count is shown in the file's facts;
- a malformed file reports the parse error with the file's path and the
  line, and the tab stays usable.

### 8.4 Bench

**None for phase 1.** The fixtures are Apache Hop's own sample
`.hpl`/`.hwf` files, vendored under
`crates/tools/tool-etl/tests/fixtures/` with their ASF licence headers
intact and their provenance recorded in a `README.md` beside them (Hop is
Apache-2.0). This is the cheapest test story in the project: no
container, no server, no credential.

Phase 2 adds `apache/hop` (a JVM on Java 21, memory-capped) to a new
`etl` profile of the bench kit, started on demand like `heavy`, with
`HS_HOP` naming it for the live test; `bench/README.md` gains its row.

### 8.5 Tests

Unit: each sample file parses; a `.hpl` and a `.hwf` into `FlowGraph`
(nodes, positions, edges); the `.hwf` edge-style table of §4.3.2 for
every flag combination, including an unexpected one; a disabled hop and
an error-handling hop; a file with no coordinates falls back to
`layout_approx`; an unknown transform type survives; a hop to a missing
transform is dropped and counted; `project-config.json` with
`${PROJECT_HOME}` in `metadataBaseFolder`; the metadata kinds and the
variables; the Open in Database match (host case, `localhost` equal to
`127.0.0.1`, no match, several matches).

Secrets: a fixture whose `rdbms` connection holds a real
`Encrypted <hex>` value — the test asserts that the string never appears
in the parsed model that reaches the UI, in the AI context, in an error
message or in a log line, and **greps the data folder** afterwards
(`.claude/rules/security.md`); the whole-word mask over a list including
`SMTP_PASS`, `dbPassword` and `AUTH_LOCKOUT_THRESHOLD`.

Widgets: `egui_kittest` snapshots of the canvas at two pane widths, the
empty state, the too-many-nodes state and the parse-error state.

Phase 2's live test is `tests/hop_server_live.rs`, gated on `HS_HOP`
(`http://<user>:<password>@<host>:8182`): Test Connection and the run
configurations, a run of `transforms/add-constants.hpl` found by the id
that was not there before, its transforms and log, a
`transforms/delay-row-basic.hpl` run stopped while it runs, a wrong
password (401) and a file the server does not have. The model is tested
on answers recorded from the 2.20.0 bench server
(`tests/fixtures/hop-server/`).

## 9. Keyboard

| Command | Default | Palette |
|---|---|---|
| `etl.refresh` | `F5` (`run.alt`) | ETL: Refresh |
| `etl.search` | `Ctrl+Alt+H` | ETL: Search… |
| `etl.browse` | `Ctrl+Alt+Shift+H` | ETL: Show or Hide Browse |
| `etl.tables` | `Ctrl+Alt+Shift+0` | ETL: Tables |
| `etl.editor` | — | ETL: Open in Editor |
| `etl.copy-path` | — | ETL: Copy Path |
| `etl.database` | — | ETL: Open in Database |
| `etl.export` | — | ETL: Export Canvas as SVG… |
| `etl.fit` | `Home` (in the canvas) | ETL: Fit Canvas |
| `etl.add` | — | ETL: Add Hop Project… |
| `etl.run-on-server` | — | ETL: Run on Server… |
| `etl.server.add` | — | ETL: Add Hop Server… |
| `etl.server.refresh` | `F5` (`run.alt`, on a server tab) | ETL: Refresh Hop Server |
| `etl.server.auto` | — | ETL: Auto-Refresh Hop Server |
| `etl.server.run` | — | ETL: Run on Hop Server… |
| `etl.server.stop` | — | ETL: Stop the Selected Run |
| `etl.ai` | — | ETL: AI Assistant |

`Ctrl+Alt+H` and `Ctrl+Alt+Shift+H` are free: the bindings in use are
`Ctrl+Alt+{B,D,E,F,G,J,K,L,M,N,P,R,S,T,U}` and
`Ctrl+Alt+Shift+{B,D,F,J,K,M,R}`, and neither `Ctrl+Alt+H` nor `Key::H`
appears anywhere in `crates/`. `Home` is handled **only while the canvas
has focus**: it is no global binding, and the two existing `Key::Home`
handlers are tool-local (`hs-term`'s keys and the Logs list), so it does
not collide. Nothing on Ctrl+C/V/X, Ctrl+Shift+V or Shift+Insert.

## 10. Decisions (owner, 2026-11-26)

The activity was proposed as "ETL" with Apache Airflow and Talend first.
What the research and the owner's answers settled:

1. **Talend is dropped.** Talend Open Studio was retired on 31 January
   2024 and never had a server API; what remains is Talend
   Administration Center or Qlik Talend Cloud, both licensed, neither
   with a container to test against, and the Studio design canvas is not
   reachable from any API.
2. **Pentaho is dropped**, for the same reason: its community edition has
   been withdrawn, leaving no testable path. `hop-import` covers a PDI
   shop partially (§4.10).
3. **Airbyte is dropped.** Its public API returns only aggregate job
   figures — per-stream statistics, attempt logs and stream
   configuration need the internal Config API — and its OSS deployment
   left Docker Compose for a `kind` cluster, which the bench is not
   built for.
4. **NiFi is dropped**, although its API is the best of the five: node
   positions, connection bends and live per-component statistics all come
   back from it and sensitive properties are masked. It was dropped for
   scope; its model (continuous flow, no runs) also shares least with
   anything else.
5. **Airflow is dropped** from this activity. Its DAG → runs → log →
   trigger → cancel shape maps almost one-to-one onto
   `tool-automation`'s `Driver` trait, so if it is wanted it belongs
   there, not here.
6. **Apache Hop alone** (owner: "ditch nifi, only hop remain"). It is
   Apache-2.0, actively released (2.20.0 on 2 November 2026), has an
   official container, and — uniquely among the five — an open design
   format carrying each node's own coordinates, so its canvas can be
   drawn faithfully.
7. **An activity, not a viewer** (owner, 2026-11-26). A `.hpl` viewer
   could have lived in the Editor; the project model — `project-config.json`
   and its variables, the metadata, the run configurations, the unit
   tests, and the server in phase 2 — is project- and connection-shaped
   and does not belong there.
8. **Files only in phase 1** (owner). Hop Server is phase 2 (§4.9). This
   keeps phase 1 off Hop's weakest surface, its older web services.
9. **Both pipelines and workflows** in phase 1 (owner); the formats
   differ only in where the coordinates sit and in the hop flags
   (§4.3.1, §4.3.2).
10. **Metadata is listed, with secrets masked** (owner) — §4.5, §6.
11. **Phase R, the rail after Analytics** (owner).
12. **No provider trait** (ADR-035): one product, so no abstraction.

## What is implemented (2026-11-30)

**FEAT-0138, the shell.** `crates/tools/tool-etl` (`EtlFactory`, id `etl`,
category Data, on the rail after Analytics):

- **The project list** is the activity's own `etl-projects.toml` beside
  the workspace's other files, of the type `hs_core::projects::Projects`
  and never `Services.projects` (§5). One copy is shared by the sidebar,
  the dashboard, every tab and Settings → ETL (`project::list`), and an
  edit or a delete reaches an open tab through an event. The shared
  `ProjectEntry` gained an optional `environment`, written only when it is
  set, so the Editor's and Git's lists read and write exactly as before.
- **`project-config.json`** is read with `${PROJECT_HOME}` resolved and a
  relative folder taken from the project; an unknown key is ignored; a
  folder with none is still opened with `metadata/` assumed and a hint; a
  broken one is said, and the folder still opens.
- **The walk** is a Job with cancel that stops it: every `.hpl` and
  `.hwf` under the folder (version control, `target`, `node_modules` and
  dot-folders skipped), each metadata kind with its count of entries, and
  a limit of 50,000 files that says when it was hit. It runs off the UI
  thread and its answer is taken at frame start; an older walk's answer is
  dropped.
- **Screens:** the dashboard (Projects, Pipelines, Workflows and Open Tabs,
  the two middle figures from open tabs only; Start Here; Saved Projects;
  Open Here), the sidebar (the Hop mark, name and path; the reorder grip;
  right-click Open, Edit and Delete behind a confirmation that says the
  folder is not touched), and a tab per project: the header band with the
  same mark, the folder and the counts; the toolbar with Browse first, then
  Refresh and Open in Editor (the project's folder), the AI assistant hard
  right; the browse column, resizable and hideable, listing the four
  sections with their counts; and the project's facts beside it. A
  protected environment is said in a note; nothing here writes, so no
  guard is needed yet.
- **Settings → ETL:** the projects left and the form right (name, folder
  with Browse leaving the button room, environment), Save, Delete behind
  the same confirmation, and the two limits (Largest File Parsed, Most
  Nodes Drawn), which the canvas reads when it arrives.
- **Keyboard:** `etl.refresh` (F5), `etl.browse` (`Ctrl+Alt+Shift+H`),
  `etl.editor`, `etl.add`, `etl.ai`.

**FEAT-0139, the tree and Search (2026-12-01).**

- **The outline** (`hopfile::outline`): a file's transforms or actions by
  name and type and its count of hops, read with `roxmltree` from the
  root's own children, so a transform's fields - which carry a `<name>`
  and a `<type>` of their own - are not mistaken for one. An unknown
  element is ignored, an unknown type kept, a nameless node left out; a
  file that is not XML or not of its kind is an error with the line.
- **The index** (`search::Index`) is built in the walk's Job, once per
  Refresh, with progress per file and a cancel between files; a file over
  Settings → ETL → Largest File Parsed is listed but not read. Search is
  a scan of names lower-cased when the index was built, run when the
  query changes.
- **The tree** (`tree::Tree`) is built once per walk; its rows are worked
  out when the filter or what is open changes, and what was open stays
  open across Refresh. The pictures are `hs_ui::fileicons` kinds
  (`pipeline`, `workflow`, `run-configuration`, `dataset`, `unit-test`,
  `variable`, added there) when Material icons are on for ETL, else a
  glyph in the picture's colour; a metadata kind Hop adds that is not one
  of the five named here is shown under its folder's name in Title Case.
- **Screens:** the browse column (`ui/tree.rs`) and the item page
  (`ui/page.rs`) of §4.2; the toolbar's Search toggle; the dashboard's
  **Recent** with Open, Remove and Clear History on a card's right-click
  menu, Clear History on the heading's (disabled when there is nothing to
  clear), each behind a confirmation. A tab restores what was picked in
  it. **Open in Editor** opened the project's folder until FEAT-0141 gave
  it the picked file.
- **The walk's Job** stops when its tab closes, and a cancelled walk that
  finishes late cannot replace a newer walk's answer. **The recent list**
  is saved off the UI thread, one save at a time, from a copy taken when
  the save runs, so a pick never waits on the disk; its entries leave the
  stored list only by Remove, Clear History or their project's deletion -
  a project list that failed to load empties nothing.
- **The tree's rows** are painted with `hs_ui::tree`'s own row painter
  (`paint_row_start`, `paint_row_icon`, extracted for this), so the
  measures are the shared tree's; what is ETL's own is drawing only the
  rows on screen, the keyboard's row, the count and the ellipsis.
- **Keyboard:** `etl.search` (`Ctrl+Alt+H`) beside the commands above.
- **Fixtures:** seven files of Apache Hop 2.20.0's own samples project
  under `crates/tools/tool-etl/tests/fixtures/`, unchanged, with their
  provenance in the `README.md` beside them (§8.4).

**FEAT-0140, the canvas (2026-12-01).**

- **The parsers** (`hopfile::pipeline`, `hopfile::workflow`) read a whole
  file with `roxmltree`, sharing the outline's helpers: the nodes with
  their places, the hops, the notepads, and for a pipeline the hops its
  error handling marks. A notepad with no place is read at the origin
  rather than lost.
- **`FlowGraph`** (`graph.rs`) is built from either; a hop that names a
  node the file does not have, or that joins a node to itself, is left
  out and counted, and the count is a row of the file's facts (**Hops Not
  Drawn**). A file with a place missing is laid out whole by
  `hs_diagram::layout_approx`, from left to right, each square centred
  on the box the layout gave its node, with the hint. **`Drawing`** is the geometry, made once.
- **The read** is a Job per pick and per Refresh (`ui/canvas.rs`): the
  file's text under the largest-file limit, its fingerprint, the graph
  under the most-nodes limit, the drawing and each node's picture. The
  answer is taken at frame start; a newer request's answer is never
  replaced by an older one's, and a tab that closes or picks another file
  cancels the read.
- **The canvas** is painted from the drawing: notes, then hops, then
  nodes. Each node on screen is a click-only widget named for its node,
  under one focusable canvas. Its states - reading, empty, too many nodes
  (with the count and the limit the file was read under), could not be
  read - go through the shared note. The status line under it gives the
  zoom and the gestures. The list of transforms or actions sits under it
  in a panel that never takes the canvas's least height; an empty file
  has no list. For the list to stay inside a short panel the shared
  `DataTable` had to stop insisting on a 200 px body (BUG-0078).
- **Node pictures** (`ui/picture.rs`): what reads and what writes the
  same thing wear different glyphs, so a node's meaning is never carried
  by its colour alone; the generic pictures (a cube for a transform, a
  puzzle piece for an action) are no known type's.
- **Export SVG** (`ui/export.rs`, `etl.export`, the toolbar's button):
  the drawing as an `hs-diagram` scene with a margin, written by
  `export::svg` for a white page and saved through `hs_core::download`.
  A notepad's text is centred in its box in the file, where the screen
  starts it at the top left: the scene's shapes centre their labels.
- **Keyboard:** `etl.export` and `etl.fit` in the palette; `Home`, the
  arrows and Enter only while the canvas has the keyboard.
- **Tests:** the parsers, the flag table with every combination, the
  graph, the drawing and the export are unit-tested; the fixtures each
  read into a graph at their file's coordinates; and the canvas is drawn
  with `egui_kittest` at two widths (each node found by its name inside
  the canvas, selected by a click and by the keys, not grown by a hover)
  and in its four states. The repository has no image snapshots: the
  widget tests assert through the accessibility tree.

**FEAT-0141, detail, metadata, variables and the secret rules
(2026-12-08).**

- **Fields** (`fields.rs`): a transform's or an action's own elements
  (all but its name, type, description and place) and a metadata entry's
  JSON, flattened to key and value pairs with dotted keys. A value in
  Hop's encoded form is **withheld where it is read** - the text never
  enters the model - and a connection's `password` is withheld whatever
  it holds. A key whose last part is a secret by whole words is marked
  for the mask.
- **The mask** is `hs_core::secrets::looks_secret`, moved there from
  Devtools' `.env` tool so both use one function; **the redaction**
  (`secrets::redact`) is applied to every error and log line this crate
  builds from a file's text: the project config's, a pipeline's or
  workflow's parse error, the search index's, the recent list's.
- **Node detail** (`ui/detail.rs`, §4.4): the column beside the canvas
  and the list. A value holding `${NAME}` shows the variable's value on
  hover (masked when the variable's name is a secret, *not set* when the
  project has none); a value over 120 characters or of several lines sits
  in a `form::well`; a key named `sql` or ending `_sql` is drawn by the
  read-only editor with SQL colours.
- **Metadata** (`metadata.rs`, `ui/metadata.rs`, §4.5): read in the
  project's walk Job. The five kinds have their columns; any other kind
  Hop keeps shows name and file. The clicked row's detail is under the
  table, with **Open in Database** on a connection's.
- **Open in Database** (`open_db.rs`, `etl.database`): Hop's plugin id to
  the Database engines it can mean, then
  `hs_core::connections::matching_db` - the matcher Analytics had, moved
  to `hs-core` so the two share it.
- **Variables** (`ui/variables.rs`, §4.6) and **File Facts**, **Copy
  Path** (`etl.copy-path`) and **Open in Editor** on the picked file
  (§4.7).
- **The AI context** (`context.rs`) is built when the pick or the
  selected node changes, never per frame; a masked or withheld field is
  named with no value.
- **Tests:** unit tests beside each module; `tests/secret_rules.rs` over
  `tests/fixtures/secrets/`, a small project written for this (not
  Hop's), whose connection and one transform hold an encoded password:
  the string is absent from the model, the AI context, every error and
  the log, and the data folder is searched for it afterwards.

**Not built**, in FEAT-0141's scope as specified: a picker narrowed to
the candidates when several saved connections match (a toast and the
Database tab's own sidebar instead, as Analytics); environment files as
a variable source (above, §4.6); a per-field eye button (one button for
the table). **Not built yet**, with its own item: Hop Server
(FEAT-0142). The Hop mark is a drawn placeholder, not Apache Hop's own
logo.
