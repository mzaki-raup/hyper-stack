# 06 — Security

**Status:** draft · **Last updated:** 2026-10-10

HyperStack holds the keys to databases, servers, buckets and APIs, often
production ones. Security is a product feature, not a checklist.

## 1. Threat model

| Threat | In scope? | Mitigation |
|---|---|---|
| Secrets leaking through files on disk (USB sticks, sync folders, repos, backups) | Yes | Secrets only in the encrypted vault (or an opt-in OS keyring); workspace files contain `secret:<id>` references only; export never includes secrets; a test greps `HyperStackData/` after an e2e run. A portable `HyperStackData/` folder is expected to travel, so the vault is designed to be safe when copied |
| Lost or stolen portable drive | Yes | Vault is useless without the master password (Argon2id, memory-hard); history and caches can be encrypted too (setting "encrypt local history", default on when portable) |
| Secrets leaking through logs, history, crash reports | Yes | Redaction layer in `tracing`; history stores resolved URLs/SQL with secret values replaced by `***`; no crash reporting upload |
| Shoulder surfing / screen sharing | Yes | Masked by default everywhere; reveal is per-click and auto-hides after 10 s; clipboard copy of a secret clears after 30 s (configurable) |
| Running a destructive action against the wrong environment | Yes | Environment banner, protected environments, destructive-statement guards, read-only connections |
| Man-in-the-middle on SSH / TLS | Yes | Host key verification with known_hosts and a first-connect fingerprint dialog; TLS via rustls with system roots; `verify=false` is a per-connection, visibly flagged setting |
| Malicious workspace folder (cloned repo with `.hyperstack/`) | Yes | Opening a workspace never runs anything; scripts (Rhai) run only when the user runs a request, in a sandbox with no filesystem/network access beyond the request itself; connections from a new workspace are shown in a review list before first use |
| Malicious server responses (terminal escape sequences, huge payloads) | Yes | Terminal parser is alacritty's (battle-tested); response bodies capped (default 50 MB) and rendered as text, never executed; JSON/HTML preview is a sanitised renderer, not a browser |
| Supply chain (crates) | Partly | `cargo deny` for licences and advisories in CI; `cargo vet` or audited lockfile review for anything touching crypto/network; release builds reproducible from tagged source |
| Compromised machine | No | Out of scope: a keylogger captures the master password; an unlocked vault is readable from process memory |

## 2. Secret storage

`hs-core::secrets::SecretStore` trait with two implementations:

1. **Encrypted vault file** (default, portable): `HyperStackData/vault.hsv`. Format:
   header (magic, version, Argon2id parameters, salt), then entries encrypted
   as one XChaCha20-Poly1305 blob keyed by `<workspace-id>/<secret-id>`; the
   key is derived from a master password with Argon2id (64 MiB, 3 iterations,
   tuned at first run to ~500 ms). Writes are atomic (temp + rename) and keep
   one `.bak`. Unlocked once per session; relock on idle timeout (default
   15 min) or on demand (Ctrl+Shift+L). Optional convenience on Windows:
   remember the master password for this machine with DPAPI (`CryptProtectData`,
   current-user scope) so the prompt is skipped on the user's own PC; the
   DPAPI blob is useless on another machine, which is exactly the point.
   Master password change re-encrypts in place; forgetting it loses the
   secrets, and the UI says so plainly when it is set.
2. **OS keyring** (opt-in for installed, single-machine use): Windows
   Credential Manager via the `windows` crate, macOS Keychain and Linux Secret
   Service via `keyring`. Entry name `hyperstack/<workspace-id>/<secret-id>`.
   Switching stores migrates entries and wipes the old location.

Rules:

- Secret values live in memory as `secrecy::SecretString` and are zeroised on
  drop.
- Tools receive a `SecretRef` and ask the store at the moment of use; the UI
  never holds the plaintext except inside the reveal widget.
- Changing a secret updates every connection that references it (they only hold
  the ref).
- A password typed into a connection form is moved into the vault when the
  profile is saved. If that cannot happen (vault locked, write failed) the
  profile is **not saved**: the form keeps the text and asks for the vault
  to be unlocked, so a typed secret never reaches the profile's TOML file.
  `{{variable}}` references are kept as typed.
- Deleting a workspace offers to delete its secrets.
- **Remove From List** on a connection, in an activity's sidebar, and
  **Delete** on its form in Settings both delete the profile **and** the
  vault secrets its fields reference
  (`Connections::remove_with_secrets`), after a confirmation that says
  so. A secret another profile still references is kept. With the vault
  locked, a profile that holds secrets is not removed at all, so a
  credential is never left in the vault with nothing pointing at it
  (FEAT-0094).

## 3. Environment protection

An environment can be `protected = true`. Effects:

