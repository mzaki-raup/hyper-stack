# 05 — Data model and storage

**Status:** draft · **Last updated:** 2026-10-10

## 1. Portable first: one data folder beside the executable

HyperStack is portable by default (ADR-017). Everything the app writes lives
in **one directory**, resolved once at startup:

1. `--data-dir <path>` command-line flag, or
2. `HYPERSTACK_DATA` environment variable, or
3. **`HyperStackData/` next to the executable** when that location is writable
   (the normal case: a tools folder, a USB stick, an extracted zip), or
4. a per-user fallback only when the executable's folder is read-only
   (`%LOCALAPPDATA%\HyperStack`, `$XDG_DATA_HOME/hyperstack`,
   `~/Library/Application Support/HyperStack`), with a one-time notice.

No registry keys, no `%APPDATA%`, no `%TEMP%` (temporary files go to
`HyperStackData/tmp/`), no files in the user's home. Deleting `HyperStackData/`
is the factory reset; copying the folder is the backup. The folder is named
`HyperStackData` rather than a generic `data` so it stays recognisable when the
executable sits in a shared tools folder next to other programs' files.

### Three kinds of state

| Kind | Where | Format | Shareable? |
|---|---|---|---|
| **Personal / machine state** — settings, themes, shortcuts, history, caches, known hosts, window geometry, logs | `HyperStackData/` root | TOML + SQLite | No (but travels with the folder) |
| **Workspace state** — connections, environments, API collections, saved queries, snippets, tab groups, layout | `HyperStackData/workspaces/<name>/` by default, or any folder the user chooses (e.g. `.hyperstack/` in a repo) | TOML / JSON files, one object per file | Yes (commit it) |
| **Secrets** — passwords, tokens, keys, passphrases | `HyperStackData/vault.hsv` encrypted with a master password (OS keyring opt-in) | binary, authenticated encryption | Never in plaintext |

### The data folder

```
HyperStack\
├── HyperStack.exe
└── HyperStackData\
    ├── settings.toml            # includes which workspace to open and the secret-store choice
    ├── shortcuts.toml
    ├── themes\custom-*.toml
    ├── vault.hsv                # encrypted secrets (+ vault.hsv.bak)
    ├── vault.dpapi              # optional: master password wrapped by Windows DPAPI for this user+machine
    ├── known_hosts              # OpenSSH format
    ├── workspaces.toml          # registry of known workspace folders (relative paths when inside HyperStackData\)
    ├── workspaces\
    │   └── default\             # built-in workspace, created on first run (layout below)
    ├── history.sqlite           # queries, requests, commands, recent files, job log (optionally encrypted)
    ├── audit\YYYY-MM.jsonl      # writes and destructive commands, no values (docs/06, FEAT-0228)
    ├── local-history\           # earlier versions of files saved in the Editor (docs/tools/editor.md, FEAT-0253)
    ├── cache\                   # icons, schema caches, S3 listings, OpenAPI specs, response bodies
    ├── tmp\                     # scratch files; cleared on start
    ├── logs\hyperstack.YYYY-MM-DD.log
    ├── update\                  # staged executable during an update
    └── instance.lock            # single-instance lock (PID), never a registry key or named mutex
```

Rules that keep the folder movable:

- Paths inside `HyperStackData/` are stored **relative** to it. External paths are
  stored as given, and may use the tokens `${DATA_DIR}` and `${EXE_DIR}` so a
  key file on the same USB stick keeps working on another machine.
- The SQLite databases use WAL mode with `synchronous=NORMAL` and are
  checkpointed on exit, so removable media stays consistent.
- The app detects well-known cloud-sync folder paths (OneDrive, Dropbox,
  Google Drive) and warns once about possible conflicts.
- Several isolated copies can coexist on one machine (different folders or
  `--data-dir`), each with its own lock file.
- Linux and macOS behave the same way when the binary's folder is writable
  (tarball, AppImage next to a `HyperStackData/` folder); app bundles and `/usr/bin`
  installs hit the per-user fallback.

### Workspace folder

