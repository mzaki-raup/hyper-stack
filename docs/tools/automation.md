# Tool spec — Automation

**Crate:** `tool-automation` · **Status:** implemented · **Last updated:** 2026-10-31 ·
**Phase:** K of [docs/10-depth-programme.md](../10-depth-programme.md) ·
**Ledger:** `FEAT-0077` to `FEAT-0083` ·
**Decisions:** [ADR-028](../08-decisions.md)

## 1. Purpose

See what the team's build servers and configuration-management tools are
doing, and do the few things a developer reaches for between commits:
start a build with its parameters, stop one that went wrong, read why it
failed.

It is **not** a CI administration console. It does not create or edit jobs,
pipelines, workflows, job templates, agents, runners or credentials on the
server, and it does not replace the server's own UI for that.

## 2. User stories

- As a developer, I want to see that the `deploy-staging` job failed ten
  minutes ago and read the end of its log, without opening the Jenkins UI.
- As a developer, I want to start a build of my branch with the parameters
  the job asks for, and watch it run.
- As an on-call engineer, I want to stop a pipeline that is deploying the wrong
  thing, and I want the app to stop me doing that on production by accident.
- As a developer, I want the assistant to read a failed log with me and say
  what most likely broke.

## 3. Layout

The connection-per-tab shape of the Queue and Redis activities.

- **Dashboard** (the permanent home tab), through `hs_ui::dashboard`: the
  band; the summaries *Servers*, *Running*, *Failed Today*, *Open Tabs*;
  Start Here with **Add Server**; **Saved Servers** (a grid, each with its
  kind's icon); Open Here. Figures come from the servers open in tabs; a
  server that is not open contributes nothing.
- **Sidebar**: the saved servers of every kind, one list, each row its kind's
  icon, name and address; the grip to reorder (`hs_ui::reorder`).
- **A tab per server**: the header band (name, kind, server version, the
  environment), the toolbar (`hs_ui::toolbar`, the AI assistant hard right),
  a **projects column** and two panes:
  - the projects column (FEAT-0121, 2026-11-20): a resizable left column,
    hidden and shown from the toolbar's first item (*Projects*, palette
    *Show or Hide Projects*, `Ctrl+Alt+J`), with a filter field, **All
    Projects** and each project with its job count — a Jenkins folder
    path ("(Top Level)" for jobs in none), a TeamCity project, an AWX
    project, the connection's GitHub / Forgejo repository or GitLab
    project. Picking one narrows the jobs list and drops the project from
    the job names; Puppet nodes have none;
  - left: the server's **jobs** as a `hs_ui::table::DataTable` — Jenkins jobs,
    TeamCity build configurations, workflows, GitLab projects' pipelines,
    and AWX job templates — with the last run's status, when, how
    long and who, and a filter box;
  - right: the selected job's **detail** in tabs: *Runs* (the recent runs
    with status, number, branch or ref, started, duration, who), *Log* (the
    selected run's log, followed while it runs), *Parameters* (what Run asks
    for), and *Queue* where the kind has one.
- `hs_ui::env_banner` across a tab whose server belongs to a protected
  environment; the tab is then read-only (§6).
- **Settings → Automation**: the saved servers, kind buttons across the top,
  list left and form right, like Settings → Queue; and the limits of §7.

## 4. Kinds

One `Driver` per kind behind one trait (§8). What each shows and does:

| | Jenkins | TeamCity | GitHub Actions | GitLab CI | Forgejo Actions | AWX / Automation Platform | Puppet |
|---|---|---|---|---|---|---|---|
| Server is | a Jenkins URL | a TeamCity URL | a repository (`owner/name`) on github.com or GHE | a project (`group/name` or id) on a GitLab URL | a repository on a Forgejo / Gitea URL | an AWX URL | a PuppetDB URL, and optionally a Puppet Enterprise orchestrator URL |
| A job is | a job (folders flattened to `folder/job`) | a build configuration | a workflow | the project's pipelines, by ref | a workflow | a job template | a node |
| Runs | builds | builds | workflow runs | pipelines | runs | jobs | the node's reports |
| Run (trigger) | `build` / `buildWithParameters` | `buildQueue` with properties | `workflow_dispatch` with inputs | create a pipeline on a ref with variables | `workflow_dispatch` with inputs | `launch` with extra vars | orchestrator `deploy` of the node (environment, noop); only with an orchestrator URL |
| Cancel | stop | cancel | cancel | cancel | cancel | cancel | — (a report is over) |
| Log | progressive text | build log | a run's job logs | a job's trace | a run's job logs | stdout | the report's log lines |
| Queue | yes | yes | — | — | — | — | — |

Notes per kind:

- **Jenkins** is read and driven through its JSON API. A job with parameters
  is triggered with `buildWithParameters`; one without, with `build`. Jenkins
  answers a trigger with a queue item, not a build number (the toast names
  it); the build appears in Runs on the next read, once Jenkins' quiet period
  is over. A username and API token are sent as
  HTTP basic, which Jenkins exempts from the CSRF crumb; a password is sent
  with a crumb fetched first.
- **TeamCity** through its REST API (`/app/rest`), JSON. An older server
  (9.x) takes HTTP basic only under `/httpAuth` and sends its login page
  from `/app/rest`: when a password login is turned away there, the driver
  asks again under `/httpAuth` and keeps that prefix for the session. Its
  REST API has no `$locator` in `fields`, so when the jobs list with each
  configuration's last build is refused, the configurations are listed
  without it (the last run shows once a job is opened). Access tokens
  arrived in 2019.1; an older server needs a password, and the form says
  so (FEAT-0119).
- **GitHub Actions** through the REST API. A run's log is per job; the tab
  lists the run's jobs and shows the selected job's log. Only workflows with a
  `workflow_dispatch` trigger can be run; the others say so.
- **GitLab CI** through REST v4. A project's "jobs" in the table are the refs
  that have pipelines (branches and tags), so the table reads like the others;
  a pipeline's log is per job, as for GitHub.
- **Forgejo Actions** through the Forgejo API (`/api/v1/repos/{owner}/{repo}/actions/...`).
  What the API offers depends on the Forgejo version; a call the server does
  not have (404) is reported as such, not as an error in the tab.
- **AWX / Ansible Automation Platform** through `/api/v2`. A template that
  asks for variables on launch shows them as parameters.
- **Puppet** through PuppetDB's query API (`/pdb/query/v4`: `nodes`, a
  node's `reports` newest first, a report's `logs`) and, when the profile
  names one, a Puppet Enterprise orchestrator (`/orchestrator/v1/command/deploy`
  for one node, with the environment and a noop flag). A node's row carries
  its latest report; a failed report is Failure, a noop report Skipped, a
  changed or unchanged one Success. Open-source Puppet has no way to start a
  run from outside the agent, so without an orchestrator URL Run says why it
  is not offered; a report cannot be cancelled. The RBAC token travels as an
  api-key in `X-Authentication` (FEAT-0092, 2026-11-06).

## 5. Connections and credentials

Connections live in `hs_core::connections` with the kinds `jenkins`,
`teamcity`, `github-actions`, `gitlab-ci`, `forgejo-actions`, `awx` and `puppet`, so
they travel with the workspace and take `{{variables}}` from
its environments. Fields per kind:

| Kind | Fields |
|---|---|
| jenkins | URL |
| teamcity | URL |
| github-actions | API URL (default `https://api.github.com`), repository `owner/name` |
| gitlab-ci | URL, project (`group/name` or numeric id) |
| forgejo-actions | URL, repository `owner/name` |
| awx | URL |
| puppet | URL (PuppetDB), orchestrator URL (Puppet Enterprise, optional; kept in the `project` field) |

**Credentials** follow the rule for every newer activity
([.claude/rules/security.md](../../.claude/rules/security.md)): one of
`password`, `token` or `api-key`, the form showing only that kind's fields,
the secret always a `secret:<ulid>`. They are read and applied through the
shared `hs_core::service_auth` (ADR-028), which the Tracker activity uses too.

| | password | token | api-key |
|---|---|---|---|
| Jenkins | basic, with a CSRF crumb | user + API token as basic | — |
| TeamCity | basic (under `/httpAuth` on an older server) | `Authorization: Bearer` (2019.1 and later) | **Browser Session**: `Cookie: TCSESSIONID=…` |
| GitHub Actions | — | `Authorization: Bearer` | — |
| GitLab CI | — | `Authorization: Bearer` | `PRIVATE-TOKEN` (the named header) |
| Forgejo Actions | basic | `Authorization: token …` | — |
| AWX | basic | `Authorization: Bearer` | — |
| Puppet | — | — | `X-Authentication` (a PE RBAC token) |

**A TeamCity behind single sign-on** (FEAT-0120): when TeamCity signs users
in through Keycloak, Microsoft or another identity provider, it never sees
their password and refuses it on its API (a 401 even under `/httpAuth`).
The TeamCity form's third credential, **Browser Session**, takes the
`TCSESSIONID` cookie copied from a browser that is signed in; it is kept in
the vault as an api-key whose header is fixed to `Cookie`, and a bare id is
sent as `TCSESSIONID=…`. It is sent on `/app/rest` and never retried under
`/httpAuth`. When the session ends, TeamCity answers with its login page or
a 401, and the tab says to sign in again and paste a fresh one - on connect
and when it re-reads its jobs. A newer TeamCity wants a CSRF token on writes
made with a session; 9.x does not.