**Production and Production Support default to protected** (owner,
2026-11-07, FEAT-0106). Every environment has a tier - Local, Development,
Integration, Testing, Training, Acceptance, Staging, Production Support,
Production - set by hand in Settings → Environments, else matched from its
name by keyword (`hs_core::environments::matched_tier`; case and separators
ignored, Production Support - `PROD-SUPPORT`, `PRODSUPPORT`, `HOTFIX` -
checked before Production - `PROD`, `PRODUCTION`, `LIVE`, `PRD` - and
`PREPROD` read as Acceptance). When an environment is **created**, or its
tier is **set or changed**, and its tier is Production or Production
Support, `protected` is turned on. It is a default, not a lock: the user
may untick it, and loading a saved environment never changes it, so an
existing workspace keeps exactly the protection it had.

| Tool | Effect in protected environment |
|---|---|
| Database | connection opens read-only by default; toggling write asks for confirmation with the environment name; UPDATE/DELETE without WHERE, DROP, TRUNCATE, ALTER are blocked unless the user types the table name |
| API client | non-GET requests show a confirm dialog naming environment and URL; collection runner refuses unless `--allow-protected` toggle set for the run |
| SSH / SFTP | the file pane is read-only until **Allow Writes** for the tab: upload, paste, save back, rename, new folder, new file, permissions and delete are refused (CR-0105); Allow Writes - the toolbar's button or the palette's command - asks first, naming the environment (CR-0111); after it, delete and overwrite confirmations name the host; `rm -rf` typed in the shell is not intercepted (shell is the shell) but a red banner stays visible |
| S3 | read-only until **Allow Writes** for the tab: upload, new folder, save back, delete, tags, version restore and delete, and an uploading sync are refused (CR-0105); Allow Writes - the toolbar's button or the palette's command - asks first, naming the environment (CR-0111); after it, delete of more than 10 objects or any prefix requires typing the bucket name; versioning status shown before delete |
| Git | `push --force`, `branch -D`, `reset --hard` disabled on protected remotes (remote pattern configurable) |
| Containers | stop/remove/prune require confirmation naming the context |
| Queue | the tab is read-only: Publish, Purge and Delete are disabled with the reason, and the driver refuses them as well; the toolbar's unlock asks, naming the environment, before it allows them for that tab (CR-0110); after it Purge still asks and Delete still asks for the name to be typed (docs/tools/queue.md §6) |
| Redis | the tab is read-only: every write is refused; the toolbar's unlock asks, naming the environment, before it allows them for that tab (CR-0111); after it a delete still asks, and `FLUSHALL`, `KEYS`, `CONFIG SET` and the like ask for the environment's name to be typed (docs/tools/redis.md §6) |
| NoSQL | the tab is read-only: every write is refused; the toolbar's unlock asks, naming the environment, before it allows them for that tab (CR-0111); after it Delete Matching still asks for the environment's name to be typed, and Cassandra's `TRUNCATE` and `DROP` stay refused (docs/tools/nosql.md) |
| Automation | the tab is read-only: Run and Cancel are disabled with the reason, and the driver refuses them as well; the toolbar's unlock asks, naming the environment, before it allows them for that tab (CR-0111); after it Cancel still asks (docs/tools/automation.md §6) |
| Tracker | the tab is read-only: Change Status, Edit, Comment and New Item are disabled with the reason, and the driver refuses them as well; the toolbar's unlock asks, naming the environment, before it allows them for that tab (CR-0111) (docs/tools/tracker.md §6) |
| Identity | the tab opens read-only: every write control is drawn disabled with the reason, and the provider refuses a write that reaches it anyway (`Guarded`); **Allow Writes** asks, naming the environment, and lasts until the tab reconnects or closes; delete, regenerate a secret and log out all sessions still ask for the name to be typed (docs/tools/idm.md §6) |

**A connection's own Read-Only box is stronger** (BUG-0204): S3 and the
SFTP pane refuse the same verbs for it in every environment, and no Allow
Writes is offered. A presigned S3 PUT counts as a write under both guards.
The box cannot limit what is typed in a shell.

**The guard is asked where a write starts, not only on its button**
(BUG-0206, BUG-0212). An answered question asks it again (Database's Run
Anyway and Import; the container, cluster and Compose verbs), and so does the
Redis and NoSQL session when a queued write's turn comes.

The whole main area gets a 2 px frame in the environment colour, and the title
bar, the banner and Settings → Environments show the red shield in place of
the tier's icon (docs/04 §5).