Default location `HyperStackData/workspaces/<name>/`; the same layout is used when the
user points a workspace at a repo's `.hyperstack/` folder:

```
<workspace>/
├── workspace.toml               # id, name, created, default environment, protected envs,
│                                #   [rail] order / hidden / sidebar_widths (docs/04, 2026-10-23)
├── icon.png                     # optional workspace logo (icon.<ext>); travels with the folder
├── environments/
│   ├── dev.toml
│   ├── staging.toml
│   └── prod.toml
├── connections/
│   ├── db/orders-staging.toml
│   ├── ssh/web-01.toml
│   ├── s3/assets.toml
│   ├── api/                         # API client (2026-10-15): collections/<id>.json, globals.json, history.jsonlshop-api.toml
│   └── docker/local.toml
├── api/
│   └── shop/                    # one collection = one folder (Bruno-style)
│       ├── collection.toml
│       ├── auth/login.req.toml
│       └── orders/create-order.req.toml
├── notes/                       # Scratchpad (2026-10-15): one Markdown note per file, pins.json
│   ├── 01M4…D03.md
│   └── pins.json
├── queries/
│   └── orders-staging/top-customers.sql   # front-matter header for metadata
├── snippets/*.toml
├── chains.toml                  # Devtools chains: name and steps, never an input (FEAT-0258)
├── tab-groups/*.toml
├── layout.json                  # last layout; gitignored by default (template .gitignore written)
└── .gitignore                   # layout.json, *.local.toml
```

Files that end in `.local.toml` override the same-named file and are gitignored,
so a team can commit `staging.toml` while each member keeps a `staging.local.toml`
with their own username.

A workspace is the project boundary. The workspace menu in the title bar
creates a new workspace (optionally seeding its `environments/` and
`connections/` from any existing workspace chosen in the dialog, and giving it
a logo), switches between them — saving the leaving workspace's layout and
restoring the entered one's tabs and pinned connections — and deletes one, with
an option to remove its folder. The built-in `default` workspace cannot be
deleted, and a delete only ever removes files inside
`HyperStackData/workspaces/`.

A workspace logo is an image file stored in the workspace folder as
`icon.<ext>` (PNG, ICO, JPG, BMP, GIF, WEBP or SVG). Because it lives inside
the portable folder, copying the workspace to another machine carries its logo.
The menu and the selected workspace switcher button show it. Settings →
Workspace can change or remove the icon after creation and rename any registered
workspace except the built-in `default`; renaming updates workspace metadata and
the registry without moving its folder.

## 2. Core entities

### 2.1 Identity

Every entity has a stable `id` (ULID, 26 chars) so renames do not break
references, and a human `name`. Secrets are referenced by `SecretRef`, which is
`"secret:<ulid>"` and resolves through the secret store.

### 2.2 Connection profile

```toml
# connections/db/orders-staging.toml
id        = "01J9ZX4K7Q9M8N0P1R2S3T4U5V"
name      = "orders — staging"
kind      = "db"                      # db | ssh | s3 | api | docker | k8s | redis | mongo
folder    = "Shop/Staging"
tags      = ["shop", "staging"]
colour    = "#3B82F6"
environment = "staging"               # optional default environment binding
read_only = false
order     = 0                         # place in the lists; written by dragging a row

`order` is what a dragged row writes (`docs/04-ui-design.md`). Profiles that
have never been dragged share `0` and fall back to sorting by name, which is
what every list did before the field existed, so an older data folder reads
the same as it always did. `ConnectionStore::reorder` renumbers only the
profiles in the view being dragged, over the order values that view already
occupies, so the SSH hosts and the Redis connections keep out of each
other's way.

[db]
engine   = "postgres"                 # postgres | mysql | mariadb | sqlite | mssql | clickhouse | duckdb
host     = "{{db_host}}"              # variables allowed in any string field
port     = 5432
database = "orders"
user     = "{{db_user}}"
password = "secret:01J9ZX5…"          # SecretRef, or "{{db_password}}" resolved from env (which may itself be a SecretRef)
ssl      = "prefer"                   # disable | prefer | require | verify-ca | verify-full
ssl_ca   = ""                         # path
options  = { application_name = "hyperstack", statement_timeout = "30s" }

[tunnel]                              # optional
ssh      = "01J9ZX6…"                 # id of an ssh connection
```

