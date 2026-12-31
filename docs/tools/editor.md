# Tool spec — Code editor

**Crates:** `hs-editor` (engine + widget) and `tool-editor` (tab, project tree, VFS) · **Priority:** P0 · **Status:** v1 implemented in M1 (local files, Markdown preview with native Mermaid flowcharts and sequence diagrams; no VFS/diff yet)

## 0a. Download (2026-10-15)

The project tree's context menu offers **Download…** for a file (a copy
to a place the user picks) and **Download as ZIP…** for a folder: the
archive is written on a worker thread (`zip_dir`, deflate, `.git`
skipped) and a toast reports the file count and path when it is done.

## 1. Purpose

A lightweight editor for the files developers and operators actually touch
from this app: configs (YAML/TOML/JSON/INI/.env), scripts (shell/PowerShell/
Python), SQL, Dockerfiles, Compose, Terraform/HCL, Markdown, and quick fixes to
source files — locally, over SFTP, or in S3. It also powers every other text
surface in HyperStack (SQL editor, request bodies, JSON viewer, diff, log
record view, console input).

Not a goal: replacing VS Code or an IDE. Language features come from an
installed language server (§11), never from a bundled one; there is no
debugger yet (§12 is the plan).

## 2. User stories

- Open `docker-compose.yml` on `web-01` over SFTP, fix an env var, Ctrl+S, it
  saves back and the SSH tab next to it is ready for `docker compose up -d`.
- Open a 200 MB CSV export and scroll, search, delete a column with
  multi-cursor, save — without the app stalling.
- Open the project folder, Ctrl+P to a file, Ctrl+Shift+F to search a string
  across the project, click a result.
- Compare two environment files side by side (diff mode).

## 3. Layout

```
┌ sidebar: project ─────────┬ main ─────────────────────────────────────────────────────┐
│ 📁 shop-api              │ compose.yml ● │ main.rs │ .env.staging                      │ (internal buffers in a tab, optional)
│ ▾ src                    │  1 │ services:                              ┌ minimap ┐    │
│   ▸ handlers             │  2 │   api:                                 │         │    │
│   ● main.rs              │  3 │     image: shop/api:{{tag}}            │         │    │
│ ▾ deploy                 │  4 │     environment:                       │         │    │
│   ● compose.yml  M       │  5 │       DB_URL: postgres://…             │         │    │
│   ● .env.staging         │  6 │                                        └─────────┘    │
│ ▸ docs                   │ ──────────────────────────────────────────────────────── │
│ 🔍 search in project     │ Ln 3, Col 12 · Spaces: 2 · UTF-8 · LF · YAML · sftp://web-01 │
└──────────────────────────┴───────────────────────────────────────────────────────────┘
```

**One window tab per project, its files inside** (owner's request,
2026-10-12, replacing the "Separate Tabs / Project Rows" choice of the
same day). Two multi-row tab strips:

- **The window's tab strip holds projects.** Every folder opened becomes
  its own editor tab, titled with the folder's name; opening a folder that
  already has a tab focuses it. The strip wraps onto more rows like every
  window tab strip (docs/04-ui-design.md §2.2).
- **Inside a project tab, a strip of file tabs** (the same
  `hs_ui::tabs::TabStrip`, `compact`: lower rows) holds that project's open
  files and **wraps onto more rows** when they do not fit, so no file tab
  is hidden. The sidebar tree shows that project only.

```
│ webshop ×  calc ×  api-gateway ×  billing-service ×  …  data-pipeline × │  window tabs
│ admin-portal ×  +                                                       │  (projects, wrapped)
├─────────────────────────────────────────────────────────────────────────┤
│ README.md ×  app.ts ×  compose.yml ×  customers.ts ×  … orders.ts ×     │  file tabs of
│ payments.ts ×  products.ts ×  refunds.ts ×  reviews.ts ●  +             │  "webshop" (wrapped)
```

- Clicking a file in the tree opens it as a file tab of this project (or
  switches to it). Files outside every project (a terminal Ctrl+click,
  Open File elsewhere) go to an **Other Files** tab that collects them; a
  file of another open project goes to that project's tab.
- A file tab: click to switch, middle-click or × to close, drag to
  reorder, right-click for Close / Close Others / Close to the Left / Close
  to the Right / Copy Path; "+" (Ctrl+N) adds an untitled file. Closing
  files with unsaved changes asks first ("Close Without Saving" / Cancel);
  closing the last file leaves an empty untitled one.
- Routing (`Tool::uri_affinity`, lower wins): a tab that has the file open
  or is that folder's project (0); the project holding the file (1 + its
  depth below the root, so of nested projects the innermost wins); the
  Other Files tab or an empty editor tab (200). Another folder never
  joins an existing project tab: it opens a new tab
  (`Action::OpenToolNewTab`). A file opened into a fresh tab replaces its
  empty untitled file.
- A layout saved while one tab could hold several projects keeps the
  active project in that tab and reopens the others as tabs of their own
  on the first frame.
- The window tab's title is the project name (the file name in the Other
  Files tab); the tab is dirty when any of its files is.
- Saved layout: `{ projects: [{ root?, expanded, files: [{path, cursor,
  preview}], active }], active }`; the one-file layout of earlier versions
  (`path`, `root`, `cursor`, `expanded`) is read once and migrated.
- One `notify` watcher per tab: the project root recursively, the folders
  of open files outside it non-recursively. Quick open (Ctrl+P) lists the
  project's files.
- Project roots are unique across the window: opening the same folder again
  (including a normalized alternate path) focuses its existing editor tab.
- The minimum width of file tabs inside a project is configurable under
  Settings → Appearance → Tabs (default 160 px, range 80–320 px).
- The status bar's encoding menu controls the encoding used when saving.
  UTF-8, UTF-8 BOM, UTF-16 LE/BE with or without BOM, and Windows-1252 are
  supported. **Reopen From Disk With Encoding** re-decodes a clean saved file;
  it is disabled while edits are unsaved. BOMs and BOM-less UTF-16 LE are
  detected automatically; BOM-less UTF-16 BE must be selected manually.
- The AI assistant panel is one per editor tab and works on the active file.
- **Git** (docs/tools/git.md §3a): branch and change letters in the tree, a
  Source Control list in the side column (the stripe's Commit button,
  §18.1), diffs and history in the main area, change markers in the
  gutter.

## 4. Engine (`hs-editor`)

### 4.1 Buffer

- `ropey::Rope` text; `Vec<u64>` line-start cache maintained by rope's own
  line API; 100 MB opens in < 2 s; files over a threshold (default 512 MB) open
  read-only in a streaming "large file" mode shared with the log viewer.
- Encoding sniffing (UTF-8/BOM, UTF-16 LE/BE, Windows-1252 fallback via
  `encoding_rs`), line ending detection and conversion, trailing newline
  policy, tab/space detection.
- Undo tree with grouping by time/edit kind; redo; "undo all since save".
- Change tracking: dirty flag, external modification detection (watcher) with
  reload/keep prompt, lossless save (same encoding/EOL unless changed).

### 4.2 Cursors and selections

- Multiple cursors with independent selections; add cursor (Ctrl+Alt+↑/↓,
  Alt+click), select next occurrence (Ctrl+D), select all occurrences
  (Alt+F3; Ctrl+Shift+L locks the vault), column/box selection
  (Shift+Alt+drag), expand selection to word/line/bracket/indent block.
- Standard navigation: word, line, page, document, matching bracket (Ctrl+Shift+\),
  go to line (Ctrl+G), smart Home.

### 4.3 Editing

Auto-indent (keep indent; language rules for `{`, `:`, `then`), bracket and
quote auto-close with overtype, comment toggle line/block per language, move
line up/down, duplicate line, delete line, join lines, sort lines, trim
trailing whitespace, upper/lower/title case, indent/outdent, transpose, insert
UUID/timestamp (from devtools), snippets with tab stops.

**Snippets** (FEAT-0219).

- *What a body holds:* the language server protocol's grammar: `$1` and
  `${1:text}` (a stop, with what it holds at first), `${1|a,b|}` (the first
  of the choices), `$0` (where the cursor ends; without one, the snippet's
  end), one stop inside another, `\$`, `\}` and `\\` for the characters
  themselves. A variable (`$TM_FILENAME`) leaves its default or nothing, and
  a transform (`${1/a/b/}`) is not carried out. Lines after the first take
  the indentation of the line it is put in, and a tab becomes the file's.
- *Filling it in:* the first stop is selected. **Tab** goes to the next one
  and **Shift+Tab** back. A number used in several places has a cursor in
  each, so it is typed once. It ends at `$0`, with Escape, with an edit
  outside it, and when Tab is pressed with the cursor elsewhere; Tab is then
  Tab again. While the completion list is open, Tab is the list's.
- *Whose:* those of the language server, which came in as plain text
  before, and the user's own in Settings → Editor → Snippets: a language,
  the word typed for it, a description and the body, kept in the settings
  file. They are offered in files of that language, with a server or
  without one, and come first among the entries that fit what is typed
  equally well.

### 4.4 Highlighting

- `syntect` with the default syntax set plus added syntaxes (TOML, HCL,
  Dockerfile, PowerShell, Nginx, logfmt), themes mapped from the app theme
  (`syntax.*` tokens) with a few bundled dark/light syntect themes.
- Incremental: parse state cached per line; an edit re-parses from the edited
  line until the state converges. Only visible lines are laid out.
- **Tree-sitter** (FEAT-0216) highlights Rust, Java, JavaScript, TypeScript
  (`.tsx` by its own grammar), Python, Go, SQL, JSON, YAML, TOML, HTML, CSS
  and Bash; every other language, SCSS and Markdown included, stays with
  `syntect`. The highlighter is a trait, and the language picks which of the
  two a view gets.
  - *Colours:* a capture (`keyword`, `string`, `comment`, …) is looked up as
    a scope in the same bundled theme `syntect` uses, so a language that
    changes highlighter keeps the look, in both themes. There is one table
    from capture to scope for all grammars.
  - *Edits:* the text of the last parse is kept (a rope clone, which shares
    its text) and compared with the new text to tell the tree what changed;
    the parse reuses the rest. Only the lines in sight are asked for colours.
  - *Never a stopped window:* a parse has a few milliseconds of the frame.
    One that needs longer goes on in a thread, and until it ends the view
    draws with the tree it has, moved by the edit, or without colours when
    the file has just been opened.
  - *A language inside another:* `<script>` and `<style>` in HTML are
    coloured as JavaScript and CSS. No other embedding is done.
  - *Limits:* a line over 4,000 characters is drawn without colours, as with
    `syntect`. A file over 16 MB stays with `syntect`: a tree takes many
    times the text's size. Printing, and a code block in the Markdown
    preview, keep `syntect`.

### 4.5 Rendering

Virtualised: only visible lines create galleys; galleys cached until the line
changes or the font/theme changes. Gutter with line numbers, folding
markers, git signs (added/modified/deleted via `tool-git` events), diagnostics
(API test failures, SQL errors, JSON validation). Current line highlight,
rulers, whitespace rendering, word wrap (soft, with indent-aware wrap),
minimap, scrollbar annotations (search matches, diagnostics).

**Folding** (FEAT-0217), in the Editor's files; a query, a request body or a
viewer has none.

- *What folds:* with a grammar, whatever takes more than one line in the
  tree: a function, a block, an object, a tag, a comment, a statement. Of
  several that begin on one line the longest counts, and an `if` or `try`
  ends before its `else` or `catch`, which folds by itself. Without a
  grammar, a line and the deeper indented ones after it. A run of `//`
  lines is not one comment.
