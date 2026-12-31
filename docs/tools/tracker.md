# Tool spec — Tracker

**Crate:** `tool-tracker` · **Status:** implemented · **Last updated:** 2026-10-31 ·
**Phase:** N of [docs/10-depth-programme.md](../10-depth-programme.md) ·
**Ledger:** `FEAT-0085` to `FEAT-0091` ·
**Decisions:** [ADR-029](../08-decisions.md)

## 1. Purpose

Read and work the team's tickets and pages without leaving the workspace:
find the issues a query names, read one with its comments, change its status
through the tracker's own workflow, edit its fields, answer it, file a new
one - and read and edit a Confluence page.

It is **not** a project administration console. It does not create
projects, edit workflows, schemes, custom field definitions, boards or
permissions, and it does not replace the tracker's own UI for those.

## 2. User stories

- As a developer, I want the issues assigned to me across Jira and GitLab in
  one place, so I start the day from one list.
- As a developer, I want to move a ticket to *In Review* the way the
  project's workflow allows, without opening the browser.
- As a support engineer, I want to read a ticket's comments and answer it.
- As a lead, I want to file a bug with its priority and labels from here.
- As a writer, I want to read a Confluence page as Markdown, edit it and
  publish it back.
- As anyone, I want the assistant to summarise a long ticket and draft a
  reply I review before sending.

## 3. Layout

The connection-per-tab shape of the Queue and Automation activities.

- **Dashboard** (the permanent home tab), through `hs_ui::dashboard`: the
  band; the summaries *Trackers*, *Assigned to Me*, *Due This Week*,
  *Open Tabs*; Start Here with **Add Tracker**; **Saved Trackers**; Open
  Here. Figures come from the trackers open in tabs.
- **Sidebar**: the saved trackers, one list, each with its product's mark,
  name and address; the grip to reorder.
