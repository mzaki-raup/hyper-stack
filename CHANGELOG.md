# Changelog

All notable changes to HyperStack are recorded here. The release workflow
prepends a section for every version it publishes, generated from the
Conventional Commit subjects since the previous tag (see
[docs/09-ci-cd-and-updates.md](docs/09-ci-cd-and-updates.md) §6). Do not edit
released sections by hand.

Format: [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) · Versioning:
[Semantic Versioning](https://semver.org/).

## Unreleased

- Added: **Row Density** in Settings → Appearance, Comfortable or Compact, for every table, tree and list row; Toggle Row Density in the palette (Ctrl+Alt+Q). The shared row heights are now functions in `hs_ui` (`table::row_height()`, `table::header_height()`, `tree::row()`, `form::list_row_height()`) in place of constants (FEAT-0260).
- Added: Home's first-run guide, **Bring Your Work In**: one card for each importer there is (settings, SSH hosts, a database by URL, API collections, an environment, AWS profiles), shown for a workspace with no connection until hidden, and from the palette at any time. It reads nothing until a card's importer is used (FEAT-0261).
- Added: **Import SSH Hosts** from an OpenSSH config file you pick: host name, user, port and identity file become SSH connections; hosts already saved are left alone, no password is imported, ProxyJump is counted and left out (FEAT-0261).
- Added: **Undo** on the toast after a connection, a Scratchpad note or an API Client request, folder or collection is deleted, for eight seconds; Undo Last Delete in the palette (Ctrl+Alt+Z). The item returns to its place. A removed connection's secrets stay in the vault until the toast is gone and are deleted then; if the vault locked meanwhile, the connection is put back instead (FEAT-0262).
- Changed: the delete confirmations for those items say Undo is offered, in place of "This cannot be undone" (FEAT-0262).

## 0.200.0 — 2026-12-31

### Added

- A diagram from Compose or a namespace (73493e37)
- Chains (a55659be)
- A page's requests, opened in the API client (267148ed)
- Start work on an issue (553e3bb7)
- Bisect (e0c9440f)
- Local History, and a test run from the gutter (330a6c7f)

### Security

- No shell reads an engine's arguments in WSL (1a943ec1)

## 0.199.1 — 2026-12-30

### Fixed

- Keep the user's own zsh prompt hooks under ksh_arrays (735f5d98)

## 0.199.0 — 2026-12-30

### Added

- Compare a failed run with the last good one (da7a050e)
- Say why a pod or container restarted (bd5c9f0b)
- Group lines into patterns and show what is new (3ae2398b)
- Run one command on many hosts (c3942038)
- Know where each command starts and how it ended (b097d938)

## 0.198.1 — 2026-12-30

### Fixed

- Send dead letters back from a quorum queue (5465adac)
- Stop Peek from using up a quorum queue's messages (48be7222)

## 0.198.0 — 2026-12-30

### Added

- List the tables a project reads and writes (857c9906)
- Show every way a user comes to a role (3f37d93f)
- Send dead letters back to where they came from (113665ea)
- Show which folders use the space as a map (599bc6a8)
- Pin a result and compare the next run with it (0a583888)

### Fixed

- Match a data compare's rows by key order, and keep NULL (be1ac6c0)

## 0.197.0 — 2026-12-30

### Added

- Draw a mail at the width of a phone or a desktop (0231108d)

## 0.196.0 — 2026-12-29

### Added

- Link a note to a connection, an issue or a query (64af4434)
- Compare two caught mails (3c02e6d1)
- Chart a result as bars or lines (6c632096)
- Copy a request as Java, JavaScript, Python or Go (4987479a)
- Compare a response with the last one or an example (da2ab43f)
- Watch a key and mark what changes (5a983480)
- Compare two documents field by field (9095a318)

## 0.195.0 — 2026-12-29

### Added

- Incident timeline (1bc8e0c0)
- Drag to scroll, and turn values with the wheel (a49aa952)
- Run the steps of a note (3b019222)

### Fixed

- Pick the record a jump names behind a filter (ffad269e)

## 0.194.0 — 2026-12-29

### Added

- Compare two environments side by side (5cce7e94)

## 0.193.2 — 2026-12-29

### Changed

- Keep renames, long lines and debug output off the frame (bd663809)
- Work a run's results out once (cd03f0e0)
- Draw only the visible rows of the Git diff and trees (a63a580f)
- Take the focus back only while in front (cf925237)
- End a closed tab's work and draw only visible keys (a3df5900)
- Write to a language server from its own thread (c4e51abd)
- Open large files at once and keep a full window moving (a2e9f538)

## 0.193.1 — 2026-12-29

### Fixed

- Keep typed passwords and tokens in the vault (fab0cda5)
- Keep a secret on its own server and close the small gaps (0bd17ed4)
- Refuse a change behind a read in SQL Lab (db3c8f36)
- Run no text conversion a repository names (efffa9b5)
- Ask the guard again where a write starts (e7028d8c)
- Trust no name or size from a server, honour Read-Only (ec840849)
- Keep programs off the clipboard and pastes whole (3743d131)
- Scope tokens to their server and take paths literally (44621da8)
- Count every statement and session switch as a write (b767947d)

## 0.193.0 — 2026-12-29

### Added

- Show which connections of the environment answer (c62bb8c4)
- Say so when long work ends while you are elsewhere (89877dd0)

## 0.192.0 — 2026-12-28

### Added

- Presentation mode masks hosts, users and addresses (3f73c597)
- An audit log of writes and destructive commands (52fadffc)

### Fixed

- Let the vault tell the log redactor its secrets (a78a3614)
- Give a host's version its own time limit (15d0e33b)

## 0.191.0 — 2026-12-28

### Added

- GRPC requests by reflection or from proto files (2153e98d)
- Serve a collection or an OpenAPI file as a mock server (db2549ec)
- Export a collection as OpenAPI and keep example responses (6b3dfaec)

## 0.190.0 — 2026-12-28

### Added

- Find saved items of every tool in Search Everywhere (94e8c6a9)
- Drag items from one tool to another (97fb3b65)
- Take files dropped on the window (5467c664)
- Find the projects in subfolders and run their Java builds (ea50be47)

### Fixed

- Write Run and Build the way PowerShell takes them (09846fb1)

## 0.189.0 — 2026-12-28

### Added

- Resolve a conflict in a three-way merge editor (990081e6)
- Format with a command per language, and on save (32dbdeef)
- Fill in snippets stop by stop (c22b977e)
- Show the file in small at the editor's edge (b0857a91)
- Fold functions, blocks and indented lines (e793d354)
- Highlight thirteen languages from a syntax tree (ef4aa4ee)

### Fixed

- Keep a header's rule out of the column beside it (38171634)

## 0.188.0 — 2026-12-27

### Added

- Browse, query and edit DynamoDB tables (1841486f)
- Replicate CouchDB databases (92479fe3)
- Browse, query and edit CouchDB views (6f3d4f5e)
- Copy a collection to another connection (970d79ac)
- Import a file into a collection (61b96ecb)
- Export a collection (68c3982e)
- Read a schema from a sample (268f7544)
- Explain a query as a tree (c6b260b0)
- Create and drop an index (ea7ac23a)

### Fixed

- Keep a document's fields in their own order (8b02dd26)
- Open a dropdown above its dialog every time (650d310f)
- Show the next points on Qdrant's next page (1e920340)
- Give Explain a key that reaches the app (d4bdb4c9)
- A MongoDB error is the server's sentence (1537978e)

## 0.187.0 — 2026-12-26

### Added

- GraphQL requests (0065d99f)
- Server-Sent Events (90a3f95c)
- WebSocket requests (57a2947b)
- Client certificates per host (c2107125)
- A cookie jar, kept in the vault (6befb25b)
- A proxy, for the app and per request (31034d7d)
- A collection runner with a data file, cancel and a report (1ae2e154)
- An Assertions tab that checks a response without a script (869143d3)

### Fixed

- Keep the reason a client certificate is refused (fdee4704)
- Say why a send failed (9409c8d6)

### Security

- Keep no vault secret in History's URL (87613cba)

## 0.186.1 — 2026-12-26

### Fixed

- Snip Work Pane leaves the pane's columns out; Maximize Tab's key works in a Browser page (b6cc35c7)

## 0.186.0 — 2026-12-26

### Added

- A maximized inner tab hides the main tabs, and Snip Work Pane (8331e4e1)
- An inner tab can be maximized to the window (25568a4a)

### Fixed

- A go-to asked while the language server starts says so (ba4b8803)

## 0.185.0 — 2026-12-26

### Added

- The debugger's requests, responses and events in the log at debug level (a261de29)

## 0.184.0 — 2026-12-25

### Added

- Call Stack names a class without a file by its class (579dd170)

### Fixed

- A frame with no source file opens no tab; no Java Debug for a Kotlin main (c6c90b82)

## 0.183.0 — 2026-12-25

### Added

- The Debug button lists the generated Debug configurations and edits its own (f711cf08)

### Fixed

- The Java server runs on a JDK it can start on (07a10de3)

## 0.182.0 — 2026-12-25

### Added

- Configurations grouped by kind, dragged into order, with a gap between rows (fec82f8f)
- A workspace opens on Home, wherever it was switched from (458be34c)
- Generated Debug configurations, Java debugging and word suggestions (659f63cb)
- The app opens on Home with every activity's tabs restored (c37b7906)

## 0.181.0 — 2026-12-25

### Added

- The Maven and Gradle window runs several goals as one command (ca1cbaf8)
- Edit Configurations lists the generated configurations, and the dropdown groups them (cf5592ce)
- An implementations arrow in the gutter and Show Usages beside the cursor (75a82160)

## 0.180.0 — 2026-12-25

### Added

- Ctrl+click lists a declaration's usages and underlines the word (66caf6ff)

### Fixed

- Keep the test module last in icons.rs (266b9496)

## 0.179.0 — 2026-12-24

### Added

- Expand All and Collapse All in the Project pane (2748900a)
- Profiles and run options in Edit Configurations (dede78b5)

### Fixed

- Start the Java server from an install with only a .py launcher (3ca4fcae)
- Ctrl+C reaches the program when the app was started ignoring it (f3c1ecfc)

## 0.178.0 — 2026-12-24

### Added

- A run toolbar with generated and saved run configurations (deb815fb)

## 0.177.0 — 2026-12-24

### Added

- Ctrl+Alt+click goes to the implementation; the key is Ctrl+Alt+I (f4269f2c)

## 0.176.0 — 2026-12-24

### Added

- An IntelliJ-style workbench - tool-window stripe, IDEA keys, Search Everywhere, navigation, Maven modules (fd4b9740)

### Fixed

- The list grows again after a narrow query; the workbench's app checks and pictures (05fb6cbe)

## 0.175.15 — 2026-12-23

### Fixed

- A sudo-rs refusal names the Sudo Password too (3aaf3b34)

## 0.175.14 — 2026-12-23

### Fixed

- Every dropdown whose list can grow shows its new rows (6b70f6c1)

## 0.175.13 — 2026-12-23

### Fixed

- A dropdown reopened with a longer list shows it all (cc9dea1b)

## 0.175.12 — 2026-12-23

### Fixed

- A reused token or API key keeps its kind (cf4976d5)

## 0.175.11 — 2026-12-22

### Fixed

- Show a long output by its first 20,000 characters (1ed75524)

## 0.175.10 — 2026-12-21

### Fixed

- Use picked files off the UI thread in the shell and Settings (38c0d30e)
- Open, save and import diagrams off the UI thread (501fc2d6)
- Save a response body and import a library off the UI thread (4e00877a)
- Write a large Save As off the UI thread (3082b16c)
- Write Save Filtered off the UI thread (4c6fdbe2)
- Read and write picked files off the UI thread (dcc2b587)

## 0.175.9 — 2026-12-20

### Fixed

- Write the ERD's SVG export off the UI thread (103ef72c)

## 0.175.8 — 2026-12-20

### Fixed

- Save a cell from the viewer off the UI thread (c9c7a60c)

## 0.175.7 — 2026-12-19

### Fixed

- Put every dialog's buttons in dialog::button_row (d3553f83)

## 0.175.6 — 2026-12-19

### Fixed

- Let a create panel and its list scroll together (bded4d63)

## 0.175.5 — 2026-12-18

### Fixed

- Keep the row being typed over Allow Writes (f4eeded2)
- Let a repository's folder name it when Name is empty (34204919)

## 0.175.4 — 2026-12-18

### Fixed

- A glyph on Copy Row, marks on Git's Source, a sentence for a NoSQL failure (6b718e2d)
- Let the row editor fill its column (b997eb4e)
- Draw a long path on one line in the file lists (594840af)
- Say why a disabled message action is off (c150653a)

## 0.175.3 — 2026-12-16

### Fixed

- Say why an Event Log cannot be read (ab279661)

## 0.175.2 — 2026-12-16

### Fixed

- The SFTP toolbar keeps its Show Hidden Files toggle on the pane (a8946601)

## 0.175.1 — 2026-12-16

### Fixed

- The assistant's hint names no prompt buttons (32b7a513)
- A glyph mark takes the same room as a picture in a dropdown row (631d570d)
- An answer or error starting with a wide character no longer closes the app (d838913b)

## 0.175.0 — 2026-12-15

### Added

- Prompt buttons in every assistant, as a two-column grid (fba55876)
- Show a message's images in the HTML tab (f71bcaeb)
- Run a remote engine's commands with sudo (bb828be2)

### Fixed

- Colour the Database, SSH, API and Valkey kinds and Db2 (7dd35991)

## 0.174.1 — 2026-12-15

### Fixed

- Event Log messages keep their dates and non-ASCII text (4ef05d49)

## 0.174.0 — 2026-12-15

### Added

- Pick the Windows Event Log from a dropdown (2ea5a388)

### Fixed

- Close the tabs of a saved item when it is deleted (f124ed74)
- Draw a field's list above the dialog it opens from (2914a936)
- Size every dialog to what it shows (f8169b38)

## 0.173.14 — 2026-12-14

### Fixed

- Keep the AI Assistant on a locked Search tab; leave click input as it was (73fb125c)
- Restore an Elasticsearch tab as a Search tab while the vault is locked (e4faa1c0)
- Keep Add Source's dropdown on top and its size its own (705dd3cf)
- Report a bad Elasticsearch query when the window is empty (dafe7634)
- Show a disabled verb's reason on hover (fb82ffc7)

## 0.173.13 — 2026-12-13

### Security

- Ask before allowing writes on a protected environment in six more tools (419170f5)

## 0.173.12 — 2026-12-13

### Security

- Ask before allowing writes on a protected environment (0d8cd90d)

## 0.173.11 — 2026-12-12

### Fixed

- Delete only what each cursor asked for when deletions reach each other (7603bd60)

## 0.173.10 — 2026-12-12

### Fixed

- Move each cursor once when typing at many, and draw only the cursors in sight (28d0fa0a)

## 0.173.9 — 2026-12-12

### Fixed

- Place Select All Occurrences' cursors in one walk of the text (df03b673)

## 0.173.8 — 2026-12-11

### Fixed

- Place Find's matches in one walk of the text (2e1d90b4)

## 0.173.7 — 2026-12-11

### Fixed

- Draw the Raw view and the plain Preview of a large response without holding the window (78bf1f11)

## 0.173.6 — 2026-12-11

### Fixed

- Read a large response and write its history off the UI thread (37b665f1)

## 0.173.5 — 2026-12-11

### Fixed

- Show a picture over the texture limit scaled instead of ending the app (3e0c15d1)

## 0.173.4 — 2026-12-10

### Fixed

- Let a button that may be disabled move to the next row of a wrapping row (d7d83950)

## 0.173.3 — 2026-12-10

### Fixed

- Keep a toolbar's caption whole and on its row's middle line (f6797e00)
- Keep the message column's tabs and action row at the smallest window (798d078a)

## 0.173.2 — 2026-12-10

### Fixed

- Move ecdsa off the yanked 0.17.0 (dc714b6d)

### Security

- Move p521 off the yanked 0.14.0 (RUSTSEC-2026-0662) (ba06a5bd)

## 0.173.1 — 2026-12-09

### Fixed

- Move serde off the yanked 1.0.229 (a0b9d5d4)

## 0.173.0 — 2026-12-09

### Added

- Each Get Started card's icon in its own colour (9bd79722)
- A folder that is an Apache Hop project wears the Hop mark (ce5bd0f4)

### Fixed

- A folder row takes clicks again, so its menu opens (af88e1b3)

## 0.172.0 — 2026-12-08

### Added

- The Hop Server tab - status, runs, logs, Run and Stop (76d666b0)
- Hop Server connection, client and session (in progress) (f32bf352)

## 0.171.0 — 2026-12-08

### Added

- The time strip stacks each bar by level (971c3bdc)

### Fixed

- A dashboard card opens the saved source, not a file (dfa6471e)
- A level after the time is the level, not a syslog host (92e50113)

## 0.170.0 — 2026-12-08

### Added

- Transform detail, metadata, variables and the secret rules (38d79f8b)

### Fixed

- Add Source says what Open still needs (13168951)
- The browse tree scrolls inside its column (6049a939)

## 0.169.1 — 2026-12-07

### Security

- Serde_json 1.0.157 for RUSTSEC-2026-0649 and -0650 (3639f182)

## 0.169.0 — 2026-12-07

### Added

- Active Directory mode on the LDAP provider (83eb9d70)

## 0.168.0 — 2026-12-06

### Added

- Create, rename and drop schemas and databases from the tree (5fb67ebd)

## 0.167.1 — 2026-12-06

### Fixed

- The dashboard counts dashboards and questions (1a36e84d)
- A package library saved in one tab reaches the others (cf800934)

## 0.167.0 — 2026-12-06

### Added

- A multi-colour icon on every dashboard summary figure (57275ab9)

## 0.166.0 — 2026-12-05

### Added

- Refuse writes on a protected environment until Allow Writes (6c23d281)

### Fixed

- Call the unlock button Allow Writes (16f599aa)
- Name the environment in the protected refusal (6d4311f4)
- Keep a toolbar's status chip whole when the row wraps (00409651)
- Guard an unbound host by the active environment (0ff7554d)
- Follow a tab's environment where it is used, not at connect (20fb0a68)
- Draw Korean text with a second fallback font (d4639dbe)

## 0.165.2 — 2026-12-05

### Fixed

- Keep a tab read-only when its environment becomes protected (2e474a70)

## 0.165.1 — 2026-12-05

### Fixed

- Take input again once a file dialog has closed (62b43589)
- Give the diagram's document a revision (cc6f28e6)
- Render, encode and write a save on the blocking pool (c07ef74d)
- Ask for native file dialogs without holding the frame (4998008e)

## 0.165.0 — 2026-12-04

### Added

- Smtp4dev and Inbucket, the servers with mailboxes (24e4bfcd)
- MailCatcher and MailHog, and the MIME decoder (4a409ebf)
- Delete, mark read and Live (b8adba3a)
- The message beside the list (8079a34c)
- Email activity shell, provider trait and Mailpit's list (2a09d912)

### Fixed

- The five products named, unread counted on every flag (4c747eca)
- The subject leads the list, the preview keeps its blocks (0a380942)
- An installed CJK font as the last fallback of every family (4e1bb368)
- Attachment mark in view, failures said without the URL (d6c9263d)

## 0.164.0 — 2026-12-04

### Added

- Address translation for a Cassandra connection (b53a816b)

### Fixed

- Test Connection tries a Cassandra form's own translation rows (7cf1cc8e)

## 0.163.0 — 2026-12-04

### Added

- The CQL console for a Cassandra connection (6c04d131)
- Cassandra keyspaces, tables and rows with reviewed writes (64423af6)
- A Cassandra / ScyllaDB connection (936e4464)

### Fixed

- The CQL console names its keyspace and its Run is primary (1acc1055)
- Cassandra rows' words, refusals in the pane, a filter per table (e9c7c642)
- Cassandra's tree, words, Test Connection line and pickers (7e01b0bc)

## 0.162.0 — 2026-12-04

### Added

- Cluster health on the dashboard's Elasticsearch cards (4eaec80e)
- Open in Kibana and Kibana's saved objects (5c713771)
- The Search tab for an Elasticsearch connection (133461f7)
- An Elasticsearch index pattern as a Logs source (cd02d220)
- The Elasticsearch and OpenSearch connection and its client (b772bec7)

### Fixed

- Keep the search view inside its column beside the preview (4df8fead)
- The Search tab's quick bar in a narrow column, and the Logs size facet (690c4dd0)
- What the review and the UI audit found in Kibana and the health card (87c40c39)
- What the review and the UI audit found in the Search tab (bdfc5873)
- What the review found in the Elasticsearch Logs source (6601c850)
- What the review found in the Elasticsearch connection (1685dced)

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