Kind-specific tables:

| Kind | Fields |
|---|---|
| `ssh` | host, port, user, auth = `password \| key \| agent \| interactive`, key_path, passphrase (SecretRef), jump = [ssh ids], keepalive, startup_command, default_remote_dir, terminal profile overrides |
| `s3` | endpoint, region, access_key, secret_key (SecretRef), session_token (SecretRef), path_style (bool), provider hint (`aws \| minio \| r2 \| b2 \| spaces \| wasabi \| other`), default bucket |
| `api` | base_url, default headers, auth block (same schema as request auth), proxy, tls (verify, client cert), cookie jar on/off |
| `docker` | transport = `local \| tcp \| ssh`, host, ssh = id, tls paths |
| `k8s` | kubeconfig path, context, namespace |
| `redis` | host, port, user, password (SecretRef), db, tls, cluster (bool), sentinel |
| `mongo` | uri (with SecretRef placeholders), tls, auth source |

### 2.3 Environment

```toml
# environments/staging.toml
id        = "01J9ZX7…"
name      = "staging"
colour    = "#F59E0B"
protected = false                      # true → confirmations + read-only defaults
parent    = "01J9ZX8…"                 # optional: inherit variables from another env (e.g. "base")

[variables]
db_host     = "staging-db.internal"
db_user     = "app"
db_password = "secret:01J9ZX9…"
api_base    = "https://staging.api.shop.example"
bucket      = "shop-assets-staging"

[defaults]                             # which connection each tool uses when "current environment" is selected
db     = "01J9ZX4K…"
ssh    = ["01J9ZXA…", "01J9ZXB…"]
s3     = "01J9ZXC…"
api    = "01J9ZXD…"
docker = "01J9ZXE…"
```

An environment can be **exported** from the Environments page as Postman
v2.1 (`values`, with `"type": "secret"` for secret keys), Insomnia v4
(`_type: "environment"`, a `data` object), Bruno (`vars`) or a flat
name/value object. A `secret:` reference is written as an empty value — the
vault is never decrypted for an export — and the page reports how many were
omitted. The workspace TOML stays the source of truth; an export is a copy
for another client.

### 2.4 Variable substitution

Syntax `{{name}}`; scopes resolve innermost first. Environment-aware text
fields (`hs_ui::varfield`) open an autocomplete when the caret enters an
unclosed `{{`: the active environment's variables are fuzzy-matched, a key is
picked with the mouse or the arrow keys plus Enter, and a brand-new variable
can be defined inline (key and value) and is written straight to the active
environment. The SSH connection form uses it for host, user, remote directory
and startup command; other tools adopt it as they are built.

