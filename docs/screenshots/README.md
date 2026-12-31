# Screenshots

Images used by the top-level [README](../../README.md). They show the build from this
repository, not mock-ups; the whole set was last refreshed on Windows 11 on
2026-11-07 from the v0.131.0 release build, at 1736x900 (the window's
minimum is 1720x860). The older set sections below are kept as history.

**The window no longer goes that small.** From 2026-10-23 the minimum is a
strict 1720 × 860 (`WindowState::MIN_SIZE`, owner's rule). Windows holds a
user's drag to it, and `HyperStackApp::enforce_min_size` pushes back against
anything else, a harness's `SetWindowPos`/`MoveWindow` included: the
undersized frame is accepted and then corrected, so a capture taken
immediately after the resize can still show the small window. A harness
asking for 1400x960 settles at 1720x860 within a frame or two, which means
the next refresh of these images will be at that size and the coordinates in
the recipes below no longer line up. Wait a beat after sizing the window,
and retake a whole page rather than patching one shot into the old set.

## How they were made

Captured from the debug build with `scripts/gui-smoke.ps1` (`start`, `click`, `dclick`, `rclick`, `mclick`,
`drag`, `wheel`, `focus`, `keys`, `shot`, `stop`). The app runs against a scratch
`--data-dir`; the window sits at 0,0 and is sized 1400x900, and the capture is
`GetWindowRect`, so the invisible 8 px border is part of each PNG. HyperStack
Dark, activity rail labels on. Clicks and keys go through `mouse_event` and
`SendKeys` at window-relative coordinates.

PNGs are quantised to 256 colours (`magick <in> -colors 256 -depth 8 <out>`)
to keep the repository small. `hyperstack-demo.gif` is a slideshow assembled
from the current set with
`magick <frames> -set delay 300 -loop 0 -resize 1200x -colors 256 -layers Optimize hyperstack-demo.gif`,
one screen every 3 s.

The assistant is covered by `settings-ai.png`, `editor-ai-review.png`,
`editor-ai-cascade.png`, `editor-ai-models.png`, `api-client-ai.png`,
`scratchpad-ai.png` and `ai-dictation.png`. The per-tool review-only panels
(terminal, SSH, SQL, S3, Redis, NoSQL) use the same layout; no separate
captures are kept for each.

## 2026-12-29: quick wins (FEAT-0236 to FEAT-0242, batch v0.35.0)

The debug build on a scratch `--data-dir`, against servers of this machine
with made-up data: `nosql-compare.png`, `redis-watch.png`,
`api-compare.png`, `db-chart.png`, `email-compare.png` (a stand-in that
answers as Mailpit does) and `scratchpad-links.png`. `email-width.png`
(2026-12-30, FEAT-0241) is from the same stand-in. The Notes menu they
show in the header band is on every tab with a connection; the older
pictures were not retaken for it.

## 2026-12-29: Compare Environments (FEAT-0233, batch v0.32.0)

`home-compare.png`: two made-up environments on stand-in servers of this
machine (Redis, RabbitMQ's management API, a Kubernetes API), read once.

## 2026-12-28: saved examples (FEAT-0225, batch v0.29.0)

- `api-examples.png` - the debug build on a scratch `--data-dir`: a request
  to a small local server, its response kept twice with Save as Example,
  the Examples tab in front.
- `api-mock.png` - new (FEAT-0226): the Mock tab serving that collection,
  its Requests view after four calls, one of them with a token in the
  query.

## 2026-12-27: folding, the minimap, snippets, formatters and the merge editor (FEAT-0217 to FEAT-0221, batch v0.27.0)

- `editor-formatters.png` - new: Settings → Editor → Formatters with two
  languages switched on.
- `git-conflict.png`, `editor-git-conflict.png` - retaken: the three-way
  merge editor on a sample repository stopped in a merge (two conflicts in
  `src/pricing.rs`, one resolved). The fourth frame of
  `git-walkthrough.gif` is the first of them; the others are unchanged.
- `editor-snippets.png` - new: Settings → Editor → Snippets with one
  snippet open.
- `editor.png` - retaken from the debug build of `batch/v0.27.0`
  (1736x900, `magick -colors 256 -depth 8`): a small Rust project with
  one constant folded, the arrows beside the line numbers and the
  minimap at the right edge.

## 2026-12-26: the API Client's Assertions tab (FEAT-0199, batch v0.25.0)

Taken from the debug build of `batch/v0.25.0` the same way (scratch
`--data-dir`, 1736x900, `magick -colors 256 -depth 8`), on a collection
with one request against a JSON file served on the loopback address.

- `api-assertions.png` - new: the Assertions tab with six rows (one
  switched off), and under it the response's Tests tab after Send: four
  checks passed and "JSON Path $.items has length 3" failed with "got
  length 2".
- `api-runner.png` - new (FEAT-0200): the Runner tab after a run of five
  requests over a two-row data file - the options, the totals (10
  requests, 2 failed, 10 of 12 tests), the results table and the picked
  request's Result column with its tests and response headers. The server
  was a small script on the loopback address.
- `api-proxy.png` - new (FEAT-0201): Settings → API Client with the
  proxy set to Custom - the URL, the user, the password shown as stored
  in the vault with its Remove button, and the No Proxy field with its
  hint. The proxy was a small script on the loopback address.
- `api-cookies.png` - new (FEAT-0202): the Cookies tab after a sign-in
  against a small script on the loopback address - two cookies of the
  Scratch environment, one with an expiry and HttpOnly, one for the
  session, Show Values ticked and the first row picked. The values are
  the script's own.
- `api-certificates.png` - new (FEAT-0203): Settings → API Client scrolled
  to Client Certificates with one entry - a PKCS#12 file, its passphrase
  shown as stored in the vault, and a CA file. Host and paths are made up.
- `api-websocket.png` - new (FEAT-0204): a WebSocket request connected to
  a local echo server, with saved messages and a picked message.
- `api-events.png` - new (FEAT-0205): an event stream from a local server,
  with a picked event.
- `api-graphql.png` - new (FEAT-0206): a GraphQL request against a local
  server, its schema fetched and a field picked.

## 2026-12-25: the Debug button's list and its Edit Configurations (batch v0.24.5)

Taken from the debug build of `batch/v0.24.5` the same way (scratch
`--data-dir`, 1736x900, `magick -colors 256 -depth 8`), on the `shop`
sample.

- `editor-debug-list.png` - new: the Debug button's list with one
  configuration of the user's own, the three made from the build files
  under a rule, Edit Configurations… and Edit debug.json….
- `editor-debug-configs.png` - new: Edit Debug Configurations with the
  user's own "My Nightly" in front (java-debug, Launch, its main class)
  and the generated ones under From the Build Files.
- `editor-run-toolbar.png` - retaken: the Configuration dropdown has
  Run and Build sub menus only; the Build one is open.
- `editor-run-configs.png` - retaken: Edit Configurations lists Run and
  Build groups, no Debug; Project Defaults is in front.

## 2026-12-25: the gutter arrows, Show Usages, the generated rows, the sub menus and picked goals (batch v0.24.3)

Taken from the debug build of `batch/v0.24.3` the same way (scratch
`--data-dir`, 1736x900, `magick -colors 256 -depth 8`).

- `editor-usages.png` - new: the `pricing` Rust sample's `main.rs` with
  the implementations arrows beside both traits and their methods, and
  Show Usages (Ctrl+Alt+F7) open on `Pricing` with four rows. It takes
  the README cell `editor-file-structure.png` had; that file is kept.
- `editor-run-configs.png` - retaken on the `shop` sample: the list's
  From the Build Files part, with the generated Build shop-core in
  front as a read-only table and Copy to Edit.
- `editor-run-toolbar.png` - retaken: the Configuration dropdown with
  the saved configurations, then the Run and Build sub menus (CR-0119),
  Run open on its three modules.
- `editor-maven.png` - retaken: the Maven window with clean and
  validate picked and Run Selected's tooltip, `mvn clean validate`
  (FEAT-0194).

## 2026-12-24: profiles and the expanded tree (FEAT-0189, FEAT-0190)

Retaken from the debug build of `batch/v0.24.1` the same way, on the
`shop` sample with three `<profile>`s in its parent POM and
`application-local.properties` and `application-uat.yml` in `web`.

- `editor-run-configs.png` - Edit Configurations, 960 px wide: Project
  Defaults first in the list, and a saved configuration with its Build
  Profiles, Spring Profiles and Skip Tests set.
- `editor-modules.png` - the Project pane after Expand All, its header
  with the two new buttons.

## 2026-12-24: the Editor's run toolbar (FEAT-0186 … FEAT-0188)

Taken from the debug build of `feat/editor-run-toolbar` the same way
(scratch `--data-dir`, 1736x900, `magick -colors 256 -depth 8`), on the
`shop` sample with a Spring Boot class in `web` and a `main` in `batch`.

- `editor-run-toolbar.png` - the second toolbar row with the
  Configuration dropdown open: a saved configuration, the two modules
  that can run, a Build for each module and Edit Configurations.
- `editor-run-configs.png` - Edit Configurations with one saved
  configuration copied from the toolbar's.

## 2026-12-24: the Editor's workbench and Search Everywhere (FEAT-0180 … FEAT-0184)

Taken from the debug build of `feat/editor-idea-revamp` on a scratch
`--data-dir` at 1736x900 with `scripts/gui-smoke.ps1`, quantised with
`magick -colors 256 -depth 8`. The projects are samples made for the
pictures under the ignored `target/demo/`: `shop`, a parent POM with
three modules (one nested), and `pricing`, a Rust crate with a trait and
two implementations, with rust-analyzer 1.100.1 running.

- `editor-maven.png` - the stripe with the Maven window showing: Skip
  Tests, Offline, the parent's nine phases and the three modules.
- `editor-modules.png` - the Project view of the same folder: each
  module's `artifactId` badge and the coloured source and resource
  folders.
- `search-everywhere.png` - retaken 2026-12-28 from `batch/v0.28.0`: the
  Saved tab with `order` typed over the `fieldops` sample, finding a log
  source, a note, a query, a snippet and API requests (FEAT-0224).
- `editor-implementations.png` - Go to Implementation on a trait's
  method: the two implementations listed at the foot, the Structure view
  beside the file.
- `editor-file-structure.png` - File Structure (Ctrl+F12) over the same
  file.

## 2026-12-15: Email's pictures and the prompt grid (FEAT-0178, CR-0113)

Taken from the release build of `batch/v0.22.3` on a scratch `--data-dir`
at 1736x900, with a PrintWindow capture, quantised with
`magick -colors 256 -depth 8`. Mailpit is the bench's, reached through an
SSH tunnel on 127.0.0.1; the assistant's provider is a local Ollama entry
with nothing behind it, so no answer is shown.

- `email-mailpit.png` - retaken: a message with a `cid:` picture, a
  `data:` picture and a remote one on its HTML tab, after Load Remote
  Images; the inline picture shows in the preview.
- `git-assistant.png` - retaken: a scratch repository's File Status with
  a diff, and the Git assistant's six prompt buttons as the two-column
  grid of cards.

## 2026-12-07: Active Directory mode (FEAT-0118)

- `identity-active-directory.png` - the bench's Samba AD tab on Users with
  `edsger` open: the Status column, the Enabled and Locked Out chips,
  Unlock beside Disable, and Account Expires on the Details page. Debug
  build of `feat/idm-active-directory` on a scratch `--data-dir` at
  1736x900, PrintWindow capture, quantised with
  `magick -colors 256 -depth 8`. The account was locked with six wrong
  passwords on the server; the scratch profile's password was removed
  afterwards.

## 2026-12-06: the dashboards' summary rows (CR-0106)

Every picture that shows a summary row, retaken now that each figure wears
its own coloured mark. Taken by the coordinator from the debug build of
`batch/dashboard-figure-icons` on a scratch `--data-dir` at 1736x900, with a
PrintWindow capture, quantised with `magick -colors 256 -depth 8`.
HyperStack Dark, coloured rail icons, the Dev environment. The servers are
the bench; their secrets were typed from `bench/.env` and `bench/.state` by
a script into a scratch vault, which was deleted afterwards.

- `terminal-dashboard.png`, `git-dashboard.png`, `db-dashboard.png` (SQLite,
  PostgreSQL and MySQL profiles), `graphics-dashboard.png` - the dashboards.
- `containers-dashboard.png`, `containers-docker.png`,
  `containers-images.png` - Docker Engine in WSL and the k3s cluster found
  by Scan Local; the host's own summary row.
- `redis-info.png`, `redis-streams.png` - the bench's Redis (port 6381):
  the Info pane's six figures, and a stream with two consumer groups.
- `automation.png`, `tracker.png` - Jenkins, TeamCity, the bench's Forgejo,
  and a public GitHub and GitLab project read without a token; Redmine.
- `identity.png` - Keycloak's demo realm and OpenLDAP.
- `analytics.png` - Metabase, Grafana, Superset and the Tableau mock.
- `etl.png` - the Apache Hop sample project.
- `nosql-elastic-health.png` - Elasticsearch's health card, beside MongoDB,
  CouchDB, Qdrant and Cassandra.
- `queue.png` - RabbitMQ, Kafka, NATS, MQTT and Redis Streams.
- `email-dashboard.png` - the five mail catchers.
- `api-open-here.png` - a collection, a request open, a package library.

`hyperstack-demo.gif` (11 frames) and `git-walkthrough.gif` (its first
frame) had the frames that show these screens replaced by the new pictures
at 1200x622 and were reassembled, 3 s a frame. `database-walkthrough.gif`
holds no dashboard and is unchanged.

`analytics.png` was taken again the same day from
`fix/analytics-figures-api-library`, with the Metabase and Grafana tabs
open and a collection read: its Dashboards and Questions figures count
now (BUG-0112).

## 2026-12-10: Email's message column (BUG-0124)

Taken from the debug build of `fix/email-column-and-toolbar-captions` on a
scratch `--data-dir` at 1736x900 (the window's minimum), with a
PrintWindow capture, quantised with `magick -colors 256 -depth 8`.

- `email-mailcatcher.png` - MailCatcher's tab: the list beside "Your
  weekly report (HTML)" on its HTML tab, the five sub-tabs with their
  labels and the action row inside the column. It takes the place of
  `email-mailpit.png`, which showed the HTML tab with the action row
  pushed off the pane: the bench's Mailpit could not store or read a
  message that day (`451 Unable to process mail`, 404 on a listed
  message), so the picture is MailCatcher's. Take Mailpit's again when the
  bench's server is put right.
- `email-inbucket-mailbox.png` was **not** retaken: the bench's Inbucket
  had every mailbox empty and refused new mail. Its list column is drawn
  narrower at this size now.

## 2026-12-14: Inbucket and Mailpit again (BUG-0124)

Taken from the debug build of ba201c5 (v0.173.13) on a scratch data
folder, the window at its minimum (1736 x 900), the bench's `mail` profile
reseeded and reached through an SSH tunnel on 127.0.0.1, so no host
address is in the pictures. PrintWindow capture, quantised with
`magick -colors 256 -depth 8`.

- `email-inbucket-mailbox.png` - retaken: Inbucket's `ada` mailbox picked
  above the search field, "Your weekly report (HTML)" on its HTML tab.
- `email-mailpit.png` - back, beside it in the README: Mailpit's tab on
  the same message, with the unread and attachment marks, the HTML
  preview and the action row inside the column.

## 2026-12-06: Allow Writes in S3 and SFTP (CR-0105)

Taken by the coordinator from the debug build of
`fix/email-attachments-and-hangul` (released as v0.166.0) on a scratch
`--data-dir` at 1736x900, with a PrintWindow capture, quantised with
`magick -colors 256 -depth 8`. The active environment is a protected one
named PROD.

- `s3-allow-writes.png` - the bench's S3 mock (port 9000), a scratch bucket:
  the Allow Writes button in the toolbar and New Folder's refusal toast.
- `ssh-allow-writes.png` - the bench's SSH server (port 2222): the same in
  the SFTP pane.

## 2026-12-05: the Email activity (FEAT-0148 to FEAT-0152)

Taken by the coordinator from the debug build of `feat/depth-s-email` on a
scratch `--data-dir`, against the bench's `mail` profile (Mailpit,
MailCatcher, MailHog, smtp4dev and Inbucket) seeded by `seed/seed-mail.sh`,
with a PrintWindow capture, quantised with `magick -colors 256 -depth 8`.

- `email-dashboard.png` - the home dashboard with the five saved servers,
  each with its product's coloured mark, and their figures.
- `email-mailpit.png` - Mailpit's tab: the list beside "Your weekly report
  (HTML)" on its HTML tab - the preview in blocks, Links and the source.
- `email-inbucket-mailbox.png` - Inbucket's tab with the `barbara` mailbox
  picked above the search field.

## 2026-12-04: Cassandra - Address Translation (FEAT-0175)

Taken from the `feat/cassandra-address-translation` debug build on a
scratch `--data-dir` at 1736 x 900, against the bench's Cassandra 5.0.9.

- `nosql-cassandra-translation.png` - Settings → Connections → the bench
  Cassandra profile: the Address Translation table under Server with its
  rows, Add Translation and the hint.

Made as the other Cassandra ones: the window driven from behind with
posted input, captured with `PrintWindow`, then quantised with
`magick <in> -colors 256 -depth 8 <out>`.

## 2026-12-04: Cassandra - rows paged by state and the CQL console (FEAT-0172 to FEAT-0174)

Taken from the `feat/depth-i-cassandra` debug build (6c04d13) on a
scratch `--data-dir` at 1736 x 900, against the bench's Cassandra 5.0.9
(profile `cassandra`, keyspace `shop`, the seeded rows).

- `nosql-cassandra-rows.png` - `shop.orders_by_customer` in Find: the key
  columns first with the key glyph, the paging bar with Page n, Next and
  Previous, and the status line in rows.
- `nosql-cassandra-console.png` - the CQL Console sub-tab with
  `SELECT * FROM shop.orders_by_customer WHERE customer_id = 42` run: 100
  rows in the grid, Next Page enabled, History (1).

- `nosql-dynamodb.png` - a `dynamodb` connection on DynamoDB Local with the
  bench's `orders` table: the filter `{"customer": "c-1"}` and the sort
  `{"day": -1}`, a Query on the table, one item open beside the list.

Made as the ELK ones below: the window driven from behind with posted
input, captured with `PrintWindow`, then quantised with
`magick <in> -colors 256 -depth 8 <out>`.

## 2026-12-04: ELK - the Elasticsearch source, the Search tab, the health card (FEAT-0167 to FEAT-0171)

Taken from the `feat/depth-m-elk` debug build on the scratch data folder
at 1736 x 900, against the bench's Elasticsearch 8.15.3 and Kibana on
the local machine (ports 9200 and 5601). The log lines are made up: a
script writes one document every two seconds to a `live-logs` index,
every seventh dated five seconds back so that one arrives late.

- `logs-elasticsearch.png` - the Logs activity following the `live-logs`
  Elasticsearch source: 951 lines with their levels coloured, the Time
  Strip, and Open in Kibana in the toolbar.
- `nosql-elastic-search.png` - the NoSQL activity's Search tab on the
  bench cluster: the target `hs-orders`, the quick query `status:paid`,
  33 hits in the table, and the preview column open on the hit `o-0002`.
- `nosql-elastic-health.png` - the NoSQL dashboard: the Elasticsearch
  connection's card with "Green · 1 node · 0 unassigned", and Refresh
  Cluster Health in Start Here.

Like the Forge screenshot below, these were not taken with
`gui-smoke.ps1`: the window was driven from behind the others with
posted input and captured with `PrintWindow`, as the Logs HTTP Server
entry describes, then quantised with
`magick <in> -colors 256 -depth 8 <out>`.

## 2026-12-03: the Forge section of the Git activity (FEAT-0163 to FEAT-0166)

Taken from the `feat/depth-j-forge` debug build on the scratch data
folder at 1736 x 900, against the bench's Forgejo and its `demo`
repository. The data on screen is made up: among it a pull request and
an issue created from the app during the check.

- `git-forge.png` - a repository tab on a Forgejo repository: the Forge
  section in the tree (Pull Requests 1, Issues 2, Checks with an amber
  dot, the same dot on the current branch's row) and the Issues view
  open - its toolbar with Refresh and Create Issue, the State dropdown,
  the filter field, Load More and a table of two issues.

Like the Logs HTTP Server screenshot below (FEAT-0161), this one was not
taken with `gui-smoke.ps1`: the window was driven from behind the others
and captured the way that entry describes.

## 2026-12-03: the Logs HTTP Server source (FEAT-0161)

Taken from the `feat/logs-http-source` debug build on the scratch data
folder at 1736 x 900. The server on screen is made up: a local static
server with an Apache-style listing, serving a generated Spring Boot log
with JSON trailers that a script appends to every two seconds.

- `logs-http.png` - a saved HTTP Server source: the folder tree with the
  file being read marked, the time strip stacked by level, the log's tail
  with its levels coloured, and a record's detail (retaken 2026-12-08 for
  CR-0108, on `hs-bench.log` from the bench's `logs` profile).

This one was not taken with `gui-smoke.ps1`. The owner was working on the
machine, and that harness moves the real pointer and takes the keyboard.
The window was driven from behind the others instead: clicks and keys
posted to its own message queue (`PostMessage`, with the window's thread
held for the length of each batch so a click stays ahead of the "pointer
left" notice the window asks for) and the picture taken with
`PrintWindow(…, PW_RENDERFULLCONTENT)`, which reads the window's own
surface, so the 8 px border comes out black rather than showing the
desktop. A drag cannot be made that way; everything else can.

## 2026-11-30: colour emoji (FEAT-0147)

Taken from the `feat/colour-emoji` release build with `scripts/gui-smoke.ps1` on
the scratch data folder at 1736 x 900, Settings -> Appearance -> Emoji on
Noto Color (the default).

- `emoji.png` - a Scratchpad note, source and preview: faces, symbols with
  and without U+FE0F, flags, keycaps, skin tones, joined emoji, and a
  Markdown table with emoji in its cells.

## 2026-12-02: Loading in the status bar (FEAT-0160)

Taken from the `batch/v0.14.0` release build with `scripts/gui-smoke.ps1` on
the scratch data folder at 1736 x 900. The project on screen is made up:
20,000 generated pipeline files in a scratch folder.

- `status-loading.png` - the ETL activity reading a large project: its
  pane says Reading with Cancel, and the status bar says Loading with the
  job's title and its percentage.

## 2026-12-01: five more Devtools tools (FEAT-0153 to FEAT-0157)

Taken from the `batch/v0.13.0` release build with `scripts/gui-smoke.ps1` on
the scratch data folder at 1736 x 900. Every value on screen is made up:
`example.test` addresses, a sample price list, a sample query.

- `devtools-qr.png` - QR Code: a link's code on its white card, with the
  options above it.
- `devtools-delimited.png` - Delimited Text: a semicolon file detected and
  shown as a table.
- `devtools-format.png` - Format: an SQL statement prettified with
  upper-case keywords.
- `devtools-yaml.png` - retaken: YAML to JSON, with the two new modes in
  the row.
- `devtools-generators.png` - retaken: Lorem Ipsum, the fifth generator.

## 2026-12-08: the ETL Hop Server (FEAT-0142)

Taken from the `feat/etl-hop-server` debug build with the background GUI
driver on the scratch data folder at 1736 x 900, Material icons on,
PrintWindow capture, quantised with `magick -colors 256 -depth 8`. The
server is the bench's Hop Server 2.20.0 reached through a local tunnel,
so the only address in a capture is `127.0.0.1:8182`; no credential is
in any capture. The projects are scratch copies of Apache Hop's samples
and of `crates/tools/tool-etl/tests/fixtures/secrets`.

- `etl-server.png` - new: a server's tab, a finished run picked: the
  figures, the runs table, the run's facts, transforms and log.
- `etl.png` - retaken: the dashboard with the Hop Servers figure, action
  and grid.
- `etl-settings.png` - retaken: Settings -> ETL with Hop Servers under
  the projects and the picked server's form.
- `etl-project.png`, `etl-workflow.png`, `etl-search.png`,
  `etl-detail.png`, `etl-connections.png`, `etl-variables.png` - retaken:
  the project toolbar's Run on Server..., and Hop Servers in the sidebar.

## 2026-12-08: ETL detail, metadata and variables (FEAT-0141)

Taken from the `feat/etl-detail-metadata` debug build with the background
GUI driver on the scratch data folder at 1736 x 900, Material icons on,
PrintWindow capture, quantised with `magick -colors 256 -depth 8`. The
project is a scratch copy of `crates/tools/tool-etl/tests/fixtures/secrets`
(made-up hosts and values); no server and no credential is in any capture.

- `etl-detail.png` - a pipeline with its TableInput picked: the Detail
  column beside the canvas and the list, its facts and its SQL in the
  read-only editor.
- `etl-connections.png` - Metadata, Connections: the table, the picked
  row's Detail and Open in Database.
- `etl-variables.png` - Variables: two values masked by their keys' whole
  words, and the picked row's Detail.

## 2026-12-01: the ETL canvas (FEAT-0140)

Taken from the `feat/etl-canvas` release build with `scripts/gui-smoke.ps1` on
the scratch data folder at 1736 x 900, Material icons on. The project is the
bench's copy of Apache Hop's own samples, as below; no server and no
credential is in any capture.

- `etl-project.png` - retaken: the tree with `transforms` open and a sample
  pipeline's canvas, with the list of its transforms under it.
- `etl-workflow.png` - a sample workflow's canvas: its success and failure
  paths, its note, an action selected on the canvas and in the list.
- `etl-search.png` - retaken: Search on, and the picked result's transform
  selected on the canvas and in the list.

## 2026-12-01: the ETL tree, Search and Recent (FEAT-0139)

Taken from the `feat/etl-tree` release build with `scripts/gui-smoke.ps1` on
the scratch data folder at 1736 x 900, Material icons on. The project is the
bench's copy of Apache Hop's own samples, as below; no server and no
credential is in any capture.

- `etl.png` - retaken: the dashboard with Recent (two pipelines and a
  workflow, each with its kind's picture) and the open tab.
- `etl-project.png` - retaken: the tree with `transforms` open, the filter
  field above it, and the picked pipeline's page - kind and counts, path,
  and its transforms with their Hop types.
- `etl-search.png` - Search on: a query, the count, the results with their
  type and path, and the picked result's transform selected in the table.

## 2026-11-30: the ETL activity and the Scratchpad font (FEAT-0138, CR-0104)

Taken from the `batch/v0.10.0` release build with `scripts/gui-smoke.ps1` on
the scratch data folder at 1736 x 900. The project is the bench's copy of
Apache Hop's own samples (`bench/.state/hop-samples`, 354 pipelines and 78
workflows); it is a folder, so there is no server and no credential in any
capture.

- `etl.png` - the home dashboard: the figures, Start Here, the saved project
  and its open tab.
- `etl-project.png` - the project's tab: the header band, the toolbar, the
  browse column dragged wider and the project's facts.
- `etl-settings.png` - Settings -> ETL with the project picked: name, folder
  with Browse, environment, and the limits card.
- `scratchpad-font.png` - Settings -> Appearance scrolled to the Interface
  Font card with the Scratchpad Font list open on its four built-in fonts.

## 2026-11-27: the Analytics activity (FEAT-0126, FEAT-0127)

Taken from the `feat/analytics-tree` debug build with `scripts/gui-smoke.ps1`
on the scratch data folder at 1736 x 900, against the bench Metabase 0.52.4
(`bench/`, profile `bi`, seeded by `seed/seed-metabase.sh`). The API key was
typed into the form from `bench/.state/metabase-api-key` and is kept in the
vault: no capture shows it, only *Stored in the vault*.

- `analytics.png` - the home dashboard with the saved server and its open tab.
- `analytics-tree.png` - a server's tab: the collection tree open on the demo
  collection, the question picked, its page with Open in Browser and Copy
  Link.
- `analytics-search.png` - Search for *orders*, 22 results with their
  collections, the kind chips above them.
- `analytics-settings.png` - Settings -> Analytics scrolled to the server and
  authentication cards.
- `analytics-question.png` - FEAT-0128: the seeded question *Orders per month*
  run and drawn as a line over 49 months, the Chart | Table | SQL strip and
  the Run, Open in Browser, Copy Link and Export buttons above it.
- `analytics-parameters.png` - the native question *Big orders (native)*: its
  `min_total` parameter as a field (100, the card's default) above the table
  of 100 rows.
- `analytics-dashboard.png` - FEAT-0129: the seeded dashboard *HyperStack
  Overview*, Overview tab: its toolbar, the Category filter with Apply, the
  tab strip, a number tile and a line tile on the 24-column grid.
- `analytics-dashboard-filter.png` - the same with Category set to *Gadget*
  and applied, scrolled to the bar and pie tiles that the filter reaches.
  Taken with the scratch window made always-on-top, as `docs/GOTCHAS.md`
  (Headless and GUI Testing) says.
- `analytics-sql.png` - FEAT-0130: the browse tree's Databases section open on
  the Sample Database down to ORDERS and its typed columns, the SQL page with
  an aggregate statement, and its 12 rows as a bar chart through the View
  picker.

## 2026-11-15: Identity with the server's version (CR-0099)

The header band of a Keycloak tab now shows the version, so the two
captures that include it were taken again the same way as the set below,
and one was added:

- `identity-users.png`, `identity-delete.png` - as below, the header now
  reading *Version : 26.8.2* (read through the profile's Version Lookup
  account, the bench's master admin; its password typed from
  `bench/.env` by a script and kept in the vault). The delete dialog is
  on a throwaway user, `hs-ui-check`, deleted afterwards.
- `identity-version-lookup.png` - Settings → Identity scrolled to the
  form's Version Lookup card: the checkbox on, Admin Password, the
  username, and the password shown only as *Stored in the vault*.

## 2026-11-14: the Identity activity (FEAT-0109 to FEAT-0116)

Taken from the `feat/idm` release build on the scratch data folder at
1736 × 900, against the bench Keycloak 26.8 (`hs-keycloak`, port 8180,
realm `hs-demo`, the `hs-admin` service-account client; its secret typed
into the form from `bench/.env` by a script and kept in the vault). The
margin outside the window frame was replaced by `home.png`'s, then each
PNG quantised with `magick <in> -colors 256 -depth 8 <out>`.

- `identity.png` - the dashboard: one server, the realm and users of the
  open tab, and Recent Changes holding the create, update and delete of
  a throwaway user (`hs-ui-check`) made during the app check.
- `identity-users.png` - a server tab on Users with `alice.nguyen`'s
  Details; the profile's environment is PRODUCTION and writes were
  allowed for the tab, so the controls are live.
- `identity-delete.png` - Delete User's typed confirmation with the name
  half typed (Delete still disabled); cancelled, nothing deleted.
- `identity-settings.png` - Settings → Identity with the server's form:
  PRODUCTION, Client Credentials, and the secret shown only as *Stored
  in the vault*.

## 2026-11-10 set: the README brought to the taller top bar (CR-0098)

The top bar grew from 46 to 54 px (its rule moved from y=76 to y=84) and
the Workspace and Environment pickers became a field's height, which moves
everything under the bar down 8 px in every screenshot.

**48 were retaken** from the v0.132.1 release build with CR-0098 applied,
on the scratch data folder at 1736 × 900: the shell (`home`, `launcher`,
`command-palette`, `dock`, `workspace-menu`, `workspace-new`,
`environment-switcher`, `environment-production`, `vault-unlock`,
`vault-create`), S3 (`s3-browser`, `s3-details`, `s3-preview`,
`s3-presign`, `s3-delete-guard`, `s3-sync`, `s3-edit`, `s3-import-aws`),
the connection forms (`connection-ssh-form`, `connection-s3-form`,
`connection-saved`), Settings (`settings-general`, `-appearance`,
`-accessibility`, `-workspace`, `-environments`, `-variables`, `-globals`,
`-security`, `-credential-edit`, `-terminal`, `-terminal-list`,
`-connections`, `-editor`, `-git`), the API Client (`api-open-here`,
`api-variable-tooltip`, `api-manage-variables`, `api-manage-auth`,
`api-manage-docs`, `api-client`, `api-client-scripts`, `api-client-ai`
with the local mock model) and the Editor (`editor`,
`editor-find-replace`, `editor-markdown-preview`,
`editor-mermaid-flowchart`, `editor-mermaid-sequence`). Their content
differs a little from the old images (Home's Recent list, the palette
over the Editor, a response time); `settings-editor.png` shows the
shop-service fixture at `D:\Temp\hs-r10\shop-service`, a copy of the
usual one.

**The other 133 were edited in place, not retaken** (owner's choice,
2026-11-13, after the retake kept running into usage limits). Each old
image was rebuilt as:

- rows 0-30, the OS title bar: kept;
- rows 31-84, the top bar: copied from a retaken screenshot whose old bar
  was identical there, piece by piece (logo, the gap, Workspace,
  Environment, the icons), dimmed by the same factor when a modal dims
  the window;
- rows 85 and down: the old picture moved down 8 px;
- what hangs from the bottom stays where it was: the status strip (from
  y=861), the rail's Sidebar and Settings buttons (from y=797) and the
  window border. The 8 rows just above them are dropped, as a shorter
  scroll area drops them.

Checked against the 48 real retakes, this explains 90-99 % of the rows
of a plain screen. What it cannot know:

- a tool's own bottom line (the Editor's status line, a result grid's
  footer) and a centred modal do not move in the app; here they sit 8 px
  lower than a real capture would show;
- the rail's last icon above Sidebar is cut 8 px shorter;
- seven images had no retake with the same bar, so their bar is the old
  one centred in the taller band, with the old, shorter pickers:
  `automation-jenkins-log.png` (v0.110 look), `devtools-env.png`,
  `devtools-snippets.png` and `s3-policy.png` (1760 px wide),
  `graphics-assistant.png`, `graphics-diagram-edge.png` and
  `graphics-erd.png` (1400 px wide). `s3-policy.png` and
  `automation-jenkins-log.png` could not be retaken at all: the bench
  MinIO returns no bucket policy, and the scratch data has no Jenkins
  profile.

`graphics-diagram-architecture.png` and `graphics-diagram-flow.png` are
diagram exports, not window captures, and are unchanged. Every PNG was
quantised again with `magick <in> -colors 256 -depth 8 <out>`.

The three GIFs were rebuilt from these images in their old frame order
(`hyperstack-demo.gif` 109 frames, `git-walkthrough.gif` 10,
`database-walkthrough.gif` 7) with
`magick <frames> -resize 1200x -colors 256 -layers Optimize -set delay 300 -loop 0 <out>.gif`.
One frame of `database-walkthrough.gif` (the Allow Writes dialog) is not a
README screenshot; it was shifted the same way at the GIF's size.

A later batch that changes a screen retakes that screen for real, which
replaces its edited image.

## 2026-11-09: the new application icon (CR-0097)

The icon changed to the owner's tool-ring design. Every screenshot shows
it in two places - the window's title-bar icon and the top bar's logo -
and `home.png` and the demo GIF's Home frame in Home's header too.
Nothing else on any screen changed, so the set was not retaken: the
logos were replaced in place, from a real capture of the new build.

- **Source:** Home captured from the v0.131.2 release build with the new
  icon (`gui-smoke.ps1`, 1736x900, HyperStack Dark), the same window
  size and layout as the 2026-11-07 set.
- **Full-window PNGs (173 at 1736x900):** at each logo spot, the old
  logo (from the previous `home.png`) was fitted to what the image shows
  as a per-channel `a * old + b` - a dialog's dimming is such a map - and
  the new logo went in through the same map, so the 18 shots with a
  dialog open show it dimmed like the rest of the window. A spot whose
  fit was not close was left alone.
- **Older captures (8, at 1760x900, 1400x960 and 1400x900):** they drew
  an earlier version of the old icon, so they were anchored on the text
  beside each logo (the window title and the top bar's "HyperStack")
  instead.
- **GIFs:** every frame of `hyperstack-demo.gif` (109),
  `git-walkthrough.gif` (10) and `database-walkthrough.gif` (7) patched
  the same way at the frames' 1200x622 scale, blended over each frame's
  own background, and rebuilt with `-colors 256 -layers Optimize -set
  delay 300 -loop 0`.
- Each PNG was quantised again with `magick <in> -colors 256 -depth 8
  <out>`; outside the logos no pixel moved by more than a few levels.
- Not changed: `graphics-diagram-architecture.png` and
  `graphics-diagram-flow.png`, diagram exports with no window.
- **Retaken:** `graphics.png` and `graphics-ops.png` showed the old icon
  as the picture open in the image editor, so they were captured again
  from the release build at 1736x900 with the new icon open - Image
  Settings at Transform, and Adjust with the Operations list after Flip
  Horizontally.

## 2026-11-07 set: the whole README retaken at 1736x900 (v0.131.0)

Captured from the release exe with `scripts/gui-smoke.ps1` against a
scratch `--data-dir`, HyperStack Dark, activity rail labels on; every
image is 1736x900. The status bar and About read `0.130.0`: the build's
version string came from the commit before the v0.131.0 release bump
(`65b14b1`), whose code is the release's.

- **Bench servers:** MySQL, MongoDB, Redis (6381), MinIO, RabbitMQ, Kafka,
  TeamCity, Redmine, Forgejo, the `hs-ssh` Alpine SSH server, and Docker
  in WSL.
- **New fixtures** in `D:\Temp\hs-shots`: the `shop-service` git
  repository with a merge in progress, `lsp-demo`, `debug-demo`, the two
  SQLite databases for Compare (`compare\source.db`, `compare\target.db`),
  a generated banner PNG for Graphics, and generated JSON logs.
- **AI shots** (editor, API client, Scratchpad, Graphics, Settings → AI
  Assistant) come from a local mock OpenAI-compatible server; no real
  provider was called.
- **GIFs** are rebuilt from 1200x622 frames with
  `magick <frames> -resize 1200x -colors 256 -layers Optimize -set delay 300 -loop 0 <out>.gif`,
  3 s a frame: `hyperstack-demo.gif` 109 frames, 8.8 MB;
  `git-walkthrough.gif` 10 frames, 0.87 MB; `database-walkthrough.gif`
  7 frames, 0.48 MB.
- **Kept from the old set:** `automation-jenkins-log.png` - the scratch
  data has no Jenkins profile. `editor-debug.png` and
  `editor-debug-stack.png` were held back while the debug panel covered
  the editor (BUG-0051) and retaken on 2026-11-08 once it was fixed:
  `D:\Temp\hs-shots\debug-demo` (`app.py`, debugpy) paused on line 16 with
  breakpoints on 14 and 16, the panel at its default 200 px.
- **Removed:** `split-scratchpad.png` - split panes left the app on
  2026-10-23.
- **New images:** `s3-preview.png` (the S3 preview column, FEAT-0108),
  `redis-slowlog.png` (the Slow Log table with the clicked entry's detail,
  CR-0092), `nosql-document-json.png` (a document's JSON in Find's right
  column, CR-0093), `queue-publish-picks.png` (RabbitMQ Exchange and
  Routing Key picked from the broker, CR-0090),
  `api-variable-tooltip.png` (a `{{variable}}` tooltip in the endpoint,
  FEAT-0107) and `api-open-here.png` (the API Client's Open Here cards,
  CR-0087, CR-0089).

## 2026-10-30 set: the Git activity, dashboards, variables, the Devtools toolbar

Captured at 1760x900 from the v0.102/v0.103 debug build with the session
harness (`hs.ps1`: `start`, `click`, `rclick`, `keys`, `wheel`, `shot`,
client coordinates = screenshot − (8, 31)), quantised with
`magick <in> -colors 256 -depth 8 <out>`. The fixture repository
`D:\Temp\hs-git-fixture` has a merge in progress (README.md conflicted
between `main` and `fix`), an unstaged change to `main.rs`, a stash, a
tag, and the `feature` and `topic` branches; `hs-bare.git` is its bare
clone for the Localhost source.

- `git-dashboard.png`, `git-repository.png` (File Status with a hunk's
  verbs under the paused-merge bar), `git-history.png`,
  `git-conflict.png`, `git-blame.png`, `git-flow.png`,
  `git-branch-menu.png`, `git-assistant.png`, `settings-git.png`,
  `settings-git-credential.png`.
- `git-walkthrough.gif`: those ten in that order,
  `magick <frames> -resize 1200x -colors 256 -layers Optimize -set delay 300 -loop 0 git-walkthrough.gif`
  (3 s a frame, 0.7 MB).
- `terminal-dashboard.png`, `db-dashboard.png`: the shared dashboard
  layout every activity's permanent tab uses since 2026-10-27.
- `settings-variables.png` (the Collection Variables and Global Variables
  cards beside the environments), `settings-globals.png` (the Globals
  editor).
- `devtools-toolbar.png`: a utility tab with its toolbar row.
- `settings-git.png` and `settings-editor.png` retaken after the
  two-column refactor of 2026-10-30 (list left, form right); both GIFs
  rebuilt with the new Settings → Git frame.
- `hyperstack-demo.gif`: the 112 frames of the 2026-10-22 set plus
  twelve new ones (the ten Git frames, the Terminal dashboard and the
  Globals editor, each `-resize 1200x -gravity center -background
  '#14161A' -extent 1200x823`), re-optimised with
  `magick <old coalesced> <new> -colors 256 -layers Optimize -set delay 300 -loop 0`:
  124 frames, 3 s each, 8.7 MB.

## 2026-10-15 set: Home, settings pages, Devtools, API client, Graphics, Browser

`home.png`, `settings-general.png`, `settings-appearance.png`,
`settings-accessibility.png`, `settings-workspace.png`,
`devtools-hashes.png`, `devtools-jwt.png` (with the variable peek popup
revealed), `devtools-jasypt.png`, `terminal-shells.png` (Nushell between
Command Prompt and Git Bash),
`devtools-pki.png`, `api-client.png`, `api-client-scripts.png`,
`api-client-ai.png` (an `hs-api` action block with Apply, answered by a
local mock model), `graphics.png`, `graphics-ops.png`, `graphics-crop.png`
(the crop placeholder), `scratchpad.png`, `scratchpad-ai.png`,
`ai-dictation.png` (the microphone toggle listening in the API client's
assistant; the phrase was played through the speakers with Read Aloud,
hence the garbled words), `editor-lsp-completion.png` and
`editor-lsp-problems.png` (rust-analyzer serving a small Cargo project:
the completion list filtered by typing with the item's documentation
beside it, and the Problems panel under the diagnostics' underlines),
`editor-debug.png` and `editor-debug-stack.png` (debugpy paused at a
breakpoint in a small Python file: the stopped line, the Variables tab
with the frame's locals, and the Call Stack tab) and
`browser.png` were captured on
Windows 11 from the debug build with the harness in
`scripts/gui-smoke.ps1` (`start`, `keys`, `click`, `shot`): `Start-Process
HyperStack.exe --data-dir <scratch>`, `SetProcessDPIAware`, the window
moved to 0,0 and sized 1400×900, keystrokes through `SendKeys`, clicks
through `mouse_event` at window-relative coordinates, and
`Graphics.CopyFromScreen` of `GetWindowRect` (so the 8 px invisible
border is part of each PNG). The theme is HyperStack Dark; the API client
shot shows a real `GET https://httpbin.org/json`, the browser shot the
DuckDuckGo home page in a WebView2 child view, the JWT shot the jwt.io
sample token. The walkthrough GIF (`hyperstack-demo.gif`) is now a
slideshow assembled with ImageMagick from the current screenshots
(`magick <frames> -set delay 300 -loop 0 -resize 1200x hyperstack-demo.gif`),
one screen every 3 s, replacing the 0.17 screen recording.

## 2026-10-19 set: Git, credentials, environments, Redis, NoSQL, Devtools

Captured on Windows 11 from the debug build with
`scripts/gui-smoke.ps1` (now started with `-WindowStyle Hidden` so the
debug console does not sit over the window), HyperStack Dark, the
activity rail labels on, and the window at 0,0 sized 1400x900.

New shots:

- `editor-git-conflict.png` and `editor-git-rebase.png` — a fixture
  repository with a real `UU shared.txt` merge and three commits loaded
  into the Interactive Rebase panel (`HEAD~3`).
- `settings-security.png` (vault unlocked, `hunter2` revealed in the
  shop-postgres row, Action column) and `settings-credential-edit.png`
  (Edit Secret for the same row).
- `settings-environments.png` (the dev environment with its variables and
  the Export… menu open) and `settings-connections.png`.
- `redis-browser.png` — a local Redis 8.6 under WSL with string, hash,
  list, set, sorted set and stream keys; `user:1001` selected.
- `nosql-browser.png` — MongoDB 7 in the `hs-mongo` Docker container, the
  `shop.orders` collection in the Find view (filter, projection, sort).
  `hs-couch` runs beside it for CouchDB.
- `devtools-regex.png` and `devtools-diff.png` — a pattern with named
  groups over four lines, and a two-text diff with +3/−2 lines.

Retaken for the current UI: `settings-general.png`,
`settings-appearance.png`, `settings-accessibility.png`,
`settings-workspace.png`, `settings-terminal.png`, `settings-editor.png`,
`settings-browser.png`, `settings-shortcuts.png` and
`settings-about.png`. The obsolete `welcome.png` (the page moved to Home)
was removed.

`hyperstack-demo.gif` is regenerated from this set with ImageMagick
(`magick <frames> -set delay 300 -loop 0 -resize 1200x -colors 256`), one
screen every 1.5 s.

Fixtures: the vault's master password is `TestMaster1` (scratch only);
Redis is started in WSL and the distro held open with a sleeping `wsl`
process (it stops when the last command exits); `docker start hs-mongo
hs-couch` after that hold, or the containers stop with the distro. SSH uses
the in-repo test server (`cargo run -p hs-ssh --features testserver
--example devsshd -- 2222`, user `dev`/`dev`, files under `/home/dev`), not
a system sshd. The database shots use a SQLite file
(`D:\Temp\opencode\shop.db`) with customers, products and orders, opened
through a seeded `shop-sqlite` profile; no server is required.

## 2026-10-19 set: Graphics activity (Phase 1)

Three shots of the Graphics activity shell, captured from the debug build
with the same harness, HyperStack Dark, the rail labels on and the window at
0,0 sized 1400x900:

- `graphics-dashboard.png` — the permanent Graphics dashboard: the sidebar
  with Image / Icon / Diagram Editor / Diagram Generator and the Recent row,
  the What To Do cards, the function list and the Open Here grid with the
  captured thumbnail of the image tab.
- `graphics-image-tab.png` — an image tab with the settings panel on the left
  and the preview on the right, and Convert to Icon in the toolbar.
- `graphics-icon-tab.png` — the Icon tab created from that picture; the
  Transparency panel picked `#285AA0` from the canvas, Tolerance 24, and
  Make Transparent cleared the blue background to the checkerboard while the
  white label remained.

The layout was seeded with one `graphics` tab
(`{"kind":"image","path":"D:\\Temp\\hs-gfx-test.png"}`) so the dashboard and
the image tab could be opened deterministically; the app added the dashboard
and the icon tab itself. The source picture is a 320x200 PNG generated with
`System.Drawing` at `D:\Temp\hs-gfx-test.png`. The Diagram Editor and
Diagram Generator rows are visibly disabled because those panes are the next
phase; the shots will be retaken when they work.

The harness needed an explicit foreground push: `SetForegroundWindow` and
`WScript.Shell.AppActivate` both failed silently while another app stayed on
top, so `D:\Temp\focus-hs.ps1` attaches to the foreground thread, restores and
raises the window before the keys and the capture. See the gotcha in
`CLAUDE.md`.

Fixtures: vault `TestMaster1`; the seeded Graphics tab above; no server.

Added with the Terminal CLI list (2026-10-19): `settings-terminal-list.png`
(the Terminal page's Shells and CLI groups with Add CLI and PATH suggestions
- `sqlite3`, `claude` and `opencode` were found on the capture machine) and
`terminal-cli.png` (the Terminal activity sidebar with a "Test Shell" CLI
profile, and the tab it opened running `cmd /k echo Hello from CLI`). The
profile was added through the Settings page; the suggestion "Claude Code" was
added disabled and moved above it to check that the TOML order follows the
page.

Second gap-filling pass, 2026-10-19: `browser-favourites.png` (DuckDuckGo
added from the toolbar star, shown in the sidebar and the bar under the
address) and `browser-passwords.png` (a "Shop Staging" login with its
username and vault-stored password); `devtools-base64.png`,
`devtools-url.png`, `devtools-yaml.png`, `devtools-generators.png`,
`devtools-cron.png` and `devtools-units.png`; `redis-console.png` and
`redis-info.png`; `nosql-aggregate.png` (the pipeline editor on shop.orders);
`scratchpad-pin.png` (a "Release checklist" note pinned to the top); and
`editor-git-tags.png` / `editor-git-prefix.png` (a v1.0-demo annotated tag and
the Conventional Commit prefix menu). The walkthrough GIF is rebuilt from
this set.

Third pass, 2026-10-19: `ssh-host-key.png`, `ssh-sftp.png` and
`ssh-follow-shell-folder.png` against `devsshd` (host key prompt for
127.0.0.1, dual pane at /home/dev, and `cd projects` followed by the file
pane), plus `db-browse.png`, `db-query.png` and `db-cell-viewer.png` against
the SQLite `shop.db` (schema tree with columns and indexes, a JOIN with
results, and a pretty-printed JSON cell). The SQL shots no longer depend on
a PostgreSQL server. `scripts/gui-smoke.ps1` gained `dclick` and `drag` for
these captures (a table's rows, the editor/result splitter). The API client
shots were reworked in the same pass: `api-client.png` shows a saved
`Shop API` collection and a live `GET https://httpbin.org/json` with the 200
response, and `api-client-scripts.png` a completed `pm.test` in the
post-response editor. Capturing them uncovered the dashboard's **New
Collection** button doing nothing (its dialog was only drawn on a request
tab); that is fixed in the same set. `browser.png` also shows the current
Browser sidebar (Favorites and Passwords) with DuckDuckGo open, and
`settings-ai.png` the Add a Provider gallery (OpenAI, Anthropic, Gemini,
Azure, Bedrock, Mistral, Moonshot, Hunyuan, 1min.AI and the rest).

Fourth pass, 2026-10-19: the SQL error, guard, refused and manual-transaction
shots and the database connection form (SQLite, dev and Production
environments); `devtools-jwt.png`, `devtools-hashes.png`,
`devtools-jasypt.png` and `devtools-pki.png`; `terminal-shells.png`,
`terminal-search.png` and `terminal-links.png`; `ssh-tunnels.png` and
`ssh-remote-edit.png` (`remote-note.txt` was uploaded over SFTP because the
test shell understands only `echo`/`cd`/`pwd`, not redirection);
`graphics.png`, `graphics-ops.png` (Brightness +35 and Grayscale in the
Operations list) and `graphics-crop.png` with the app icon; `scratchpad.png`
with a new note; `editor-projects.png`, `editor-find-replace.png` and
`editor-markdown-preview.png` (the architecture flowchart rendered beside its
source); `launcher.png`, `command-palette.png`, `dock.png`,
`workspace-menu.png`, `workspace-new.png`, `environment-switcher.png`,
`tabs-multi-row.png` (from the 32-tab session before duplicates were closed),
`vault-unlock.png`, `vault-create.png` (a second instance on a fresh data
folder) and the SSH and S3 connection forms. `editor-git-tree.png`,
`editor-git-diff.png` and `editor-git-history.png` were retaken from the
ir-conflict fixture: a modified `note1.txt` in Source Control, its inline
diff, and the commit list with the `v1.0-demo` tag.

S3 pass, 2026-10-19: `moto_server` 5.2.4 on `127.0.0.1:5055`
(`testing`/`testing`) seeded three buckets - `assets-bucket` with
`config/`, `data/`, `docs/` and `images/`, `shop-backups` and
`release-artifacts` - and a `mock-s3` profile with path-style addressing.
That produced `s3-browser.png` (bucket list and a prefix), `s3-edit.png`
(`config/app.toml` opened in the editor from its temp copy),
`s3-presign.png` (a signed GET URL with its expiry), `s3-delete-guard.png`
(a single-object confirmation that notes versioning is off) and
`s3-import-aws.png` (the import dialog's empty state, because this machine
has no AWS CLI profiles).

AI pass, 2026-10-19: a local mock OpenAI-compatible server
(`D:\Temp\opencode\mock_ai.py`) on `127.0.0.1:11434` served
`mock-small`/`mock-large` and streamed canned answers; it was added as
**Mock OpenAI** in Settings. That produced `editor-ai-review.png` (Review
with a code block and Insert), `editor-ai-models.png` (the model picker),
`editor-ai-cascade.png` (Cascade armed), `api-client-ai.png` (an `hs-api`
block with Copy and Apply), `scratchpad-ai.png` (Markdown and Mermaid blocks
with Insert) and `ai-dictation.png` (the microphone listening, with the
countdown). No real provider was contacted.

Editor pass, 2026-10-19: `lsp-demo` (a Point struct) produced
`editor-lsp-completion.png` through the palette's **Editor: Show
Completions** action, and a `let n: i32 = "not a number";` line produced
`editor-lsp-problems.png` with the editor's own Problems panel (NOT the
bottom dock, which lists another source). `debug-demo/app.py` ran under
debugpy and paused on a breakpoint at line 12: `editor-debug.png` shows the
Variables tab with `orders`, `editor-debug-stack.png` the Call Stack
(`main` app.py:12, `<module>` app.py:16). `editor-mermaid-flowchart.png` and
`editor-mermaid-sequence.png` come from `docs/03-architecture.md` with the
preview widened and its scrollbar dragged; the second shows the runtime
sequence diagram.

## Final SQL and split pass (2026-10-19)

- PostgreSQL 16 in Docker (WSL) with the `shop` database (customers, products,
  orders) and `shop-postgres` pointing at 127.0.0.1; `db-completion.png` shows
  table completion after `FROM or` with the schema cache loaded.
- `split-scratchpad.png` is the Scratchpad split with `Release checklist` on
  the left and `Build ideas` on the right.

## Diagram core exports (2026-10-19)

These two are produced by `hs-diagram`, not by the editor UI:

- `graphics-diagram-flow.png` — the offline `Checkout flow` template: start,
  add to cart, stock decision, payment, cancelled branch and order placed.
- `graphics-diagram-architecture.png` — the `Service architecture` template
  with the VPC boundary, client, API, database and events.

Both were written at 2× with a white background by
`cargo run -p hs-diagram --example export -- D:\Temp\hs-diagram-out`; the same
scene also produced the SVG and PDF files.

The editor shots are from the running app (data folder
`%TEMP%\hs-gui-data`, vault `TestMaster1`):

- `graphics-diagram-editor.png` — a Diagram tab with the `Checkout flow`
  template loaded from the Diagram panel, the canvas fitted, the Start node
  selected and the properties/outline column on the left.
- `graphics-diagram-architecture-editor.png` — the `Architecture` template in
  the same tab, showing the grid, the VPC boundary and labelled connectors.
- `graphics-diagram-generator.png` — the Generator tab with the offline
  template preview and the no-provider message; the same dialog can show the
  AI result once a provider is configured.
- `graphics-erd.png` — the ERD template with entities, columns, keys and a
  `1 .. *` relationship.
- `graphics-sequence.png` — the basic sequence template with Client, API and
  Database participants and labelled messages.
- `graphics-save-project.png` — the Save to Project modal with the project,
  `docs/diagrams` subfolder, file name and overwrite checkbox.
- `graphics-diagram-edge.png` — an edge selected from the Outline, with its
  label field, Add/Clear Waypoints and Delete Edge.
- `graphics-assistant.png` — the review-only assistant open over the generator
  with no provider configured; with a provider the same panel shows the
  four quick actions and More Suggestions.

## 2026-10-20 set: UI consistency, live source and shapes

Recaptured from the debug build at 1400x900, HyperStack Dark, rail labels
on, after the UI consistency pass:

- `graphics-dashboard.png` — the dashboard with the "What To Do" spacing,
  centred cards and the aligned function action column.
- `graphics-source-preview.png` — the Diagram Editor's Split view: live
  JSON source to the right of the canvas.
- `graphics-node-shapes.png` — the architecture template with the database
  drawn as a real cylinder, shape icons in the Outline and separated
  properties sections.
- `graphics-edge-properties.png` — an edge selected, with label, Arrow,
  Route, Line, Add Waypoint and Delete Edge in the properties pane.
- `settings-general.png` — the new Behaviour card with the visible Undo
  Limit slider (1–100).

`hyperstack-demo.gif` was rebuilt from the full activity set with
`magick <frames> -set delay 300 -loop 0 -resize 1200x -colors 256 -layers Optimize`.
## 2026-10-21: frame resize, title frame and assistant column

- `graphics-ai-column.png` — the Diagram Editor with the AI Assistant as its
  own right-hand column and the title frame around the diagram.
- `graphics-dashboard.png` — enabled New Diagram / New Generation cards.
- `graphics-node-shapes.png` — updated to the current editor.
- `hyperstack-demo.gif` rebuilt from the current dashboard, assistant column,
  source split, editor and settings screenshots.
## 2026-10-21: full walkthrough GIF

`hyperstack-demo.gif` now covers every activity and every Settings page,
in this order:

Home, launcher, workspace menu/new, command palette, multi-row tabs;
Editor (file, projects, find, Markdown, Mermaid, LSP, debug, Git tree/diff/
history/conflict); Terminal (shell, search, links, CLI); SSH (SFTP, tunnels);
S3 (browser, edit); Database (browse, query, completion, guard); Redis
(browser, console, info); NoSQL (browser, aggregate); API client (request,
scripts, assistant); Devtools (hashes, JWT, YAML, regex, diff, units);
Browser (page, favourites, passwords); Graphics (dashboard, image, icon,
diagram editor, generator, source, assistant, ERD, sequence); Scratchpad
(note, assistant); Settings (General, Appearance, Accessibility, Workspace,
Environments, Security, Connections, Terminal, Editor, Browser, AI Assistant,
Shortcuts, About).

```powershell
magick <frames> -resize 1200x -gravity center -background '#14161A' `
  -extent 1200x771 -colors 256 -layers Optimize -set delay 300 -loop 0 `
  hyperstack-demo.gif
```

Every frame is held for 3 seconds. The GIF has 70 frames.
## 2026-10-22 set: every screenshot retaken for the current UI

Every PNG the README references was recaptured on this date from the
debug build of the `tool-logs` branch (v0.72.0 plus that branch): the rail
with one colour per activity and the new **Logs** entry, the Graphics
dashboard with its icon buttons, the tabbed Manage Collection page, the
AI settings grouped by Chat and Image providers, the Logs dock tab, and
the Markdown-rendered assistant answers. The harness is
`shots.ps1` in the session scratchpad (the `gui-smoke.ps1` pattern with
client-coordinate clicks checked against the dev pid and an
`AttachThreadInput` foreground push); the window is now **1400x960** so
the whole rail - thirteen activities, the sidebar toggle and Settings -
is in frame, which 900 px no longer fit. HyperStack Dark, rail labels on,
scratch data folder `D:\Temp\hs-gui-data` with the vault `TestMaster1`.

Fixtures, as before: `devsshd` on 2222 (`dev`/`dev`), moto on 5055
(`mock-s3`), the mock OpenAI server on 11434, Redis in WSL on 6379, the
`hs-mongo`, `hs-couch` and `hs-postgres` containers, the SQLite `shop.db`,
the `ir-conflict`, `lsp-demo` and `debug-demo` projects, and for the Logs
activity a generated `D:\Temp\hs-logs\app.log` (JSON lines with a stack
trace) followed live.

Logs activity shots: `logs.png` (the file followed to its tail, the
source list and preset hints on the left), `logs-detail.png` (an ERROR
record selected, its fields with filter/exclude/pin actions and the raw
line) and `logs-filter.png` (a `"timeout"` text chip, 130 of 490 shown,
with Clear and Save Preset…).

New in this set: `api-manage-variables.png`, `api-manage-auth.png` and
`api-manage-docs.png` (the tabbed Manage Collection page of a seeded
**Shop API** collection: Orders and Products folders, three variables,
collection-level OAuth 2.0 client credentials, a SigV4 request and a
Markdown description; `api-client.png` sends its `List orders` request to
httpbin with two passing `pm.test`s). `settings-ai.png` shows two seeded
providers (Mock OpenAI and a ComfyUI workstation) with the gallery open.

Retaken on the same date, all at 1400x960: every Settings page, Home,
launcher, palette, workspace and environment dialogs, the dock, every
Devtools utility (sample inputs typed through the harness), the Scratchpad
(notes, assistant answer, split), Browser, Redis (the console shows the
FLUSHALL guard), NoSQL (find with `$in`, an `$unwind`/`$group` pipeline),
SQL (Postgres browse, JOIN, completion, script error, DELETE guard, Manual
Commit badge, Production refusal, SQLite cell viewer), the connection
forms, S3 (moto re-seeded with `D:\Temp\opencode\seed_s3.py`), SSH (host
key prompt after forgetting the key in `known_hosts`, SFTP, follow folder,
remote edit, a live tunnel to 5432), Terminal (shell, search hits,
Ctrl-hovered link, Test Shell CLI, Terminal List), the Editor (projects,
find/replace, Markdown, both Mermaid diagrams, Git tree/diff/history/
conflict/rebase/tags/prefix on a rebuilt `ir-conflict`, rust-analyzer
completion and Problems on `lsp-demo`, debugpy paused on `debug-demo`, the
assistant's Review, model picker, Cascade and dictation) and Graphics
(every diagram tab, image, icon, operations, crop, dashboard last so its
thumbnails are filled). `vault-create.png` comes from a second instance on
an empty data folder.

Harness notes for next time (`shots.ps1`): `rail <k>` clicks the k-th
activity by finding the Home icon's colour in a fresh capture, because
the rail's vertical position depends on how many tab rows the active
activity has; `type` takes `<sp>` for a leading space, `<dl>` for `$` and
`<sc>` for `;` (commands are trimmed and split on semicolons, and the
shells expand `$`); `ctrlhover x y` holds Ctrl over a point and `rawshot`
captures without moving the pointer, for the terminal link shot; `shot`
nudges the pointer inside the client area first so the frame after a
click is painted; a `type` straight after a `click` needs a 500 ms `wait`
or the text lands before the field has focus; `HS_DATA`/`HS_PIDFILE`
drive a second instance. The fixture projects are rebuilt by
`make_fixtures.py` (a merge left in conflict, a Cargo crate with one type
error, a Python script with a `.hyperstack/debug.json`) and the layout's
editor tabs by `seed_editor.py`; `seed_api.py` writes the Shop API
collection and `seed_cli.py` the two CLI profiles.

`hyperstack-demo.gif` is rebuilt from the new set with
`magick <frames> -resize 1200x -gravity center -background '#14161A' -extent 1200x823 -colors 256 -layers Optimize -set delay 300 -loop 0 hyperstack-demo.gif`:
112 frames in activity order (shell, vault, Editor, Terminal, SSH, S3,
Database, Redis, Logs, NoSQL, API client, Devtools, Browser, Graphics,
Scratchpad, Settings), 3 s each, 9.6 MB.

Depth programme, phase A (2026-10-30), against Redis 8.6.3 in WSL with
the `seed.sh` keys (40 `session:*` strings, a 60 KB `cache:big:1`, the
`demo:events` stream with two groups): `redis-info.png` retaken as the
Info dashboard (cards, three sparklines after a burst of GETs, the raw
sections folded), `redis-tools.png` (Tools → Big Keys after a run) and
`redis-streams.png` (Streams on `demo:events`: 25 entries, the workers
group with 5 pending, the newest entries).

Depth programme, phase B (2026-10-30), on the SQLite fixture
`D:\Temp\hs-depth-b\shop.db` (customers, orders, imports): `db-explain.png`
(Explain of a join as the plan tree), `db-edit.png` (two pending edits with
the Apply Changes review open) and `db-import.png` (the Import CSV dialog on
`imports` with the mapping guessed from `stock.csv`).

Depth programme, phase D (2026-10-30): `logs-merge.png` (the API and Worker
saved sources merged, written by `D:\Temp\hs-depth-d\writer.py`, with the
Statistics panel open) and `logs-eventlog.png` (the Windows Event Log
Application log followed on this machine).

Depth programme, phase E (2026-10-30): `ssh-monitor.png` (the WSL Ubuntu
host over key auth with the Monitor strip above the shell: CPU, load,
memory, disk, uptime and the top processes).

Depth programme, phase F (2026-10-30), against moto at 127.0.0.1:5055 with
the `hs-depth-f` bucket (versioning on, a tagged and thrice-written
`reports/quarter.json`, a bucket policy and CORS rules) and the local folder
`D:\Temp\hs-depth-f\local`: `s3-details.png` (the details pane with metadata,
custom headers, tags and three versions), `s3-sync.png` (the dry run: two new
files and one changed) and `s3-policy.png` (the read-only policy and CORS
viewer).

Depth programme, phase H (2026-10-31), on two SQLite fixtures built by a
script at `D:\Temp\hs-depth-h\{source,target}.db` — `customers`, `orders`
and `order_lines` with a composite key; the target lacks `orders.note` and
carries a stale `legacy_audit` — opened through two seeded profiles,
**Depth H Source** and **Depth H Target**:

- `db-erd.png` — the ER diagram in the Diagram Editor: entities with their
  columns badged PK / FK / UQ, the `1 .. *` edge from `orders` to
  `customers`, and the structured Columns panel beside the canvas.
- `db-ddl.png` — Generated DDL with the dialect switched to **PostgreSQL**
  against a SQLite source, so it shows `GENERATED BY DEFAULT AS IDENTITY`,
  the table-level key, and the caution that column types are kept as the
  source server spelled them.
- `db-compare.png` — Compare Schema between the two: `legacy_audit`
  Missing, `orders.note` New, and the generated migration with the
  `DROP TABLE` commented out and the `ADD COLUMN` live.

Captured at 1736x900 (the window's own minimum) with
`scripts/gui-smoke.ps1` and quantised with `magick <in> -colors 256
-depth 8 <out>`. **`gui-smoke.ps1` takes window-rect coordinates — the
same numbers the screenshot shows.** The `screenshot − (8, 31)` offset
noted elsewhere belongs to the later `hs.ps1` harness, which works in
client coordinates; using it here puts every click 31 px high, which
silently hits nothing. The vault prompt is dismissed with **Later**: a
SQLite profile stores no secret, so none of this needs the vault. Clicks
land only after `D:\Temp\focus-hs.ps1` has pushed the window foreground.

The ER diagram's **Export** was exercised in the same pass: Ctrl+Alt+Shift+D
opened the native Save As with `main.svg` pre-filled, and the written file
was a 2.6 KB SVG naming both entities, `customer_id` and the `1 .. *`
label. A native dialog leaves focus on whichever tab opened it, so the next
keystroke can reach the wrong tab — re-focus and click the intended tab
before sending more keys.

- `db-data-compare.png` — Compare Table Data on `customers`: 3 rows read on
  the source and 2 on the target, row 2 **Differs** on `city`, row 3 **New**,
  and the generated `UPDATE` / `INSERT` with deletes left commented.

Reaching that dialog through the editor does not work from the harness: it
needs a statement naming a table, and focus kept staying on the schema tree,
where the typed SQL goes nowhere. The table's **right-click → Compare Data…**
takes no editor text and works first time; prefer it.

Depth programme, phase O (2026-10-31): `scratchpad-folders.png` - the
Scratchpad tree with a `Work` folder holding a nested `Clients`, the note
*Client meeting* open from inside it, and two notes at the top level, each
row with its grip. Three notes were seeded as plain `.md` files in
`D:\Temp\hs-gui-data\workspaces\default\notes`; the folders were made in the
app with **New Folder** and the folder's right-click, and the note dragged in
with the harness's `drag` verb (a real press, move and release, which egui's
drag-and-drop needs). The Scratchpad is not on the rail in that data folder,
so it was opened from Home's launcher. The same pass checked a name clash
(`work` beside `Work` became `work 001`), a search and Ctrl+P showing
*Work / Clients*, collapse and order surviving a restart, a pinned note
showing its folder, and the guarded folder delete.

Depth programme, phase L (2026-10-31): `queue.png` (the Queue dashboard with
five brokers open), `queue-rabbitmq.png` (a RabbitMQ queue peeked, with the
requeue warning, headers and the JSON body), `queue-kafka-lag.png` (Kafka
consumer group *billing* with lag per partition, on a profile marked
read-only so Purge is disabled) and `queue-settings.png` (Settings → Queue
with the RabbitMQ form). Brokers are the WSL containers `hs-rabbitmq`
(`rabbitmq:4-management`, user `dev`), `hs-kafka` (`apache/kafka:4.0.0`),
`hs-redis`, `hs-nats` (`nats:2.11 -js`) and `hs-mqtt` (`eclipse-mosquitto:2`
with `/mosquitto-no-auth.conf`; start it with `MSYS_NO_PATHCONV=1` from Git
Bash). Demo data came from the brokers' own tools: `kafka-topics.sh`,
`kafka-console-producer.sh` and `kafka-console-consumer.sh --group billing
--max-messages 9` in `hs-kafka`, the management API for the RabbitMQ queues,
exchange and binding, `redis-cli XADD` / `XGROUP` / `XREADGROUP`,
`natsio/nats-box` for the NATS stream and consumer, and `mosquitto_pub -r`.
The RabbitMQ profile was made in the app; its password went to a scratch
vault created for the pass. The other four profiles were written as files.

Depth programme, phase K (2026-10-31): `automation.png` (the Automation
dashboard with five servers open), `automation-jenkins-log.png` (a Jenkins
build's log followed while it runs), `automation-cancel.png` (Cancel Run's
confirmation) and `automation-settings.png` (Settings → Automation with the
Jenkins form: a token credential stored in the vault, Test connected). The
bench is WSL containers: `hs-jenkins` (`jenkins/jenkins:2.528.1-lts-jdk21`
on port 8091, set up by an `init.groovy.d` script that creates the user
`dev` and an API token, with two jobs made through `createItem`),
`hs-forgejo` (`codeberg.org/forgejo/forgejo:11` with `INSTALL_LOCK`, a user
and token from `forgejo admin user`, a repository `dev/demo` with a
`workflow_dispatch` workflow) and `hs-forgejo-runner`
(`data.forgejo.org/forgejo/runner:11`, registered with the label
`docker:host` so steps run in the runner's own shell). The GitHub and GitLab
tabs read BurntSushi/ripgrep and gitlab-org/cli anonymously. TeamCity and
AWX point at ports nothing listens on, which is the error state.

Depth programme, phase N (2026-10-31): `tracker.png` (the Tracker dashboard
with five trackers open), `tracker-redmine.png` (a Redmine issue with its
fields, description and comments beside the query's items),
`tracker-review.png` (Edit's review of the changed fields before Save) and
`tracker-settings.png` (Settings → Tracker with the Redmine form: an API key
stored in the vault, Test connected). The bench adds `hs-redmine`
(`redmine:6` on port 3010, default data loaded, the REST API switched on with
`rails runner`, a public project `demo`) to `hs-forgejo`'s `dev/demo`
repository. The GitHub and GitLab tabs read BurntSushi/ripgrep and
gitlab-org/cli anonymously; Jira points at a port nothing listens on. The
Redmine profile was made in the app; the others were written as files.

## Containers (2026-11-05)

Taken from the v0.119.0 release build against the scratch data folder, at
the 1736 × 900 window the harness settles on, with Docker Engine 29.5.0 in
WSL Ubuntu-24.04 found through the dashboard's **Scan Local** (the
`hs-*` bench containers of the other activities are what it lists).

- `containers-dashboard.png` — the activity's home tab: Engines, Clusters,
  Saved Configs and Open Tabs figures, Start Here (Add Container…, Scan
  Local), the hosts and the open tab's last picture.
- `containers-docker.png` — the WSL engine's tab: the host band, the
  running / stopped / images / volumes / networks figures, the object
  tree with its counts and the Containers table.
- `containers-images.png` — the same tab on Images: name, size, created, id.

A Kubernetes capture waits for a cluster on this machine (`hs-k3s` was
stopped when these were taken).

- `db-designer.png` (2026-11-06, FEAT-0103): the bench MySQL `shop.tickets` in the table designer with a column removed, the generated `ALTER TABLE … DROP COLUMN` in the script panel; release build, 1736×900 window.
- `db-schema-ddl.png` (2026-12-06, FEAT-0104): the bench PostgreSQL `shop` with the Databases group open and the Drop Schema dialog for a scratch schema, its name typed; debug build, 1736×900 window, PrintWindow capture, quantised with `magick -colors 256 -depth 8`.

- **Retaken 2026-12-09 (CR-0109):** `home.png` - Home on a scratch
  `--data-dir` at 1736x900, each Get Started icon in its own colour;
  PrintWindow capture, quantised with `magick -colors 256 -depth 8`.

## 2026-12-28: a repository of several projects (FEAT-0230)

`editor-subprojects.png`, from a debug build on a scratch `--data-dir` at
1736x900, quantised with `magick -colors 256 -depth 8`. The project is a
sample made for the picture: a `flutter` folder with a `pubspec.yaml` and
a `java` folder with a one-module Maven build.

## 2026-12-28: a gRPC request (FEAT-0227)

`api-grpc.png`, from the debug build of `batch/v0.29.0` on a scratch
`--data-dir` at 1736x900, quantised with `magick -colors 256 -depth 8`.
The server is the crate's own example (`grpc_server`, bench/README.md) on
the loopback address; the order is its sample.

## 2026-12-28: the audit log and presentation mode (FEAT-0228, FEAT-0229)

`settings-audit.png` and `shell-presentation.png`, from the debug build of
`batch/v0.30.0` on a scratch `--data-dir` at 1736x900, quantised with
`magick -colors 256 -depth 8`. The audit records are samples written for the
picture; the two SSH hosts are `example.com` names, never connected.

## 2026-12-29: environment health and Notify When Done (FEAT-0231, FEAT-0232)

`home.png` and `settings-general.png`, retaken from the debug build of
`batch/v0.31.0` on a scratch `--data-dir`, quantised with
`magick -colors 256 -depth 8`. The servers that answer are stand-ins on the
loopback address; the hosts are `example.com` names, never connected.

## 2026-12-29: runbooks (FEAT-0234)

`scratchpad-runbook.png`, from the debug build of `batch/v0.33.0` on a
scratch `--data-dir`, quantised with `magick -colors 256 -depth 8`. The
note, its SQLite file and the API behind it are made up.

## 2026-12-30: the data tools (FEAT-0243 to FEAT-0247)

`db-pin.png`, `s3-map.png`, `queue-send-back.png`, `identity-why.png` and
`etl-tables.png`, from the debug build of `batch/v0.36.0` on a scratch
`--data-dir`, quantised with `magick -colors 256 -depth 8`. The S3 store
and the Keycloak are stand-ins on the loopback address, the broker is a
throwaway RabbitMQ, and the databases, the Hop project and every name in
them are made up.

## 2026-12-30: the operations tools (FEAT-0248 to FEAT-0252)

`terminal-commands.png`, from the debug build of `batch/v0.37.0` on a scratch
`--data-dir`, quantised with `magick -colors 256 -depth 8`; the prompt is a
plain one set for the picture.

`ssh-many-hosts.png`: three temporary containers with OpenSSH, one with an
older `/etc/app-version`, and one address where nothing listens.

`logs-patterns.png`: the log of a TeamCity build agent, 12,604 lines in 274
patterns, with the sidebar hidden.

`containers-why.png`: a pod on a local k3s that fills its 24 MiB on purpose.

`automation-compare.png`: a Jenkins job run twice, the second time with
`FAIL` set.

## 2026-12-31: the developer tools (FEAT-0253 to FEAT-0259)

From the debug build of `batch/v0.38.0` on a scratch `--data-dir`, quantised
with `magick -colors 256 -depth 8`; every project and name is made up.

`editor-local-history.png`: a small Cargo project, one line changed and saved.

`editor-tests.png`: a small Maven project with a mistake in it, one class run.

`git-bisect.png`: a repository of a dozen made-up commits, the first try.

`tracker-start-work.png`: issues of a test Forgejo.

`browser-requests.png`: a made-up page on the loopback address, sending to
httpbin.

`devtools-chain.png`: a made-up order, gzipped and in Base64.

`graphics-from-namespace.png`: a namespace of a local k3s with a made-up shop.

## 2026-12-31: shell comfort (FEAT-0260 to FEAT-0262)

From the debug build of `batch/v0.39.0` on a scratch `--data-dir`, quantised
with `magick -colors 256 -depth 8`; every host and name is made up.

`shell-compact.png`: a query on a SQLite sample, rows set to Compact.

`home-guide.png`: Home with Bring Your Work In showing.

`home-dbeaver.png`: the confirmation after a made-up DBeaver
`data-sources.json` was picked from the guide.

`undo-delete.png`: Settings → Connections just after a host imported from a
made-up OpenSSH config was deleted.