- *What is seen:* the first line stays, with a `…` box after its text, and
  so does a last line that only closes (`}`, `</div>`, `done`). Line
  numbers are the file's own, so they jump. Each line that can fold has an
  arrow between its number and the text: down when open, right when folded.
- *Fold and open:* a click on the arrow or the `…`; **Fold** (Ctrl+Shift+[)
  folds the innermost open range around the cursor, again the one around
  that; **Unfold** (Ctrl+Shift+]) opens the one on the cursor's line;
  **Fold All** and **Unfold All** (Ctrl+Alt+[ and Ctrl+Alt+]). A cursor
  inside goes to the end of the first line.
- *What opens one by itself:* a cursor that lands inside, by a search hit,
  a go-to, an undo or the Right key. Up, Down, Page Up, Page Down and a
  cursor added above or below step over it.
- *Edits:* the buffer keeps a fold as positions in the text, moved by every
  edit, undo and redo, so one between two cursors stays where it is. An
  edit that takes away its first line's end, or its last line's, opens it.
  Text selected across a fold includes what is hidden.
- *Kept with the tab:* the folded ranges and the text's length. A file of
  another length when it is opened again comes back with all open, and so
  does one read again from disk.

**Minimap** (FEAT-0218), in the Editor's files: the file in small at the
right edge of the text, 100 points wide, on by default.

- *What is drawn:* a character is a point wide and two high, a row three,
  in the colours of the text; what is past column 100 is left out. Folded
  lines are left out, as in the text.
- *Where it scrolls:* the rows in sight are marked. A file with more rows
  than fit goes along with the text and reaches its end together with it.
  A click brings the row under it to the middle; dragging the mark scrolls.
- *The picture* is of the rows that fit, not of the file, so a long file
  costs what a short one does. It is made again when the text, the folds,
  the colours, the theme or its first row change, and not for a frame. The
  lines' colours have a few milliseconds of a frame; the others come with
  the next ones.
- *Left out* where the editor is narrower than 520 points. It belongs to
  the text, so a maximized tab keeps it. Settings → Editor → Show Minimap,
  or **Show or Hide Minimap** (Alt+Shift+M).

### 4.6 Find and replace

In-file: incremental, regex (`regex` crate), case/whole-word, in-selection,
replace one/all with capture groups, match count and overlay highlights.
In-project (Ctrl+Shift+F): background Job walking the tree with `ignore`
crate (respects `.gitignore`), results grouped by file with context, click to
open at line, replace across files with preview (P1).

### 4.7 Modes

- `Edit` — normal.
- `ReadOnly` — viewers (JSON response, Redis value, log record).
- `Diff` — two buffers, side-by-side or inline, synced scroll, change
  navigation, hunk actions (copy left/right), word-level diff via `similar`.
- `Merge` — three-way with base/ours/theirs and a result pane, below.
- `Single line` — console/palette inputs share the key handling.

**The merge editor** (FEAT-0221, `hs_editor::merge::MergePane`): the one
view for a conflicted file, in the Editor's Source Control and in the Git
activity (each owns the pane; a tool never depends on another).

- *What it merges:* the three versions in Git's index, written as a
  checkout would write them (line endings, filters), not the markers in the
  file, so it needs no `merge.conflictStyle=diff3`. The merge is by lines
  (`hs_git::merge`); a change on one side only is taken, and what both
  changed is a conflict, trimmed of the lines both begin and end with, as
  Git does. The result keeps our side's encoding and line endings.
- *Layout:* above, **Ours | Base | Theirs**, read only, each under its name
  and the label Git gave it; below, the **Result**, which can be edited. The
  divider can be dragged. **Base** is shown from 900 points of width on, and
  its button shows or hides it. Conflicts have a coloured background in all
  four, the current one the strongest; what one side alone changed has a
  grey one above.
- *A conflict* starts with the base's text in the result and is **open**. It
  is resolved by Take Ours, Take Theirs, Take Both (ours, then theirs), Keep
  Base, or by typing in it. All Ours and All Theirs do it for the whole file.
  It is a range of the text that moves with every edit; undo puts the range
  back too, and opens a conflict again when its text is the base's again.
- *Which one:* Previous and Next bring a conflict to the middle of all four
  texts; a click in a conflict, above or below, makes it the current one.
- *Save* (Ctrl+S) writes the file as it stands: an open conflict goes in with
  Git's markers, so nothing takes it for settled. **Save and Mark Resolved**
  writes and stages it, and waits for every conflict to be resolved.
- *The file on disk:* one without markers was settled by hand or saved from
  here, and its text is the result, with nothing left to decide. One that is
  neither that nor as Git left it gets a line above that says a save
  replaces it.
- *Not by lines:* a file one side deleted, or that is no text, offers Keep
  Ours, Keep Theirs or Delete the File (which asks first).
- *Kept:* what was decided stays with the tab, also while another file is
  shown, until the file is resolved, the merge is aborted or the tab is
  closed; the tab wears the unsaved dot. The four texts do not scroll
  together: Previous and Next line them up.
- *Keys*, in the palette and rebindable, while a merge is in front: Next
  Alt+Shift+N, Previous Alt+Shift+P, Ours Alt+Shift+O, Theirs Alt+Shift+T,
  Both Alt+Shift+B, Base Alt+Shift+K, Save and Mark Resolved
  Alt+Shift+Enter.

## 5. Tool (`tool-editor`)

- **Project tree** on `hs-ui::Tree` with one root per project (local, or a
  remote `sftp://` / `s3://` folder); lazy load, `notify` watcher (local only;
  remote refresh on focus; a refresh keeps expanded subfolders open, and the
  expanded set is saved with the tab and carried to new tabs on the same
  root, so only the user collapses a folder), create/rename/delete/move with confirmation, drag
  into terminal/SFTP/S3, context menu "Open in terminal here", "Git: show
  diff", "Copy path / relative path".
- **VFS**: `hs-core::vfs` `read/write/stat/list` by scheme; saves are atomic
  for `file://` (temp + rename), direct `PUT` for `s3://` and
  write-to-temp-then-rename for `sftp://` when the server allows.
- **Quick-open provider**: fuzzy over project files (ignore-aware index built
  in the background, cached).
- **Status bar**: Ln/Col, selection count, indentation, encoding (clickable to
  convert), EOL, language (clickable to override), URI.
- **Minified JSON** (Settings → Editor → Lay Out Minified JSON When
  Opening, on by default): a JSON file that arrives on one line or with a
  line over 400 characters (a source map, a minified payload) is indented
  as it opens, as one undoable edit. `.map` counts as JSON for
  highlighting. The file on disk is untouched until the user saves, and
  the tab shows the unsaved dot to say the buffer differs from it; Ctrl+Z
  restores the original line. A file that is already laid out is left
  exactly as it is.
- **Markdown preview** (Ctrl+Shift+M, because egui turns Ctrl+Shift+V into
  a paste): `pulldown-cmark` rendered to egui with a native Mermaid subset
  (flowchart, sequence), side-by-side with scroll sync (P1).
  *Implemented (`hs-editor::mermaid`):* `flowchart`/`graph` in all four
  directions with rect, round, stadium, diamond, circle, cylinder and
  hexagon nodes, `-->`, `---`, `-.->`, `==>`, `--x`/`--o`, labels as
  `-->|text|` or `-- text -->`, chains, `&`, `;`, quoted labels, `<br/>`,
  nested `subgraph … end` drawn as frames and edges to a subgraph; ranks by
  longest path, order by neighbour barycentre, top-down ranks wider than
  760 px wrap onto another row. `sequenceDiagram` with `participant`/`actor
  … as …`, the eight arrow kinds, self messages, `Note left of/right of/
  over A[,B]`, `loop`/`alt`/`opt`/`par`/`critical`/`break` with
  `else`/`and`; long labels wrap. A diagram wider than the preview shrinks
  (down to ~55 %) and then scrolls sideways. `classDef`/`style`/`click`,
  `activate` and `autonumber` are accepted and ignored; other diagram kinds
  (gantt, class, state, …) show their source under a "not supported" note.
  Edges are straight lines, so a long edge can cross a node.
- **Formatting** (FEAT-0220). **Format Document** (Shift+Alt+F) asks the
  first of these that can: the language's formatter command, if it is
  switched on; the language server; for JSON, the built-in layout, which
  changes white space only.
  - *A command* is a row in Settings → Editor → Formatters: a language, a
    command, its arguments and On, which is **off** until the user switches
    it on (a bare command need not know the project: `rustfmt` alone takes
    the 2015 edition, which is why its row says 2024). Empty fields keep
    the command and arguments shown (`rustfmt`, `prettier`, `black`,
    `gofmt`, `sqlfluff`, …); arguments are split at white space, and
    `{file}` is the file's path. Kept in `settings.toml` as `formatters`,
    in the shape of `language_servers`.
  - *Running it:* the command is looked up on `PATH`, never in the project
    or through a shell, and started in the file's folder, so it finds its
    own configuration. The text goes in on standard input and comes back on
    standard output. It is a Job, which can be cancelled; after 10 seconds
    it is stopped, with everything it started.
  - *The answer:* only the lines that differ are changed, as one undo step.
    If the text changed meanwhile, the answer is dropped and a toast says
    so. An error, a missing command, one that is too slow and one that
    gives back nothing leave the text alone: a toast says why, and Problems
    has the whole message at the line it names, until the file is formatted
    or closed.
  - *Format on Save*, off by default, formats and then writes a save asked
    for by hand (Ctrl+S, the toolbar, the palette). If formatting fails the
    file is saved as it is. A save before Run or Debug, on closing or by
    Save As writes what is there.

## 6. Languages (v1 highlighting + comment/indent rules)

Rust, TypeScript/JavaScript (+JSX/TSX), JSON/JSONC, YAML, TOML, INI/.env,
Markdown, HTML, CSS/SCSS, SQL (generic, PostgreSQL, MySQL, T-SQL), Shell
(bash/zsh), PowerShell, Batch, Python, Go, Java, Kotlin, C#, C/C++, PHP, Ruby,
Dockerfile, Compose, HCL/Terraform, Nginx, Apache, XML, GraphQL, Protobuf,
Makefile, Diff, Log/logfmt, CSV (coloured columns).

## 7. Keyboard (editor scope)

