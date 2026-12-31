# Tool spec — the Git activity (`tool-git`)

Owner's requirement, 2026-10-29. This document is the specification for
the **Git activity**: a sidebar activity of its own, separate from the
Git view inside the editor ([git.md](git.md) §3a/§3b, which stays as it
is). The editor's Git view answers "what did I change in the file I am
editing"; the Git activity answers "manage this repository", the way
SourceTree, GitKraken or Fork do, for repositories that need not be open
in the editor at all.

The owner gave leave to enhance, modify and add what suits the activity;
every such addition is marked *(addition)* below so the requirement and
the design stay distinguishable.

## 1. Placement

- **Activity rail**: a `Git` entry immediately after `Editor`
  (`crates/hyperstack/src/tools/mod.rs` registers `GitFactory` right
  after `EditorFactory`; `rail_order` appends it after Editor for a fresh
  layout and at the end of a saved order, which Settings → Appearance
  can move). Icon `ph::GIT_BRANCH`, colour `#f0883e` (git's orange, no
  other activity uses it).
- **Settings**: a `Git` page between `Editor` and `Browser`
  (`settings_ui::Page::Git`, key `settings-git`).
- **Tabs**: a permanent home tab that is the dashboard (§6); one working
  tab per repository, titled with the repository's name, icon from the
  entry.

## 2. Stores

### 2.1 Per-workspace repository list — `hs_core::git_repos`

`<workspace>/git-repos.toml`, modelled on `projects.toml`
(`hs_core::projects`): one array, order is the point, **a list of
references that never owns a folder**. Removing an entry forgets it;
nothing in the module can delete a directory.

```toml
schema = 1
[[repo]]
id = "01J…"
name = "hyper-stack"
icon = ""                 # a glyph key from the icon picker, or "" for the default
source = "remote"         # "local" | "localhost" | "remote"
host_url = "https://git.zacx.net"
project = "owner/hyper-stack"   # the host's project path, when fetched from a host
url = "https://git.zacx.net/owner/hyper-stack.git"
path = 'D:\WORKSPACES\RUST\hyper-stack'
credential = "01J…"       # id of a global Git credential, or ""
order = 3
language = "rust"         # cached detection, as projects.toml does
```

`Services.git_repos: Arc<RwLock<GitRepos>>`, loaded at start and on a
workspace switch beside `projects`. The Git sidebar, the dashboard and
Settings → Git all read and write it.

### 2.2 Global Git credentials — `hs_core::git_hosts`

`HyperStackData/git-credentials.toml` (application-wide, like
`globals.json`): a list of `GitCredential { id, name, kind, base_url,
username, token }`. `kind` is `github | gitlab | forgejo | gitea |
bitbucket | azure | generic`; `base_url` defaults from the kind for the
public hosts and is required for self-hosted ones. **`token` is a
`secret:<ulid>` vault reference, never the token** - the Settings form
runs the typed value through `store_typed_secrets` and refuses to save
while the vault is locked, exactly as a connection profile does. The
token is handed to `git` through `GIT_ASKPASS` pointing at a one-shot
helper the app writes under `HyperStackData/tmp/` for the duration of
the command (never into the URL, never into `.git/config`), and to the
host's REST API as a bearer header for **Fetch Project**.

## 3. Settings → Git

Three cards, in the shared `hs_ui::form` style:

1. **General** *(addition)*: Default Clone Folder (where a fetched
   project is cloned unless the form says otherwise); Protected Branch
   Patterns (`main`, `master`, `release/*` - a push or force action onto
   one asks first, `hs_git::write::is_protected`); Git Flow prefixes
   (`feature/`, `release/`, `hotfix/`, develop/production branch names);
   Terminal Profile for Open Terminal (default: the workspace's default
   shell, pwsh on Windows).
2. **Git Credentials**: master list (name, kind, host) with Add / Remove
   and a detail form (Name, Kind, Host URL, Username, Token). **Test**
   calls the host's `whoami` endpoint (`/user`, `/api/v4/user`,
   `/api/v1/user`) and reports the login it answers with.
3. **Repositories**: master/detail. The list has Add Repository, Remove
   and a search box; rows show icon, name and path. The detail form:
   - **Source**: Local Folder (Browse…), Localhost (a bare repository or
     `file://` path on this machine), Remote (host).
   - **Name**, **Icon** (a picker over the Phosphor set plus the Nerd
     Font brand marks, with the host's avatar as the default when the
     project came from a host - *addition*, phase 6).
   - **URL / Host**: for Remote, the host URL comes from the chosen
     **Credential** (dropdown over §2.2) and can be overridden.
   - **Fetch Project**: asks the host API for the projects the
     credential can see (paged, cached per credential for the session)
     and fills the searchable **Project** dropdown (fuzzy, matching
     `owner/name`, description and language). Choosing one fills URL,
     Name and the default Path (`<Default Clone Folder>/<name>`).
   - **Path**: the local folder. For a Remote or Localhost source that
     is not yet cloned, Save **clones** into it as a `Job` with
     progress; for a folder that already holds the repository, Save
     only records it.
   - **Save** is disabled until the mandatory fields hold: Path, and
     for Remote a URL; the hint under the button names what is
     missing. An empty Name is the folder's own name, as the field's
     hint says, so it is missing only while there is no Path to take
     it from (BUG-0154). **Close** discards the draft.
   - Saving a **new** repository closes the form, opens the repository
     in the Git activity, and lists its folder as an **Editor project**
     too (`Projects::add_root`), unless that folder is already a
     project, whose name is then left alone (FEAT-0093). The Git tab
     strip's `+` lands on this form with the Name field focused, as the
     sidebar's Add Repository does.

## 4. Sidebar

The repository list, in the saved order: icon, name, path; the row of
the repository the active tab shows is highlighted. Drag to reorder
(`hs_ui::reorder`, the grip owns the drag). Right-click: **Edit
Repository Settings** (Settings → Git with the entry in the form) and
**Remove From List** (asks first; closes the repository's tabs; **never
deletes the folder**). The work pane's header band wears the same icon as
the row and the tab: the uploaded picture when there is one (CR-0036). The `+` in the sidebar header opens Settings →
Git with an empty Add Repository form. A click opens the repository's
tab, or focuses it if it is open.