The Environments settings page can also copy variables between environments
with "Copy Variables From…": it reads any environment in any workspace (the
current workspace's live, others loaded from their folder), compares the
source keys against the environment being edited, marks each as new or
already-present, and copies the multi-selected keys in (missing keys ticked by
default, existing values left untouched unless re-ticked).

```
request / query literal  →  collection vars  →  environment  →  parent environment  →  workspace globals  →  built-ins
```

Built-ins: `{{$uuid}}`, `{{$ulid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`,
`{{$randomInt(1,100)}}`, `{{$env:HOME}}` (OS env), `{{$file:path}}`,
`{{$secret:<ulid>}}`. Unresolved variables are highlighted red in every editor
and block execution with a "define it now" quick-fix. Secret-backed variables
display masked everywhere except an explicit "reveal" click, and are redacted
from logs and history.

### 2.5 API collection and request

```toml
# api/shop/orders/create-order.req.toml
id     = "01J9ZXF…"
name   = "Create order"
method = "POST"
url    = "{{api_base}}/v1/orders"
seq    = 20                                   # ordering inside the folder

[[params]]
key = "dryRun"; value = "true"; enabled = false

[[headers]]
key = "Content-Type"; value = "application/json"

[auth]
type   = "bearer"                              # none | inherit | basic | bearer | apikey | oauth2 | awsv4 | digest
token  = "{{access_token}}"

[body]
type = "json"                                  # none | json | text | xml | form | multipart | binary | graphql
text = '''
{ "customerId": "{{customer_id}}", "items": [ { "sku": "A1", "qty": 2 } ] }
'''

[[tests]]                                      # P1
name   = "created"
assert = "status == 201"
[[tests]]
name   = "has id"
assert = "json.id exists"

[scripts]                                      # P1, Rhai
pre  = ''' env.set("ts", now()); '''
post = ''' if res.status == 201 { env.set("order_id", res.json.id); } '''
```

`collection.toml` holds collection-level variables, auth, default headers and
an optional OpenAPI source for re-import.

### 2.6 Saved query

```sql
-- hyperstack: { "id": "01J9ZXG…", "name": "Top customers", "connection": "01J9ZX4K…", "params": ["since"] }
SELECT customer_id, sum(total) FROM orders WHERE created_at > {{since}} GROUP BY 1 ORDER BY 2 DESC LIMIT 50;
```

Plain `.sql` with a one-line JSON header so it stays usable by other tools.

### 2.7 Tab group and layout

```toml
# tab-groups/morning-checks.toml
name = "Morning checks"
[[tabs]]
tool  = "db";  state = { connection = "01J9ZX4K…", query_file = "queries/orders-staging/errors-last-24h.sql" }
[[tabs]]
tool  = "ssh"; state = { connection = "01J9ZXA…" }
[[tabs]]
tool  = "api"; state = { request = "01J9ZXF…" }
```

**Deleting a workspace** (`Registry::remove`) drops its registry entry
and, when asked, its folder under `workspaces/` (never an external folder
the user registered). Any workspace can go, the built-in `default`
included, but never the last one: the app always has a workspace open,
and `Registry::startup_name` picks the last-opened or first registered
one when the configured startup workspace is gone. Deleting the open
workspace switches to another first.

`layout.json` is the serialised `TabSpace`: tab list (factory id +
`save_state` JSON, whether the tab is pinned and whether it is its
activity's permanent **home** tab), active id, sidebar/dock
sizes, active environment. The home flag is stored rather than derived
from the order: a layout written before an activity had a home tab has
none, and restoring then adds a fresh one instead of turning whichever
connection or note came first into a dashboard. It is
written one second after a strip change (open, close, reorder, activate), on
close, and whenever a five-second poll finds that a tab's `save_state` differs
from what was last written (a devtools field, an API draft), so a crash or a
forced stop loses at most a few seconds of input. Tools keep secrets out of
`save_state` (devtools writes only `{{references}}`).

## 3. History database (SQLite)

Tables (all with `workspace_id`, `created_at`, `environment_id`):

| Table | Columns |
|---|---|
| `query_history` | connection_id, sql (secrets redacted), duration_ms, row_count, status, error |
| `request_history` | request_id?, method, url (resolved, secrets redacted), status, duration_ms, size, response_path (cache file for bodies < 5 MB) |
| `command_history` | host_id?, cwd, command, exit_code |
| `recent_items` | kind, ref, title, last_opened |
| `jobs` | tool, title, status, started, finished, log_path |
| `transfer_history` | source_uri, target_uri, bytes, status |

Retention: configurable (default 90 days / 50 k rows per table). `VACUUM` on
startup when more than 20 % free.

## 4. Import sources

| Source | What we read | Notes |
|---|---|---|
| Postman v2.1 collection + environment JSON | folders, requests, auth, variables, tests (translated where possible) | most common ask |
| Insomnia v4 export, Bruno folders | same | Bruno's `.bru` grammar is simple |
| OpenAPI 3.x (JSON/YAML), Swagger 2 | servers → api connection, operations → requests with example bodies, schemas kept for completion | re-sync keeps user edits via `seq` and id mapping |
| curl command | single request | from clipboard |
| `~/.ssh/config` | hosts, users, ports, identity files, ProxyJump | watch and offer re-import. **Built (FEAT-0261):** a config the user picks - hosts, users, ports and the first identity file; ProxyJump is counted and left out, the file is not watched |
| `~/.aws/credentials` + `config` | S3 profiles | secrets go straight to the vault |
| DBeaver `data-sources.json`, `.pgpass`, `.my.cnf`, DataGrip (partial) | DB connections | passwords are not importable from DBeaver's encrypted store; prompt. **Built (FEAT-0264):** a `data-sources.json` the user picks - name, folder, engine, host, port, database and the user where the file has one; 4 MiB and 2000 connections at most; no password is read and the credentials file is never opened; a connection of an engine with no driver, or with no name or host, is counted and left out; one whose name is saved already is left alone. `.pgpass`, `.my.cnf` and DataGrip are not built. |
| Docker contexts, kubeconfig | docker / k8s connections | |
| `.env` files | environment variables | option to mark keys matching `/(pass|secret|token|key)/i` as secrets |

Home's first-run guide (docs/04, addendum 2026-12-31) offers the importers
that are built, and reads nothing until one is used. Whether it was hidden is
`general.guide_hidden` in `settings.toml`; the row density is
`appearance.density` (`comfortable` or `compact`). A deleted item held for
Undo (FEAT-0262) is held in memory only: nothing is written for it, and a
removed connection's secrets leave the vault when its toast goes.

Exports: whole workspace folder (already files), Postman collection JSON,
OpenAPI from a collection (FEAT-0225), CSV/JSON/SQL from results.

## 5. Migrations

Every TOML file carries `schema = N` at top level. `hs-core::storage` runs
forward migrations on load and writes the new version; a backup copy
`<file>.bak-<schema>` is kept once. SQLite uses numbered migration scripts.
Because a portable folder may be opened by an older executable (two sticks,
two versions), files written by a newer schema are opened read-only with a
clear message instead of being downgraded silently.

## Addendum (2026-10-15): new settings sections and the settings bundle

`settings.toml` gained `[appearance] mode`, `light_theme`, `rail_labels`,
`rail_order`, `min_file_tab_width`; `[accessibility] tts_enabled`,
`tts_rate`, `reduce_motion`; `[browser] home_url`, `adblock`, `javascript`,
`dark`, `blocklist`. An empty `mode` means "whatever `theme` is" (settings
written before modes existed), so old files keep their look.

Settings → General → Export writes a **settings bundle**: one TOML file
holding `settings` (every section) and `shortcuts` (action → combo), plus
the exporting version and time. It never contains secrets: AI provider
keys are vault references and a typed key that was never stored is
dropped. Import overwrites the sections the bundle carries, keeps the
machine's sidebar width, dock height and last update check, merges AI
providers by id (existing updated, new appended) and sets each shortcut
the bundle names. Both directions ask for the master password.

**Amended 2026-10-16.** An AI provider in `[[ai.providers]]` gained
`secret_key`, `region` and `api_version` for the kinds that need them
(AWS Bedrock signs with an access key and a secret key in a region; Azure
OpenAI pins an API version). `secret_key` is a `secret:<ulid>` vault
reference exactly like `api_key`, so the bundle still carries no secret.

The API client keeps its collections as one JSON file each under
`<workspace>/api/collections/`, globals in `api/globals.json` and the last
200 sends in `api/history.jsonl`; values may be `secret:<id>` references
that only the vault resolves at send time.


**Amended 2026-10-19.** `settings.toml` gains `[terminal] cli` — an ordered
array of tables, one per CLI profile the Terminal activity lists below its
shells: `id`, `name`, `command`, `args`, `cwd` (empty = the activity's
default, `{{workspace}}` = the workspace folder), `icon` (`terminal`,
`database`, `cloud` or `ai`) and `enabled`. The array order is the sidebar
order, so reordering on Settings → Terminal writes the array; a disabled
profile stays in it. The same section holds `shell_order`, which already
existed for the detected shells. Per-profile environment injection and an
icon colour are P1 and not stored yet. No secret is stored in a profile.

## Global variables (2026-10-29)

`HyperStackData/git-credentials.toml` holds the Git hosts and their
credentials for the Git activity (`hs_core::git_hosts`, 2026-10-29):
name, kind, base URL, username and a `secret:<ulid>` token reference -
never the token. `<workspace>/git-repos.toml` is the workspace's saved
repository list (`hs_core::git_repos`: id, name, icon key, source,
host URL, project, clone URL, path, credential id, order, language), a
list of references that never owns a folder, like `projects.toml`.
`<workspace>/git/icons/<id>.<ext>` holds an uploaded repository icon
(`GitRepos::set_icon`), one file per entry, removed with the entry.

An Editor project's entry in `<workspace>/projects.toml` also holds its
saved run configurations (`configs`: id, name, kind `run` or `build`,
folder, command, env, and - written only when set - `build_profiles`,
`spring_profiles`, `jvm_args` and `skip_tests`, FEAT-0189) and the id of the configuration its toolbar runs
(`config`: a saved one's id, or a generated one's such as
`gen:run:web`); neither key is written while it is empty
(docs/tools/editor.md §18.7, §18.8).

`HyperStackData/globals.json` holds the one application-wide variable
set (`hs_core::globals::Globals`: `{schema, values: [{enabled, key,
value, description}]}`). It is deliberately *not* under a workspace: a
global reads the same in every workspace, under every environment, from
every tool. `Environments::lookup` resolves a `{{name}}` through the
active environment and its parents first and then through this set, so
an environment variable of the same name wins. Every `Environments` the
app loads - at start and on a workspace switch - is handed the set
(`Globals::apply_to`), and every save re-applies it and bumps
`globals::version()`, which the API client watches to refresh its own
copy. Before this date the API client kept the set per workspace in
`<workspace>/api/globals.json`; `Globals::migrate_from` seeds the new
file from the current workspace's old one, once, and never overwrites.

## Addendum (2026-12-02): a reused credential is a copy (FEAT-0125, built 2026-11-20)

Use Saved Credential on a connection form writes nothing new to the
profile's shape: the profile gets the picked connection's user and a new
`secret:<ulid>` of its own, holding a copy of the secret. No profile
points at another profile's secret. The rules are in
`docs/06-security.md` (the addendum of the same date).

## Addendum (2026-12-26): the API Client's proxy (FEAT-0201)

`settings.toml` gains `[api.proxy]`: `mode` (`system`, the default,
`none` or `custom`), `url`, `user`, `password` and `no_proxy`. `password`
is a `secret:<ulid>` or empty, never the password; the vault's entry is
removed when the setting's Remove is pressed. A request's file gains
`settings` (`proxy`: `inherit`, `none` or `custom`, and `proxy_url`),
written only when it differs from the default, so files saved before
are unchanged. The rules are in `docs/tools/api-client.md` (the addendum
of the same date).

## Addendum (2026-12-26): the API Client's cookie jar (FEAT-0202)

`<workspace>/api/cookies.json` is an index and holds no cookie:
`{"<environment id>": "secret:<ulid>"}`, with `none` for the jar of no
environment. Each named vault entry (label *API Client cookies: <the
environment's name>*) holds one jar as JSON, the cookies that have an
expiry and have not passed it. Clear Cookies deletes the entry and its
line of the index. `settings.toml` gains `[api] cookies` (default
`true`), and a request's `settings` gains `no_cookies`, written only
when set. An environment that is deleted leaves its jar's entry in the
vault; nothing reads it again. The rules are in
`docs/tools/api-client.md` (the addendum of the same date).

## Addendum (2026-12-26): the API Client's client certificates (FEAT-0203)

`settings.toml` gains a list, `[[api.certificates]]`, written only when
it has an entry: `host` (with `:port` for that port only), `cert`, `key`,
`ca` (paths, as typed) and `passphrase`, a `secret:<ulid>`. The files
are read where they are and never copied into the data folder. Removing
an entry deletes its vault entry.