**The guard follows the environment (BUG-0106, BUG-0108).** A tab's
environment is its connection's own, else the active one, *as it is now* -
not as it was when the tab connected. Every activity that keeps a protected
flag for its tab (Database, Redis, NoSQL, Queue, Automation, Tracker,
Identity, Email) reads it again on each frame the tab is drawn, before a
verb is offered or sent (`Services::env_change`: two read locks and two
comparisons). When the environment's name or its protected flag changes -
the active environment is switched, Protected is ticked in Settings →
Environments, the profile is bound to another environment - the tab locks
at once and **Allow Writes is taken back**: it was given for the
environment it named. It is given for one connection too, and does not
carry to another one opened in the same tab. **Allow Writes is asked
for, in every activity** (CR-0110, CR-0111): the unlock opens a question
that names the environment, only its Allow Writes unlocks the tab, and a
question still open when the environment changes is dropped
(`hs_core::environments::AllowWritesAsk`). Where the session itself
refuses on a flag it was opened with (Database, Queue, Automation, Tracker,
a Cassandra or DynamoDB session) it reconnects to match; Database never drops a running
statement or an open transaction for that - it refuses writes at once and
reconnects when the statement has ended and the transaction is closed.
Identity's gate is shared with its provider and changes in place; Redis and
the other NoSQL sessions read the tab's. At start the shell sets the saved active environment
**before** it restores the tabs, so a restored tab connects under it. No
event is needed for any of this, so none can be missed.

## 3a. Where a credential goes (BUG-0210, BUG-0207)

**A credential stays with its server.** A redirect is followed while scheme,
host and port stay the same (`hs_core::service_http::same_server_redirects`,
used by the shared service client, the AI and Git host client, Qdrant and
ClickHouse). Where it leaves, a read is made there once more without the
credential - a build's log is often kept on a storage host with a signed
address - and a write is not sent on; the message names the other host. S3
has its own rule (docs/tools/s3.md); the API Client follows the request's own
setting.

**An error names the host, never the address**, whose path and query can hold
a key. A secret copied from the variable popup is cleared from the clipboard
like one copied in Settings.

## 4. Destructive SQL classifier

A small classifier (not a full SQL grammar) in `tool-db::sql` classifies each
statement: `Read`, `Session` (BEGIN/COMMIT/SET/USE…, allowed on read-only
connections), `Write`, `WriteUnbounded` (UPDATE/DELETE with no WHERE or LIMIT
at its own level), `Ddl`, `DdlDestructive` (DROP, TRUNCATE, ALTER … DROP),
`Admin` (GRANT/REVOKE, ALTER SYSTEM/USER/ROLE, CREATE USER/ROLE, KILL,
SET GLOBAL, `pg_terminate_backend()`…). It runs on the tool's own
dialect-aware tokenizer rather than `sqlparser`: it only has to be right
about the verb, CTE bodies (`WITH d AS (DELETE …)`, `EXPLAIN ANALYZE
DELETE …`) and a missing WHERE, and anything it does not know is a `Write`.
It also names the target (`DROP TABLE x`, `DELETE FROM x`) for the "type the
name" guard. Unit tests cover comments, strings and quoted identifiers
containing keywords, CTEs, subqueries with their own WHERE, `ON DELETE
CASCADE`, `FOR UPDATE` and multi-statement scripts.

What the tool does with the class (docs/tools/database.md §9, §15):
read-only profiles and protected environments (until **Allow Writes** for
the tab) refuse anything but `Read`/`Session`, and their server session is
read-only too; `WriteUnbounded`, `DdlDestructive` and `Admin` (and `Ddl` on
a protected environment) open a dialog naming the connection and the
environment, and on a protected environment the target's name has to be
typed.

## 5. Network

- HTTP: `reqwest` with `rustls`, system root store (`rustls-platform-verifier`),
  optional client certificates, proxy from settings or environment variables.
  Per-connection "skip TLS verification" prints a red badge on every response.
- SSH: `russh`. Algorithms: modern defaults; legacy
  algorithms opt-in per host. Agent support (Pageant/OpenSSH agent on Windows,
  `SSH_AUTH_SOCK` elsewhere). Known hosts in OpenSSH format so it interoperates.
- DB TLS: per-driver, surfaced with the same `ssl` modes vocabulary.
- No outbound connection without user action except the opt-in update check,
  which fetches a signed manifest.
- The AI assistant (ADR-019) sends only what the user chose (the selection,
  the open file, or nothing) and only when the user asks or Cascade continues
  a task the user started. Provider keys live in the vault; the settings
  page warns that code leaves the machine and points to local servers (LM
  Studio, Ollama). Edits the model proposes change the buffer, never the
  file on disk, and a read-only or protected buffer refuses them.

## 6. Scripts (API tests, pre/post request)

Embedded **Rhai**: no file I/O, no network, no process spawn; access only to
the request, response, environment variables (set/get) and a small std. CPU and
memory limits per run. Scripts are visible in the request file, never hidden.

