# Changelog

All notable changes to HyperStack are recorded here. The release workflow
prepends a section for every version it publishes, generated from the
Conventional Commit subjects since the previous tag (see
[docs/09-ci-cd-and-updates.md](docs/09-ci-cd-and-updates.md) §6). Do not edit
released sections by hand.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) · Versioning:
[Semantic Versioning](https://semver.org/).

## Unreleased

### Added

- Elasticsearch and OpenSearch: the `elasticsearch` connection is a working one - a form of its own in Settings → Connections (URL, a credential of None, Username and Password, Token or API Key with only that kind's fields, Verify TLS, CA File, Kibana URL, Default Index Pattern), the secret kept in the vault and listed in Settings → Security, Use Saved Credential, and Test Connection, which says which product answered, its version and the cluster's name; an address that carries a user name or a password is refused, never saved; behind it one client in `hs_core::elastic` for the Logs source and the NoSQL Search tab still to come - info, health, indices, mappings, aliases, lifecycle, search and the point in time in both products' spellings, a refusal said in the server's own words (FEAT-0167, depth phase M)
- Logs: an Elasticsearch or OpenSearch index pattern as a source - Add Source offers **Elasticsearch (Index Pattern)**: a saved connection picked with its mark, the Index Pattern and the Time Field as fields filled from the cluster (its open indices, the pattern's date fields) and plain text when it cannot be reached, a Query that is a Lucene query string or, when it starts with a brace, Query DSL, Follow with its interval, History Lines up to 10,000 and Test Connection, which says how many documents match and how many of them the first read covers; the newest lines of the last 24 hours are read first, each hit a record with its time, its level and the document's fields flattened to dotted paths with `_index` and `_id`; Follow reads the last 30 seconds again each interval and drops what it holds by `_index` and `_id`, so a document that becomes searchable late is still shown; Load Older reads the page before the oldest line inside a point in time where the server has one, and a second crowded with more documents than a page is read whole; an answer some shards did not give is said in the status line; a bad query, a missing index, a pattern that matches nothing and a refused credential are the tab's error state in the server's own words; the source wears Elasticsearch's mark and its rotating colour (FEAT-0168)
- NoSQL: an Elasticsearch or OpenSearch connection opens in a **Search** tab of its own - a browse column of the cluster's indices (each with its health's colour), aliases and data streams, with a filter, Show Hidden and Refresh, hidden by the toolbar's first item and resizable; an **Overview** table of the indices (health, status, documents, deleted, size in bytes, primaries, replicas); and for an index, an alias or a pattern typed or picked, **Search** - a Query DSL body in the editor, a quick bar that writes the body for a Lucene query string, Run on Ctrl+Enter as a job that can be cancelled, the hits as a table, a tree or JSON with `_id` and `_score` first and the picked hit beside the list, Load More by `search_after` or `from`, the answer's aggregations, and a status line with the hits, the total and the time - **Mappings** (field, type, analyzer, options, and the raw JSON), **Aliases** and **Lifecycle**; the header band names the product, its version, the cluster and its health; the tab only reads, and a search body is sent to `_search` whatever it says; the dashboard and the sidebar show the profile by its address's host and offer Add Elasticsearch; Connect and a new profile's Save open the kind in this tab (FEAT-0169)
- Kibana: **Open in Kibana** on the Logs toolbar for an Elasticsearch source and on the NoSQL Search tab's toolbar opens Discover in the Browser on the pattern's data view, with the query on screen (Lucene in the query bar, Query DSL as a filter) and the time range the Logs tab has read (all time from the Search tab); it is drawn disabled with its reason while the connection has no Kibana URL or Kibana's data views are still being read, and the address never carries a credential; the Search tab's browse column gains **Saved Objects** - Kibana's dashboards, saved searches and data views, each opened in the Browser, with its own loading, empty and error states, so a Kibana that refuses leaves the rest of the tab working; OpenSearch Dashboards is recognised and said to be not supported yet (FEAT-0170)
- NoSQL: the dashboard's card for an Elasticsearch or OpenSearch connection shows the cluster's health - a dot in green, yellow or red with the word, the nodes and the unassigned shards (`Yellow · 1 node · 3 unassigned`) - asked once each time the dashboard is shown and again with **Refresh Health** in Start Here, never on a timer; a cluster that does not answer or refuses, and a connection whose secret is in the locked vault, say so on the card; `hs_ui::dashboard::saved_dashboard_with_status` draws it, and every other dashboard is unchanged (FEAT-0171)
- NoSQL: a **Cassandra / ScyllaDB** connection (`cassandra`) through the pure-Rust `scylla` 1.10 driver (ADR-040, TLS through the workspace's own rustls and ring configuration, no OpenSSL) - the Settings → Connections form shows only what the store needs (Contact Points, Port, Keyspace, Datacenter, User, Password in the vault, TLS with Verify TLS and CA File; no URL import and no SSH tunnel; Keyspace and Datacenter are pick fields filled from the last Test Connection), **Test Connection** runs a CQL query of `system.local` and names the product, its release, the cluster and the datacenter (`Cassandra 5.0.9 · hs-bench · dc1`), a datacenter the cluster lacks is refused naming the ones it has, and the tab opens, names the server's version and lists the keyspaces (the user's first, `system*` last) in a column that speaks of keyspaces, each saying its tables come in a later version; the sidebar, the dashboard, Home's launcher and Settings → Security list the kind with Cassandra's mark; tables, rows and the CQL console follow (FEAT-0172, depth phase I)
- NoSQL: a Cassandra connection's keyspaces, tables and rows - the tree lists each keyspace's tables and views (the key in a table's tooltip, the `system*` keyspaces last and muted), Find is a `SELECT` with the filter box after `WHERE` and pages by the driver's paging state (**Next**, **Previous** over the pages walked, **Page n**; no skip), each row a document by the spec's type table (decimals and varints whole, nanosecond times, `NaN` and `Infinity` as strings) with the key columns first and marked, and **Save**, **New Row** and **Delete** show the CQL statement in **Review the Statement** and run exactly that (`UPDATE` of what changed on the whole key, `INSERT` that says it overwrites, `DELETE` on the whole key; key columns, counters and shortened blobs refused in words; the read-only and protected-environment guards before and after the review); Count says it is a full scan, Delete Matching is disabled with the reason, Indexes lists the primary key and the secondary indexes; a read in flight can be cancelled (**NoSQL: Cancel the Read**, and on closing the tab), and Next Page and Previous Page are palette commands (FEAT-0173, depth phase I)
- NoSQL: a **CQL Console** sub-tab for a Cassandra connection - one statement in the editor with completion from the schema (keyspaces, tables, the columns of the statement's table, functions, keywords), **Run** on Ctrl+Enter (rebindable), the rows in the shared grid a page at a time with Previous and Next, and Cancel for a read; each statement classified by its first keyword before it is sent (reads run, `INSERT`/`UPDATE`/`DELETE`/`BATCH` are asked first, `TRUNCATE`/`DROP`/`ALTER`/`CREATE`/`GRANT`/`REVOKE` ask for the object's name typed), every write refused on a protected environment until Allow Writes and `TRUNCATE` and `DROP` refused there outright; History keeps each statement and its row count, never the rows, with a password masked (FEAT-0174, depth phase I)

### Fixed

- Toasts: a long message wraps inside its box instead of running off both edges of the window (`hs_ui::toast`, every tool); the NoSQL activity says a failed Find in the pane, keeps each table's filter to that table, and for Cassandra counts rows and keeps an empty table's header (FEAT-0173)
- NoSQL: the Elasticsearch Search tab stays in its column beside the hit's preview - its quick bar measured the whole row's width and ran past the column, drawing the Search button, the body and the hits under the preview; the view is now laid out in the width the split leaves it and clipped to it, and the preview cannot open so wide that the view keeps less than 360 px; the quick bar's Search button is no longer squeezed into a letter a line in a narrow column, the field taking the row and Size and Search wrapping whole (FEAT-0169)
- Logs: a source that measures no bytes - Grafana, Elasticsearch - shows its lines alone in the toolbar, not "0 B · 551 lines" (FEAT-0168)
- Kibana and the cluster health card after their review: Open in Kibana opens on the data view closest to the pattern (honouring a data view's exclusions), finds data views however many dashboards Kibana keeps, takes a Kibana URL pasted from the address bar as its base, says when Kibana was not reached, and says in a toast why its palette command cannot act; the Search tab's Refresh reads the profile's Kibana URL again; a health card that said the vault was locked is asked again once it is unlocked, a cluster still being read is not asked a second time and its card keeps its last answer while it refreshes, a read waits 15 s at most, the cards are centred on their lines with the status as their tooltip, and the button and the palette both say Refresh Cluster Health (FEAT-0170, FEAT-0171)
- NoSQL: the Elasticsearch Search tab after its review - Load More no longer copies every hit it holds (pages are shared and only the new page is laid out) and stops at 10,000 hits held with the reason; a search cancelled from the Jobs panel no longer leaves the tab "Searching…"; an index hidden by the server's `index.hidden` setting is hidden whatever its name, there and in the Logs source's Index Pattern list; each part of the tab is laid out only when its own input changed, the health dots follow a theme switch, and an earlier read of the cluster or of Kibana's saved objects no longer overwrites a later one; the browse column draws only the rows on screen; the Lifecycle table fits its pane, hit, alias and saved-object rows wear their Material pictures, every view and toggle has a palette command, and every sentence of the tab is from the locale (closed indices read Closed). Open in Kibana from a Logs tab whose Follow was turned off now covers the lines Follow brought, and Refresh Cluster Health is listed only on the NoSQL dashboard (FEAT-0169, FEAT-0170, FEAT-0171)

## 0.161.0 — 2026-12-03

### Added

- Issues in the Forge section (88d15cb2)
- Pull and merge requests in the Forge section (7963b114)
- The Checks view of the head commit (8b551f1f)
- The Forge section of the repository tree (6bf5f917)
- A client for the forge behind a repository (22c12cc0)

### Fixed

- Show a refused forge read whole, and follow the helper's new shape (a74ebe8f)
- Ask the saved credential before the machine's own helper (dedaee20)
- What the review and the UI audit found in the forge work (11bf553c)

## 0.160.0 — 2026-12-03

### Added

- Follow the log files a web server serves (b39b901f)

### Fixed

- Open a source added from the dashboard in its own tab (3bdbe427)

## 0.159.1 — 2026-12-02

### Fixed

- Take twelve kinds of work off the UI thread (5db4e395)

## 0.159.0 — 2026-12-02

### Added

- Keys for tabs and activities, a stall watch, Loading in the status bar (0a764df3)

## 0.158.0 — 2026-12-01

### Added

- YAML and JSON, QR codes, Lorem Ipsum, delimited text, Format (3ecf9d47)

## 0.157.0 — 2026-12-01

### Added

- The pipeline and workflow canvas, with Export SVG (c0eefecd)

### Fixed

- A table in a short pane stays inside it (6d1e0321)

## 0.156.0 — 2026-12-01

### Added

- The project tree, its filter, Search and Recent (88b3ca97)

## 0.155.0 — 2026-11-30

### Added

- Colour emoji wherever text is drawn, Noto Color or Twemoji (fbb9089f)

## 0.154.0 — 2026-11-30

### Added

- A font setting for the note, Fira Code by default (89171631)
- The ETL activity's shell for Apache Hop projects (e75faabb)

## 0.153.1 — 2026-11-30

### Fixed

- Close out v0.9.0 - SSPI dropped, sign-in errors and the SQL note reworded (b5db0eeb)

## 0.153.0 — 2026-11-30

### Added

- NTLM sign-in for Power BI Report Server (bd3118fd)

## 0.152.0 — 2026-11-29

### Added

- A combo's second axis, the card's colours, value lists and number formatting (bdca0dd4)

## 0.151.1 — 2026-11-29

### Fixed

- Curve25519-dalek 5.1.0 for the new advisory (d5cdb685)
- A Power BI KPI's trend draws (acd6e7b7)

## 0.151.0 — 2026-11-29

### Added

- A Grafana panel's picture, absolute ranges and nested folders (b3e7313f)

## 0.150.1 — 2026-11-29

### Fixed

- The Grafana tree, time cells and tile text (f78f3cf7)

## 0.150.0 — 2026-11-29

### Added

- Load Older for a Grafana source (d5543435)

### Fixed

- Draw a Grafana panel at Grafana's grid row (6c7bb7db)

## 0.149.0 — 2026-11-29

### Added

- A Grafana source (aa971bb3)
- A Grafana provider and the shared Grafana client (054db3ff)

### Fixed

- Name a Grafana service-account token as such (b0e65994)
- A Grafana source's history default and its read error (2cec05fa)

## 0.148.0 — 2026-11-29

### Added

- The Power BI Report Server provider (b0425570)

## 0.147.0 — 2026-11-28

### Added

- The Apache Superset provider (86ef4026)

## 0.146.0 — 2026-11-27

### Added

- The SAS Viya provider (cafd2944)

### Fixed

- Format the SAS Viya live test and name the preview inbox type (21e3bf2c)

## 0.145.0 — 2026-11-27

### Added

- The Tableau Server provider (ec574119)

## 0.144.0 — 2026-11-27

### Added

- SQL colours and completion, and Open in Database (8bb6c6fb)

## 0.143.0 — 2026-11-27

### Added

- The Databases section and an SQL page for a Metabase server (babadbbd)

## 0.142.0 — 2026-11-27

### Added

- A Metabase dashboard on its grid, with tabs, filters and tile runs (9b8ef404)

## 0.141.0 — 2026-11-27

### Added

- Run a Metabase question and show it as a chart, a table or its SQL (5823367e)

## 0.140.0 — 2026-11-26

### Added

- The collection tree, filter and Search for a Metabase server (62a140cb)

## 0.139.1 — 2026-11-26

### Fixed

- Offer Test Connection for a Metabase server (a52ea89e)

## 0.139.0 — 2026-11-26

### Added

- Analytics activity with Metabase sign-in, Settings page and dashboard (bc9be664)

## 0.138.3 — 2026-11-26

### Changed

- Update Claude Advisor (36e1f63f)

## 0.138.2 — 2026-11-26

### Fixed

- Credentials cells on one middle line, JSON laid out in previews (v0.8.2) (e3f8ca3c)

## 0.138.1 — 2026-11-20

### Fixed

- The owner's list of 2026-11-20 (v0.8.1) (c3264a90)

## 0.138.0 — 2026-11-20

### Added

- The Directory section for an LDAP server (4e3dc581)

## 0.137.0 — 2026-11-19

### Added

- LDAP directories through the Users and Groups pages (bdcac09a)

## 0.136.0 — 2026-11-18

### Added

- Sign in to a single-sign-on TeamCity with the browser's session (358ca457)

## 0.135.1 — 2026-11-18

### Fixed

- The Package Library title wears its tab's mark (8d8d1f2e)
- Put the Git repo project row on one middle line (be953df5)

## 0.135.0 — 2026-11-18

### Added

- Sign in to an older TeamCity (9.x) with a domain password (97cdc0fa)

## 0.134.2 — 2026-11-18

### Fixed

- Reconnect an open tab when its profile is edited (ddfc45b4)

## 0.134.1 — 2026-11-17

### Fixed

- Reconnect an open tab when its profile is edited (0ba2e43d)

## 0.134.0 — 2026-11-17

### Added

- Read the server version for Nexus, WebDAV, MinIO, Kafka and Redmine (58d0eaa4)

### Fixed

- Identity event dates use the local day, and Test Connection errors read in sentence case (2c8a0d60)

### Security

- Take zip 9.0.5 and list chrono's unmaintained notice in deny.toml (8cfa3de9)

## 0.133.0 — 2026-11-15

### Added

- Finish the Identity screens and read Keycloak's version (fe1720ae)
- Show the server version in more work-pane headers (d7bd944e)
- The Identity screens - Settings, dashboard, tab and every section (57b754b2)
- IDM activity foundation - provider trait, Keycloak provider, guarded writes, audit (24ed0a09)

## 0.132.2 — 2026-11-13

### Fixed

- Iterate instead of indexing in two reorder lists (clippy on Rust 1.100) (4d875e01)

### Security

- Move russh to 0.65 for RUSTSEC-2026-0495 (044f9e73)

## 0.132.1 — 2026-11-09

### Fixed

- Settings rows put label and Apply on the fields' middle line (66a15767)
- A picture from the command line opens in Graphics, not as bytes (05fe8129)

### Security

- Move the bundled SQLite to 3.54.1 (rusqlite 0.41) (d5a180b3)

## 0.132.0 — 2026-11-09

### Added

- A new application icon - the code stack ringed by tool tiles (757a85f6)
- Evaluate only while paused, and say when the user stopped a run (bd88fca1)

### Fixed

- A hidden browse column comes back at the width the user gave it (d4bb7992)
- The S3 columns fill their width; UI tests for the browse columns (7298b887)
- Find and replace bars use the standard text field (3d1371fd)
- Keep the debug console's output above its evaluate field (61c17b85)
- Stop reading every repository's picture from disk each frame (022e9780)

## 0.131.2 — 2026-11-08

### Fixed

- Clear the debug panel's last pause when a session ends (6e940c97)

## 0.131.1 — 2026-11-07

### Fixed

- The debug panel keeps its height instead of covering the editor (8800ecba)

## 0.131.0 — 2026-11-07

### Added

- A structured header for the preview column (6c90fb28)
- Icon+label buttons everywhere, S3 preview, Redis Slow Log table, NoSQL JSON column, variable tooltips, shell focus (65b14b18)

## 0.130.0 — 2026-11-07

### Added

- Devtools forms, marked titles and tabs, Open Here icons, row middle lines (3ed359a1)
- Dropdown marks by kind, 18 colour schemes, environment tiers, lettered workspace tiles (a59b8d5d)

## 0.129.0 — 2026-11-06

### Added

- Settings forms standard, headers and tabs in colour, hover without growth, log level words (112e85e5)
- SSH marks and monitor, dropdowns, toolbar sizes, item columns, tool pictures, log colours, product logos (36b6b3aa)

### Fixed

- Readable selected rows, fitted tab titles, menu glyphs and the other screen-check defects (35f4aca8)

## 0.128.0 — 2026-11-06

### Added

- History and saved-item menus, Material list icons, tab-row minimums, Logs source colours (6b15a865)
- One layout standard applied; coloured icons in tabs, dashboards and the palette (6869df8e)

## 0.127.0 — 2026-11-06

### Added

- A table designer tab - columns, indexes and keys as a form, the script before it runs (89c3abce)
- ALTER generation from a table edit, per engine (ceb8e19a)

## 0.126.0 — 2026-11-06

### Added

- Coloured icons on the Browser side tabs and the Logs sidebar rows (6fd68d50)
- A Saved Hosts card and an Add Host button on the dashboard (22f4322e)

### Fixed

- Saved commands and configs open, in colour, cut to the row (043e447a)

## 0.125.0 — 2026-11-05

### Added

- The AI Assistant's services draw their marks in colour (cd4a9eb2)

### Fixed

- List rows cut their title and subtitle to the row with an ellipsis (8f56d03c)

## 0.124.0 — 2026-11-05

### Added

- The Git page's lists wear the sidebar's marks (b4fa1e16)
- Clone a host repository into a folder the user picks, and register it as an Editor project (06a980af)

### Fixed

- A host click no longer takes over an open repository tab (e0fc9c35)

## 0.123.0 — 2026-11-05

### Added

- Brand marks for Puppet, Qdrant, MQTT, S3, Redmine, MySQL and MariaDB; Kafka's glyph in teal (35d9ec9e)
- Puppet - PuppetDB nodes, reports and logs, a deploy through the orchestrator (f197a9db)

## 0.122.0 — 2026-11-05

### Added

- Rename, delete, upload and a branch picker in Files; shallow clones from hosts (27243e68)

### Fixed

- Enter submits the Files prompts; FEAT-0102 verified in the app (9210b4e6)

## 0.121.0 — 2026-11-05

### Added

- The Files view - read, edit and add files in a repository (ee2f9273)

## 0.120.0 — 2026-11-05

### Added

- Sidebar tab icons, library colour, focus on open, Recent glyphs, dashboard marks, no growth on hover (65bd750c)
- A tab per host with its repositories, and the language logo on repository rows and tabs (377bccd4)

## 0.119.0 — 2026-11-05

### Added

- S3 kind colours on rows and tabs, a narrower calendar, centred table cells with a bolder header, tighter Home toolbar (b38d779a)
- The folder column is a tree that expands in place (50edfffe)
- Each query tab keeps its own results; double-click a cell to edit it (e400a4c8)
- Server-fed Assignee, Priority and ref, a date picker, a laid-out run log (e6fb53ed)
- Credentials at page width, ODBC client hints, Home toolbar names, the UI standard written down (178b8e44)
- Name a forward when creating it (42e97307)
- List key folders before bare keys, each by name (54cecf73)

## 0.118.2 — 2026-11-05

### Changed

- Release 0.118.2

## 0.118.1 — 2026-11-04

### Changed

- Release 0.118.1

## 0.118.0 — 2026-11-04

### Added

- Fal.ai as an image provider with a model chosen per purpose (da0b1d38)

## 0.117.0 — 2026-11-04

### Added

- Product, OS, shell and language logos in their own colours (dd31dc1a)
- Folder column, toolbar and Source Control layout (e1d659f5)
- Add and Manage buttons land on the right form or list (8a602b9d)

### Fixed

- Start Here's primary button reads on the light theme (cbb46092)

## 0.116.0 — 2026-11-03

### Added

- Remove From List deletes a profile and its credentials (9edbe88f)
- Add lands on a focused form, and Save opens what it added (364613f8)

### Fixed

- Deleting a connection deletes its stored credentials too (17eb9dc7)
- A slow or crashing terminal probe no longer sinks the run (2983ba93)

## 0.115.2 — 2026-11-03

### Fixed

- Fixed and pinned tabs size to their name (5bd4d5a3)

## 0.115.1 — 2026-11-03

### Fixed

- Opening the activity no longer hangs the app (01697de5)

## 0.115.0 — 2026-11-02

### Added

- Material icons for the items every work pane lists (0f3661dd)

### Fixed

- Open the file a record names, or say why not (f6d5351e)
- Hold the debug panel at the size it was dragged to (a0c2e31e)
- Four of BUG-0037's six reports (5b2a50c8)

### Security

- Pulldown-cmark 0.13.6 for RUSTSEC-2026-0433 (8be162e2)

## 0.114.0 — 2026-11-01

### Added

- Verify the new engines and keep an ODBC session alive on a driver panic (cadceab6)
- SQL Server, ClickHouse, DuckDB, Oracle and Db2 engines (e19d6983)
- Count folders on the dashboard and draw folder glyphs larger (398f2bba)

### Fixed

- List every saved credential in Settings -> Security (a31c27f2)

## 0.113.0 — 2026-10-31

### Added

- Tracker activity for Jira, Redmine, GitHub, GitLab and Forgejo issues and Confluence pages (depth programme phase N) (87b9a62a)

### Fixed

- Let gui-smoke wheel scroll down (5688155e)

## 0.112.0 — 2026-10-31

### Added

- Automation activity for Jenkins, TeamCity, GitHub Actions, GitLab CI, Forgejo Actions and AWX (depth programme phase K) (12af07c1)

### Fixed

- Keep the command queued behind a poll (4dd2ee0d)

## 0.111.0 — 2026-10-31

### Added

- Queue activity for RabbitMQ, Kafka, Redis Streams, NATS and MQTT (depth programme phase L) (35c02a2b)

## 0.110.0 — 2026-10-31

### Added

- Folders and subfolders for notes (depth programme phase O) (3e82911f)

## 0.109.0 — 2026-10-30

### Added

- Export the ER diagram as SVG, and verify phase H on live servers (b26f5036)
- ER diagram, DDL generator, schema and data compare (depth programme phase H) (67077806)

## 0.108.0 — 2026-10-30

### Added

- Devtools depth - network checks, listening ports, snippets and a .env editor (03ec8901)

## 0.107.0 — 2026-10-30

### Added

- Object details with tags and versions, folder sync, policy viewer (depth programme phase F) (7e26f617)
- Tunnels pane with forwards kept per host, broadcast input, server monitor (depth programme phase E) (ef492ed9)

## 0.106.0 — 2026-10-30

### Added

- Journald and Windows Event Log sources, merged views, statistics and alerts (depth programme phase D) (8c2df919)

## 0.105.0 — 2026-10-30

### Added

- Explain tree, inline editing, CSV import, Excel export; vault Redis and NoSQL typed secrets (depth programme phase B) (84fe26fd)

## 0.104.0 — 2026-10-30

### Added

- Info dashboard, Slowlog, Client List, big keys, bulk ops, Pub/Sub and Streams (depth programme phase A) (cf605031)

## 0.103.1 — 2026-10-30

### Fixed

- Settings lists keep their form in a right column (795b750c)

## 0.103.0 — 2026-10-29

### Added

- The Git activity's polish (phase 6): dashboard figures, host avatars, palette commands, keyboard (20871efc)

## 0.102.0 — 2026-10-29

### Added

- The Git activity's AI Assistant (phase 5) (108ef9e7)

## 0.101.0 — 2026-10-29

### Added

- The Git activity's hosts (phase 4): Fetch Project, Clone and Save, credential hand-off (b72faa3d)

## 0.100.0 — 2026-10-29

### Added

- The Git activity's operations (phase 3) and a Devtools toolbar row (43b0b527)

## 0.98.0 — 2026-10-29

### Added

- A Git activity with saved repositories, File Status and Settings ΓåÆ Git (phase 1) (e5250658)

## 0.97.0 — 2026-10-29

### Added

- Scratchpad notes resolve variables and open their links in the Browser (37912c84)
- Compare a collection's variables with another collection, and sync them (b48f7383)

## 0.96.0 — 2026-10-29

### Added

- Application-wide global variables, and collection/global cards in Settings (2389d413)

## 0.95.1 — 2026-10-29

### Fixed

- Eight findings from testing - workspace parking, browser focus, scripts, Apply, probes, Java run, SSH cd (fedea911)

## 0.95.0 — 2026-10-28

### Added

- Lay every activity's dashboard out as a page (36500d10)

### Security

- Update pulldown-cmark and move off a yanked crypto-bigint (4ad5d04c)

## 0.94.0 — 2026-10-27

### Added

- Lay the Editor dashboard out as a page (4cc420d1)

## 0.93.0 — 2026-10-27

### Added

- Lay the Scratchpad dashboard out as a page (8f471b89)

### Fixed

- The Editor kept losing its dashboard (e9f926ef)

## 0.92.0 — 2026-10-26

### Added

- Pick a project's language, Open Here in the Editor, and named actions (6c9e45e4)
- Add a project the way a connection is added, and two fixes (e524ccc3)

### Fixed

- Removing a project closes its tabs, and Open Folder As Project finds the form (dd72d7db)

## 0.91.0 — 2026-10-26

### Added

- The last header bands, and toolbars that break onto rows (25da28cd)

### Fixed

- A Devtools result lines up with the cards around it (136f2c19)

## 0.90.0 — 2026-10-26

### Added

- Header bands for the Container and API Client work panes (ba609f5c)
- Header bands for the Redis, NoSQL and S3 work panes (633f8e58)
- A header band on every work pane, and fields you can see (f2be55a1)

### Fixed

- New Tunnel no longer hides the saved SSH hosts (de99e921)
- Tooltips above the cursor in the title bar, and a Logs column that resizes (767642c2)

## 0.89.1 — 2026-10-26

### Fixed

- The project list went blank while a project was being edited (7a1c61ce)

## 0.89.0 — 2026-10-26

### Added

- Lay the Editor activity out around projects (ed8020aa)

## 0.88.0 — 2026-10-26

### Added

- Settings opens the Editor page with a project list (823f241e)
- The workspace keeps a project list for the Editor activity (eda2f0fe)
- Every toolbar button carries its icon and its name (9724babb)

### Fixed

- A saved AI provider wears its own service's mark (8b970ac8)

## 0.87.0 — 2026-10-26

### Added

- Every connection kind and AI provider wears its own mark (e2d01101)
- Hosts and shells wear their own logo, and the title bar says where you are (d69c7fae)
- A tab wears its own item's icon, not its activity's (fb37cac7)
- Outline the coloured activity icons, and a switch for it (ae9b5c08)

### Fixed

- Draw brand marks at the size of the icons beside them (9da33818)
- Tooltips above the cursor, and four reports from the sidebar (d448cafe)

## 0.86.1 — 2026-10-25

### Fixed

- Hide the add-tab button in the Container activity (f4e17013)
- New Note and the strip's + open a tab instead of doing nothing (6caa055c)
- Close the window without hanging, and a toolbar over the pane it acts on (7b9e2eb8)

## 0.86.0 — 2026-10-24

### Added

- Edit This Connection, Connect, and detail views for every Docker list (d7900892)

## 0.85.0 — 2026-10-24

### Added

- An assistant, action blocks and a Problems feed for containers (484c5796)
- Open a shell inside a pod from the Container activity (6e200ec9)

## 0.84.0 — 2026-10-24

### Added

- Write to a Kubernetes cluster from the Container activity (5484d353)
- Read a Kubernetes cluster in the Container activity (f458e1c0)
- Qdrant in the NoSQL activity, and saved registry credentials (da82c556)
- WebDAV and Nexus Repository in the object browser (c97863a6)
- An ObjectStore trait with WebDAV and Nexus clients (288cb934)
- Valkey as a connection kind of its own (3ada9c48)
- Compose projects and Swarm in the Container activity (4aeaabd4)
- The Portainer-shaped Docker pane, clickable ports and Scan Local (9f85ef6a)
- Container activity phase 3, the activity itself (92f2c324)
- Container activity phase 2, the Docker and Podman driver (8e79329f)
- Container activity phase 1, and make DataTable scroll (0e4b22b4)

### Fixed

- Strip terminal escapes from log lines at ingest (3d5714c4)
- Make the whole workspace row clickable and size its menu to fit (abdf51f1)
- Show Open Here on the Container dashboard, as every activity does (0fb26618)

### Security

- Take crypto-bigint 0.7.6 for RUSTSEC-2026-0387 (4a569cac)

## 0.83.0 — 2026-10-23

### Added

- A cross-tool searcher registry, and Find Everywhere on top of it (30bde722)
- The time strip, window compare, investigations and a Problems inbox (10548e94)

## 0.82.1 — 2026-10-23

### Fixed

- Four Logs reports, providers in a card, and image properties (717279e6)

## 0.82.0 — 2026-10-23

### Added

- Summarise a thread dump by state, and follow its deadlock cycle (e44487c9)
- Read JVM thread dumps, and stop the assistant hanging on a picture (c580ec5e)

## 0.81.0 — 2026-10-23

### Added

- Configurable AI Assistant prompt buttons (a2e9423d)

### Fixed

- Find Docker and systemd inside WSL (a05c0f4c)
- Logs service detection, tab names, and a scan per tab (bdd9d736)

### Security

- Take the tokio 1.54.1 fix for the AsyncFd unsoundness (6b508066)

## 0.80.1 — 2026-10-23

### Fixed

- Colour the level word, fill the service form, fit assistant tables (d9d1fc3d)

## 0.80.0 — 2026-10-23

### Added

- Logs sidebar sections, Running Service, horizontal scrolling (3685aadd)
- An assistant, a dashboard and three Logs fixes (09a67cd3)
- Collapse repeats in the Logs tool (b9c9e753)

### Fixed

- Read every level alias, in any case (f51cbb3a)
- Restore the database screenshots deleted by a stray glob (cef5e3b7)

### Security

- Take the ctutils fix for RUSTSEC-2026-0385 (31e4c2ef)

## 0.79.0 — 2026-10-23

### Added

- Redaction rules for the Logs tool (d7123b4d)

### Fixed

- Read every shape ComfyUI describes a combo input in (453d8e81)

## 0.78.0 — 2026-10-22

### Added

- Remove split panes (0d59d4e0)

## 0.77.0 — 2026-10-22

### Added

- A strict 1720 x 860 minimum window, Full Screen or Custom only (4b43ca79)

## 0.76.0 — 2026-10-22

### Added

- Resize the window from Settings, General, Startup (55343765)

## 0.75.0 — 2026-10-22

### Added

- The Graphics sidebar uses the shared tool-list row (bd807d17)
- Upscale as its own job, enhance stops resizing, bigger workspace logos (34c198ac)

## 0.74.0 — 2026-10-22

### Added

- Update from the release zip, per-workspace rail and sidebar, plain activity icons (b190e9ef)

## 0.73.0 — 2026-10-22

### Added

- Logs activity, Logs dock tab, readable ComfyUI errors, assistant layout (626e8eff)

### Fixed

- Compact the rail, measure the assistant composer, open logs at the tail; retake every screenshot (3f6ca719)
- Update the tool-logs lock entry to 0.72.0 (95086d14)

## 0.72.0 — 2026-10-22

### Added

- OAuth 2.0 and AWS SigV4 authentication in the API client (095366f9)

### Fixed

- Ask the server for transaction state, import and export off the UI thread, mock the image servers (e6bc9430)

## 0.71.1 — 2026-10-22

### Fixed

- Fluent for every diagram label, protected-host guards in SSH (364c3272)

## 0.71.0 — 2026-10-22

### Added

- Tabbed Manage Collection, live variable edits, Graphics function icons and Image menu (f38e8e63)

## 0.70.0 — 2026-10-22

### Added

- Self-hosted image providers, capability-grouped AI settings, rendered answers (d67acd71)

## 0.69.0 — 2026-10-22

### Added

- Edit and enhance the current picture through 1min.AI (3751fc5b)

## 0.68.0 — 2026-10-21

### Added

- DeepSeek in the AI gallery, SDXL 1.0 as the default image model (427a0a9a)
- Package libraries, Manage Collection, AI pictures, per-activity sidebars (9f4cbe71)

## 0.67.0 — 2026-10-21

### Added

- Frame-to-frame edges and icon-only ERD/sequence toolbar buttons (876576f0)

## 0.66.0 — 2026-10-21

### Added

- Sequence note strips and draw.io image cells (7aebfff7)

### Fixed

- Review pass over the week's code, narrow-window toolbars and panels (4ae67227)

## 0.65.0 — 2026-10-21

### Added

- Choose a draw.io page on import (cdffdb8f)
- Finish sequence fragment ranges and ERD DDL import (80b52fc9)

### Fixed

- Diagram editor polish, markdown assistant, API rename dedup (37caa302)

## 0.64.0 — 2026-10-21

### Added

- Add structured ERD columns and sequence fragments (4d07674d)

## 0.63.0 — 2026-10-21

### Added

- Continue graphics R2 with schema migration and diagram types (8b544666)

## 0.62.2 — 2026-10-21

### Fixed

- Place the edge label indicator on the painted label (e1811f85)
- Tidy frame title controls and label indicators (5fadaeee)

## 0.62.1 — 2026-10-21

### Fixed

- Render the missing frame title controls and Add Frame button (49beacd8)

## 0.62.0 — 2026-10-21

### Added

- Frame label placement, inner frames and API folder tools (5c386b7d)

## 0.61.2 — 2026-10-21

### Fixed

- Draw coloured material icons in the API tree (11e2861a)

## 0.61.1 — 2026-10-21

### Fixed

- Keep new scratchpad notes above the saved order (96d7102f)

## 0.61.0 — 2026-10-21

### Added

- Material API tree icons and scratchpad note order (4d7aff43)

## 0.60.3 — 2026-10-21

### Fixed

- Show the outline separator for frame selection (abd5334b)
- Stop the generator assistant overlay overlapping quick actions (9514151d)


## 0.60.2 — 2026-10-21

### Changed

- Reapply "fix: select frames on click and keep the outline separator" (d6b7ba06)

## 0.60.1 — 2026-10-21

### Fixed

- Select frames on click and keep the outline separator (2cbc2e78)

## 0.60.0 — 2026-10-21

### Added

- Resize diagram frames and refresh screenshots (ccb7b3aa)

## 0.59.0 — 2026-10-20

### Added

- Markdown assistant with inline diagram actions (7edb6857)

### Fixed

- Clear the new webpki security advisories (560aeef6)
## 0.58.0 — 2026-10-20

### Added

- Improve diagram selection, frames and assistant layout (bf9bdf02)
## 0.57.0 — 2026-10-20

### Added

- Select and highlight diagram frames (5013b559)

### Fixed

- Keep every tab close cross visible (97143ac8)
## 0.56.0 — 2026-10-20

### Added

- Add diagram colours, frames and generator templates (a8c37a2f)
## 0.55.0 — 2026-10-20

### Added

- Align Graphics UI and add offline diagram drafts (a65be63e)

## 0.54.0 — 2026-10-20

### Added

- Import Mermaid sequence diagrams (6a5adbda)
- Add ERD and basic sequence diagram types (7ba38aa5)

## 0.53.0 — 2026-10-20

### Added

- Accept the .diagram.json alias (60062238)

## 0.52.0 — 2026-10-20

### Added

- Import compressed draw.io pages (59b2b526)
- Import Archify JSON and draw.io XML (4186cd63)

### Fixed

- Decode compressed draw.io percent escapes as bytes (2b2d496c)

## 0.51.0 — 2026-10-20

### Added

- Finish the diagram editor project, draft and edge work (90e74ddd)

## 0.50.0 — 2026-10-20

### Added

- Keep closed diagram tabs as Recent drafts (3a221236)
- Repair invalid generated diagram IR once (1dfe6bf7)
- Show third-party notices on About (dae76a33)
- Add Graphics AI assistants to diagrams and the generator (d8e6b6bd)

## 0.49.0 — 2026-10-20

### Added

- Add the diagram generator (39693ee2)

## 0.48.0 — 2026-10-20

### Added

- Add the diagram core and editor (32cc1ccc)

### Fixed

- Update the hs-diagram lock entry to 0.47.0 (37f80cdd)

## 0.47.0 — 2026-10-19

### Added

- Add icon colour-key transparency (2480bb24)

## 0.46.0 — 2026-10-19

### Added

- Add the Graphics activity shell (519fdba0)

## 0.45.1 — 2026-10-19

### Fixed

- Open the New Collection dialog on the dashboard (034accb0)

## 0.45.0 — 2026-10-19

### Added

- A reorderable CLI list in Terminal settings (f4d132e7)

### Fixed

- Re-read PATH when refreshing the CLI suggestions (2ff826b1)

## 0.44.2 - 2026-10-18

### Fixed

- Scroll every sidebar list under its fixed header (0c254b29)

## 0.44.1 - 2026-10-18

### Fixed

- Re-check the paused operation after a status refresh (f5f593ff)

## 0.44.0 — 2026-10-18

### Added

- A block-by-block conflict editor (fd6e08e1)

## 0.43.0 — 2026-10-18

### Added

- Edit credential secrets and export environments (2756c9e2)

## 0.42.0 — 2026-10-18

### Added

- Interactive rebase and annotated tags in Source Control (f4c593c8)

## 0.41.0 — 2026-10-18

### Added

- Branches, remotes, tags and merge/rebase in Source Control (03472454)

## 0.40.0 — 2026-10-18

### Added

- Import environments from settings (695513a9)

## 0.39.0 — 2026-10-18

### Added

- A regex tester and a text diff (d8760636)

## 0.38.0 — 2026-10-17

### Added

- Import Insomnia, Bruno and OpenAPI collections (f85354d3)
- Stage, unstage or discard one hunk from the diff view (f0f1a959)
- Commit, push, pull, stash and branches from Source Control (9bb7e30f)
- A favourites bar under the address bar (f8e6cc3e)

### Fixed

- Favicons and room between the favourites bar's chips (cd3b5042)

## 0.37.0 — 2026-10-17

### Added

- Build and run a project from the editor, in its own terminal (08f89192)
- A terminal inside the editor (c46314ad)

### Fixed

- A request or folder can be dragged anywhere in the sidebar (61bdd1c6)

## 0.36.0 — 2026-10-17

### Added

- A home tab for the workspace's API client (034f41ed)
- Dashboards for Terminal, SSH, Devtools and the Scratchpad (1a0a901b)
- Dashboards for Redis, NoSQL and S3 home tabs (9a74c403)
- Dashboards for an activity's home tab, starting with Database (392adcba)
- A permanent home tab per activity, and no add-tab button (56bfbed4)

### Fixed

- A permanent tab is named after its activity, and pinning follows it (27cd3e45)
- A dashboard home tab is never taken over by a connection (eb76d322)

## 0.35.0 — 2026-10-17

### Added

- Unit conversion, a Java debug adapter, and unsaved new files (0d981465)
- Favourites and passwords per workspace, one tab per project (5c326be9)
- Rename in place, drop onto folders, and one action per click (25e92848)
- New Request lands in the list, and Duplicate copies the request (37ba8525)
- Pin from any connection list, and group the pins by type (a8f035f2)
- No splitting from the tab menu, and Duplicate knows when to refuse (0903720f)

## 0.34.0 — 2026-10-17

### Added

- Open Data runs in a query tab of its own (9a272300)

### Fixed

- Freeze the row number, keep the footer reachable, terminate statements (56297046)
- The result grid scrolls horizontally (e4638f7d)
- A refilled query tab shows its whole statement (cc0b81d2)

## 0.33.0 — 2026-10-17

### Added

- Prettify the open query, and give each HTTP method its colour (18d5470d)
- A tab per request, drags across folders, and numbered copies (d9dcfd53)
- The sidebar says where you were, and Get Started is in setup order (29eee499)

### Fixed

- The method picker is as tall as the URL field beside it (2c9633de)

## 0.32.0 — 2026-10-17

### Added

- Drag the collections sidebar into order, at every level (5d44984f)
- The Workspace page lists every workspace (ab958b5c)
- Query tabs per connection, and the address bar accepts typing (4db2a53a)
- Favicons on browser tabs, the database schema as its own column, tidier credentials (b88ca847)
- The AI assistant reaches Redis and the NoSQL tool (48d48a2f)

### Fixed

- Restored query text goes back to the tab it came from (d40e42cc)
- Forced dark mode covers the whole page (5f9bf5be)

## 0.31.0 — 2026-10-16

### Added

- A credentials table, SFTP commands in the shell, one place for the assistant (595cd5f5)
- Test Connection proves a profile before it is saved (44658fdb)
- Explain a checked cron expression, a result card per generator, one Graphics tab per image (e42e06d3)
- A cron builder that writes all three dialects at once (22ac02ea)
- Generators, and TOML and XML checking with formatting (236b53d0)
- Pin connections for real, and give the sections their own weight (022fa95b)

### Fixed

- The AI assistant is a column, not something drawn over the tool (f9da7f21)
- Pinned tabs keep their name, one tab per connection, New File creates files (e7c9aadd)

## 0.30.0 — 2026-10-16

### Added

- Download Zipped and Material file icons finish the SFTP pane (693dfa24)
- New File in the SFTP toolbar, and a permissions dialog (dea55ce9)
- Drag to reorder Settings -> Connections and the shell profiles (66e07413)
- Drag to reorder the database, Redis, NoSQL and S3 lists too (b121dcab)
- Drag a row to reorder a list, starting with the SSH hosts (9ffe2138)
- Tools can be hidden from the activity rail, and come back when they are used (47bd723e)
- Refresh PATH and extension status without restarting, and ask before running unsaved files (92591b03)

### Fixed

- Drag rows by a grip, so the rows themselves stay clickable (b5930200)

## 0.29.1 — 2026-10-16

### Fixed

- Find a language server's Windows shim, not the extensionless file beside it (0f7a4562)

## 0.29.0 — 2026-10-16

### Added

- Copy files and folders between the SFTP pane and the system clipboard (cf8cd881)
- Dock Inspect under the page, and tidy the Redis list and the sidebar headers (7cd43fe4)
- Document store client for MongoDB and CouchDB, finishing M3 (79ace060)
- A connections column in the sidebar, so one click moves the tab to another server (6ea51c6c)

## 0.28.0 — 2026-10-16

### Added

- Redis tool: SCAN key tree, type-aware viewers and editors, console with guards (ab533f4e)

## 0.27.0 — 2026-10-16

### Added

- Providers for Anthropic, Gemini, Azure OpenAI and AWS Bedrock, added from a service gallery (6c0c68b7)

### Fixed

- Give each YAML tab its own text (795bc086)
- Line up the workspace cards and set New Workspace apart (58fc2abc)

## 0.26.0 — 2026-10-15

### Added

- Assistant quick actions and Insert and Run, URL and YAML devtools, readable terminal selection (6f54e785)

## 0.25.0 — 2026-10-15

### Added

- Debugger through debug adapters: configurations, breakpoints, stepping, variables, call stack, console (0ea88a26)

## 0.24.0 — 2026-10-15

### Added

- Language server client: completion, hover, diagnostics, definition, references, rename, format (c0c38761)

## 0.23.0 — 2026-10-15

### Added

- Delete any workspace but the last, default included; workspace logos wherever the name shows (b72f5ca1)

## 0.22.0 — 2026-10-15

### Added

- Dictation keeps the phrase in flight and times out, Home workspace logos, DownloadΓÇª everywhere, rail labels on by default (63cb1427)

## 0.21.0 — 2026-10-15

### Added

- Microphone toggle in every assistant with offline speech to text (6eb6ba94)

## 0.20.1 — 2026-10-15

### Fixed

- Crop placeholder resizes from every edge, live Adjust sliders, Grayscale and Invert toggles (cf084c6b)

## 0.20.0 — 2026-10-15

### Added

- Scratchpad notes collection with AI, API client assistant that fills the client, graphics crop placeholder and tidy sidebar, title-bar icon rhythm (60a2a3f4)

## 0.19.0 — 2026-10-15

### Added

- Per-utility tabs, persisted inputs, secrets to the environment vault, variable peek; Nushell in the terminal (8f4a3b51)
- Run (F5) for files and projects; API client AI assistant; docs, screenshots and harness for the 2026-10-15 work (41731182)
- Embedded browser tool with WebView2 pages, ad and script blocking, forced dark mode, devtools and print (2f5c3b83)
- Devtools (JWT, Jasypt, PKI messages, hashes, Base64, Firebase tokens), API client with Postman import/export and JavaScript scripts, Graphics tool, Snip and Print (0423b966)
- Home tab, theme mode, rail order and labels, Read Aloud, settings import/export, AI Insert, DB binary preview (9824cee4)
- Workspace logo in the switcher, pinned Settings tab with Welcome page, notification history, Quick Open fix, editor encodings, review-only AI assistant in Terminal, SSH, SQL and S3 (b5073a50)

### Fixed

- Enable wry's devtools feature so Inspect compiles in release builds (90f079fc)
- Build the editor project-tab test's expected paths from the canonical temp folder (3c8bf729)

## 0.18.0 — 2026-10-12

### Added

- Git view in the editor: tree status, Source Control, diffs, history (8746f145)
- One window tab per project with a multi-row strip of file tabs (ca9199a7)

## 0.17.0 — 2026-10-12

### Added

- Choose where files open, separate tabs by default (27cf9151)
- Hs-git read engine for the editor's Git view (d90018da)
- List the models 1min.AI's chat API accepts (7cab12ef)

## 0.16.0 — 2026-10-12

### Added

- Open pinned connections from their chips (d7860d26)

## 0.15.0 — 2026-10-12

### Added

- Pick the model from the provider's model list (35ae7707)
- Several projects in one editor tab, each with its own row of file tabs (72e8b72b)

## 0.14.0 — 2026-10-12

### Added

- AI assistant with 1min.AI and OpenAI-compatible providers (205ac253)
- Open the data folder from About in Eden Explorer; keep editor folders expanded (17677f4f)

## 0.13.0 — 2026-10-11

### Added

- SQL database tool for PostgreSQL, MySQL/MariaDB and SQLite (59ca64d4)

### Security

- Never save a typed secret the vault could not take (b9397bb5)

## 0.12.1 — 2026-10-11

### Fixed

- Bump betas from the last stable tag; add Pester tests (80b68dcf)

## 0.12.0 — 2026-10-11

### Added

- S3 browser with SigV4 client, AWS profile import and guarded delete (562d5804)
- Tunnels service for local port forwards (c1804a8b)
- Draw Mermaid flowcharts and sequence diagrams in the Markdown preview (2146cd54)
- Scrollback search and Ctrl+click links (34ef1ead)

## 0.11.0 — 2026-10-11

### Added

- Add MIT License (6dd4cec8)

## 0.10.0 — 2026-10-11

### Added

- Public GitHub mirror with per-forge update source (a2aac6c6)

## 0.9.0 — 2026-10-11

### Added

- Copy variables between environments across workspaces (f37645bb)
- {{ }} variable autocomplete with inline add (472583b9)
- Per-workspace logo and copy-from picker (0eaa35d1)
- Workspaces as projects; fix SSH dual-pane layout (fe430b94)

### Fixed

- Show connection kinds with proper casing (255a5f94)

## 0.8.0 — 2026-10-11

### Added

- SSH + SFTP tool with a synced dual pane (8d6e0854)

## 0.7.0 — 2026-10-10

### Added

- Settings menu order, About with updates, icon buttons, status bar (e1ada2a7)

## 0.6.0 — 2026-10-10

### Added

- One tab per file; fix collapsed variable fields (31348d65)

## 0.5.0 — 2026-10-10

### Added

- Settings redesign, colour schemes, window state, instant terminal (8a2b6e24)

### Fixed

- Read panel sizes from egui's PanelState (outer_rect) (b945f352)

## 0.4.0 — 2026-10-10

### Added

- Material file and folder icons in the project tree (d6795a2c)
- One component per tab strip, headless install/revert, larger rail (83a45621)

## 0.3.0 — 2026-10-10

### Added

- Bundled Nerd Font Mono families and a system-font picker (6bb618b2)
- Settings open as a tab; font sizes say what they affect (56aba2b3)

## 0.2.0 — 2026-10-10

### Added

- Code editor tool with project tree, highlighting, find and preview (54514f67)
- Right-click copies the selection or pastes the clipboard (9e9d352f)
- Local terminal tool on alacritty_terminal with shell profiles (f76872ee)
- Settings > Updates with check, verified download, install and revert (15a38e06)

- Settings open as a regular tab (categories in the sidebar) instead of a floating window.
- Settings pages redesigned: cards, label/field grids, comfortable full-width text fields, icons in the category list; the Settings tab cannot be duplicated.
- Colour schemes: HyperStack Dark/Light, Dracula, Nord, One Dark, Monokai, Gruvbox Dark, Catppuccin Mocha, Solarized Dark/Light, GitHub Light; the terminal and editor follow the scheme.
- Window size, position and maximised state, sidebar width and dock height are restored on the next start.
- Terminal opens instantly: shell detection (which runs `wsl -l`) is cached and prefetched at startup.
- Tooltips appear above the pointer; toolbars and sidebar headers got vertical padding; the terminal's shell list has larger icons with hover and selection highlights and a framed hint panel.
- Hidden `--install-update` and `--revert-update` flags run the updater's install and revert headlessly (scripted end-to-end tests).
- Larger activity rail (56 px) and icons.
- The editor's project tree uses VS Code Material Icon Theme icons for folders and files (132 bundled SVGs, MIT).
- The tab strip shows one component at a time: the activity rail switches between editor tabs, terminal tabs, settings and so on instead of mixing every tool's tabs in one strip.
- Appearance → Interface Font Size now exists and applies; the terminal and editor font sizes say what they affect.
- Font families: JetBrainsMono, Fira Code and BitstromWera Nerd Font Mono are bundled (JetBrainsMono is the default for the terminal and the editor) and any font installed on the machine can be picked for the interface, the terminal or the editor.

### Fixed

- Plain absolute paths from the command line; narrower context menu (6e7a43e0)
- Keep typing in one undo group; add kittest view test (198ea9dd)

## 0.1.0 — 2026-10-10

### Added

- Phase 0 foundation ΓÇö workspace, core services, shell and two built-in tools (6aa27efc)

### Changed

- First commit (89f50b7b)