| Shortcut | Action |
|---|---|
| Ctrl+S / Ctrl+Shift+S | save / save as (local or remote) |
| Ctrl+F / Ctrl+H / Ctrl+Shift+F | find / replace / find in project |
| Ctrl+D / Alt+F3 | select next occurrence / all occurrences |
| Ctrl+Alt+↑/↓ | add cursor above/below |
| Alt+↑/↓ · Shift+Alt+↓ | move line · duplicate line |
| Ctrl+/ · Ctrl+Shift+/ | toggle line / block comment |
| Ctrl+G | go to line |
| Ctrl+Shift+\ | jump to matching bracket |
| Ctrl+Shift+M | Markdown preview (Ctrl+Shift+V is paste on Windows) |
| Ctrl+F4 | close the active file (Ctrl+W closes the whole editor tab) |
| Ctrl+Alt+PgDn / Ctrl+Alt+PgUp | next / previous file tab |
| Ctrl+Shift+G / Ctrl+Shift+H | Source Control in the sidebar / repository history (docs/tools/git.md §3a) |
| Ctrl+Space · Ctrl+Shift+Space | completions · hover for the symbol at the cursor (§11) |
| F12 · Shift+F12 · Ctrl+click | go to definition · references · go to definition, or on the definition itself its references (§18.4) |
| Ctrl+Alt+click | go to implementation (§18.4) |
| F2 · Shift+Alt+F · Ctrl+Shift+J | rename symbol · format document · Problems panel |
| Ctrl+F5 · F9 · Ctrl+Shift+D | start or continue debugging · toggle breakpoint · debug panel (§12) |
| F5 (paused) · F10 · F11 · Shift+F11 · Shift+F5 | continue · step over · step into · step out · stop |
| Alt+Shift+M | show or hide the minimap (§4.5) |
| Ctrl+Shift+[ · Ctrl+Shift+] | fold · unfold (§4.5) |
| Ctrl+Alt+[ · Ctrl+Alt+] | fold all · unfold all |
| Alt+Z | toggle word wrap |
| Ctrl+` | the editor's terminal (§13) |
| Ctrl+Shift+B | build the project (§14) |
| Shift, Shift · Ctrl+Alt+A | Search Everywhere (§18.3) |
| Ctrl+Alt+F12 · Ctrl+Shift+F12 | go to implementation · go to type declaration (§18.4) |

An Editor tab has IntelliJ's keys on top of these (§18.2).

## 8. Settings

Font and size (separate from UI), tab size and insert-spaces per language,
auto-save (off / after delay / on focus loss), trim whitespace on save, final
newline, word wrap default, rulers, minimap, bracket colouring, auto-close,
format on save, file exclusions for search, large-file threshold.

## 9. Implementation notes and tests

- Property tests on the buffer (random edits vs. a `String` oracle), undo/redo
  round-trips, encoding round-trips, line-ending conversion.
- Snapshot tests of rendering for highlighting and selection with
  `egui_kittest`.
- Benchmarks: open 100 MB, type at end of 100 MB, find across 100 MB.
- Reference points when designing: Lapce (`floem` editor core), Zed, Helix
  (selection model), CodeMirror 6 (view virtualisation).

## 10. AI assistant (ADR-019)

- **Panel**: toolbar **AI Assistant** or Ctrl+Shift+I opens a resizable
  panel on the right. A chat picks a provider and, from a **dropdown**, a
  model: the list the provider offers (`GET {base}/models` for
  OpenAI-compatible servers, asked when the provider is first picked and
  shared by every editor tab for the session; ⟳ asks again; Anthropic and
  Gemini list theirs through their own endpoints; 1min.AI cannot list its
  chat models, so it offers the 95 ids its chat endpoint accepts,
  `hs_core::ai::ONEMIN_MODEL_GROUPS`, under vendor headings with the
  display name as a tooltip; the separate "1min.AI (OpenAI-Compatible)"
  preset points at its `/openai/v1` adapter, whose `/models` is read
  live), plus an **Other model id** field at the bottom for an id the list
  lacks.
- **Providers** (Settings → AI Assistant, ADR-019 amended 2026-10-16 and
  2026-10-22): the page is arranged by **capability** - Chat Providers
  and Image Providers (`hs_core::ai::Capability`) - in the gallery, the
  provider list and the kind picker, so a chat service and an image
  server never read as interchangeable. **Add Provider** opens the
  gallery: under Chat, Hosted Services (OpenAI, Anthropic, Google Gemini,
  Azure OpenAI, AWS Bedrock, Mistral, DeepSeek in both API shapes,
  Moonshot/Kimi, Tencent Hunyuan, 1min.AI), Gateways (OpenRouter,
  1min.AI's OpenAI-compatible adapter) and On This Machine (LM Studio,
  Ollama, vLLM, any other OpenAI-compatible server); under Image, Hosted
  (1min.AI) and Self-Hosted Servers (AUTOMATIC1111, SD.Next, Forge,
  ComfyUI, SwarmUI and its ComfyUI backend, InvokeAI, Fooocus-API, the
  Stability Matrix packages, any other WebUI API), with **fal.ai** beside
  1min.AI under Hosted since 2026-11-05 (`docs/tools/graphics.md`,
  FEAT-0099). Picking a card fills
  the kind, base URL and default model, and the form shows only the fields
  that kind needs: a Resource URL, API Version and Deployment for Azure; a
  Region, Access Key ID and Secret Access Key for Bedrock; an API Key for
  the other chat kinds; a Server URL and an optional Credential
  (`user:password` for a WebUI's `--api-auth`, SwarmUI's account token, a
  proxy's bearer token) for an image server, followed by its **Image
  Workflow** section (checkpoint with Fetch Checkpoints, negative prompt,
  steps, CFG, sampler, scheduler, seed, upscaler and factor, the three
  ComfyUI workflows with Customise / Reset to Built-in, and an extra JSON
  object merged into every request); an API Key for fal.ai, followed by
  its **Models by Purpose** section (one endpoint id each for generate,
  edit, enhance, upscale and describe, with a picker filled by Fetch
  Models once Test Connection has passed). **Fetch Models** asks the service
  for its list (Bedrock cannot, so it offers **Known Models** instead) and
  **Test Connection** sends a one-line question to a chat provider or
  pings an image server for its version. Bedrock answers in one piece
  rather than word by word, which the page says. Make Default applies to
  chat providers; `Ai::chosen()` and `chat_providers()` skip image kinds,
  which only the Graphics activity lists (`image_providers()`).
- **Answers are rendered, not shown raw** (owner's request, 2026-10-22):
  `hs_ui::ai_assistant::markdown_text` reads the prose into blocks -
  headings, paragraphs with their lines joined, nested bullet and numbered
  lists, task items, block quotes, rules and **pipe tables drawn as a
  striped grid** (header row bold, horizontal scroll when wide) - with
  bold, italic, code, strikethrough and links inline. Every assistant
  (shared panel, editor panel, user turns) goes through it; fenced code
  stays a code block with its own actions.
- **Context**: Auto (the selection when there is one, else the whole file),
  Whole File, Selection Only or No Code. Only the newest request carries the
  code; earlier ones are reduced to their text. Files over 120 000
  characters are cut with a note.
- **Quick actions**: Explain, Review, Improve, Add Comments (also palette
  commands `AI: Explain/Review/Improve Selection or File`). They are the
  Editor's prompt buttons in Settings → AI Assistant → Prompt Buttons
  (BUG-0143): renamed, rewritten, hidden, reordered or added to there,
  read again when the panel opens, and drawn in the shared two-column
  grid of cards (`ai_assistant::quick_grid`, CR-0113). A palette command
  sends its button's prompt as Settings has it.
- **Edits**: the system prompt asks for SEARCH/REPLACE blocks. Each block
  is drawn as a diff (red removed, green added) with Apply / Reject and
  Apply All. The block is located exactly (once) or line by line ignoring
  indentation and trailing spaces; a block that matches nowhere or twice is
  marked Not Applied. An applied block is one undo step. Code fences in
  answers get Copy and Insert at Cursor.
- **Cascade** (toggle): blocks are applied automatically and the updated
  file is sent back ("continue or answer DONE") until DONE, no block
  applies, or Settings → AI Assistant → Maximum Rounds (default 4).
- The request streams on the runtime; Stop aborts it. Read-only buffers
  refuse edits. Keys come from the vault (unlock first).

## 11. Language servers (LSP, 2026-10-15)

Zed-inspired language features without a bundled toolchain: the editor is
an LSP client (`hs-lsp`, ADR-023) and the user installs the servers.

- **Which server**: `hs_lsp::registry::DEFAULTS` maps an editor language
  to the usual server command (`rust-analyzer`, `typescript-language-server
  --stdio`, `pyright-langserver --stdio`, `gopls`, `clangd`, `jdtls`,
  `vscode-json-language-server --stdio`, `yaml-language-server --stdio`,
  `taplo lsp stdio`, `bash-language-server start`, `intelephense`,
  `solargraph stdio`, `lua-language-server`, `marksman server`, …) and
  how to install it. Settings → Editor → Language Servers lists every
  language with its command, arguments, an on/off switch and whether the
  command is on `PATH`; an empty command keeps the built-in one, and any
  server speaking LSP over stdio can be entered, which is how a language
  "extension" is added. Nothing is downloaded.
- **Finding the command on `PATH`** (`hs_lsp::registry::on_path`, and the
  same rule for adapters in `hs_dap::adapters`): a name with no directory
  in it is looked up in each `PATH` entry. On Windows it is looked up
  **through `PATHEXT` only** - `jdtls.bat`, `jdtls.cmd`, `jdtls.exe` -
  never as a bare file, because a file with no extension cannot be
  started there: the Eclipse JDT LS tarball unpacks `bin/jdtls` (a Python
  script) next to `bin/jdtls.bat`, and resolving to the former gets
  "%1 is not a valid Win32 application" from `CreateProcess`. Elsewhere
  the bare name is the program. A command the user types with a path or
  an extension is taken as it is.
  Of `PATHEXT`, only `.exe`, `.com`, `.cmd` and `.bat` are tried, and
  then `.py`: Python's installer adds `.PY` to `PATHEXT`, and the list
  also names what Windows opens rather than runs (`.js`, `.vbs`,
  `.msc`). A `.py` launcher is started as `python <launcher>` - `python`
  from `PATH`, else `py` (`registry::launch`, BUG-0175).
  `PATH` itself is whatever the process inherited at start, but it can be
  read again: **Refresh Status** in both settings tables calls
  `hs_core::env_path::refresh`, which on Windows re-reads the machine and
  user `Path` values from the registry (expanding a `REG_EXPAND_SZ`),
  appends anything the process was given that the registry does not know
  about, and forgets what the table had decided about each command. So a
  server installed from a terminal is found without a restart, and the
  button says whether `PATH` had actually moved. Elsewhere there is no
  such store and the inherited value stands.
- **jdtls on Windows** needs more than its own folder on `PATH`:
  `bin/jdtls.bat` runs `python bin/jdtls`, so Python has to be on `PATH`
  too, and the server itself needs Java 21 or newer. Started that way it
  keeps its workspace under the system temp folder, keyed on the project
  folder's name - that is the server's own choice, not something
  HyperStack configures.
  An install with **no `.bat`** (the 1.9 tarball: `bin/jdtls` and
  `bin/jdtls.py`) is not started through its launcher, which wraps its
  paths in single quotes that `cmd` hands to Java as they are ("Unable
  to access jarfile") and still exits 0; an install **with** one
  (`bin/jdtls.bat`, newer releases) is not either, because that
  launcher starts on `JAVA_HOME`'s Java whatever the server needs
  (BUG-0179). When `plugins/
  org.eclipse.equinox.launcher_*.jar` and `config_win` sit beside the
  launcher's folder, HyperStack starts Java on that jar with the
  launcher's own options (BUG-0176): Java is `JAVA_HOME`'s, else the one
  on `PATH` - unless the server needs a newer Java than that to start
  (JDT LS 1.64 needs Java 25; what it needs is read from the manifests of
  its `org.eclipse.jdt.core`, `org.eclipse.core.resources` and
  `org.eclipse.jdt.ls.core` bundles). Then it is the first JDK that is
  new enough among `JAVA_HOME`, the JDK of PATH's `java` and the JDKs in
  the folders those two are in, oldest first, by each one's `release`
  file (BUG-0179). Only the server runs on it: the project is still
  read and built with `JAVA_HOME`'s JDK. The install is read only (`osgi.sharedConfiguration.area`);
  the server's configuration is `cache/lsp/jdtls/config-<launcher
  version>` (a folder a version of the server, BUG-0179) in the data
  folder and its workspace `cache/lsp/jdtls/<folder name>-<hash of the
  project's path>`. Python is not needed for it.