## 7. Clipboard and screen

- Copying a secret or a token from the JWT tool clears the clipboard after a
  timeout (setting).
- **Presentation mode** (command palette, Ctrl+Alt+Shift+P) masks host names,
  user names and IP addresses in what the shell draws, for screen sharing
  (FEAT-0229, 2026-12-28). It is off at every start and is not saved.
  - **What is masked:** an IPv4 or IPv6 address; both sides of `user@host`;
    the host of a URL and the login before it; and, as a whole word, each
    host and user name a saved connection holds and this computer's own.
    Never a part of a longer word: `bastions` is not `bastion`. A name
    every server has (`postgres`, `root`, `admin`, `localhost` …) tells
    nobody anything and is masked only in `user@host`.
  - **By what:** `host-1`, `host-2`, `user-1` … A name keeps its stand-in
    until the app closes, so two connections still read as two and the same
    host reads the same in its tab, its row and its header.
  - **Where:** tab titles (the inner strips too), the header band, list rows
    in every sidebar, dashboard cards, Home's Pinned and Recent, the status
    bar, the dock's jobs, the palette's rows and toasts.
  - **What is not:** what a tool draws itself - terminal output, query
    results, a log, a key tree - and forms, dialogs, tooltips and Settings.
    A connection *named* after its customer keeps that name: it is not a
    host or a user.
  - A mark in the title bar says it is on; a click on it ends it. Nothing
    but the drawing changes: what is copied, saved or sent is the real text.

## 8. Updates and distribution

Full design in [09-ci-cd-and-updates.md](09-ci-cd-and-updates.md). Security
properties:

- Release binaries are built by the Forgejo release workflow from a tagged
  commit on `main`; the job re-runs all checks, publishes a `manifest.json`
  signed with an Ed25519 (minisign) key held only as a forge secret, and then
  downloads its own release anonymously to verify it before it may go green.
- The app embeds the minisign public key(s). It accepts a release only if the
  manifest signature verifies and the downloaded file's size and sha256 match
  the manifest. TLS alone is not trusted: a compromised or mirrored host cannot
  inject a binary without the signing key. Authenticode signing is added when
  a certificate is available (`WinVerifyTrust` checked when present).
- No downloaded file is executed before verification; after verification it
  is run once with `--self-test` in a child process before being installed.
- Install is rename-and-relaunch inside the executable's folder; it never
  touches `HyperStackData/` except `HyperStackData/update/`. The previous
  executable is kept for a one-click revert, and a crash before the first
  successful frame of the new version offers the revert automatically.
- Update checks are a single anonymous GET to the project's own forge, on by
  default, switchable, with no identifier beyond the version string. Mirrors
  and `enabled = false` can be set in `settings.toml` for managed machines.
- Windows ships as a zip containing `HyperStack.exe`; no installer, nothing
  elevated, nothing in the registry.

## 9. Local data hygiene

- Response bodies and query result caches are stored under `HyperStackData/cache/` and
  deleted according to the retention policy; a "Clear all local data" action
  exists in Settings → Data, and deleting the `HyperStackData/` folder is a complete,
  documented factory reset.
- Portable defaults: history and cache encryption on, idle relock on, clipboard
  clearing on. Settings → Security shows a one-line "this folder may travel"
  summary of what is and is not protected.
- Logs rotate daily, keep 7 days by default, never contain secrets (redaction
  layer), and the Output panel shows what would be written.

## Addendum (2026-10-15): scripts, browser, devtools, exports

- **API client scripts** run in Boa with no host I/O (no `fetch`, timers
  or files) and a loop/recursion limit. They see variable *references*,
  never vault values: `secret:` strings resolve only in the send pipeline.
  A non-GET request to a protected environment asks first.
- **Browser**: navigation to a blocklisted host is refused by the view's
  navigation handler; ad containers are hidden by style. WebView2 keeps
  its own cookies and cache outside `HyperStackData/`; **Clear Browsing
  Data** empties them. Pages are restored from `layout.json` (URLs and
  titles only).
- **Devtools**: inputs are saved with the tab, except keys, passwords,
  tokens and service accounts, which are written only as `{{references}}`
  to environment variables (a typed secret is blanked by `for_save()`).
  **Save to Environment…** is the sanctioned way to keep one: it goes into
  the vault and the field keeps the reference. The peek popup masks vault
  values until Reveal and never writes them anywhere. The Firebase utility
  talks to Google only when its two network buttons are pressed.
- **Settings bundles** carry no secrets (vault references only) and need
  the master password to export or import.
- **Read Aloud** sends text to a local child process (Windows Speech,
  `say`, espeak-ng); nothing leaves the machine.