## 5. The work pane

### 5.1 Header band

`Project icon · Name │ Language │ Version │ URL │ Path`, through
`Tool::header()` so the shell draws it like the editor's. Language and
version come from `hs_core::projects::detect_language` and the editor's
toolchain probe pattern (`hs_core::versions`); URL is the `origin`
remote (or the entry's); Path is the folder.

### 5.2 Toolbar

Left to right: **Commit**, **Pull**, **Push**, **Fetch**, **Branch**,
**Merge**, **Stash**, **Tag**, **Discard**, **Git Flow**, **Terminal**,
then a search box over the history, and the **AI Assistant** toggle as
the hard-right item (`hs_ui::toolbar::hard_right`). Each verb opens an
inline panel (not a nested menu with text fields - see the GOTCHAS on
`TextEdit` in menus) with its options and an **Apply** button.

### 5.3 Layout

Three columns, the SourceTree arrangement:

- **Left tree** (resizable): Workspace (File Status, History, Search),
  Branches (local, with the current one bold and ahead/behind counts),
  Remotes (expandable to their branches), Tags, Stashes, Submodules
  *(addition, read-only list)*. Right-click on a branch: Checkout,
  Merge into Current, Rebase Current onto, Rename, Delete, Set
  Upstream, Push; on a remote: Fetch, Edit URL, Remove; on a tag: Push,
  Delete; on a stash: Apply, Pop, Drop.
- **Centre**:
  - **File Status**: Unstaged and Staged lists with Stage / Unstage
    all and per-file buttons, a filter, and the commit box under them
    (message, Amend, Sign-off, Push after commit; the message field
    takes the assistant's suggestion). Selecting a file shows its diff
    on the right with per-hunk Stage / Unstage / Discard
    (`hs_git::write::apply_hunk`).
  - **History**: the commit graph - lanes drawn from the parent list
    (`hs_git::log` already gives parents), with branch and tag labels
    on the rows, author, date, subject; a search box filters by
    message, author, hash or path. Selecting a commit shows its details
    (hash, parents, author, committer, message) and changed files, each
    opening its diff.
  - **Blame**: for a file chosen from a commit or the working tree,
    `git blame --porcelain` parsed into per-line commit, author and
    date, coloured by age *(addition)*.
- **Right**: the diff viewer (`hs_git::diff`, side-by-side or inline,
  whitespace toggle, word-level highlights from `line_changes`); the
  three-way merge editor ([editor.md §4.7](editor.md#47-modes)) when the repository is mid-merge or mid-rebase; the
  AI Assistant column when toggled.

### 5.4 Operations

Every write goes through `hs_git::write` on the blocking pool with the
result delivered through a channel drained at frame start; a slow one
(clone, fetch, push) is a `Job` with cancel. Guards: a push or a branch
deletion onto a protected pattern asks first; a discard asks always;
`force` is a checkbox that is off and names itself.

- Commit (amend, sign-off, GPG per the repo config), stage/unstage
  (file and hunk), discard, remove untracked.
- Pull (merge or rebase), push (with upstream, tags, force-with-lease
  *(addition - never bare force)*), fetch (one remote or all, prune).
- Branch: create (from any ref), checkout, rename, delete, set
  upstream; merge (no-ff, squash, no-commit), rebase (onto, interactive
  through `hs_git::write::rebase_interactive`), cherry-pick, continue /
  abort / skip for each.
- Tags: annotated or lightweight, push, delete.
- Stashes: push (with untracked), apply, pop, drop.
- **Git Flow**: Initialise (writes the prefixes into the repo config),
  Start / Finish for feature, release and hotfix, built from plain git
  (`checkout -b`, `merge --no-ff`, `tag`, `branch -d`) so no `git-flow`
  extension is needed; the panel shows the exact commands before Apply.
- **Terminal**: opens a Terminal activity tab with pwsh (or the
  configured profile) in the repository root (`OpenRequest::Terminal {
  cwd }`), the same path the editor's Run uses.
- Remotes: add, edit URL, remove.
- File history *(addition)*: right-click a file → History, a log
  filtered to that path.

## 6. Dashboard (the home tab)

The shared `hs_ui::dashboard::Page` layout every activity uses:

- **Header band**: `ph::GIT_BRANCH`, "Git", a one-line description.
- **Summaries**: Repositories (count), With Changes (repositories whose
  status is dirty - probed lazily, cached per repository), Ahead /
  Behind (sum over repositories with an upstream), Credentials (count).
- **Start Here**: Add Repository (Settings → Git with the empty form),
  Clone From Host (the same form on the Remote source), Git Credentials
  (the credentials card), Open Settings.
- **Saved Repositories**: the grid of saved entries (icon, name, path),
  a click opens the tab; empty state tells where to add one.
- **Open Here**: the activity's open tabs.

## 7. AI Assistant

The shared `hs_ui::ai_assistant` column, hard right, review-only by
default with **Insert and Run** for the command blocks (ADR-019 as
amended). Quick actions: **Write Commit Message** (from the staged
diff), **Explain These Changes**, **Review Before Push**, **Resolve
This Conflict** (the conflict file's three sides), **Suggest Branch
Name**, **Explain This Commit**. A fenced `git` or `bash` block in an
answer renders as a runnable command block: **Insert** types it into
the repository's terminal tab, **Run** runs it there (through the
Terminal activity - the activity never spawns a shell of its own). The
assistant is given the repository's name, branch, upstream and a
bounded slice of the diff; never the token.

## 8. Phases

Status: **phase 6 landed 2026-10-30** - the dashboard's With Changes
and Ahead / Behind figures (`GitTool::probe_figures`, one `git status`
per saved repository, kept for a minute), the host avatar as the
repository icon when a project is chosen in Fetch Project
(`hosts::fetch_avatar`, `GitRepos::set_icon_bytes`; an uploaded icon is
never replaced), a palette command for every verb (`GitTool::commands`,
bindable in Settings → Shortcuts), Up / Down over the file lists and
History, and the README screenshots. All six phases of §8 are in.

Phase 5 status: **landed 2026-10-30** - the assistant column
(`RepoPane::assistant_column`), its six prompt buttons shipped through
`hs_core::prompts` so Settings → AI Assistant → Prompt Buttons edits
them, and the command hand-off: **Insert and Run** opens a Terminal tab
in the repository root with the command (the terminal runs it, as the
editor's Run does); plain **Insert** on a command copies it to the
clipboard and opens that terminal, because the Terminal request has no
"type but do not run" form and review-only means exactly that. A
```commit block's Insert fills the commit box. Phase 4 landed the day
before.

Phase 4 status: **landed 2026-10-29** - the host clients
(`tool-git::hosts`), Fetch Project with the fuzzy dropdown, Clone and
Save as a Job, the credential Test, and the token hand-off
(`tool-git::auth`). One design change from §2.2: the token reaches git
as a one-command **credential helper** (`GIT_CONFIG_COUNT` /
`GIT_CONFIG_KEY_0=credential.helper` / `!f() { cat "<file>"; }; f`)
rather than `GIT_ASKPASS` - git runs the helper through its own shell on
every platform, the file holds `username=` / `password=` lines, and it
is written for one command and deleted after, which is the promise that
mattered. Fetch Project is covered by fixture tests of each host's
answer shape, not by a live token. Phase 3 landed earlier the same day.

*Corrected 2026-12-03 (BUG-0103):* the environment's configuration is
read after the system's, the user's and the repository's, and git asks
its credential helpers in the order it read them - so the helper above
came after the machine's own (Git for Windows sets `credential.helper =
manager`), which answered first with a login of its own or a sign-in
window. The environment now carries two entries: an empty
`credential.helper`, which clears the list, and then the one-command
helper. For that command the saved credential is the only helper asked;
a repository with no saved credential is given the machine's helpers,
as plain git would be.

*Corrected 2026-12-29 (BUG-0200):* the helper is set for one address, the
credential's own (`credential.https://host.helper`), or `origin`'s for a
credential saved without one. Fetch asks every remote, and a helper for
all of them gave the token to any server that asked for a sign-in. Scheme
and port count: a token saved for `https` is not sent over `http`.

Phase 3 status: **landed 2026-10-29** - the verbs (`tool-git::verbs`:
Branch, Merge, Rebase and Interactive Rebase, Stash, Tag, Git Flow,
Rename, Remote panels), the tree's and History's context menus, the
paused-operation bar and the guards. Git Flow writes nothing into the
repository's config: the names live in Settings → Git → Git Flow and
the panel builds plain git from them. Phase 2 landed earlier the same
day.

Phase 2 status: **landed 2026-10-29** - the tree, History with the
graph, commit details and file diffs, Blame, per-hunk Stage / Unstage /
Discard, the conflict editor, File History; and uploaded repository
icons (§3, Icon). Phase 1 landed earlier the same day.

**Repository icons** (owner's requirement, 2026-10-29): the Icon row
takes an uploaded image beside the glyph picker. The file is copied to
`<workspace>/git/icons/<id>.<ext>` (`GitRepos::set_icon`, same formats
as a workspace logo) and shown on the tab (`Tool::tab_icon_uri`), the
sidebar row, the dashboard cell and the Settings list through
`hs_ui::icons::image_uri`, which reads the bytes once per modification
stamp and registers them with the context under a `bytes://` name.
Remove Image deletes the file; Remove From List removes it with the
entry.

Phase 1 status: **landed 2026-10-29** (the stores, the crate, the
dashboard, the sidebar, the header band, File Status with the commit box,
Fetch / Pull / Push / Terminal on the toolbar, Settings → Git with the
Local Folder source; the Remote and Localhost sources are offered in the
form but Fetch Project and cloning wait for phase 4, so the folder must
already hold the repository). `hs_core::langver` moved out of the editor
so both header bands share one toolchain-version cache.

| Phase | Scope | Release |
|---|---|---|
| **1 — Foundation** | `hs_core::git_repos`, `hs_core::git_hosts`, `Services.git_repos`, the `tool-git` crate registered after Editor (rail entry, colour, permanent dashboard home, sidebar list with reorder and context menu, header band, repository tab with File Status and the commit box as the first working surface), Settings → Git (General, Git Credentials, Repositories master/detail with Local Folder source), routes, Remove From List, locale, docs | `feat:` minor |
| **2 — Work pane** | Left tree (branches, remotes, tags, stashes), History with the graph and commit details, Blame, diff viewer with hunk actions, conflict editor, search | `feat:` minor |
| **3 — Operations** | Pull / push / fetch, branch verbs, merge / rebase / cherry-pick with continue/abort, tags, stashes, discard, remotes, Git Flow panel, Open Terminal, protected-branch guards, file history | `feat:` minor |
| **4 — Hosts** | Remote and Localhost sources, host API clients (GitHub, GitLab, Forgejo/Gitea, Bitbucket), Fetch Project with the searchable fuzzy dropdown, clone as a `Job`, `GIT_ASKPASS` token hand-off, credential Test | `feat:` minor |
| **5 — Assistant** | The AI Assistant column, git quick actions, runnable command blocks through the Terminal activity | `feat:` minor |
| **7 — Host tabs** | Hosts section in the sidebar (the credentials), one tab per host with the repository column, the inner repository strip over the existing pane, clone-on-open into the clone folder and registration in the list; then the Files view (tree, preview, edit, new file/folder); then rename, delete, upload, branch picker, shallow clones (FEAT-0100, three items) | `feat:` minor each |
| **6 — Polish** | Host avatars as repository icons, dashboard summaries probed and cached, palette commands and shortcuts for every verb, keyboard navigation of the lists, screenshots and the README | `feat:`/`docs:` |

Each phase is gated (fmt, clippy, tests), exercised in the running app
with the GUI harness, documented (this file, `CHANGELOG.md`,
`CHECKLIST.md`, `docs/07-roadmap.md`, `README.md`) and released from
`main` before the next begins.

## 9. Non-goals

- Replacing the editor's Git view ([git.md](git.md) §3a/§3b); both stay,
  on the same `hs-git` crate.
- A `gix`-based engine: the activity reads and writes through the git
  CLI like the rest of `hs-git` (ADR-006); nothing here depends on a
  `git-flow` extension either.
- Deleting anything on disk from the list: Remove From List forgets,
  never deletes (owner's requirement; `hs_core::projects` has the same
  rule).

## Addendum (2026-11-05): host tabs (FEAT-0100, phase 1)

**Sidebar → Hosts.** Under the repository list, a Hosts section lists the
Git credentials themselves (Settings → Git → Git Credentials), each with
the forge's logo and its address - nothing else, no repositories. The
list is read from `Services.git_credentials` every frame, so a credential
saved in Settings is a host row at once, a renamed one renames its row
and its tab, and a removed one takes its row with it (an open host tab
stays and says the credential is gone). The `+` opens Settings → Git →
Git Credentials; saving a **new** credential there also opens its host
tab (`SettingsEffect::OpenConnection { tool: "git" }`), as Add lands on
what it added elsewhere.

**One tab per host.** A host row opens through `OpenRequest::Connection
{ id: <credential id> }`; the tool answers `current_connection()` with
the credential id, so the shell's one-tab-per-connection rule focuses the
tab that already has the host. The tab is titled after the credential,
wears the forge's logo, and its header band says Kind · URL · User ·
Open (the inner tabs).

**The host tab's work pane** (`tool_git::host::HostView`):

- *Left column:* the host's repositories from `hosts::list_projects`
  (owned, collaborated and organisation repositories; GitHub, GitLab,
  Forgejo/Gitea, Bitbucket - Azure and Generic have no listing and say
  so), grouped **Mine** (the credential's login owns them) and
  **Shared**, with a filter and a Refresh. Read once when the tab opens
  and on Refresh, never per frame. A private repository wears a lock.
- *Right:* an inner tab strip of repositories (`hs_ui::tabs::TabStrip`,
  compact, the Database tab's shape), one tab per repository - opening a
  repository that has a tab focuses it - and under it the repository pane
  itself (`RepoPane`: left tree, File Status / History / Blame, diff
  viewer, commit box, toolbar), exactly as a repository's own tab draws
  it. Closing an inner tab forgets the tab; the clone and the list entry
  stay.
- *Clone on first open.* A repository that is not cloned yet is cloned as
  a Job (git's progress lines, cancel) into
  `<Settings → Git → Default Clone Folder>/<host>/<owner>/<name>` (every
  piece a slug; `HyperStackData/repos/` when no folder is set), then
  recorded in the workspace's repository list with `Source::Remote`, the
  host, the project and the credential - so the plain sidebar and the
  dashboard see it and the next open is instant. A repository the list
  already has, or whose clone folder already exists, opens without
  cloning. One clone at a time per host tab.
- The layout saves the host id, the inner tabs (project, name, path) and
  which is in front; a restored tab whose clone folder is gone says so
  and offers nothing else until it is closed and opened again.

Phases 2 and 3 (the Files view with the tree and the editor; rename,
delete, upload, the branch picker, shallow clones) follow in their own
items.

## Addendum (2026-11-05): the language's logo in its colour (CR-0047)

A repository with no uploaded picture and no chosen glyph wears its
detected language's logo in the language's own colour -
`hs_ui::icons::language_conn_icon`, the mark the Editor gives a project
of that language - in the sidebar row, on the tab (`tab_icon_uri` /
`tab_icon_colour`), in the header band and on the dashboard tile. A
picture still wins; a chosen glyph stays a plain glyph.

## Addendum (2026-11-05): the Files view (FEAT-0101, phase 2)

**Files** is a third row under Workspace in the repository pane's left
tree, beside File Status and History, for a repository opened any way - a
host's inner tab or the list's own tab.

- *Centre column:* the working tree as a folder tree (`hs_ui::tree`),
  listed one folder at a time on the blocking pool as carets are opened,
  `.git` never listed, folders first then files by name, Material icons
  when Settings → Appearance → Material Icon has Git on. Above it: New
  File, New Folder, Refresh (forgets the listings; open folders are
  listed again as they are drawn).
- *Right column:* the picked file. Text (no NUL in its first 8 KB, at
  most 2 MB) opens in the editor engine (`hs_editor::EditorView`,
  `read_only` until **Edit**); a binary or larger file says so and offers
  **Open in Editor**, which every file has (an `OpenRequest::File` to the
  Editor activity). **Save** (the button, or the editor's save key)
  writes the file on the pool and the pane reads its status again, so the
  change appears in File Status and is committed through the commit box
  as any other change; **Discard** puts the text back.
- *New File / New Folder:* a name prompt (no slashes), created under the
  picked folder - the picked file's folder, or the root - and refused
  when something of that name is there; the folder is listed again, and
  a new file opens empty and editable at once.
- Palette: Git: Files, Git: New File, Git: New Folder.
- `tool-git` now depends on `hs-editor` for the engine, as the Database
  tool does.

## Addendum (2026-11-05): Files, phase 3 (FEAT-0102)

The Files view's toolbar row gains **Upload**, **Rename** and **Delete**
(the last two enabled by a picked row), and a branch row under it.

- *Rename:* a name prompt starting with the row's name; the new path must
  be free. The open preview, the picked row and the expanded folders
  follow the new path at once; the parent folder is listed again when the
  rename lands.
- *Delete:* guarded, not forbidden - a file behind a confirmation button,
  a folder by typing its name (everything inside goes too). The removal
  runs on the pool; a preview at or under the path closes; the status is
  read again so File Status shows the deletion for the commit box.
- *Upload:* the system file picker (`rfd`), then every file copied into
  the picked folder on the pool. A name already there refuses the whole
  upload before anything is copied.
- *Branch picker:* a combo over the local branches from the pane's refs,
  showing the current one; picking another runs the pane's checkout verb.
  Whenever a verb finishes the Files view forgets its listings and, if
  the open file has no unsaved edits, reads it again.
- Palette: Git: Rename File, Git: Delete File, Git: Upload Files.
- *Shallow clones:* Settings → Git → **Shallow Clones from Hosts** makes
  a host tab's first-open clone `git clone --depth 1`
  (`settings.git.shallow_clones`, off by default;
  `hs_git::write::clone` takes `depth: Option<u32>`). The Settings → Git →
  Repositories clone stays full.

## Addendum (2026-11-06): the host tab stays apart, the clone folder is the user's, Settings draws the marks (BUG-0044, CR-0053, CR-0054)

- **A host never takes a repository tab over.** The shell binds a
  connection to a tab of the same tool that holds no connection yet; a
  repository tab reported none, so clicking a host while one was open
  turned that tab into the host's. A repository tab now reports what it
  is taken by (`repo:<id>`, or `path:<folder>` for a folder opened outside
  the list), so the shell opens the host beside it. One tab per host and
  one per repository still hold (BUG-0044).
- **Clone into a folder of the user's choice.** Opening a host repository
  that is not cloned asks for the parent folder with the system picker,
  offering the host's last pick, else the default layout's parent
  (Settings → Git → Default Clone Folder, or `repos/` in the data folder).
  The clone lands at `<picked folder>/<repository name>`. The pick is
  remembered per host across restarts. A clone found at the default
  layout's path still opens without asking (CR-0053).
- **A finished clone is an Editor project too**: it is added to the
  Editor's project list (`Projects::add_root`), without opening the
  Editor, beside its entry in the Git list (CR-0053).
- **Settings → Git draws the sidebar's marks**: the Repositories list
  shows the picture, else the chosen glyph, else the language's logo in
  colour (`tool_git::repo_conn_icon`), and the Git Credentials list shows
  the forge's mark (`tool_git::host_conn_icon`) - both helpers are the
  activity's own, now public (CR-0054).

## Addendum (2026-11-06): the dashboard's Saved Hosts card and Add Host (CR-0056)

The Git dashboard draws a second grid, **Saved Hosts**, under Saved
Repositories: one card per Git credential with the forge's mark
(`host_conn_icon`), its name and its host; a click opens the host tab, one
per host as the sidebar's Hosts section does. Start Here gains **Add
Host** right after Add Repository, running the sidebar's Add Host action
(Settings → Git → Git Credentials with the form open). The shared
`hs_ui::dashboard::Page` carries the second grid as `extra`
(`Pick::OpenExtra`), so any activity can add one.

## Addendum (2026-11-07): a restored tab's picture (BUG-0048)

A repository tab restored at start-up names its picture from the saved
entry (`hs_ui::icons::image_uri_name`) before its pane is first drawn, so
its Open Here card and tab wear the repository's uploaded icon exactly as
the sidebar row does. The lookup runs once per change to the saved
repositories (`hs_core::git_repos::icon_generation`), never per frame.

## Addendum (2026-12-03): the Forge section (depth phase J)

**Built (FEAT-0162 to FEAT-0166): each sub-section's *As built*
paragraph says where the code differs from the design above it or
sharpens it.**
The programme's row (`docs/10-depth-programme.md`, phase J): pull / merge
requests, issues and the CI status of the current branch's head, for a
repository on GitHub, GitLab or Forgejo / Gitea, in the Git activity.
Repository listing, the Files view and clone are already in (FEAT-0100
to FEAT-0102).

### Which repositories have one

A saved repository whose entry names a **Git credential** (§2.2) of kind
`github`, `gitlab`, `forgejo` or `gitea`, and whose `origin` URL is on
that credential's host. The project's path is read from the remote URL -
`https://host/owner/repo(.git)`, `git@host:owner/repo.git`,
`ssh://git@host[:port]/owner/repo.git`; a GitLab path keeps its
subgroups (`group/sub/repo`). A repository with no credential, a
credential of another kind (Bitbucket, Azure DevOps, Generic) or an
origin on another host has no Forge section: nothing is drawn that could
not be filled.

### The client — `tool_git::forge`

On `hs_core::service_http::Http`, with the API base `hosts::api_base`
already gives (github.com's own API host, `/api/v3` on GitHub
Enterprise, the base URL of a self-hosted GitLab or Forgejo) and the
token `auth::resolve` reads from the vault, sent as a bearer header. One
enum over the three hosts and no trait: the hosts differ in paths and
field names, not in shape. Requests run on the runtime; nothing is
cached on disk, and the token reaches no log line and no URL.

| | GitHub | GitLab | Forgejo / Gitea |
|---|---|---|---|
| Pull requests | `GET /repos/{o}/{r}/pulls?state=…` | `GET /api/v4/projects/{path}/merge_requests?state=…` | `GET /api/v1/repos/{o}/{r}/pulls?state=…` |
| Create one | `POST /repos/{o}/{r}/pulls` | `POST …/merge_requests` | `POST …/pulls` |
| Issues | `GET /repos/{o}/{r}/issues?state=…` (pull requests dropped) | `GET …/issues?state=…` | `GET …/issues?state=…&type=issues` |
| Create one | `POST /repos/{o}/{r}/issues` | `POST …/issues` | `POST …/issues` |
| Labels | `GET /repos/{o}/{r}/labels` | `GET …/labels` | `GET …/labels` |
| Checks of a commit | `GET …/commits/{sha}/check-runs` and `…/commits/{sha}/status` | `GET …/pipelines?sha={sha}` then `…/pipelines/{id}/jobs` | `GET …/commits/{sha}/status` |
| Default branch | `GET /repos/{o}/{r}` | `GET …/projects/{path}` | `GET …/repos/{o}/{r}` |

The shared types: `PullRequest` (number, title, author, head branch and
whether it is a fork's, base branch, open / draft / merged / closed,
updated, web address), `Issue` (number, title, author, labels, comments,
state, updated, web address) and `Check` (name, state - pending,
running, success, warning, failed, cancelled, skipped - a detail line,
web address). A list is read 50 at a time with **Load More**.

*As built (FEAT-0162, 2026-12-03):* `tool_git::forge` - `place_of` (the
credential's kind and the origin's host and path; the port is not
compared, since a host's SSH port is never its HTTPS one, and a forge
served below a path keeps that path out of the project), `Forge` with
`pulls`, `issues`, `labels`, `default_branch`, `checks`, `create_pull`
and `create_issue`, and `combined` for the one state a commit's checks
add up to (failed, else running, else pending, else cancelled, else
warning, else success; skipped only when every check was). The token is
a bearer
header on GitHub and GitLab and `Authorization: token` on Forgejo and
Gitea, as their APIs document. GitLab's Closed list asks for merged and
closed both, because GitLab's "closed" leaves the merged ones out and
the other two hosts count them in. A label has its id beside its name,
because Forgejo's create takes ids where the others take names. A
Forgejo pull request whose title starts `WIP:` or `Draft:` is a draft
when the server does not say so itself.

*After the review of 2026-12-03:* a check has a seventh state,
**warning** - ended, and neither a pass nor a failure: Forgejo's
`warning` status, and a GitLab job that failed where failing is allowed
("passed with warnings"). It is drawn in the warning colour with its own
word and adds up over a success and under everything worse or
unfinished. `place_of` refuses a path that is not names - a `.` or `..`
part, an empty one, or one holding `?`, `#`, `%` or white space - and
the client percent-encodes owner and repository each as one segment of
the address, so nothing in a remote URL can point the API somewhere
else. On GitHub the check runs and the statuses are read apart: a token
that may read one and not the other shows what answered, and the read
is refused only when both were.

### The tree

A **Forge** section under Stashes and Submodules, its head with
**Refresh**, and three rows that open in the centre column as File
Status and History do:

- **Pull Requests** (**Merge Requests** on GitLab) with the count of open
  ones;
- **Issues** with the count of open ones;
- **Checks** with a dot for the head commit's combined state (green
  success, red failed, amber pending or running, muted none).

The section has its loading state, and its error state is one line with
the server's refusal ("the server refused the credentials (401)") and
**Open Settings**. The current branch's row in Branches wears the same
dot as Checks.

*As built (FEAT-0163, 2026-12-03):* `tool_git::forge_view::ForgeView`
holds one tab's forge state and `tree::forge_section` draws it, under
Stashes - the tree has no Submodules section. The three rows are an
item-kind column as the Workspace rows are (a 20 px glyph in the kind's
colour; no Material picture is bundled for these kinds), the count at
the row's right edge; a full first page reads `50+`. Refresh is an icon
with a tooltip on the section's head, drawn muted while a read is on its
way. The place is worked out when the credential or the origin changes,
never per frame. The error state is the section's when both lists were
refused, or the vault is locked: the refusal on one line, cut with an
ellipsis and whole in its tooltip, and **Open Settings** (Settings → Git
→ credentials) under it; a list refused on its own (issues turned off)
keeps its row without a count and says why in its view. Cancelled and
skipped checks draw the muted dot, as none do. A view opened from the
section takes the centre and the right column both, having no diff
beside it; in a repository with no forge it says what gives one. A head
commit no remote-tracking branch holds was never pushed: it is not
asked about, and has no checks.

*After the review of 2026-12-03:* a refused read of the checks is not
"nothing ran": the Checks row and the current branch's row wear the
warning mark in place of the dot, and their tooltip is the refusal.
Before the first answer for a head the dot is the muted one and the
tooltip says the checks are being read. The current branch's row says
its dot in words too, under the commit's subject. The tree's column is
never dragged narrower than the width that shows every Forge row's
label whole beside its count or dot (`Tree::forge_min_width`, measured
when the language, the forge, a count or the font changes).

### Pull requests

A `DataTable`: **#**, **Title**, **Author**, **Branches** (`head →
base`), **State**, **Updated**; a State dropdown (Open, Closed, All) and
a filter field over the rows read. The view's toolbar has **Create Pull
Request** and **Refresh**. A row's right-click menu, each item with its
glyph: **Open in Browser**, **Check Out**, **Copy Link**.

- **Open in Browser** hands the pull request's web address to the
  Browser activity (`OpenRequest::Url`).
- **Check Out** fetches the head and switches to it, as an operation
  of the pane, one at a time, like Fetch: a branch of the same
  repository is fetched from `origin` and checked out as a local
  branch tracking it; a fork's is
  fetched through the host's own ref - `pull/<n>/head` into `pr-<n>`
  (GitHub, Forgejo, Gitea), `merge-requests/<n>/head` into `mr-<n>`
  (GitLab). When the work tree has changes the checkout would overwrite,
  git's own refusal is the sentence shown; nothing is stashed or
  discarded on the user's behalf.
- **Create Pull Request** opens an inline panel, as the toolbar's verbs
  do: **Title** (the branch's last commit subject to start with),
  **Description** (several lines), **Base** (a `form::pick_field` of the
  remote's branches, the repository's default branch chosen) and
  **Draft**. The head is the current branch. Create is disabled, with
  the reason under it, when the branch is the base or has not been
  pushed to `origin` - the remote has no branch of its name. Draft is
  the host's own flag on GitHub, the
  `Draft:` title prefix on GitLab and the `WIP:` one on Forgejo and
  Gitea (their default work-in-progress prefix). The answer is a toast
  with the new number and the list read again.
- **A create panel and its list scroll together.** The list under an
  open panel takes the height the panel leaves and never less than its
  filter row, its header and three rows; where the pane is too short for
  both (the smallest window) the view scrolls, so a row is never cut off
  at the pane's edge. The same holds for Create Issue (BUG-0156).

*As built (FEAT-0164, 2026-12-03):* `tool_git::forge_lists` - the list
(`List`, a page of 50 at a time by state), the table, the filter and a
row's menu are written once for this view and Issues. The view's
toolbar has **Refresh** then **Create Pull Request** (**Create Merge
Request** on GitLab); under its rule, on one row that wraps, the
**State** dropdown, the filter over the rows read and **Load More**,
which is disabled when the last page was not full. Open is green, a
draft muted, merged in the accent and closed red. A double-click opens
the row in the Browser, as its menu's first item does. Listing Closed
or All reads the open first page beside it, so the tree's count stays
the count of open ones.

**Check Out** is an operation of the pane as Fetch and Pull are - on
the blocking pool, one at a time, the credential handed to git through
the same helper file; like them it is not a Job and has no cancel.
`forge_lists::checkout_plan` names what is
fetched: a branch of the same repository as
`+refs/heads/<head>:refs/remotes/<remote>/<head>`, then a local branch
created from it and tracking it, or switched to when it is there
already; a fork's head as `refs/pull/<n>/head:refs/heads/pr-<n>` on
GitHub, Forgejo and Gitea and `refs/merge-requests/<n>/head:
refs/heads/mr-<n>` on GitLab, with no `+`, so a `pr-<n>` with commits
of its own is refused by git rather than overwritten (and so is a
fetch into the `pr-<n>` that is checked out). `hs_git::write::
fetch_ref_env` is new for the one-refspec fetch. The remote is the one
whose address the Forge section was worked out from. A head branch's
name is the server's text and reaches a git command line: one git
would not take as a branch name is refused in words before git is
run. The item is disabled while another operation runs.

**Create Pull Request** opens under the toolbar: Title, Base and
Draft in a form grid, Description under it, the line saying where it
will be created, then Create and Cancel with the reason under them
while Create is disabled - a detached HEAD, no base, the branch is
the base, the branch is not on the remote, no title, in that order.
The base is offered the repository's default branch once, when the
forge has said which it is; it is asked for the first time the panel
opens. A branch counts as pushed when the remote has a branch of its
name, not when it has its latest commit, and the reason under a
disabled Create says so. A refused create keeps the panel and what was
written.

*After the review of 2026-12-03:* a row's menu is the row's own context
menu (`DataTable::show_with_menu`, new in `hs_ui::table`), as every
other menu of the activity is; the hand-made popup of the first cut is
gone. GitLab's Closed list is two lists, merged and closed, read page
by page: after **Load More** all the rows read are put newest change
first again, so a second page of one never sits under older rows of
the other; a page there can hold up to 100 rows, and there may be more
while either list had a full page.

### Issues

A `DataTable`: **#**, **Title**, **Author**, **Labels**, **Comments**,
**Updated**; the same State dropdown and filter; **Open in Browser** and
**Copy Link** on a row; **Create Issue** with **Title**, **Description**
and **Labels** (a `pick_field` from the repository's labels, one per
pick). Issues are listed and created here; editing, commenting and
transitions are the Tracker activity's (`docs/tools/tracker.md`), which
reads the same hosts.

*As built (FEAT-0165, 2026-12-03):* `forge_lists::issues_view`, on the
list, table, filter and row menu the Pull Requests view uses. The
table has a **State** column as well (Open green, Closed muted), which
Closed and All need; the labels are one cell, and the filter reads it.
**Labels** is `form::multi_pick_field_width` - the field for a list of
values, one per pick: the names picked, with the repository's labels
behind the caret, a plain field while the forge has listed none. They
are asked for the first time the panel opens. Each name picked is sent
as the repository's label of that name; a name it does not have goes
by name on GitHub and GitLab, which take names, and on Forgejo and
Gitea, which take ids, is the reason under a disabled Create. An issue
is onto no branch, so only a protected remote asks before the create.
A row's menu has **Open in Browser** and **Copy Link**; a
double-click opens it. `git.forge.create_issue` opens the view with
its panel.

### Checks

For the current branch's head commit, named in the view's head (short
hash and subject): a `DataTable` of **Name**, **State** (the word in its
colour), **Detail** (the host's description or duration) with **Open
Log in Browser** on each row. GitHub's check runs and commit statuses
are shown together; GitLab shows the newest pipeline for the commit and
its jobs; Forgejo and Gitea show the commit's statuses. The empty state:
"No checks have run for this commit."

*As built (FEAT-0166, 2026-12-03):* `ForgeView::checks_ui`. Under the
view's title its toolbar has **Refresh** and **Open Log in Browser**,
which opens the selected check's log and is disabled, with a tooltip
saying why, while no check with a log is selected; then a rule, the
head's line - what the checks add up to as the dot and the word, the
short hash, the subject - and the table. A check's log also opens on a
double-click of its row, and from the row's right-click menu, which
has **Open Log in Browser** and **Copy Link**, both disabled for a
check the server gave no address for. Only an `http` or `https`
address is opened or copied: the address is the server's text. The
rows are built once per answer, not per frame, and the selection
follows its check by name when a poll replaces them. A head that was
never pushed says "This commit has not been pushed, so nothing has run
for it yet." under the table's header in place of the empty state's
sentence, and a repository with no commit has no table. A refusal is
the sentence with **Open Settings**, the head still named above it.
Forgejo's `warning` status has ended and is not a failure: it had been
read as pending and would have been polled for ever. It is the state
**Warning** (see the client's note above), in the warning colour. The
row's menu is its own context menu, as in the two lists.

### When it is read

When the repository's tab is first shown, on **Refresh**, after a push
that succeeded and when the head is another commit (a checkout, a pull,
a commit) - the head moved, so Checks is read again and then polled
while a check is pending or running and the tab is in front: every 15
seconds while the checks are changing and for ten minutes after their
last change, every 60 seconds after that, and not at all once an hour
has passed without a change - a check that never ends is not asked
about for ever. Refresh, a push or a new head starts the watch again;
it stops when all have ended. Nothing is read for a tab that is not in
front.

*As built (FEAT-0163, 2026-12-03):* the view has no timer of its own.
`ForgeView::tick` runs from the repository pane's `ui`, which the shell
calls only for the tab in front (in a host tab, the inner tab in
front), so "in front" is "being drawn"; the pane's own four-second
refresh frame is what notices a poll that is due, so a poll comes 15 to
19 seconds after the last answer. A push that succeeded - the toolbar's
Push, a branch's Push in the tree, Push After Commit - reads everything
again; a push made in a terminal is not seen until Refresh. Because a
CI registers its first check a moment after the push, a head with no
checks is asked again every 15 seconds for two minutes after a push,
then left. A refused read ends the poll until Refresh. The activity's
own Refresh (`git.refresh`) reads the repository, not the forge.

*After the review of 2026-12-03:* the pane hands the forge view the
head its status reads (`forge_view::Seen`); when it is not the commit
the checks were read for, they are dropped at once - the old dot is
never shown for the new head - and read again, once per change of
head. The poll's pace is `forge_view::poll_every`: 15 s, then 60 s
from ten minutes after the last change, then nothing after an hour;
a read that was asked for begins the count again. One HTTP client is
built for a place and its credential and kept (`forge_view::Client`),
not one per read; Refresh builds it again, so a token changed in
Settings is taken up. The two git commands that read the head run
with a checks read and at no other time. A read the locked vault
refused is asked again when the vault is unlocked (`Event::
VaultUnlocked`), the next time the tab is in front. A push still
running is not forgotten when a second verb is refused meanwhile.

### Guards

Creating a pull request or an issue writes to the server, never to the
repository; each is behind its own panel's button and says where it
will be created (`owner/repo` on the host). Check Out is a checkout like
any other and keeps that verb's guards. Nothing here merges, closes,
deletes or force-pushes.

*As built (FEAT-0164, 2026-12-03):* the Git activity has no protected
environment of its own - a repository is not tied to one - and guards
its writes by the protected patterns of Settings -> Git, as a push
does. A create is a new write and is put behind the same guard
(`forge_view::guarded_target`): when the base branch or the remote's
address matches a pattern, the pane's confirmation bar asks first and
names what matched. One create runs at a time.

### Commands

`git.forge.refresh`, `git.forge.pull_requests`, `git.forge.issues`,
`git.forge.checks`, `git.forge.create_pull_request` and
`git.forge.create_issue`, each in the palette and each rebindable, with
free default chords chosen when they are built.

*As built (FEAT-0163, 2026-12-03):* `git.forge.refresh`,
`git.forge.pull_requests`, `git.forge.issues` and `git.forge.checks` are
in the palette of a repository that has a forge and of no other, the
second titled Merge Requests on GitLab. Like the activity's other
commands they name no shortcut action yet, so they have no default
chord: that part is still to be built.
`git.forge.create_pull_request` (FEAT-0164) opens the Pull Requests
view with its create panel, titled for merge requests on GitLab, and
`git.forge.create_issue` (FEAT-0165) the Issues view with its.
`git.forge.open_log` and `git.forge.copy_link` act on the row selected
in the forge view in front - a check, a pull request or an issue - and
do nothing when none is, or when it has no web address.

### Testing

A mock server in the crate's tests (the Tracker's `tests/mock.rs`
pattern) with each host's recorded answers into the shared types - the
three lists, the two creates with the body each host wants, a fork's
head, the combined check state, a 401 - and the remote-URL parser on
every URL form. Live against the bench Forgejo (`HS_FORGEJO`: the
`demo` repository - list, create an issue and a pull request, a
commit's statuses). GitHub and GitLab are verified from recorded
answers only: there is no token for them here and the owner keeps
writes local.

### Not in this phase

Reviewing, commenting on, merging or closing a pull request; editing an
issue; the CI log inside the app (the Automation activity reads runs
and logs); linking issue numbers in commit messages
([git.md](git.md) §11); Bitbucket and Azure DevOps.

## Addendum (2026-12-29): large changes (BUG-0219)

A diff and both lists of changed files draw only the rows on screen, and the
pane shares the status and the diff with the task that read them instead of
copying them.

## Addendum (2026-12-31): bisect (FEAT-0255)

A guided search for the commit that broke something, over `git bisect`.

- **Start:** the toolbar's Bisect panel (`git.bisect`), or *Bisect from Here*
  on a commit in History. It takes the last known good commit and the known
  bad one (empty: HEAD), typed or picked from the tags and branches. It is
  refused while files Git tracks are changed, since each step checks another
  commit out over them, and while a merge, rebase or cherry-pick is under
  way. A name that is no commit, or a good commit that is not before the bad
  one, begins nothing.
- **The bar** under the toolbar shows the commit to try, how many are left
  and how many tries that is at the most, with **Good**, **Bad**, **Skip**
  and **Stop Bisect**. At the end it names the first bad commit, with its
  author, date and Copy Commit Hash; when only skipped commits are left it
  lists those it can be.
- **Stop** checks out what was checked out before. While the search is not
  over it asks first, for what was marked is forgotten.
- **Nothing is kept by the app:** what is shown is read from Git's own files
  and refs (`BISECT_START`, `BISECT_TERMS`, `refs/bisect/*`) at each refresh.
  So a search is picked up again after the app was closed, and so is one that
  was begun on the command line, with words of its own too (`--term-old`).
- **Keys** while a Git tab is in front: Ctrl+Alt+B start, Ctrl+Alt+G good,
  Ctrl+Alt+N bad, Ctrl+Alt+K skip, Ctrl+Alt+Shift+B stop.
- Not there: running a script at each step (`git bisect run`).

## Addendum (2026-12-31): a repository's own filter commands (BUG-0221)

A repository whose own config names `filter.*` commands shows a bar over
its changes until it is trusted: the commands are off, reading works, and
the verbs that write through a filter wait. **Review Commands** shows
them; **Trust Repository** turns them on for that folder. The Editor's
Commit column shows the same bar. The rule is in docs/06-security.md.

Since BUG-0232 the same bar and question cover the repository's hooks and
the other commands its config names (ssh, credential helpers, signing,
merge and diff drivers); until the answer only reading works.