- **Lifecycle**: one server process per server id and project root,
  started when the first file of that language opens in the tab, stopped
  with `shutdown`/`exit` when the tab closes or the settings table changes
  (then every open file is re-registered). `initialize` advertises UTF-8
  and UTF-16 position encodings and the server's answer decides how
  columns are converted (`hs_lsp::text`). Documents are synced as full
  text 150 ms after the last keystroke, and always right before a request
  that depends on the text.
- **Completion**: as you type an identifier or a server trigger character
  (`.`, `::`), or on Ctrl+Space. When the server answers a typed word
  with nothing, or fails, and in a file whose language has no server,
  the list holds **the file's own words** (FEAT-0195): every name of
  three characters or more, once, the nearest the cursor first, at most
  400, read within 200,000 characters each way. Not after a trigger
  character - a word of the file is not a member. A Java server that is
  older than the JDK it runs on knows none of the JDK's classes and
  answers a dot with nothing; the first time it reports that ("The type
  java.lang.Object cannot be resolved", "Unbound classpath container:
  'JRE System Library'") the editor says so in a warning, once per
  server (BUG-0178). The list opens at the caret: kind icon,
  label, detail; the selected item's documentation beside it. Up/Down,
  Page Up/Down move, Enter or Tab accept, Escape closes, typing filters
  (prefix, then substring, then subsequence; `sortText` orders). Accepting
  applies the item's `textEdit` or inserts its text, plus
  `additionalTextEdits` (auto-imports), as one undo step; a snippet
  goes in with its tab stops (§4.3). While the list is open the
  view hands those keys to it (`EditorView::popup_open`).
- **Hover**: rest the mouse on a symbol for 550 ms, or Ctrl+Shift+Space
  at the cursor (stays until Escape, a key or a click). Markdown is
  rendered with the Markdown preview's renderer, fenced code highlighted.
- **Diagnostics**: `publishDiagnostics` draws wavy underlines by severity
  (error, warning, info, hint); the message shows as a tooltip under the
  mouse. The status bar counts errors and warnings and opens the
  **Problems** panel (Ctrl+Shift+J), a bottom panel listing every
  diagnostic of the tab's open files with file, line and column; a click
  jumps there. The same panel shows **References** (Shift+F12).
- **Navigation**: F12 or Ctrl+click goes to the definition (the first
  location; another file opens through the shell's routing, so a file of
  another project goes to that project's tab). F2 renames the symbol
  across the project: open files are edited in place, other files are
  rewritten on disk. Shift+Alt+F formats the document through the server when no
  formatter command is on (§5).
  **While the server is still starting** (BUG-0182) a go-to - F12,
  Ctrl+click, Ctrl+Alt+click, References, Show Usages, Go to
  Implementation, Go to Type Declaration - shows the toast "<server> is
  still starting. Try again when the status bar shows it is ready." and
  nothing else; a server that failed has its own message in the status
  bar, and no toast.
- **Installing a server**: when the language has a known server that is
  not on `PATH`, the status bar and Settings → Editor → Language Servers
  show an **Install** button. It opens a terminal tab and runs the
  server's install command (`rustup component add rust-analyzer`, `npm
  install -g …`, `pip install pyright`, …), or opens the download page
  when installation is platform-specific (clangd, jdtls, lua-language-
  server, …). The same button sits beside a missing debug adapter.
- **Status bar**: the server for the active file with its state
  (starting, a `$/progress` message such as rust-analyzer's "Indexing
  37%", ready, or stopped with the last stderr line), or, when the
  language has a known server that is not installed, a warning whose
  tooltip carries the install command.
- **Out of scope for now**: incremental sync, signature help, code
  actions, semantic tokens, inlay hints, workspace symbols, and servers
  over TCP. Files over the read-only threshold are never sent to a server.

## 12. Debugger (DAP, 2026-10-16)

The second half of the Zed-inspired request: a Debug Adapter Protocol
client (`hs-dap`, ADR-024). Adapters are installed by the user, like
language servers.

- **Adapters** (`hs_dap::adapters::ADAPTERS`): CodeLLDB (`codelldb
  --port {port}`, TCP) and lldb-dap or GDB 14 (`gdb -i dap`) for Rust, C
  and C++; debugpy (`python -m debugpy.adapter`) for Python; delve (`dlv
  dap --listen 127.0.0.1:{port}`) for Go; netcoredbg for C#; **js-debug**
  (VS Code's own JavaScript debugger, `node dapDebugServer.js {port}` over
  TCP) for JavaScript and TypeScript, which is also what a `launch.json`
  `"type": "node"` or `"pwa-node"` maps to. **Java** (`java-debug`,
  FEAT-0193) is not a program of its own: Microsoft's debugger is a
  plugin the Java language server loads, so the LSP and DAP clients work
  together. The newest `com.microsoft.java.debug.plugin-*.jar` in a
  folder named `bundles` beside the server's `bin` is handed to jdtls as
  a bundle when it starts (`initializationOptions.bundles`); a Java
  session then asks the running server, through `workspace/executeCommand`,
  for the main class (`vscode.java.resolveMainClass`: the one the
  configuration names, else the first under the module's folder), its
  class path (`vscode.java.resolveClasspath`) and a debug session
  (`vscode.java.startDebugSession`, which answers with a port), and the
  DAP client connects to `127.0.0.1` on that port and launches with
  `mainClass`, `projectName`, `classPaths`, `modulePaths` and the
  module's folder. Without a running Java server (no Java file of the
  project was opened yet), without the plugin, or with no main class,
  the session ends with a sentence that says which. HyperStack does not
  download the plugin.
  Settings →
  Editor → Debug Adapters shows each adapter's command, arguments and
  whether it is on `PATH` (for Java: whether the plugin is found beside
  the server), with the install line when it is not; the
  command can be replaced (a virtual environment's `python`, a CodeLLDB
  unpacked from the VS Code extension).
- **Configurations** (the toolbar's **Debug** button, Ctrl+F5): the
  picker lists `.hyperstack/debug.json` (Zed's shape: `label`, `adapter`,
  `request`, `program`, `cwd`, `args`, `env`, a `build` step with
  `command`/`args`; `${workspaceFolder}`, `${file}` and `$ZED_WORKTREE_ROOT`
  are substituted), `.vscode/launch.json` (`name`, `type` mapped to an
  adapter: `lldb`, `python`, `go`, `coreclr`, …; comments and trailing
  commas allowed) and generated ones: a Cargo package (`cargo build`,
  then the binary under `target/debug` with the first installed adapter),
  the open Python file, a Go module. **Edit debug.json…** creates the file
  from the generated entries and opens it.
  The list has the user's own first (`debug.json`, then `launch.json`),
  a rule, then the ones made from the build files - a Maven or Gradle
  module's, a Cargo package's, a Go module's, the Python file's (§18.7) -
  in the order the user dragged them into; rows are `form::MENU_ROW_GAP`
  apart, each with the bug mark (FEAT-0197).
- **Edit Configurations…** (FEAT-0197; the last rows of the button's
  list, `editor.debug_configs`, Alt+Shift+F9 in Editor tabs) is the
  Debug button's own dialog, shaped like the run configurations' (§18.8):
  a list beside the form of the row in front, 960 px wide.
  - **Your own** are the entries of the project's `debug.json`. **Add**
    makes one; its form has Name, Adapter (a dropdown of
    `ADAPTERS`, each with the languages it serves), Request (Launch or
    Attach), Program - **Main Class** for `java-debug` - Arguments
    (separated by spaces) and Folder. Delete asks first. They are
    dragged by a grip into any order, which is the file's order and the
    button's. Every one needs a name and an adapter before Save.
  - **From the Build Files** lists the generated ones under them: read,
    not edited (name, adapter, request, program, folder), dragged into
    order among themselves, and **Copy to Edit** makes one of your own
    from it. Their order is kept as their names in the project's
    `debug_order` when the folder is a saved project; one the order does
    not name follows.
  - **Save** writes `debug.json` (`hs_dap::adapters::write_own`): the
    form's fields, and everything else an entry had - a build step,
    `env`, an adapter's own settings - as it was. Comments in the file
    are not kept. With no configuration of one's own and no file,
    nothing is written. **Edit debug.json…** is in the dialog too, for
    what the form does not show. `launch.json` is read, never written.
- **Session**: a build step runs first, its output in the console; the
  adapter is started on a thread (stdio, or a TCP port polled until it
  listens), `initialize` → `launch`/`attach` → on `initialized` every
  breakpoint, the adapter's default exception filters and
  `configurationDone`. `runInTerminal` is refused: generated
  configurations keep the program's console inside the editor
  (`console: internalConsole`, CodeLLDB `terminal: console`).
- **Breakpoints**: click left of a line number or press F9 (the cursor's
  line); red dots, hollow until the adapter verifies them. They are sent
  to a running session at once and saved with the tab's layout.
- **Stepping**: Continue (F5 while paused, or Ctrl+F5), Pause, Step Over
  (F10), Step Into (F11), Step Out (Shift+F11), Restart, Stop (Shift+F5)
  in the toolbar while a session runs. A stop highlights the frame's line
  with an arrow in the gutter and opens its file.
- **Panel** (Ctrl+Shift+D, a bottom panel): **Console** (program output,
  adapter messages, and an expression line evaluated in the selected
  frame), **Variables** (scopes with their variables; values with
  children expand on click and are fetched then), **Call Stack** (frames;
  clicking one selects it and jumps to its line), **Breakpoints** (every
  breakpoint with a remove button).
- **A frame without a file** (BUG-0180): a frame whose source is not a
  file path - the Java debugger names a JDK class by a `jdt://` address -
  is listed in Call Stack and its variables are read, but nothing is
  opened and the editor stays where it was. Its row shows the class and
  line (`java.lang.Thread:1510`), the whole address as its tooltip
  (CR-0123).
- **The traffic log** (CR-0124): with Settings → General → Behaviour →
  Log Level at Debug, `hs-dap` writes one line for every message it
  sends (`->`) and reads (`<-`): the kind, the command or event, its
  sequence number, and of its contents only the thread, the frame, the
  variables reference, the reason, the exit code, whether all threads
  stopped or continued, and an output's category and size - `-> request
  next seq=12 threadId=1`, `<- event stopped seq=40 reason=step
  threadId=1`. So a stop nobody asked for can be told from a step that
  was sent. A message's other contents - a launch's arguments and
  environment, an expression, a value, the program's output - are never
  written, and nothing is written at the default Info level.
- **Out of scope for now**: conditional and logpoint breakpoints,
  attach pickers, hover evaluation, watch expressions, several sessions
  at once, and adapters that need a terminal.

## 13. Terminal (2026-10-17)

A shell inside the editor, so building and running a project does not mean
leaving it. Owner's requirement, 2026-10-17.

- **Where.** A resizable panel at the foot of the editor pane, above the
  status row, opened from the **Terminal** button in the editor toolbar,
  the palette (*Editor: Toggle Terminal*) or **Ctrl+`** - the shortcut
  the bottom dock's terminal had until that was removed on 2026-10-18.
- **Where it starts.** In the project's folder - the root of the editor
  tab that opened it - so `cargo build`, `mvn test` or `npm run dev` need
  no `cd`. With no project open it starts in the workspace folder. The
  folder is shown at the right of the panel's strip.
- **Which shell.** PowerShell 7 where it is installed, otherwise the
  Terminal activity's own default, otherwise the first shell detected.
  Settings → Editor → Terminal picks another; a terminal that is already
  running keeps the shell it started with.
- **What PowerShell is given.** Run, Build and the goals are written the
  way `cmd` and `sh` take them; for PowerShell the line is changed as
  little as it needs (BUG-0195): a wrapper of the folder gets its `.\`, a
  quoted program its `&`, and an argument with a dot or a comma in it
  (`-Dexec.mainClass=x`, `-Pa,b`) its quotes. What is quoted already, or
  written in PowerShell's own syntax, is left as it is.
- **Several.** The strip lists the panel's terminals; **+** adds one in
  the same folder, the bin closes the active one, and ✕ hides the panel
  without killing anything. A shell that exits says so and offers a
  restart.
- **Links.** Ctrl+click opens a `path:line` in this editor tab and a URL
  in the system browser (Shift for HyperStack's own), the same rule the
  dock terminal follows.
- It is the terminal tool's engine (`hs-term`: session, grid, keys,
  scrollback search, links) in a panel, not a second implementation, so
  the terminal settings - scrollback, copy on select, right-click
  copy/paste, link detection - apply here too. The font size is the
  editor's.

## 14. Projects: build and run (2026-10-17)

What the project **is** decides what Run and Build do, so that a Java
project is not "a folder with .java files in it".

| Found at the root | Project | Run | Build |
|---|---|---|---|
| `pom.xml` | Maven | `mvn -q compile exec:java` | `mvn package -DskipTests` |
| `pom.xml` naming Spring Boot | Maven + Spring Boot | `mvn spring-boot:run` | as above |
| `build.gradle[.kts]`, `settings.gradle` | Gradle | `gradle run` | `gradle build -x test` |
| the same naming `org.springframework.boot` | Gradle + Spring Boot | `gradle bootRun` | as above |
| `Cargo.toml` | Cargo | `cargo run` | `cargo build` |
| `package.json` | npm | `npm run dev` for a dev server, else `npm start` | `npm run build` |
| `go.mod` | Go | `go run .` | `go build ./...` |
| a `.csproj` | .NET | `dotnet run` | `dotnet build` |
| `pyproject.toml`, `requirements.txt` | Python | `python -m main` | `python -m compileall .` |
| `CMakeLists.txt` / `Makefile` | CMake / Make | `cmake --build build --target run` / `make run` | `cmake --build build` / `make` |

- **Where it runs.** Both go to the editor's own terminal (§13), in the
  project's folder — not to a tab of the Terminal activity, which is what
  they did until the owner asked for this on 2026-10-18.
- **Maven and Gradle.** A project that ships `mvnw`/`gradlew` is run
  through it, because the wrapper pins the version the project expects.
  Settings → Editor → Build Tools sets the command for each (a full path
  works, and one with spaces is quoted) and can turn the wrapper
  preference off.
- **Spring Boot** is recognised from the `pom.xml` or the Gradle build
  file, which is what picks `spring-boot:run` / `bootRun` over
  `exec:java` / `run`, and makes the project a web application.
- **A web application opens in the Browser.** The address is not guessed:
  the terminal's output is read until the program says where it listens -
  a dev server's `Local:  http://localhost:5173/` or Spring Boot's
  "Tomcat started on port(s): 8080" - and that address opens as a page in
  the Browser activity, once per run.
- **Run still runs a single file** when the open file is not the
  project's own: a Python helper inside a Maven project runs as a script.
  The project's build file (pom.xml, build.gradle, package.json, …)
  counts as the project, so Run is offered while it is open.

## 14a. Markdown preview links (2026-10-29)

`hs_editor::markdown::render` returns a `MarkdownResponse` whose
`link_clicked` names a link the reader clicked, bracketed or a bare
`http(s)://` address; the Scratchpad opens it in the Browser activity.
The editor's own Markdown preview ignores the value for now.

## 15. The project list (2026-10-26, language picker 2026-10-27)

The activity is a list of **projects**, not of folders that happen to be
open: the sidebar shows every saved project, the work pane gives each one
a single tab, and the list itself is owned by `hs_core::projects`
(`HyperStackData/projects.toml`, one `ProjectEntry` per row: id, name,
root, language, order and the repository identity).

- **One tab per project.** Clicking a project that is already open
  focuses its tab rather than opening a second one. The activity also
  keeps a permanent workspace tab and a dashboard.
- **The sidebar** lists the projects in their saved order, draggable by
  the grip (never by the row — `hs_ui::reorder`, and see the Gotcha about
  `dnd_drag_source` swallowing clicks). `+` opens the add-project form in
  Settings with the folder chooser; Home → Get Started → Open Folder As
  Project goes to the same place.
- **Right-click** a row for *Edit This Project Settings*, which jumps
  into Settings → Editor the way a connection's menu does, and *Remove
  From List*, which closes every tab under that root and **never touches
  the folder on disk**. The confirmation says so in those words, because
  "Remove" beside a path reads as something much worse than it is.
- **Settings → Editor → Project List** is the same list as a
  master/detail card, Connections-shaped: Add Project Folder leads the
  card and opens an empty form in the detail column, and Save returns to
  the list.
- **Per-project settings** are Name, Project Folder, Language, and six
  repository-local Git keys (name, email, signing key, a three-state Sign
  Commits, default branch and remote URL) written to the repository's own
  `.git/config`. An empty field *unsets* the key rather than writing a
  blank one, so the global identity is inherited again — **except the
  remote URL**, which has no global value to fall back on. Unsetting
  `remote.origin.url` alone leaves the rest of the `[remote "origin"]`
  section behind and `git fetch` can no longer resolve the remote, so an
  empty URL field leaves the remote as it is. A remote is removed in the
  Git activity's Remotes tree, which drops the whole section.
- **Close** leaves the form without saving and returns to the list, the
  same place Save returns to.
- **Language.** `projects::detect_language` reads the folder's manifest
  (`Cargo.toml` → Rust, `go.mod` → Go, a `package.json` beside a
  `tsconfig.json` → TypeScript, …), which is right for most folders and
  wrong for one that carries none or carries two. An Apache Hop project
  is found first, by the `metadataBaseFolder` key of its
  `project-config.json`, and wears the Hop logo ("Apache Hop"); it is
  detected only, never offered in the list (FEAT-0176). The Language field
  lists the 26 ids `hs_ui::icons::language_icon` draws, pre-selected from
  detection and overridable; **Detect from the folder** is the empty
  value and puts it back. Whatever it says reaches the tab icon, the
  sidebar row and the header band's `Version : Rust 1.89.0` fact
  (`tool-editor::langver`, which asks the toolchain once per session on
  the blocking pool).
- **Run settings** (2026-10-29): a project's **Run** card in Settings
  carries Spring profiles (`SPRING_PROFILES_ACTIVE`), Maven/Gradle `-P`
  profiles, a goal or task that replaces `spring-boot:run` / `exec:java`
  / `bootRun` / `run`, extra arguments, JVM arguments (`JAVA_TOOL_OPTIONS`)
  and `KEY=VALUE` environment lines. The flags go on the command line
  (`project::run_command_with`); the environment is set on the shell
  Run starts, so it reaches the application whatever the shell is. Run
  is offered for a project folder whether or not a runnable file is in
  front.
- **The dashboard** is laid out as the Scratchpad's is (2026-10-27): a
  band with the activity's mark, name and subtitle; the **Projects** and
  **Open Tabs** figures in equal rounded boxes; **Start Here** with Add
  Project Folder and Manage Projects; **Saved Projects**, every project
  a cell in a grid carrying its language icon and name over the folder's
  path; and the shared **Open Here** grid - each section ruled apart.
  It is the home tab and it stays one: it reports no uri, no
  `uri_affinity` and no project roots, and draws no toolbar, so a file
  opened from anywhere gets a tab beside it rather than replacing the
  dashboard. Reporting a uri was what made the Editor look as though it
  had no dashboard at all - one file in, and it was gone for the life of
  the workspace (owner's report, 2026-10-27; the same trap the Devtools
  home tab fell into, recorded in CLAUDE.md).

## 16. The folder column and the toolbar (CR-0035, 2026-11-04)

- The folder column's header holds **New Folder**, **New File**,
  **Expand All**, **Collapse All** and **Refresh**, in that order. The
  first two act inside the selected folder, beside the selected file, or
  at the project's root. Closing a project and opening a
  folder as another project left the header: the project list and the
  palette (`file.open_folder`) do those.
- **Expand All** (`editor.tree.expand_all`, Ctrl+Alt+=) opens the whole
  hierarchy; **Collapse All** (`editor.tree.collapse_all`, Ctrl+Alt+-)
  closes everything under the project's root (FEAT-0190). Expand All
  reads the folders on the blocking pool, a parent before its children,
  and the tree opens when the read is back. It leaves closed what a
  build or a package manager writes - `node_modules`, `target`, `build`,
  `dist`, `out`, `.gradle`, `.venv`, `venv`, `__pycache__` - which can
  still be opened by hand, and it stops at 2000 folders with a toast
  that says so.
- The header is **responsive**: the buttons carry their labels while the
  column has room for them and a few characters of the title, and become
  icon buttons with tooltips when it does not; the title truncates rather
  than running under them.
- The toolbar no longer has **Open Folder** and **Open File**; both stay
  palette commands with their shortcuts (`file.open_folder`, `file.open`).
- A file's tab wears the **same icon as the file list**: its Material
  picture when Material icons are on, the generic file glyph when not.

## 17. List rows and project cards (CR-0067, CR-0068, 2026-11-06)

Project cards on the dashboard have a right-click **Remove From List**, as the sidebar row does. Project and branch rows wear their Material pictures when Material icons are on.

## 18. The IntelliJ-style workbench (FEAT-0180 to FEAT-0188, 2026-12-24)

Owner's request, 2026-12-24: the Editor should look and work like IntelliJ
IDEA and OpenIDEA (<https://github.com/l0ng-ai/openidea>) - a stripe of
tool windows beside the file list, Search Everywhere on Shift, Shift, Go to
Implementation, and a project that knows its Maven modules. OpenIDEA
(Apache-2.0) was read for its behaviour only: **no code, icon or other
file of it or of the IntelliJ Platform is in HyperStack**, so it adds no
licence text or notice here. The icons are the Phosphor glyphs and
Material pictures the app already ships.

### 18.1 The tool-window stripe (FEAT-0180)

```
┌──┬ Project ────────────┬ main ───────────────────────────┐
│▣ │ ▾ shop-parent  ⬚    │ App.java × │ pom.xml ×          │
│⎇ │   ▾ api  ⬚ shop-api │                                  │
│☷ │     ▾ src/main/java │                                  │
│⬚ │   ▸ web  ⬚          │                                  │
│  │                     │                                  │
│──│                     │                                  │
│▭ │                     │                                  │
│⚠ │                     │                                  │
│🐞│                     │                                  │
└──┴─────────────────────┴──────────────────────────────────┘
 stripe   side column          editor
```

- A stripe 40 px wide (`hs_ui::stripe`) sits left of the side column. Its
  upper group picks the column's view: **Project** (the file tree),
  **Commit** (Source Control, with the number of waiting changes in its
  tooltip), **Structure** (§18.4) and, for a Maven or Gradle build,
  **Maven** / **Gradle** (§18.5). Its lower group, under a rule, shows or
  hides the bottom panels: **Terminal**, **Problems**, **Debug**.
- Each button is an icon with a tooltip that carries the view's name and
  its keys; each wears its own palette colour, or its Material picture
  when Material icons are on (Project, Commit, the build file). The view
  that is showing is filled with the accent.
- **Clicking the button of the view that is showing collapses the
  column; the stripe stays.** Clicking another button shows that view.
  The toolbar's first toggle (Folder) still hides the column **and** the
  stripe together, for an editor at full width. Shift+Escape collapses
  the column from the keyboard.
- The segmented Project / Source Control switch at the top of the column
  is gone: the stripe replaces it. The column is never narrower than
  200 px.
- The view, whether the column is collapsed and whether it is hidden are
  saved with the tab's layout (`side`, `side_closed`, `column_hidden`).

### 18.2 IntelliJ's keys in Editor tabs (FEAT-0181)

The keymap has **scopes**: a binding named `editor/<action>` applies
while an Editor tab is in front, wins there over a global binding with
the same keys, and does not exist anywhere else. Other activities keep
their keys. Every row is rebindable in Settings → Shortcuts like any
other, and a scoped key is taken out of the frame's input, so it never
also reaches the text.

| Keys (Editor tabs) | Action | Elsewhere |
|---|---|---|
| Ctrl+B | go to declaration | F12 (Ctrl+B toggles the sidebar) |
| Ctrl+Alt+I | go to implementation (CR-0116; Ctrl+Alt+click too, §18.4) | Ctrl+Alt+F12 |
| Ctrl+Shift+B | go to type declaration | Ctrl+Shift+F12 |
| Alt+F7 | find usages (references) | Shift+F12 |
| Ctrl+Alt+F7 | show usages in a list beside the cursor (FEAT-0192, §18.4) | Ctrl+Alt+F7 |
| Ctrl+E | recent files | — |
| Ctrl+F12 | file structure | — |
| Ctrl+Alt+Left / Right | navigate back / forward | — |
| Ctrl+Shift+N | go to file (Quick Open) | Ctrl+P |
| Ctrl+Shift+A | find action (the command palette) | Ctrl+Shift+P |
| Ctrl+Alt+L | reformat | Shift+Alt+F |
| Ctrl+Q | quick documentation (hover) | Ctrl+Shift+Space |
| Ctrl+F9 | build the project | Ctrl+Shift+B |
| Ctrl+F2 | stop what Run or Build started (§18.6) | Ctrl+Shift+F2 |
| Alt+Shift+F10 | edit the run configurations (§18.8) | Ctrl+Alt+Shift+F10 |
| Alt+Shift+F9 | edit the debug configurations (§12) | Ctrl+Alt+Shift+F9 |
| Ctrl+Alt+= · Ctrl+Alt+- | expand · collapse the whole project tree (§16) | the same |
| Alt+1 · Alt+0 · Alt+7 · Alt+8 | Project · Commit · Structure · Maven/Gradle | — |
| Ctrl+Shift+F10 · Ctrl+Alt+Shift+T · Ctrl+Shift+F9 | run the test at the cursor · the file's tests · the last tests again (§18.10) | — |
| Alt+4 | Tests (§18.10) | — |
| Alt+5 · Alt+6 · Alt+F12 | Debug · Problems · Terminal | Ctrl+Shift+D · Ctrl+Shift+J · Ctrl+` |
| Shift+Escape | hide the side tool window | — |

The global keys of §7 keep working in an Editor tab wherever a scoped
key does not take them (F12 still goes to the declaration). Left out on
purpose: Ctrl+N (it stays New File), Ctrl+Shift+V (egui's paste) and the
actions the editor does not have yet (hierarchies, intentions).

### 18.3 Search Everywhere (FEAT-0182)

- **Shift, Shift** - Shift pressed twice on its own - opens one list over
  the window from any activity; **Ctrl+Alt+A** (`palette.everywhere`,
  rebindable) and the palette command *Search Everywhere* open it too.
- The double press is down, up, down, up, each step within 300 ms of the
  one before (`hs_core::shortcuts::DoubleTap`). Any other key, a mouse
  button, Ctrl or Alt, or the window losing focus in between cancels it,
  so Shift+A, Shift+click and a held Shift never open the list.
  Settings → General → *Open Search Everywhere With Shift, Shift* turns
  the gesture off; the key and the command stay.
- Four tabs above the field - **All**, **Files**, **Saved**, **Actions** -
  turned with Tab and Shift+Tab or a click. Files are the files of every
  open project (what Quick Open lists); Saved is what every tool keeps in
  the workspace, and the connections (docs/04 §4, FEAT-0224); Actions are the command palette's rows, with their keys. Ranking and
  the row layout are the palette's.
- Not there yet: Classes, Symbols and Text tabs. They need a symbol
  index or `workspace/symbol`, which the client does not ask for.

### 18.4 Navigation (FEAT-0183)

- **Go to Implementation** and **Go to Type Declaration** ask the
  language server (`textDocument/implementation`, `typeDefinition`). One
  answer is a jump; several are listed in the bottom panel that shows
  References, titled *Implementations (n)*; none is a toast. A server
  that cannot answer, or no server, says so.
  **Ctrl+Alt+click** on a name asks for its implementations too
  (FEAT-0185): the click puts the one cursor there, and an
  implementation in a file that is not open opens it in a tab of its
  own. Alt+click alone still adds a cursor and Shift+click still extends
  the selection.
  **Ctrl+click** is IntelliJ's (CR-0117): on a use of a name it goes to
  the declaration; on the declaration itself - the server answers with
  the place the click is already on - it lists the usages in the
  References panel, as Alt+F7 and Shift+F12 do. A server that cannot
  list references leaves the cursor on the declaration.
  **While Ctrl is held, the word under the mouse is underlined** and the
  pointer is a hand, to show that a click follows it
  (`EditorView::link_hover`, `EditorResponse::link_word`). It is on only
  where the file's language server can answer a declaration request;
  in a file with no server nothing is underlined.
  **An arrow in the gutter** (FEAT-0191) marks a declaration that is
  implemented somewhere else: a class, an interface (a Rust trait) or a
  method declared directly in one, when the server's answer to
  `textDocument/implementation` names any place but the declaration's
  own line. It sits right of the line number, in a slot the gutter keeps
  for every file whose server can list symbols and implementations
  (`EditorView::impl_slot`), so the text does not move when the answers
  arrive. A click on it (`EditorResponse::impl_mark_clicked`) is Go to
  Implementation for that declaration - one answer jumps, several are
  listed - and sets no breakpoint; the rest of the gutter still does.
  The declarations come from the file's outline (`impl_candidates`, at
  most 64 a file). The server is asked once per set of declarations, not
  per edit - the arrows follow the outline's lines as the text moves -
  again after any file is saved, and only while it reports no work in
  progress, because an index still being built answers "none"; what it
  answered before or while it worked is asked again once the work is
  done.
  **Show Usages** (Ctrl+Alt+F7, `editor.usages_popup`, FEAT-0192) asks
  for the references of the name at the cursor and lists them beside
  the cursor rather than in the panel: a heading *Usages (n)*, then a
  row a usage - its line of code, trimmed, and the file name and line
  at the right - ten in sight, 200 at most. Up, Down, Page Up, Page
  Down move, Enter or a click goes there, Escape closes; so does
  typing, a click in the text or another file coming to the front. The
  keys work whether or not the text holds the keyboard (the list can be
  asked for from the palette). The
  lines of code are read from the files on the blocking pool
  (`usage_rows`), never on the UI thread. None is the toast "No
  references found."
- **Back / Forward**: every jump (declaration, implementation, a
  location row, a symbol, a recent file) remembers where it left from -
  the file and the cursor - up to 50 places per tab. Back returns there,
  Forward undoes Back, and a new jump forgets the way forward.
- **Recent Files**: the files that have been in front in this tab, most
  recent first, in a list over the editor with a filter; Enter on the
  first row is "the file I was just in".
- **Structure**: the outline of the file in front, from the server's
  `textDocument/documentSymbol` (both answer shapes), as a tree of rows -
  kind glyph, name, detail - in the side column, and as a filterable list
  over the editor (**File Structure**). A click or Enter jumps to the
  symbol. It is asked for again once changed text has reached the
  server, and the outline before stays on screen until the new one
  arrives. A file with no server says where servers are set up.

### 18.5 The project model: Maven and Gradle modules (FEAT-0184)

- A folder with a `pom.xml` is read as a **Maven build**
  (`tool-editor::modules`, on the blocking pool, never while drawing):
  each POM's `artifactId`, `packaging` (`jar` when it names none) and its
  `<modules>` - Maven 4's `<subprojects>` and the modules a profile adds
  too - followed module by module, a module being a folder or the path
  of a POM in one. A module named twice is read once; at most 500
  modules, 12 deep. Nothing runs Maven. A POM that is not well-formed is
  still a module, with its folder's name.
- A folder with a `settings.gradle[.kts]` or `build.gradle[.kts]` is a
  **Gradle build**: the projects its settings file `include`s (never an
  `includeBuild`) whose folders exist.
- **The project tree shows it.** A module's folder wears a package badge,
  with its `artifactId` when that is not the folder's name. The source
  folders that exist are coloured by kind: `src/main/<java|kotlin|groovy|
  scala>` as sources, `src/test/<lang>` as tests, `src/main/resources`
  and `src/test/resources` as resources, `target` (Gradle: `build`) as
  excluded. Git's badge and colour win where it has one.
- **The build window** (the stripe's Maven or Gradle button) lists the
  modules as a tree; an open module lists its goals - Maven's nine
  lifecycle phases, or Gradle's `clean`, `assemble`, `build`, `check`,
  `test`. A goal runs in the editor's terminal (§13) from the build's
  root, with the wrapper or command §14 would use: a Maven module through
  its own POM (`mvn -f web/admin/pom.xml test`), a Gradle project by its
  path (`gradle :web:admin:build`). **Skip Tests** and **Offline** add
  `-DskipTests` / `-o` (Gradle: `-x test` / `--offline`). The arrow runs a
  goal on one click, the row on a double-click, because `deploy` is not
  something to start by brushing past it.
  **Several goals as one command** (FEAT-0194): a click on a goal's name
  picks it, another unpicks it, and a picked row keeps the selection
  fill. The picked goals are of one module - a goal of another module
  starts a new set - and **Run Selected**, above the tree, runs them as
  one command in the build's own order whatever order they were clicked
  in (`mvn -f web/pom.xml clean compile`; Gradle
  `gradle :web:clean :web:build`), with Skip Tests and Offline as for
  one goal; its tooltip is the command. **Clear** unpicks them. The
  arrow and the double-click still run that one goal alone
  (`modules::toggle_goal`, `modules::goal_command`).
- The model is read when the tab gets its folder, again when a build
  file (`pom.xml`, `settings.gradle*`, `build.gradle*`) changes on disk,
  and on the window's Reload or the tree's Refresh.
- Not there yet: profiles, plugin goals, dependencies, Gradle's own task
  list, Cargo and npm workspaces. Run and Build for one module are the
  run configurations of §18.7.

### 18.6 The run toolbar (FEAT-0186)

Owner's request, 2026-12-24: "the toolbar like from openidea/jetbrain
... below the current editor toolbar". The editor's toolbar has a
**second row** under a rule (`toolbar::row_break`), left to right:

- **Git**, when the project's folder is in a repository: the branch
  menu under the name of the branch that is checked out (the same menu
  as the Commit view's Branches), **Update** (pull; the number of
  commits behind when there are any), **Commit** (opens the stripe's
  Commit view; the number of changed files) and **Push** (the number of
  commits ahead; a protected remote asks first, as in the Commit view).
  New Branch opens the Commit view too, where the name is typed. A
  folder that is not in a repository shows none of it.
- **Configuration**: a dropdown of what Run can start (§18.7, §18.8),
  each row with a green play mark for a Run, a hammer for a Build and a
  file mark for the file in front, and its command as the tooltip;
  **Edit Configurations…** is its last row. Then **Run** (F5) for the
  chosen one, the debugger's **Debug** and **Debug Panel** (§12; its
  own list, which holds every debug configuration - the generated ones
  too - and its own Edit Configurations, FEAT-0197), **Stop** and
  **Build** (the whole project, §14).
- **Search Everywhere** (§18.3).

Run, Build, Debug and Debug Panel are no longer on the first row. The
row wraps like any toolbar; the dropdown has a caption so it moves to
the next row whole.

**Stop** interrupts what the last Run or Build started: Ctrl+C in that
shell, as typing it there would. The shell stays, so its output can
still be read; a shell is not told apart from the program in it, so
Stop is offered while that shell is alive. During a debug session the
debugger's own Stop is shown instead, and `editor.stop` ends the
session.

Ctrl+C reaches the program whatever started HyperStack: Windows keeps
an "ignore Ctrl+C" flag per process that every child inherits, and a
launcher that sets it would leave every shell in the app deaf to
Ctrl+C. `hs_term::pty` clears it before it spawns a shell (BUG-0174).

### 18.7 Run configurations made from the build files (FEAT-0187)

Owner's request, 2026-12-24: a Java multi-module project should get
its Maven run and build configurations by itself. Nothing is written
to disk for these: they are made each time the build files are read
(§18.5), in `tool-editor::runconfigs`, and nothing runs the build tool
to make them.

| The folder is | The dropdown lists |
|---|---|
| a file that runs on its own (a script outside the project) | **Current File** |
| a project of one module, of any kind of §14 | **Run** and **Build**, as §14 has them; Maven's Run names the main class when the sources have one (`-Dexec.mainClass`), unless a goal override is set |
| Maven or Gradle builds in folders below it | the same for each of them (§18.9) |
| a Maven build with modules | a **Run** for every module that can run, then a **Build** for the whole build and for every module |
| a Gradle build with included projects | the same |

In a Maven or Gradle project the entries made from the build files are
not rows of the dropdown itself but of two sub menus, **Run** and
**Build**, each with its kind's mark (CR-0119): a build of five modules
has eleven of them, and they pushed the saved ones out of sight. The
file in front and the saved configurations stay in the dropdown
itself, above the sub menus, and Edit Configurations below them. A
project of another kind has two entries and keeps them in the list
(`runbar::menu_rows`, `form::mark_menu_button`).

**Debug** (FEAT-0193): everything that has a generated Run has a
generated Debug too, with the bug mark. They are not in this dropdown:
the toolbar's **Debug** button lists them, after the user's own debug
configurations, and its Edit Configurations orders them (§12,
FEAT-0197; owner, 2026-12-25 - until then they were a third sub menu
here and Run started them). Choosing one starts a session of the
debugger (§12).

| The folder is | Its Debug |
|---|---|
| a Maven or Gradle build | one for every module that can run (one for the project when it has no modules), through the Java language server (§12); the main class is the one the files named, else the server's first under the module. A module whose entry point is a Kotlin file has a Run but no Debug: that server does not compile Kotlin (BUG-0181) |
| a Cargo package, a Go module | the debugger's own generated configuration (§12): `cargo build`, then the binary with the first installed adapter; `dlv` |
| any, with a Python file in front | that file with debugpy |

They are made with the Run and Build entries (`runconfigs::generated_debug`);
the Cargo and Go ones read the folder's files, so they are read with
the modules, off the UI thread.

- **A Maven module can run** when its packaging is not `pom` and its
  own `src/main/java` or `src/main/kotlin` has an entry point (the
  first 4,000 source files are read, names in order): a class
  annotated `@SpringBootApplication` runs as `mvn -f web/pom.xml
  spring-boot:run` and is a web application (its address opens in the
  Browser, §14); else a class with `static void main(` (Kotlin: a
  file with `fun main(`, as `<File>Kt`) runs as `mvn -q -f
  batch/pom.xml compile exec:java -Dexec.mainClass=<package.Class>`.
  A library has no Run. Like the build window's goals (§18.5) a
  module's Run goes through its own POM, so the sibling modules it
  needs come from the local repository - build them first.
- **A Maven module's Build** is `mvn -pl web -am package -DskipTests`:
  the module and the siblings it needs.
- **A Gradle project can run** when its build file names the Spring
  Boot plugin (`gradle :web:bootRun`) or the `application` plugin
  (`gradle :cli:run`); its Build is `gradle :web:build -x test`.
- Every command starts from the build's root with the wrapper or
  command §14 would use, and every generated Run takes the project's
  run settings (§14: build profiles, skip tests, arguments, Spring
  profiles, JVM flags, environment). A goal override there applies to
  the project's own Run only.
- **The choice is the project's**: it is written to the project's
  entry (`config`) when the folder is a saved project, and kept for the
  tab when it is not. With no choice, Run starts the file in front
  when it runs on its own, else the first generated configuration -
  what Run did before the toolbar.
- The list is kept between frames and made again when the build files,
  the project's run settings, the saved configurations, the file in
  front or the build-tool settings change.

### 18.8 Saved run configurations (FEAT-0188)

**Edit Configurations…** (the dropdown's last row, `editor.configs`)
opens a dialog, 960 px wide, with **Project Defaults** and the
project's saved configurations in a list beside the form of the row
that is selected. The form scrolls inside a fixed height.

Under the saved ones the list has **From the Build Files** (CR-0118):
every Run and Build of §18.7, as the toolbar's dropdown lists them (the
file in front is not one). Such a row is read, not edited - its name,
kind, folder, command and environment in a table - because it follows
the build files and Project Defaults; **Copy to Edit** saves a copy that
can be changed. The dialog opens on the row the toolbar shows, and Save
makes the row in front the toolbar's configuration, saved or generated.
The generated Debug configurations are not listed here: they have the
Debug button's own dialog (§12, FEAT-0197).

The generated rows are in a group a kind - **Run** and **Build** -
each under a rule, with a header that folds it (a caret and
how many it holds); **Expand All** and **Collapse All** are above the
groups. What is folded is kept while the dialog is open (FEAT-0196).

Every row but Project Defaults has a grip. A generated row is dragged
among the rows of its own kind; the user's own rows are dragged into
any order, whatever their kinds. Save keeps both - the generated order
as the ids in the project's `config_order`; a configuration it does not
name (a module added since) follows the ones it names - and the
toolbar's dropdown and its sub menus list them in that order.

The rows of this list, of the dropdown and of its sub menus are
`form::MENU_ROW_GAP` apart (CR-0122).

**Project Defaults** (FEAT-0189) is the project's run settings of §14 -
Build Profiles, Spring Profiles, Goal or Task, Extra Arguments, JVM
Arguments, Skip Tests, Environment Variables - which Run and every
configuration made from the build files (§18.7) use. Settings →
Projects edits the same values.

A saved configuration has:

| Field | |
|---|---|
| Name | what the dropdown shows |
| Kind | Run or Build: the mark it wears; a Run of a web project has its address opened in the Browser |
| Folder | where the command runs, relative to the project; a module of the build can be picked; empty is the project's folder |
| Command | the whole command line, as it would be typed in the terminal |
| Build Profiles | comma-separated; added to a `mvn`, `mvnw`, `mvnd`, `gradle` or `gradlew` command as §14 does (`-Pa,b` for Maven, `-Pa -Pb` for Gradle), and to no other command |
| Spring Profiles | comma-separated; sets `SPRING_PROFILES_ACTIVE` |
| JVM Arguments | sets `JAVA_TOOL_OPTIONS` |
| Skip Tests | `-DskipTests` for a Maven command, `-x test` for a Gradle one |
| Environment | `KEY=VALUE` lines set for the program, as §14's; a line here wins over the two variables above |

Both profile fields are typed or picked (`form::multi_pick_field`):
Build Profiles lists the `<profile>` ids of the build's POMs, Spring
Profiles the `application-<profile>.properties`, `.yml` and `.yaml`
files in each module's `src/main/resources` and its `config` folder.
They are read with the project model (§18.5), on the blocking pool. A
profile the build does not name can still be typed.

- **Add** makes an empty one; **Copy Current** starts from the
  configuration the toolbar shows, generated or saved, with its
  command, folder and environment filled in. **Delete** asks first.
- **Save** writes the list to the project's entry in `projects.toml`
  (docs/05) and makes the selected row the toolbar's choice; a
  configuration without a name or a command cannot be saved, and the
  dialog says so. Cancel and Escape change nothing.
- Saved configurations are listed before the generated ones. Project
  Defaults do not apply to them: a saved configuration says everything
  it runs with, its profiles included.
- They belong to a saved project: for a folder that is not in the
  project list the command says to add it first.
- Like §14's run settings, the Environment is stored as written. A
  secret does not belong in it.

### 18.9 Projects in the folders below (FEAT-0230)

Owner's request, 2026-12-28: a repository with a `flutter` and a `java`
folder is a Flutter project and a Java project, not a folder of files,
and the Java one should get its run, build and debug configurations by
itself.

- **What is looked for.** The folders below the project's, three deep
  and at most 1,000 of them, are asked the question §15's language icon
  asks of the root: which manifest is here (`pubspec.yaml`, `pom.xml`,
  `package.json`, …; `hs_core::projects::sub_projects`). It is read with
  the project model (§18.5), on the blocking pool, and again when a
  manifest comes or goes and on Refresh.
- **What is not a project of its own:** anything inside a project that
  was found (a build's modules, the `android` folder of a Flutter app);
  a folder in the root's own language, JavaScript and TypeScript
  counting as one; the platform folders of a Flutter or React Native
  root; hidden folders and what a build or a package manager writes
  (`node_modules`, `target`, `build`, `vendor`, …).
- **Where it shows.** The folder wears its language's glyph and name in
  the project tree, and the header's Language lists every language
  ("Dart, Java"). A saved project whose own folder names no language
  takes the first one found - the nearest folder, then by name - for its
  icon in the lists; one picked in Settings → Projects is kept.
- **Java.** Every Maven or Gradle build found has the Run, Build and
  Debug of §18.7, as it has when it is opened by itself: they start in
  the build's own folder, with its own wrapper, and take the project's
  run settings. A build of one module goes by its folder (`java`); a
  module keeps its name, with the folder after it when there are several
  builds (`web (java)`). Its source folders are coloured in the tree, a
  Java file of it in front runs as that build, and its profiles and
  modules are in Edit Configurations' lists.
- **The toolbar's Build**, when the folder itself is no project, builds
  the Java build that holds the file in front, else the first one.
- Not there yet: the build window (§18.5) shows the root's own build
  only, and the other languages found below have no run configurations
  - Flutter has none anywhere yet.

### 18.10 Running a test (FEAT-0254)

Rust and Java first. The tests of a file are found in its syntax tree
(§4.4), so they are there before a language server is, and in a file with
errors: in Rust a function under `#[test]` or an attribute whose last name
is `test` (`#[tokio::test]`), in Java a method under `@Test`,
`@ParameterizedTest`, `@RepeatedTest`, `@TestFactory` or `@TestTemplate`.
A module or class with a test in it is a group.

- **The mark:** each test and each group has a mark in the gutter, in the
  slot of the implementations arrow (which it replaces on that line). A
  click runs it. After a run a test's mark says how it went: a tick or a
  cross.
- **Commands:** Run Test at Cursor (`editor.run_test`, Ctrl+Shift+F10), Run
  Tests in File (`editor.run_file_tests`, Ctrl+Alt+Shift+T), Run Last
  Tests Again (`editor.rerun_tests`, Ctrl+Shift+F9) and the Tests panel
  (`editor.tests`, Alt+4; it has a button in the stripe). Unsaved files are
  asked about first, as for Run.
- **Rust:** `cargo test` in the package the file is in, for the target the
  file belongs to (`--lib`, `--bins`, `--test live` …), with the test's whole
  path and `--exact`; a group is the path with its colons. A module moved
  with `#[path]` is looked for where its file says, and not found.
- **Java:** Maven `test -Dtest=Class#method`, for a module with `-pl <module>
  -am`; Gradle `:module:cleanTest :module:test --tests Class.method`. With the
  wrapper or command of §14, from the build's root. The build has to be the
  open folder or one below it (§18.9).
- The project's build profiles and environment (§14) apply; its goal,
  arguments and Skip Tests do not.
- **The result is what the runner reports:** for Cargo the lines it prints
  (its JSON is not in the stable toolchain), for Maven and Gradle the JUnit
  XML files written since the run began. A run that ends without one test -
  it did not compile, or there is none of that name - says so and shows the
  output.
- **The panel:** the tests by module or class, those that failed first, with
  the time where the runner gives it; beside them what the picked test wrote,
  or all of the output. A click on a failed test goes to the line it failed
  on: Rust's panic, or the first line of the stack trace in the test's own
  class.
- A run is a job: it has Stop, in the panel and in the Jobs list, which ends
  the whole process tree. A new run ends the one before. It is a process of
  its own, not a shell of the terminal, and keeps the last 20,000 lines.

## Addendum (2026-12-02): large files and the terminal panel leave the UI thread (BUG-0085, BUG-0096)

- **A file of 1 MiB or more is read on the blocking pool** - opened,
  restored at startup, or reloaded after a change on disk. Its tab is
  there at once and the pane says **Loading <name>…**; the cursor, the
  line asked for and the Markdown preview are placed when the text
  arrives. The document is read-only until then, and Save does nothing:
  a document whose text is not its file's yet must never be written. A
  read that fails closes the tab with the usual "Could not open" toast;
  a reload that fails leaves the text as it was.
- **A smaller file is read where it is asked for.** That is a bounded
  read of under a megabyte; handing it over would cost every ordinary
  source file a frame of "Loading" for nothing. (Restoring many small
  files from a slow network folder still reads them one after another in
  the frame the tab is made.)
- **A buffer of 1 MiB or more is saved on the blocking pool** from
  Ctrl+S, the toolbar and the palette, with **Saving <name>…** in the
  status bar. The document is marked saved only if nothing was typed
  while the write ran. One write of a file at a time, whichever tab or
  project the file is open in: a second Save while one is under way does
  nothing, and the saves that must finish before going on - Save As,
  saving before a close - wait for it and write in place. Reload and
  Reopen with Encoding wait until a save has ended, and Save As is
  refused while the document is still Loading.
- **Deleting a file or folder** from the tree runs on the blocking pool
  with **Deleting <name>…** in the status bar; the tree is read again
  when it is gone.
- **The terminal panel** asks for its shell and starts it off the UI
  thread, as the Terminal activity does (BUG-0083): the panel says
  **Starting <shell>…**, or **Looking for the shells on this machine…**
  while the installed shells are still being found. Run and the
  debugger's build go the same road; the command is typed when the shell
  is up.
- **Settings → Terminal and Settings → Editor** take the installed
  shells without waiting for them (a hint says they are being looked
  for), and Settings → Terminal's Suggestions looks the known
  command-line tools up on PATH on the blocking pool, saying **Looking
  on PATH…** meanwhile. Settings → Editor's Language Servers and Debug
  Adapters tables do the same for each row's command, once per command:
  looking all of them up in the page's first frame held it for a third
  of a second, and typing in a Command field did it again on every key.
- Not changed: laying out a minified JSON file on open, and the text
  sent to a language server on save, still run in the frame.

## Addendum (2026-12-11): a very long line is drawn by its columns in sight (BUG-0129)

The view draws the lines in sight, and until now each of them whole.
egui lays a text out in one piece, so one line of many megabytes (a
minified file, an API response on one line) held the window for seconds
however little of it showed. A line longer than the highlighter's limit
(`highlight::MAX_HIGHLIGHT_LINE`, 4,000 characters - such a line was
already drawn without colours) is now drawn by the columns in sight
only: the view asks the buffer for that slice and places it at its
column. Search highlights on such a line are drawn for those columns
only, and the highlighter asks the buffer for a line's length instead of
copying the line out to count it. Lines of 4,000 characters or fewer are
drawn exactly as before.

Not changed: Find still searches the whole text on the UI thread when
the query changes (what that costs is in BUG-0130's addendum below);
past about two million columns on one line positions are coarser than a
pixel (the view's coordinates are `f32`); and opening such a file in
the Editor activity was not tried for this change.

## Addendum (2026-12-11): Find places its matches in one walk of the text (BUG-0130)

The search gives byte offsets and the view keeps places in characters.
Each match's two offsets were turned into places by counting the
characters from the start of the text, so a search cost its number of
matches times the size of the text: 15 s for 9,797 matches spread
through 16 MB. The count now carries on from the match before, one walk
of the text for all of them. Replace All did the opposite conversion the
same way, from the start for every match, and now cuts the text in one
walk as well (`replace_matches`).

What a query change still costs on the UI thread is one copy of the text
and one search of it: no stall line for most queries on 16 MB, 71 ms for
one whose first letters occur everywhere. Find shows, steps through and
replaces at most 20,000 matches, as before.

Select All Occurrences counted the same way; BUG-0131's addendum below
has it.

## Addendum (2026-12-12): Select All Occurrences places its cursors in one walk of the text (BUG-0131)

Select All Occurrences (Alt+F3) turned each occurrence's byte offset
into a place by counting the characters from the start of the text, as
Find did before BUG-0130: 1.6 s for 10,000 occurrences spread through
8 MB. The count now carries on from the occurrence before; the same
selection takes 6 ms, and 580,000 occurrences of one letter in that text
29 ms. In the app, on a 16 MB response shown in Raw, a word with 9,797
occurrences is selected with no line in the stall log.

It has no cap on occurrences, and none was added: selecting is one walk
of the text whatever their number. What very many cursors cost came
after the selection, as measured then (BUG-0132, fixed the same day;
its addendum is below):

- typing: `insert_at_cursors` moves every other cursor for each cursor
  it types at, so its time grows with the square of their number - 3 ms
  for one character at 1,000 cursors, 209 ms at 10,000;
- drawing: with the 587,820 occurrences of a word in that 16 MB response
  selected, the selection held one frame 147 ms and every frame after it
  40 to 100 ms (a debug build). 200,000 cursors cost under 5 ms a frame
  in a test, so the cost is not the view's two passes over the list
  alone; where the rest goes was not looked for.

The key is Alt+F3. This document named Ctrl+Shift+L until this change;
that combination is the shell's Lock Vault, which wins over a tool's
keys.

## Addendum (2026-12-12): very many cursors (BUG-0132)

Two things made very many cursors slow, and both are fixed. Select All
Occurrences still has no cap.

- **Typing and deleting move each cursor once.** `insert_at_cursors`
  and `delete_at_cursors` moved every other cursor for each cursor they
  edited at, so a key cost the square of the number of cursors: three
  characters at 40,000 cursors took 3.3 s in a test. Both now put the
  cursors in order and merge them first, build the edits from the last
  cursor to the first, and place the cursors in one pass that carries
  how much the cursors before have put in and taken out. The text, the
  cursors and Undo come out as before (compared on 200,000 random
  cases). What a deletion takes when cursors' ranges reach each other
  changed afterwards: BUG-0133's addendum below.
- **The view draws only the cursors in sight.** Every cursor was asked
  about for every line in sight, and on a line too long to highlight
  (over 4,000 characters, drawn by its columns in sight since BUG-0129)
  every selection and caret on the line was handed to the painter
  wherever it was: with 587,820 occurrences selected on one 16 MB line
  every frame took 40 to 100 ms. The view now picks out, once a frame,
  the cursors that reach the lines in sight - and on such a long line
  the columns in sight - and draws those.

What is left grows with the number of cursors, about half a microsecond
a cursor for a key. In the app (a debug build) 50,000 cursors type,
delete and scroll with no stall warning. At 500,000 a key still holds
the window: 0.3 s for a character at the carets, 0.6 s for one typed
over the selections, 0.4 s for Backspace or an arrow key, 0.2 s for
Undo; scrolling and idling cost nothing. A key crosses the 100 ms
warning somewhere past 100,000 cursors.

Select All Occurrences takes no cap, by the owner's decision of
2026-12-12 on these figures ("No cap"): it selects every occurrence,
however many, where Find stops at 20,000 matches.

## Addendum (2026-12-12): deletions that reach each other (BUG-0133)

With several cursors, Backspace, Delete, Ctrl+Backspace and Ctrl+Delete
take **the union of what each cursor asks for on the text as it was**:
a selection whole, else the character or the word before or after the
caret. Ranges that reach each other are joined and deleted once, each
cursor lands where the range it is in starts (cursors that meet there
become one), and Undo gives back the text and every cursor.

Before, each cursor's deletion was made as if the others had already
happened, and three cases took text no cursor asked for:

- **Ctrl+Delete, two carets in one word:** both ask to the start of the
  next word, the two edits overlapped, and a character after the word
  went too - `abc def` with carets after `a` and after `c` left `aef`
  for `adef`, and Undo did not give the line back.
- **Ctrl+Backspace, two carets in one word:** the lower caret was moved
  to the start of the higher one's deletion and deleted a further word
  from there - `x abcdef` with carets after `b` and after `e` left `f`
  for `x f`.
- **Backspace, a caret on the end of a one-character selection:** the
  selection, emptied by the caret's deletion, became a caret and took
  the character before it - `abcd` with `c` selected left `ad` for
  `abd`.

The ranges are joined in one walk of the cursors and the cursors placed
in one walk of the ranges, so the cost still grows with the number of
cursors, as BUG-0132 left it.

## Addendum (2026-12-29): what may not hold the window (BUG-0214, BUG-0220)

- Each language server has one thread that writes to it. A document's text
  waits there, and a newer one takes its place: a server that does not read
  holds nothing but itself.
- A rename's edits to files that are not open are written off the UI thread,
  one rename after the other; a file that could not be written is named in a
  toast.
- The length of the longest line is kept through an edit, and counted again
  only when the longest line itself got shorter.
- What a debugged program prints is taken into the console, and cut to its
  limit, also while another tab is in front.

## Addendum (2026-12-31): Local History (FEAT-0253)

Earlier versions of a file, kept on save, without Git. **Local History** is
in the palette (`editor.local_history`, Ctrl+Alt+Shift+5) and in a file's
menu in the project tree. It takes the editor's place, as the repository
history does: the versions at the left, newest first, and beside them what
changed from the picked one to the text now, side by side or inline.

- **What is kept:** the text each save writes, and before the first of them
  (or when something else has changed the file since) what was on disk. A
  save that changes nothing keeps nothing.
- **Restore** puts the version's text into the open document as one undo
  step. The file on disk is as it was until it is saved.
- **Where:** `HyperStackData/local-history/`, a folder per file named by a
  hash of its path; nothing is written beside the file.
- **Not encrypted, and what is left out for it:** a version is a plain copy,
  so these are never kept: `.env` files, private keys and key stores, files
  that hold credentials by their name (`.npmrc`, `.pgpass`, `.netrc`,
  `credentials` …), a text with a private key in it, and a text with a value
  of the vault in it. The pane says so for such a file. A password written
  straight into another file is copied with it, as Git would.
- **Caps:** 30 days and 200 MB for all files together, the oldest going
  first (Settings → Editor → Local History, where it is also turned off). A
  file over 5 MB is not kept.
- **Clear History** removes one file's versions, after a question; turning
  the setting off keeps what is there until it is cleared or too old.
- Reading, writing and comparing are off the UI thread. A version that could
  not be written does not fail the save: the pane says it the next time.