- **Speech to text** (the assistants' microphone) likewise runs the
  operating system's dictation engine as a local child process; audio is
  never recorded to disk or sent anywhere, and the recognised text only
  lands in the input box the user then edits and sends, or not. The
  language setting is validated to a culture name before it reaches the
  PowerShell command line.

## Addendum (2026-10-16): the browser's debugging port

Settings → Browser → **Dock Inspect Under the Page** starts every web view
with `--remote-debugging-port` so the inspector can be docked under the
page (docs/tools/browser.md). The port is bound to 127.0.0.1 and chosen
fresh each time the setting is switched on, and `--remote-allow-origins`
is limited to the front end's own origin, but while it is on **any process
running as this user can speak the DevTools protocol to the browser tabs**
and read or drive what is in them. The setting is therefore off by
default. The other ports HyperStack opens are the ones the user asks for:
SSH and Kubernetes port forwards, and the mock server (its addendum).

## Addendum (2026-10-17): the credentials table

Settings → Security lists every connection in the workspace in one grid —
Connection Name, Type, Connection String, Host/URL, Port, Username, Password,
Key — so one page answers "what is stored here, and where does it point"
without opening six forms. Owner's requirement, 2026-10-17.

- **Passwords are masked.** Uncovering one costs the **master password**,
  even when the vault is already unlocked: an unlocked vault means the app
  may use a secret, not that the person at the keyboard may read it.
- **The reveal is per row and it lapses.** One row at a time, 30 seconds,
  then it covers itself again; the page asks for the frame that does it, so
  the lapse does not wait for the next keystroke. Owner's requirement.
- **No plaintext is held in UI state.** A row carries the vault *reference*;
  the value is read through `SecretStore` on each frame it is shown and
  dropped with the frame (`crate::credentials`). A reference the vault does
  not hold says so rather than showing an empty cell.
- **Copying a password is a reveal by another route**, so it is gated the
  same way, and it finally honours **Clear Clipboard After Copying a
  Secret**: the shell arms a timer and empties the clipboard when it fires
  (0 disables it). That setting existed and did nothing before this.
- A `{{variable}}` in a password field is **not** masked — it names an
  environment value rather than being one, and hiding it would hide the only
  thing worth reading. Text sitting in a profile (which the forms refuse to
  write) is masked like a vault secret.

## Addendum (2026-10-31): every saved credential, not only connections (BUG-0036)

The table listed connection profiles only, and not all of them: Git
credentials, container registries and AI provider keys live outside the
connection store and never showed, and container hosts, WebDAV and Nexus
profiles had no row either. `crate::credentials::rows_from` now gathers
every place a secret is kept - connection profiles, then Git credentials
(Type *Git Credential · GitLab*), container registries and AI providers (Type
*AI Provider · OpenAI-compatible*, the Bedrock secret key in the Key column).
Reveal and Edit work on all of them; an edit is written back to where the
credential lives (the Git credentials file, or `settings.toml` for
registries and providers). A store added later must be added there too.

## Addendum (2026-10-19): editing credentials and exporting environments

- **Reveal Secret uncovers every secret in the row.** The Action column has
  Reveal Secret (eye) and Edit Secret (pencil). Reveal asks for the master
  password and shows the password and, for an SSH key host, the key
  passphrase for 30 seconds; the key file path is not a secret and stays
  visible. One row at a time, as before.
- **Edit Secret is gated like reveal.** It asks for the master password
  every time, then opens a dialog for the password and key. A typed value
  moves into the vault when the profile is saved; an empty field clears the
  secret; a `{{variable}}` stays a reference. No plaintext reaches the
  profile TOML, and a save that cannot write the vault does not happen.
- **An environment export never carries a secret in plaintext.** A
  `secret:` reference exports as an empty value (Postman keeps
  `"type": "secret"` on the entry), and the UI reports how many were
  omitted. Exporting is a deliberate copy for another client, not a way to
  read the vault.

## Addendum (2026-11-07): variable tooltips never decrypt (FEAT-0107)

The `{{variable}}` hover tooltip (`hs_ui::varpeek`) resolves a name
without decrypting it: a reference to a vault secret is shown as a fixed
mask and a note that it is a secret, a locked vault says so, and the
secret's plaintext is never loaded on hover - unlike the explicit peek
popup, which needs the user's click. Test: `a_secret_never_appears_in_the_tooltip`.

## Addendum (2026-12-02): the key is derived off the UI thread (BUG-0084)

Creating, unlocking and re-keying the vault derive a key with Argon2id
(64 MiB, three passes) and read or write the vault file. That ran inside
the dialog's own frame and held the window for as long as it took. The
step runs on the blocking pool now (`hyperstack::vault_work`): the
dialog stays up with its fields disabled and says **Unlocking the
vault…**, **Creating the vault…** or **Changing the master password…**,
and neither Escape nor a click outside ends a step that is under way.
The master-password prompt of Settings → Credentials (Reveal, Edit) and
of settings export and import go the same road.

Nothing about what is stored or how changes. The password is moved into
the task as a `SecretString` and dropped with it; the result that comes
back is only success or the error. `change_master` derives the new key
before it takes the vault's lock, so a `get` on the UI thread never
waits behind Argon2.

## Addendum (2026-12-02): Use Saved Credential (FEAT-0125, built 2026-11-20)

Every connection form has a **Use Saved Credential** pick beside its
credential. It lists the other connections that keep a secret in the
vault by name, user and kind - never the secret, and never a preview of
it. Picking one copies the user into this form and makes a **new**
`secret:<ulid>` that holds a copy of the secret, so the two connections
stay independent: editing or deleting one does not touch the other. The
copy needs the vault unlocked, like any other write to it.

The copy is made when the row is picked, not when the form is saved, so
a form closed unsaved leaves one unused entry in the vault. The secret
goes from the vault to the vault and the profile holds only the new
reference; what each kind of profile is given is tested
(`a_reused_credential_lands_where_each_kind_keeps_it`), the vault copy
itself and a grep of the data folder after it are not yet.

## Addendum (2026-12-23): a reused credential keeps its kind (BUG-0169)

A saved credential is a password, a token or an API key, and Use Saved
Credential offers **like for like**: a row says which it is (Token,
API Key), a token or an API key is offered only to a connection kind
that takes one as such, and a password only to a kind that signs in with
one. The copy is saved with its kind. Before this a token kept by an
Automation, Tracker, Identity, Email, ETL, Analytics or Queue connection
read as a password: it was offered to every form and saved as a
password with an empty user. What a kind takes is asked of the kind's
own profile reader (`credentials::offered` writes the credential into an
empty profile and reads it back), so a new kind needs no list of its
own; tested by
`a_reused_token_or_api_key_keeps_its_kind_on_every_connection`.

## Addendum (2026-12-15): a sudo password goes on standard input (FEAT-0177)

A container engine reached over SSH may need `sudo`. Its **Sudo
Password** is one more of `ContainerFields::secret_fields`, so the form
stores it in the vault with the connection's other secrets and the
profile keeps only its `secret:<ulid>`. What runs carries the reference,
never the value: the runner reads the vault on a worker, at the moment it
runs the line, and writes the password to the command's standard input
(`sudo -k -S -p ''`), then closes it. The password is never in a command
line - which the host would log and show in `ps` - nor in a log line, a
Logs source file (that keeps `stdin_secret` as the reference) or
`Debug`. A locked vault fails the command with "the vault is locked"
rather than running it without. A test saves a connection with a sudo
password and greps every file under the data folder for it.

## Addendum (2026-12-26): cookies are kept in the vault (FEAT-0202)

A session cookie is a credential: whoever has it is signed in. The API
Client's cookie jar therefore stores nothing outside the vault - one
entry per workspace environment, holding that jar as JSON - and the
workspace's `api/cookies.json` keeps only the `secret:<ulid>` of each.
The jar is never written while the vault is locked: it then lasts the
session and is stored at the first send, or the first opening of the
Cookies tab, after the unlock. The Cookies tab covers every value until
Show Values is ticked, and its rows have no Copy Row. A collection run's
saved report and History keep no response header, so no `Set-Cookie`
reaches them. Tests set a cookie over a real socket and search every
file of the data folder for its value.

## Addendum (2026-12-26): client certificate passphrases (FEAT-0203)

The passphrase of a client certificate's key is stored in the vault and
settings hold its reference. With the vault locked, a request to that
host is not sent. The opened key lives in memory, in the HTTP client
built with it, for as long as the client is kept (sixteen at most,
until the app closes). `TlsSpec`'s `Debug` leaves the passphrase out. A
test sends through a server that demands a certificate and then searches
every file of the data folder for the passphrase.

## Addendum (2026-12-28): the mock server listens (FEAT-0226)

The API Client's mock server (docs/tools/api-client.md §13) answers HTTP
requests from saved examples while it is started. What bounds it:

- It listens on 127.0.0.1. *Let Other Computers Connect* listens on every
  address, only after a question that says there is no sign-in and no
  encryption, and the choice is not kept.
- It serves examples only: no file, no other route. Tokens were masked in
  a JSON example when it was saved (FEAT-0225).
- A template in an example is filled from the request and from generated
  values. The workspace's variables, the vault and `{{$env:NAME}}` are
  never read: an OpenAPI file someone else wrote must not be able to send
  them out.
- The log is in memory, without headers and bodies, and a secret's value
  in a query is masked.
- A body is read up to 10 MB, headers for at most 30 s, 256 connections at
  once. No CORS header is sent, so a web page of another origin cannot
  read an answer.
- It ends with its tab, and does not start by itself with the app.

## Addendum (2026-12-28): the audit log (FEAT-0228)

What this app changed, and where: one record for each write or destructive
command a tool sends for the user. Reads are not recorded (owner,
2026-12-26). It is local, it is nobody's evidence - whoever can use the
folder can edit the file - and the servers' own audit stays the
authority.

**A record holds** the time (UTC), the workspace, the tool, the
connection's id and name, the environment and whether it is protected, the
verb, the target (a table, a key, an object, a queue, a container), a
detail, the outcome and the operating system's user.

| Outcome | When |
|---|---|
| `ok` | the server took it |
| `failed` | it was sent and refused or lost; the error in words |
| `refused` | this app did not send it: a read-only profile, or a protected environment without Allow Writes |

A question the user cancels is not a write and leaves no record.

**A record never holds a value.** The detail is what says *what kind* of
change it was, without the data:

- a SQL or CQL statement with every literal and every comment replaced by
  `?`, cut at 2,000 characters;
- a Redis command as its verb and its key, never what was stored;
- a document's id and the **names** of the fields changed or filtered on;
- a file's, object's or message's name, count and size, never its content.

On top of that every text field goes through the redactor, which holds each
secret the vault has given out in this session (below).

**Where:** `HyperStackData/audit/YYYY-MM.jsonl`, one JSON object per line.
It is personal state, so it is not in the workspace folder, which may be
committed to a repository. Whole months are kept and removed: twelve by
default, Settings -> Audit Log sets it, and 0 keeps them all. Identity keeps its own
`idm/audit.jsonl` (docs/tools/idm.md 6.4) and writes here as well.

**How:** `Services::audit`. A tool hands over a record and goes on; one
thread writes, in order, and the app waits for it when it closes. A record
that cannot be written is a warning in the log and in the viewer: a write
is never held back because its record failed.

**The viewer** is a page of Settings, *Audit Log* (command palette: *Show
Audit Log*, Ctrl+Alt+Shift+A). It lists the records,
newest first, with filters for tool, connection, environment, outcome and
time; the picked row's detail; Export to CSV or JSON lines; and Clear,
which asks for the word to be typed and leaves one record saying it was
done.

**Not recorded, on purpose:**

- a request sent from the API Client, which has its own history;
- what is typed in a terminal, the app's or a server's: the app does not
  know what a shell line does;
- Git's stage, unstage and fetch, and a file saved on this computer;
- a message marked read because it was opened;
- a dry run, a plan and `compose config`, which change nothing.

An ETL run is recorded when it is sent, not when it ends: the server's own
run history has the end. A statement the app cannot read as a write is not
one here either, so a function called from a `SELECT` leaves no record.

### The redactor is fed by the vault (BUG-0197)

Section 9 says the log never contains a secret, and `logging::Redactor`
replaces the values it knows. Until now nothing told it any. The vault
store gives it each value of four characters or more as it is read or
written, and the log and the audit log share the one redactor. Locking the
vault does not empty it: a line written after may still name what was used
before.

## Addendum (2026-12-29): Compare Environments (FEAT-0233)

- **No value of a secret is shown, copied or kept.** The two sides are
  compared in memory and only the outcome leaves `hs_core::compare`: Same,
  Different, only in one, or Not Known while the vault is locked. That
  covers a vault reference, a variable or field whose name says it is a
  secret, a field filled from such a variable, and a value that carries one
  (`Password=…`, `?token=…`, a bearer token). An address is shown without its
  sign-in. The page writes no file.
- **It only reads.** Every connection is opened read-only, whatever its
  profile and environment allow. Redis is asked `SCAN` and `TYPE`, brokers
  for their list, engines for theirs; no value and no message is read.
- **It signs in only when asked.** Read Servers is a button; nothing
  repeats it, so a wrong password is tried once.

## Addendum (2026-12-29): runbooks (FEAT-0234)

A note's steps run SQL, shell commands, API requests and restarts
(docs/tools/scratchpad.md §7). A note may have been written by somebody
else, so:

- **Nothing runs by itself**, and only a block that says `run` can. Steps
  are found in the note before variables are put in, so a value holding a
  fence does not make one.
- **What asks first:** a SQL step with any statement that is not a read; a
  shell command, always, since its text does not say what it does; a
  request other than GET, HEAD and OPTIONS, and any request that carries a
  vault secret, since the note decides where that goes; a restart, always.
  The question shows the whole text with its variables in place and
  secrets masked.
- **What is refused:** each of those writes on a read-only connection or in
  a protected environment. The check is in the tool's runner, where the
  work is started, and is made again when the question is answered. A SQL
  step that only reads has a session opened read-only.
- **A secret never goes on a command line:** a shell step that a variable
  gives a `secret:` reference is refused.
- **A restart takes a name**, letters, digits, `_`, `.` and `-` only, never
  something the engine's command could read as an option.
- **Results** pass the vault's redactor before they are cut and shown, and
  are in memory only.
- **The audit log** has each write, refused ones too: a statement with its
  values masked, a command by its program only, a request by its method,
  host and path.

## Addendum (2026-12-30): a mail drawn as a page (FEAT-0241, ADR-046)

Email's Width View draws a mail's own HTML, which a stranger wrote. It may
be looked at and nothing more: no script, form, frame, link, window,
download or fetch. The policy sent with the page, the view's own settings
and a browser process without a network each refuse on their own. It
shares nothing with the Browser activity, runs in private mode in
`HyperStackData/cache/mail-view`, and starts only from its own button. A
refused address is not logged, since it may carry a token.

## Addendum (2026-12-31): a deleted item's secrets leave the vault (BUG-0231)

- A vault entry lives as long as something names it. A connection's
  entries go with the connection (FEAT-0262); since BUG-0231 an API
  Client request's, folder's or collection's go with it too, once its
  Undo is over, unless another request, folder or collection of the
  workspace still names them.
- A locked vault is never written to and nothing is forgotten: the
  entries are removed after the vault is unlocked.
- An imported connection brings no secret: the DBeaver import
  (FEAT-0264) reads `data-sources.json` only, takes no password from
  it, and never opens DBeaver's `credentials-config.json`.

## Addendum (2026-12-31): a repository's own filter commands wait for trust (BUG-0221)

- `filter.<name>.clean`, `.smudge` and `.process` named by a repository's
  own config (`.git/config`, what it includes, and a worktree's config)
  are commands git runs when it compares, stages or checks out a file. A
  repository received as a zip or opened from a share brings them along.
  Filters from the user's own global or system config (Git LFS set up
  for the account) are the user's and are not asked about.
- Until the repository is trusted, every git the app starts there turns
  those filters off (`-c filter.<name>.clean=` and so on), so opening,
  comparing and reading history run nothing. A file under such a filter
  can show as changed meanwhile.
- The verbs that would write a file or the index without the filter -
  stage, commit, checkout, switch, restore, reset, stash, merge, rebase,
  pull, cherry-pick, revert, apply, bisect, worktree, submodule - are
  refused until then. They are not run with the filter off, because an
  encrypted file would then be committed in plain text.
- The Git activity and the Editor's Commit column show a bar over such a
  repository; **Review Commands** lists each config key with its command,
  and **Trust Repository** keeps the answer in `settings.toml`
  (`git.trusted_repos`: the folder and the commands). Another or a
  changed command is another question.
- The commands are read with `git config`, which runs nothing, and read
  again when the config file's time or size changes. A file it includes
  that changes on its own is seen at the next start.
- Not covered: a git the user starts themself in a terminal.

## Addendum (2026-12-31): the trust question covers every command a repository names (BUG-0232)

This replaces the list of what is asked about and what waits in the
addendum above; the rest of it stands.

- **Asked about**, when the repository's own config (or what it
  includes, or a worktree's config) names them: `filter.*` commands,
  `core.sshCommand`, `core.hooksPath`, `core.editor`, `sequence.editor`,
  `core.askPass`, `core.gitProxy`, credential helpers, `gpg.*.program`,
  `merge.*.driver`, `mergetool.*.cmd`, `diff.external`, `diff.*.command`
  and `.textconv`, `remote.*.uploadpack`, `.receivepack` and `.vcs`, and
  `submodule.*.update`. And every script in its hooks folder that is
  not a `.sample` - `.git/hooks`, or where `core.hooksPath` points.
- **A hook is shown** by its name, its size and a mark of its text, not
  its text. One that is added, removed or written again is another
  question, as is any changed command.
- **Before the answer only reads are run**: status, diff, log, show,
  blame, the lists of branches, tags, remotes and stashes, and reading
  and writing config. Each has the filters turned off by name, hooks
  turned off (`core.hooksPath` at a folder that is not there) and
  `log.showSignature` off; a `diff` is run only with `--no-ext-diff`.
- **Everything else is refused**, not run without its commands: stage,
  commit, checkout, merge, rebase, stash, tag, fetch, pull, push, clean,
  reset and the rest. A write would go without its filter or hook, and
  a fetch, push, signed commit or merge would run the ssh command,
  helper, signing program or driver the repository names.
- A repository whose hooks were installed by a tool the user runs
  (Git LFS, husky, pre-commit) is asked about once, like any other.
- The mark of a hook is not a cryptographic hash: it tells a changed
  script from an unchanged one, which is what the question needs.