**An edit reaches an open tab** (BUG-0066): when a profile's connection
(its kind's fields or credential), its environment or its Read-Only flag
changes in Settings, every open tab on it reconnects and Allow Writes locks
again. Renaming or pinning the profile leaves the session as it is.

## 6. Guards

- **Run** and **Cancel** are writes. On a protected environment the tab is
  read-only: the controls are disabled with the reason as their tooltip, and
  the driver refuses them as well, so a palette command cannot get round the
  disabled button (docs/06-security.md §3).
- **Allow Writes asks first** (CR-0111). On a protected environment the
  toolbar's unlock opens a question that names the environment and says
  what it allows. Only its **Allow Writes** unlocks Run and Cancel for the tab (the session
  reconnects without its read-only flag); Cancel leaves
  it read-only. A question still open when the tab's environment changes
  is dropped, because it named another one, and the question is drawn
  whatever the connection's state, as the button is. A read-only profile
  has no unlock.
- **Run** always opens its form (the parameters, or a line saying the job has
  none) and is sent only from there; there is no one-click run.
- **Cancel** asks first, naming the run.
- Nothing is triggered except the job the user chose.

## 7. Work and progress

All server I/O runs on the tokio runtime and lands through the bounded
channels drained at frame start; nothing blocks the UI thread.

- The jobs list and its last-run figures are read once per poll, every 10 s
  while the tab is visible (Settings → Automation), never while it is not.
- A running build's log is fetched incrementally every 2 s while the Log pane
  shows it, from the offset already read; a finished one once. At most 5 MB of
  log is kept per run; the beginning is dropped first, and the pane says so.
- **Open in Logs** hands the log read so far to the Logs activity as text, as
  a snapshot (a live stream there would need the Logs activity to depend on
  this one).
- A server that has not answered in 15 s is reported, not waited on.
- Listings are bounded: 500 jobs, 50 runs per job.

## 8. Implementation notes

- `crates/tools/tool-automation/`, depending on `hs-core` and `hs-ui` only.
  `src/driver.rs` holds the trait — `jobs`, `runs`, `parameters`, `trigger`,
  `cancel`, `log`, `queue` — and the shared types (`Job`, `Run`, `RunState`,
  `Param`, `LogChunk`); one module per kind (`jenkins.rs`, `teamcity.rs`,
  `github.rs`, `gitlab.rs`, `forgejo.rs`, `awx.rs`), all over
  `reqwest`. A `Guarded` wrapper refuses writes on a read-only session, as in
  the Queue activity.
- `hs_core::service_auth` (new): the credential fields (`auth`, `user`,
  `secret`, `header`), their resolution against the vault and variables, and
  applying the result to a `reqwest::RequestBuilder` in the scheme a kind asks
  for. The Queue activity keeps its own copy for now (ADR-028).
- Registered in `crates/hyperstack/src/tools/mod.rs::factories()` after
  Containers, under **Infra** (the programme's place).
- The AI assistant (ADR-019, review-only) is told the selected job, its last
  runs and the tail of the selected log, with an **Explain This Failure**
  quick action.

## 9. Keyboard

| Command | Id | Default |
|---|---|---|
| Automation: Refresh | `automation.refresh` | F5 (`run.alt`, tool-local) |
| Automation: Run… | `automation.run` | Ctrl+Alt+R |
| Automation: Cancel Run… | `automation.cancel` | — |
| Automation: Open Log in Logs | `automation.open_log` | Ctrl+Alt+L |
| Automation: Add Server | `automation.add` | — |
| Toggle AI Assistant | `automation.ai` | — |

All rebindable in Settings → Shortcuts. Nothing on Ctrl+C/V/X, Ctrl+Shift+V or
Shift+Insert.

## 10. Open questions

1. **Live log into the Logs activity** needs a log source the Logs activity can
   own without depending on this crate; until then it is a snapshot.
2. **Client-certificate TLS** (Jenkins behind mTLS).
3. **Artifacts** (download a build's artifacts) and **test reports**.
4. **Bamboo, CircleCI, Azure Pipelines, Buildkite, Argo Workflows** as later
   kinds.
5. **Puppet** was deferred on 2026-10-31 and built on 2026-11-06
   (`FEAT-0092`, §4): PuppetDB nodes, reports and logs, a deploy through a
   Puppet Enterprise orchestrator. Tested against a mock server and seen on
   screen against recorded PuppetDB answers (`hs-puppetdb-fake`); no Puppet
   Enterprise runs here.

## What is implemented (2026-10-31)

All six kinds as §3-§9 describe. Checked on screen and by `tests/live.rs`
against a Jenkins 2.528.1 container (parameterised run, the log followed
from its offset, stop with the confirmation, Open in Logs) and a Forgejo 11
container with a host-mode runner (dispatch with inputs, the run picked up),
and read-only against public repositories on github.com and gitlab.com.
TeamCity and AWX could not run here (TeamCity's first start needs its setup
wizard; AWX needs a Kubernetes operator), and the owner kept writes off
GitHub and GitLab: those calls are tested in `tests/mock.rs` against a mock
server whose answers are written from each API's reference, not captured
from a server. Where the build differs from the text above:

- **Forgejo** has no Log tab and no Cancel: its API (11.0) has neither. The
  Queue tab shows the jobs waiting for a runner, and a run appears only once
  a runner has taken it (the API lists tasks, not runs). Double-clicking a
  run therefore opens it in the Browser activity, where Forgejo's own pages
  show the log, and the runs hint says why there is no Log tab — a kind
  without `caps.log` answers the gesture rather than ignoring it
  (BUG-0037).
- **GitHub** serves workflow logs only to a token, even for a public
  repository; an anonymous connection says so once instead of failing per
  job. Anonymous calls are also limited to 60 an hour, which a tab polling
  every 10 s uses up in minutes: a GitHub connection wants a token.
- **Jenkins** console notes (hidden markup in the plain-text log) are taken
  out of what the pane shows.
- A Log pane whose run ends reads the runs again once, so its state and
  Cancel catch up without waiting for the next poll.
- Kind icons are the products' own marks from the bundled Nerd Font where
  Phosphor does not shadow them (CR-0024); TeamCity's does not show, so it
  has a gear.

## Addendum (2026-11-05): the spacing pass (CR-0033)

The job list and the job pane breathe by `hs_ui::form::PANE_GAP`: under
the Jobs title before the filter row (and under the filter row, as every
`DataTable` now does), between the Runs / Log / Run / Queue row and the
job's name, under the name, between the runs table and the selected
run's state line, and in the Log tab between the run's state line and
the log well.

## Addendum (2026-11-05): the ref list and the laid-out log (FEAT-0095)

- **Ref.** The GitHub and Forgejo Run forms list the repository's branches
  (`/repos/{repo}/branches`, up to 100, the default branch first) in a new
  `ParamKind::Pick`: typed *or* chosen, since a tag or a commit is a valid
  ref the list does not carry. A server that will not list them gives an
  empty `Pick`, which `form::pick_field` draws as the plain text field it
  was. GitLab's jobs *are* refs and Jenkins has none, so neither changes.
- **Log.** `logfmt::lines` lays the stream out in steps: this crate's own
  `===== job =====` banners, `##[group]` / `::group::` / `##[section]`
  groups (GitHub, Forgejo), `[Pipeline] { (Stage) }` stages (Jenkins),
  `[command]` / `+ ` / `$ ` command echoes, with a blank line before each
  step, the body indented by its depth, GitHub's per-line timestamps
  dropped and `[Pipeline]` bookkeeping muted. Laid out once per change of
  the text, drawn with `show_rows`.

## Addendum (2026-12-30): a failed run beside the last good one (FEAT-0252)

**Compare with Last Good Run** (under a selected run that did not pass, the
palette, Ctrl+Alt+Shift+4) fills the **Compare** tab.

- **The good run** is the newest one before it that passed: on the same
  branch when there is one, else on another. Only runs the server still has
  are looked at; with none, the page says so.
- **Where the logs part:** the first line of the failed run that the good
  one does not have, with what is around it, and what the good run did
  next. Times, durations, ids and long numbers are left out, also inside a
  word (`/tmp/jenkins120007993.sh`), and so are lines that only say who
  started the run and where. A small number stays: `exit code 1` is not
  `exit code 0`. A line counts as shared wherever the good log has it, so
  steps that ran side by side do not differ.
- **Parameters** that differ, by name. A secret's value is never shown,
  only that it is another one.
- **Commits** between the two, newest first.
- **What a server does not give is said**, not left blank:

| Server | Parameters | Commits | Log |
|---|---|---|---|
| Jenkins, TeamCity, GitLab | yes | yes | yes |
| GitHub | no | yes | yes |
| AWX | yes | the project's revision only | yes |
| Forgejo | no | yes | no |
| Puppet | no | the configuration version only | the report's lines |

- **Bounds:** a log is read up to Settings → Automation → Log Kept per Run;
  past that its beginning is compared, and the page says so. Everything is
  read off the UI thread and laid out once. Nothing is written or stored.