- **A tab per tracker**: the header band, the toolbar (`hs_ui::toolbar`, the
  AI assistant hard right), a **projects column** and two panes:
  - the projects column (FEAT-0122, 2026-11-20): a resizable left column,
    hidden and shown from the toolbar's first item (*Projects*,
    `Ctrl+Alt+Shift+J`), with a filter field, **All Projects** and every
    project the server lists (Redmine `/projects.json`, Jira `/project`).
    Picking one runs the list for it through the search builder. The
    forges list none: their connection names one repository or project;
  - left: a **query bar** in the tracker's own language (JQL for Jira,
    Redmine's filters, GitHub / GitLab / Forgejo search syntax) with saved
    queries, then the **Search Builder** (FEAT-0124, Redmine and Jira,
    `Ctrl+Alt+Shift+F`): Status (open, closed, all, then the server's
    statuses), Assignee and Author (me, then the project's members or
    assignable users), Type, Priority and Text, each a `pick_field` from
    the server; **Build and Search** writes the kind's own query into the
    bar - Redmine's words (`author:` and `priority:` added), or JQL - and
    runs it; then a `DataTable` of **items** - key, summary, status,
    assignee, priority, updated;
  - right: the selected **item** - its fields, the description rendered as
    Markdown, attachments (names, open in the Browser), links, its
    **Parent** and its **Sub-Tickets** (FEAT-0123: Redmine's `children`,
    nested ones indented; Jira's `subtasks`), each opening its own page,
    comments - with **Edit**, **Transition**, **Comment** and **Open in
    Browser**.
- **Confluence** tabs show a **space → page tree** on the left instead of the
  items table, and the page on the right, rendered from its storage format
  to Markdown, with **Edit** (Markdown, converted back on publish).
- **New Item** opens a form of the project's fields.
- `hs_ui::env_banner` and read-only on a protected environment (§6).
- **Settings → Tracker**: kind buttons, list left, form right; the limits of §7.

## 4. Kinds

| | Jira | Redmine | GitHub Issues | GitLab Issues | Forgejo Issues | Confluence |
|---|---|---|---|---|---|---|
| Connection is | a site (Cloud or Data Center) | a Redmine URL | a repository on github.com or GHE | a project on a GitLab URL | a repository on a Forgejo / Gitea URL | a site (Cloud or Data Center) |
| Query | JQL | project, status, assignee, tracker filters and full text | GitHub search syntax (`is:open label:bug`) | GitLab issue filters and search | Forgejo issue filters and search | CQL, or browse spaces |
| Item text | Atlassian Document Format (Cloud) or wiki markup (DC) → Markdown | Textile or Markdown | Markdown | Markdown | Markdown | storage format (XHTML) → Markdown |
| Status change | the issue's transitions | any status the role may set | open / closed | open / closed (`state_event`) | open / closed | — |
| Edit | summary, description, assignee, priority, labels, due date | subject, description, assignee, priority, due date | title, body, assignees, labels | title, description, assignees, labels, due date | title, body, assignees, labels, due date | the page's body, as Markdown |
| Comment | yes | yes (a journal note) | yes | yes (a note) | yes | yes (page comment) |
| Create | yes | yes | yes | yes | yes | — (pages: open question) |

Notes per kind:

- **Jira** through REST v3 (Cloud) or v2 (Data Center); the kind's form says
  which. Descriptions in Atlassian Document Format are converted to Markdown
  for reading and back for writing, for the subset ADF and Markdown share
  (paragraphs, headings, lists, code, links, emphasis); a description with
  other nodes is edited as text with a warning before it is overwritten.
- **Redmine** through its REST API (`.json`), API key in
  `X-Redmine-API-Key`.
- **GitHub, GitLab and Forgejo Issues** through the same REST APIs as the
  Automation activity's kinds, with the same credentials.
- **Confluence** through REST v2 (Cloud) or v1 (Data Center). A page is
  converted from its storage format to Markdown and back for the subset the
  two share; a page holding macros or layouts is shown read-only with a
  note, so publishing can never drop content the converter does not know.

## 5. Connections and credentials

Connections live in `hs_core::connections` with the kinds `jira`,
`redmine`, `github-issues`, `gitlab-issues`, `forgejo-issues` and
`confluence`. Fields per kind:

| Kind | Fields |
|---|---|
| jira | site URL, Cloud or Data Center, default project key |
| redmine | URL, default project identifier |
| github-issues | API URL (default `https://api.github.com`), repository `owner/name` |
| gitlab-issues | URL, project |
| forgejo-issues | URL, repository `owner/name` |
| confluence | site URL, Cloud or Data Center, default space key |

**Credentials** through `hs_core::service_auth` (ADR-028), one of
`password`, `token` or `api-key`:

| | password | token | api-key |
|---|---|---|---|
| Jira | Data Center basic | Cloud: email + API token as basic; DC: personal access token as bearer | — |
| Redmine | basic | — | `X-Redmine-API-Key` |
| GitHub Issues | — | bearer | — |
| GitLab Issues | — | bearer | `PRIVATE-TOKEN` |
| Forgejo Issues | basic | `token …` | — |
| Confluence | Data Center basic | as Jira | — |

**An edit reaches an open tab** (BUG-0065): when a profile's connection
(its kind's fields or credential), its environment or its Read-Only flag
changes in Settings, every open tab on it reconnects and Allow Writes locks
again. Saving or deleting a query from the tab, renaming or pinning the
profile leaves the session as it is.

## 6. Guards

- **Transition**, **Edit**, **Comment** and **Create** are writes. On a
  protected environment the tab is read-only: the controls are disabled with
  the reason, and the driver refuses them as well.
- **Allow Writes asks first** (CR-0111). On a protected environment the
  toolbar's unlock opens a question that names the environment and says
  what it allows. Only its **Allow Writes** unlocks them for the tab (the session reconnects
  without its read-only flag); Cancel leaves
  it read-only. A question still open when the tab's environment changes
  is dropped, because it named another one, and the question is drawn
  whatever the connection's state, as the button is. A read-only profile
  has no unlock.
- **Edit** shows what changes, field by field, before it is sent; **Publish**
  of a Confluence page shows the page's diff first.
- Nothing is sent from the assistant: it drafts, the user sends.

## 7. Work and progress

- A query reads at most 100 items a page, with **More** for the next page;
  the open tab re-reads its query every 60 s while it is visible.
- An item is read when it is selected; its comments up to 200.
- A server that has not answered in 15 s is reported, not waited on.

## 8. Implementation notes

- `crates/tools/tool-tracker/`, depending on `hs-core` and `hs-ui` only, with
  `src/driver.rs` (the trait: `search`, `item`, `comments`, `transitions`,
  `transition`, `edit`, `comment`, `create`, `fields`; and for Confluence
  `spaces`, `pages`, `page`, `publish`), one module per kind, a `Guarded`
  wrapper, and `src/markup.rs` for the ADF, Jira wiki, Textile and
  Confluence storage conversions.
- The HTTP plumbing (`Http`, refusals in words) is shared with
  `tool-automation` through `hs-core` rather than copied (ADR-029).
- Registered after Automation in the rail, under **Infra**.
- The assistant (ADR-019, review-only) is told the selected item and its
  comments, with **Summarise This Ticket**, **Draft a Reply** and **Suggest a
  Status**; a reply it drafts can be put in the comment box, never sent by it.

## 9. Keyboard

| Command | Id | Default |
|---|---|---|
| Tracker: Refresh | `tracker.refresh` | F5 (`run.alt`) |
| Tracker: Search… | `tracker.search` | Ctrl+Alt+F |
| Tracker: New Item… | `tracker.new` | Ctrl+Alt+N |
| Tracker: Change Status… | `tracker.transition` | Ctrl+Alt+T |
| Tracker: Start Work… | `tracker.start` | Ctrl+Alt+S |
| Tracker: Comment… | `tracker.comment` | — |
| Tracker: Open in Browser | `tracker.browser` | — |
| Tracker: Add Tracker | `tracker.add` | — |
| Toggle AI Assistant | `tracker.ai` | — |

## 10. Open questions

1. **YouTrack** and **Azure Boards**: later kinds.
2. Creating **Confluence pages** (and moving them in the tree).
3. **Attachments** upload.
4. **Notifications / mentions** ("unread mentions" on the dashboard needs
   each tracker's notification API).

## What is implemented (2026-10-31)

All six kinds as §3-§9 describe. Checked on screen and by `tests/live.rs`
against a Redmine 6 container (filter, read, change status through the
workflow's allowed statuses, edit with the field review, comment, create,
the API key kept in the vault) and the Forgejo 11 container (create,
comment, close, reopen), and read-only against public projects on
github.com and gitlab.com. Jira and Confluence need an Atlassian licence key
and could not run here, and the owner kept writes off GitHub and GitLab:
those calls are tested in `tests/mock.rs` against a mock server whose answers
are written from each API's reference, not captured from a server. Where the
build differs from the text above:

- The driver trait folds `comments` into `item` (an item is always read
  with its comments) and adds `mine_query`, the query the dashboard's
  *Assigned to Me* counts; *Due This Week* counts the items listed in open
  tabs.
- **Redmine** has no search language: the query bar takes `project:`,
  `status:` (`open`, `closed`, `all` or a status name), `assignee:` (`me` or
  an id) and `tracker:`, and searches the rest in the subject. An assignee
  is set as `me` or a user id. Redmine 6 writes CommonMark by default, so
  the profile says whether the site writes **Textile** instead; only then is
  text converted.
- **Forgejo and GitLab** take the same words (`is:open`, `label:`,
  `assignee:`), since neither has a search language either.
- **gitlab.com** serves a public issue anonymously but not its notes; the
  issue opens and says a token is needed for the comments.
- **Jira Cloud** pages its search by token (`/search/jql`); Data Center by
  offset. A description converted from ADF or wiki markup that dropped
  anything says what (`Shown as Markdown without: panel, mention`), and
  Edit repeats it before a new description is saved over it.
- **Confluence**: Browse (a space and its page tree) or Search (CQL); Edit
  is offered only on a page the converter can keep whole, and Publish shows
  the line diff and sends the next version number.
- Saved queries are kept in the profile (`queries`), so every tab of that
  tracker shares them.
- Kind icons are the products' own marks from the bundled Nerd Font where
  Phosphor does not shadow them (CR-0024); Redmine has no mark and takes a
  bug.

## Addendum (2026-11-05): the spacing pass (CR-0033)

The item list breathes by `hs_ui::form::PANE_GAP`: under the header rule
before the query row, between the query row and the item count, between
the count and the filter row, and under the filter row. The item pane is
ruled into its sections - the key and summary header with its chips, the
field table, the description, the comments, the comment form - with a
rule and the gap between each. The Edit and New Item forms keep the gap
between their field grid and the description editor.

## Addendum (2026-11-05): fields the server fills (FEAT-0095)

- **Edit:** Assignee and Priority are `hs_ui::form::pick_field`s - a text
  field with the server's list behind a caret. Opening Edit asks the driver
  for the create form of the profile's project (`Cmd::Fields`), and
  `CreateForm` now carries `assignees`: Redmine's project members
  (`/projects/{id}/memberships.json`, users only, name → id kept so a picked
  name resolves without a second call), Jira's assignable users
  (`/user/assignable/search?project=`). A server that gives no list, or
  cannot be reached, leaves the field free text, so nothing is lost offline.
  Due Date is `hs_ui::datefield::date_field`: the ISO text with a calendar
  beside it; a picked day is written as `YYYY-MM-DD`, which is what Redmine,
  Jira and GitLab take and give.
- **New Item:** Type and Priority were already the server's lists; unchanged.
- **Change Status:** the item's summary, status and assignee in a key/value
  table, a rule, then **Move To** as a list of rows in a well (the current
  status shown selected and disabled), the read-only reason as a hint, and
  Cancel hard right - the shape of the other form panes.

## Addendum (2026-12-31): Start Work (FEAT-0256)

From an item, in one step: a branch named after it, its status moved, its
project opened. **Start Work** on the toolbar (`tracker.start`, Ctrl+Alt+S)
opens a form in the item's place, not offered for Confluence pages.

- **Branch:** suggested from the key and the summary (`42-fix-the-login`,
  `OPS-12-rotate-the-keys`), at most 60 characters, letters, digits and
  dashes only; it can be changed, and Git judges what was typed.
- **Repository:** the Editor's projects and the Git activity's repositories.
  The tab remembers the one used last; with one saved it is chosen already.
- **Move To:** the statuses the tracker offers for the item, the same list
  as Change Status. One that says work has begun ("In Progress", "Doing")
  is chosen beforehand; else the status is left as it is.
- **Open Project:** the folder in the Editor.
- **Order:** the branch is made first, from what is checked out; one that is
  there already is switched to. When Git refuses (changes a switch would
  lose, no repository) its reason is shown, the form stays, and nothing else
  is done. A status the server refuses to move is said and leaves the branch.
- **Read-only** connections and protected environments refuse the status, as
  Change Status does, and it is asked again after the branch was made. The
  branch itself is local and is not refused.
- The Tracker does not know Git: the shell hands it
  `hs_core::branches::Branches` through `Services`, which the Git activity
  implements (ADR-004). The branch is recorded in the audit log.
