# Tool spec — API client

**Crate:** `tool-api` · **Priority:** P0 (REST, collections, environments, importers) · P1 (scripts, runner, WebSocket/SSE, GraphQL, cookies/proxy/certs) · P2 (gRPC, mock server) · **Status:** P0 and the scripting part of P1 implemented (2026-10-15); see §0

## 0. What is implemented (2026-10-15)

- **Requests**: method, URL with `{{variables}}`, params, headers, body
  (none, JSON, text, XML, form, multipart with file parts, binary file),
  auth (inherit, none, basic, bearer, API key in header or query, and
  since 2026-10-22 **OAuth 2.0** and **AWS Signature V4** - §3 below),
  docs, pre-request and post-response scripts. Send (Enter in the URL
  field or F5), cancel, Copy as curl, Import curl.
- **Collections and folders** use Material icons in the sidebar (`folder-api`
  for a collection, a themed `folder-*` for a folder). They are one JSON file
  per collection under
  `<workspace>/api/collections/<id>.json` (not `.req.toml` per request as
  §7 planned: one file imports and exports Postman cleanly and keeps a
  tree in order). Collection variables, collection and folder auth and
  scripts (inherited outermost first), collection **libraries** (pasted
  JavaScript evaluated before every script). Rename, duplicate, delete,
  New Folder, Save As into a collection or folder, filter.
- **Variables**: local (runtime) → active HyperStack environment (with its
  parents and the built-ins `{{$uuid}}`, `{{$timestamp}}`, …) → collection
  → globals (`<workspace>/api/globals.json`). `secret:` references resolve
  through the vault only when the request is built; unresolved names block
  the send with their list.
- **Scripts** in JavaScript on Boa with the `pm` API (ADR-020):
  environment / globals / collectionVariables / variables, `pm.request`
  editable before sending, `pm.response`, `pm.test`, `pm.expect`,
  `console`. A Snippets menu inserts the common patterns. Results show in
  the response's Tests and Console tabs; variable changes are saved where
  they belong.
- **Formatting**: a JSON or XML body is laid out when it is loaded (opening
  a request, importing, an assistant block, loading from history) and when
  the body kind is switched; **Format** does it on demand and says so when
  there is nothing to do. The response body is laid out the same way for
  JSON, XML and HTML. Keys, values and numbers are never rewritten: only
  whitespace changes (`hs_core::fmt` re-indents the text rather than
  re-serialising it, because `serde_json::Value` sorts object keys).
- **Download**: the request body (JSON, XML or text) saves to a file from
  the Body tab; the response body has Save…
- **Response**: status, time, size, HTTP version, remote address; body as
  Pretty (highlighted JSON/XML/HTML/text), Raw, or Preview (pictures as
  pictures, HTML as sanitised text); headers; cookies; Save…, Copy.
- **Import/export**: Postman v2.1 collections (folders, requests, auth,
  bodies incl. GraphQL as JSON, scripts) and environments from Postman,
  Insomnia environment resources/exports, Bruno environment JSON (`vars`),
  or generic JSON objects with a `values` or `variables` map (all imported
  into a HyperStack environment). The same environment formats can also be
  imported from Settings → Environments → Variables, where they merge into
  the selected draft and require Save to persist; export a collection as
  Postman v2.1. An environment exports as Postman v2.1, Insomnia v4, Bruno
  or flat JSON; `secret:` values are written empty because the vault is
  never decrypted for an export. A collection import is read and parsed on
  a blocking runtime task and an export is serialised and written on one
  (`ImportDone` / `ExportSlot`, applied in `poll`), so a large collection or
  a Bruno folder never stalls the frame; only the native file dialog runs
  on the UI thread (2026-10-22).
- **History** (`<workspace>/api/history.jsonl`, last 200), one click
  re-opens an entry as a draft. An entry's URL is the one that was sent
  with every vault secret's value replaced by `***`, as the value is and
  as a URL escapes it; the request under it is kept as written, with its
  `secret:` references, so it sends again (BUG-0184, 2026-12-26).
- **Guards**: a non-GET request against a protected environment asks
  first, naming the environment, method and URL.
- **AI Assistant**: quick actions write a **Pre-request Script**, a
  **Post-response Script**, a script that saves response values to
  environment, collection or global variables, **Generate Tests**,
  **Explain Response** and **Write Docs**; each answers with an `hs-api`
  block the user applies. The shared assistant sees the request, the last response and
  the collection tree (names only). It can **act on the client**: its
  system prompt (`assist::system_prompt`) describes a JSON action schema
  and asks for one fenced `hs-api` block per answer; the block shows an
  **Apply** button that edits the open request and the collections exactly
  as the sidebar would (`assist::Action`: `new_collection`, `new_folder`,
  `new_request`, `open_request`, `set_name`, `set_method`, `set_url`,
  `set_param`/`remove_param`, `set_header`/`remove_header`, `set_body`,
  `set_auth`, `set_script`, `set_docs`, `set_variable`, `save`). Every
  action is attempted, failures are reported in the toast, the request tab
  of the last change is focused, and applying the same block again reuses
  the collection and request it made. Sending stays a user action. Plain
  code blocks still Insert into the body or the post-response script.

**OAuth 2.0 and AWS SigV4 (2026-10-22).** `AuthKind::OAuth2` holds the
token URL, the grant (`client_credentials`, `password`, `refresh_token`),
client id and secret, scope, audience and the grant's own fields; the
token is fetched when the request is sent (`send::DynamicAuth`,
`send::dynamic_headers`: a form POST with HTTP Basic client
authentication per RFC 6749 §2.3.1, the id in the body too for servers
that read it there) and cached per token URL / client / grant / scope
until a minute before `expires_in`; **Refresh Token Now** forgets the
cache. The authorization-code flow (a loopback listener and a browser
round-trip) is not built; the three non-interactive grants cover
service-to-service and test accounts. `AuthKind::AwsSigV4` holds the key
pair, an optional session token, the region and the service, and signs
the final request with the S3 signer (`hs_core::objstore::sigv4`):
`host`, `x-amz-date`, `x-amz-content-sha256` (the exact body bytes) and
`content-type` / `x-amz-security-token` when present are the signed
headers. Both kinds inherit like the others, travel through Postman
(`oauth2` / `awsv4`) and Insomnia (`oauth2` / `iam`) import and export,
and are reachable from the assistant's `set_auth` (`oauth2`, `awsv4`).
Copy as curl omits the dynamic headers, since the token and signature
exist only at send time. Tests: a SigV4 known-answer over a fixed date
and body, and an OAuth 2.0 token fetch against a mock endpoint that
checks the grant, the Basic client credentials and the cache.

Not yet: the OAuth 2 authorization-code flow and digest auth, `api`
connections (§14), SSE/GraphQL/gRPC, response diff,
`pm.sendRequest`.

## 1. Purpose

A Postman-class client whose collections are plain files in the workspace,
whose environments are the same environments the DB, SSH and S3 tools use, and
which never needs an account. Optimised for the loop: edit request → send →
read response → tweak → save → commit.

## 2. User stories

- Import the team's Postman collection and environment; secrets land in the
  vault; the collection folder is committed to the repo.
- Send `POST {{api_base}}/v1/orders` against staging, see 201 in 120 ms, copy
  the `id` from the response into a saved variable, run `GET /orders/{{id}}`.
- Switch environment to `prod` (protected): a confirmation names the URL before
  any non-GET request is sent.
- Paste a `curl` from a bug report, send it, save it into the collection.
- Open a WebSocket to the notifications endpoint and watch messages while
  triggering events from the DB tab.

## 3. Layout

```
┌ sidebar: collections ────┬ main ──────────────────────────────────────────────────────────┐
│ 🔍 filter                │ ▌staging▐   POST ▾  {{api_base}}/v1/orders                 Send ▶ │
│ ▾ shop                   │ [Params] [Headers (3)] [Body ●] [Auth: bearer] [Tests] [Scripts] [Docs] │
│   ▾ auth                 │ 1 │ {                                                            │
│     POST login           │ 2 │   "customerId": "{{customer_id}}",                           │
│   ▾ orders               │ 3 │   "items": [{ "sku": "A1", "qty": 2 }]                      │
│     POST create order ●  │ 4 │ }                                                            │
│     GET  get order       ├────────────────────────────────────────────────────────────── │
│     GET  list orders     │ 201 Created · 118 ms · 1.2 KB · HTTP/2 · TLS 1.3        ⇩ Save  │
│ ▸ payments               │ [Body ▾ pretty JSON] [Headers (12)] [Cookies (1)] [Timing] [Tests ✓3] │
│ ▸ History (today 41)     │ 1 │ {                                                            │
│ ▸ Environments           │ 2 │   "id": "ord_01J9…",                                         │
│                          │ 3 │   "status": "pending"                                        │
└──────────────────────────┴────────────────────────────────────────────────────────────── ┘
```

Request and response are stacked by default; a toggle puts them side by side.
Each tab is one request (saved or unsaved draft).

## 4. Request model

See the file format in [05-data-model-and-storage.md](../05-data-model-and-storage.md).

- **Method** any standard plus custom.
- **URL** with `{{var}}`, path params `:id` (auto-listed in Params with
  values), query params table (enable/disable, bulk edit as text), URL
  encoding toggle.
- **Headers** table with completion of common names and values; inherited
  collection/connection defaults shown greyed; disable per row.
- **Body**: none, JSON (editor with validation and formatting), text, XML,
  form-urlencoded, multipart (fields and files with content types), binary
  (file), GraphQL (query + variables, P1). Body editor is `hs-editor`.
- **Auth**: inherit from folder/collection, none, basic, bearer, API key
  (header/query), digest (P1, not yet), OAuth 1.0a (P2), OAuth 2.0 (client
  credentials, password and refresh grants with a token cache and Refresh
  Token Now - done; authorization code with PKCE using a local redirect
  listener on `127.0.0.1:<random>` - P1, not yet), AWS SigV4 (reusing the
  S3 signer - done), NTLM (P2), mTLS client cert per host (FEAT-0203; see
  its addendum).
- **Settings** per request: follow redirects, timeout, retries, SSL verify
  (flagged), HTTP version, proxy override, send cookies.
  Built so far: the proxy override (FEAT-0201) and send cookies
  (FEAT-0202); see their addenda.
- **Docs**: Markdown description rendered in a tab; used by export.

## 5. Sending

`reqwest` client per `api` connection (connection pool, cookie jar, proxy,
TLS settings). Sending is a Job: cancellable, shows elapsed time live.
Response capture: status, version, headers, cookies set, body (streamed to a
temp file over 5 MB), timing breakdown (DNS, connect, TLS, TTFB, download),
size (compressed/uncompressed), remote IP, TLS details (cipher, cert chain
viewer). Large and binary bodies: hex view, save to file, image preview for
image types, PDF via text extraction (`pdf-extract`).

Body views: pretty (JSON/XML/HTML/YAML with folding, search, JSONPath filter
box), raw, preview (sanitised HTML text rendering, no scripts), as table (when
the JSON is an array of flat objects), diff against the previous response of
the same request or a saved example (see the 2026-12-29 addendum).

## 6. Variables and environments

Shared engine from `hs-core::environments`. Scope chain: request literal →
folder → collection → environment → parent env → workspace globals → built-ins.
Hover any `{{var}}` to see its resolved value (masked if secret) and scope.
"Set variable from response": right-click a JSON value → store as collection
or environment variable (writes to the file; secrets to the vault). Unresolved
variables block Send with an inline fix.

## 7. Collections

- Folder on disk, one file per request, `collection.toml` for metadata, order
  by `seq`. Sidebar tree with drag reorder/move (rewrites `seq`), folders with
  auth/variables/scripts inheritance, duplicate, rename, delete (to a
  `.trash/` folder for a session).
- Import: Postman v2.1 (collections + environments + globals), Insomnia v4,
  Bruno folders, OpenAPI 3.x / Swagger 2 (operations → requests with example
  bodies from schemas, servers → `api` connections, security schemes → auth),
  HAR (P1), curl (single). Postman JavaScript tests and pre-request scripts
  are kept as they are and run on the `pm` shim (ADR-020); nothing is
  translated.
- Export: Postman v2.1, OpenAPI 3 (FEAT-0225; see its addendum), curl per
  request, Markdown docs.

## 8. Tests and scripts (P1)

- **Assertions** without code (FEAT-0199): the request editor's Assertions
  tab, beside Scripts, is a table of rows saved with the request. A row is
  a switch, what to check, a header's name or a path where the check needs
  one, a comparison, and the expected value:

  | Check | Looks at | Comparisons |
  |---|---|---|
  | Status | the status code | equals, does not equal, is less than, is greater than |
  | Header | one response header, its name in any case | equals, does not equal, contains, does not contain, matches regex, exists, does not exist |
  | JSON Path | a value in the JSON body | all of the above, is of type, has length |
  | Body | the body's text | equals, does not equal, contains, does not contain, matches regex |
  | Response Time | milliseconds | is less than, is greater than |
  | Size | the body's bytes | equals, is less than, is greater than |

  - **Status in a range:** an expected value of `2xx` (any digit, then
    `xx`) is any status of that hundred; a wider range is two rows.
  - **Paths** are a subset of JSONPath: `$.a.b`, `$.items[0]`,
    `$.items[-1]` (from the end), `$['a key']`, with the leading `$.`
    optional. Wildcards, slices and filters are a script's work.
  - **Comparing:** a number in the body equals an expected value that
    reads as the same number (`1` and `1.0`); anything else is compared as
    text, a string as itself and other values as their JSON. Contains on
    an array asks whether one of its items equals the value. Is of type
    takes `string`, `number`, `boolean`, `object`, `array` or `null`. Has
    length counts a string's characters, an array's items or an object's
    keys.
  - **Variables:** `{{name}}` in a header name, a path or an expected
    value is resolved as it is in the request, from the scopes as they
    stand after the pre-request scripts.
  - **Results** join the scripts' in the response's Tests tab, the
    table's rows first, each named by its row ("Status equals 200"). A
    row that fails says what it got; a path that is not there, a body
    that is not JSON, or an expected value that is not a number where one
    is needed, fails with a sentence. A row switched off is not run.
    Assertions run when the request was answered, whatever the status.
  - **Postman** has no such table: an exported collection carries the
    rows as generated `pm.test` calls ahead of the request's own test
    script. They are not turned back into rows on import.
  - **Not built:** validation against a JSON Schema, which needs a
    validator the app does not carry.
- **Scripts** are JavaScript on the Boa engine with Postman's `pm` object
  (ADR-020, which replaced the Rhai plan of ADR-010): pre-request can
  change the request; post-response can set variables and add tests.
  §0 lists what of `pm` is there.
- Results in the response "Tests" tab and the Problems dock.

## 9. Collection runner (P1)

Built 2026-12-26 (FEAT-0200). **Run…** in a collection's or a folder's
right-click menu, *Run Collection* in the palette and Ctrl+F6 (the
collection of the request in front) open a **Runner** tab for that
collection or folder; there is one per collection or folder.

**What runs, and in what order.** Every request under the collection or
folder, in the sidebar's order, a folder's requests before what follows
the folder. Each goes through the same path as Send: inherited
authentication and scripts, `{{variables}}`, its Assertions table (§8) and
its scripts' tests. With more than one iteration the whole list runs
again.

**Options.**

| Option | What it does |
|---|---|
| Iterations | 1 to 1000 times through the list |
| Delay (ms) | a wait before every request but the first |
| Data File | a CSV file with a header row, or a JSON array of objects: row *n* gives iteration *n* its variables, above every other scope. Picking a file sets Iterations to its row count; with more iterations than rows the last row is used again |
| Stop on First Failure | the run ends after the first request that failed |
| Allow Writes to the Protected Environment | shown only when the active environment is protected, off by default. Without it a request whose method is not GET, HEAD or OPTIONS is not sent: its row says so and it is counted as skipped, not as failed |

**Variables.** A run starts from the globals, the collection's variables
and the active environment as they are when Run is pressed. What a script
sets is seen by the requests after it, to the end of the run, and is
**not** saved to the workspace: a run changes nothing but its report.

**A request failed** when it could not be sent, when a test or an
assertion failed, or when one of its scripts threw.

**The run is a Job**: its progress is requests done of the total, and
Cancel (the tab's button or the Jobs list) stops the request in flight.
What ran before the cancel is kept and reported.

**The tab** has the options and Run or Cancel in its first rows, then the
totals (requests, failed, skipped, tests, time), then a table that fills
as results arrive - iteration, request, status, time, size, tests passed
of the total - with the picked row's detail beside it: its URL, its tests
with what each got, what its scripts logged, and the response's headers
and the first 64 KiB of its body. Headers and body are kept for the tab
only, never written to the report.

**The report** is written when the run ends, cancelled or not, to
`<workspace>/reports/api-run-<date>-<time>-<collection>.json`: the
collection, folder and environment, the options, when it started and how
long it took, and for each request its name, method, URL, status, time,
size, tests and error. The value of every vault secret the collection,
the globals or the environment refers to is replaced with `***` in the
report and in the tab, so a key sent in a URL or echoed in a test's
message is not written down. **Past Runs** lists the reports of this
collection, newest first, and opens one in the table again (without the
response detail, which was never saved). **Export HTML…** writes the
report in front as one self-contained page.

Not built: the command-line `hyperstack run <collection> --env <name>`
(P2).

## 10. WebSocket and SSE (P1)

WebSocket tab: URL, headers, subprotocols; connect/disconnect; message
composer (text/JSON/binary, saved messages); message log with direction, time,
size, pretty JSON; filters; auto-reconnect option; `tokio-tungstenite`. SSE
tab: event stream list with event type and data, reconnection per spec.

## 11. GraphQL (P1)

Body type GraphQL with schema introspection on demand (cached per connection),
completion and validation from the schema, variables pane, operation picker,
explorer tree to build queries by ticking fields, subscriptions over WebSocket
(graphql-ws) (P2).

## 12. gRPC (P2)

Built 2026-12-28 (FEAT-0227, ADR-045): unary and server-streaming calls to
a server whose services are read by reflection or from `.proto` files.

**What makes one.** Its method is **GRPC**, chosen in the method dropdown
or by typing a `grpc://` (plain) or `grpcs://` (TLS) URL; a URL whose
variable holds one becomes one at Send. As with WebSocket there is no
second kind of file: it is saved, moved, duplicated and searched like any
other request. The URL is the server's, with no path and no query. New
gRPC Request (Ctrl+Shift+F7) starts one with `grpcs://`.

**Its tabs** are Message, Metadata, Auth, Docs and Settings. Metadata is
the request's headers; the value of a `-bin` key is typed as Base64. Auth
applies as metadata, OAuth 2.0 included; an API key in the query is
refused, there being none.

**Saved with it:** `grpc`, `{service, method, protos, imports}`, left out
of the file while empty. The message is the JSON body.

**Services.** *Load Services* (Ctrl+Alt+F8) reads them, as a Job that can
be cancelled, and a first Send does so by itself:

- **Reflection**, when the request names no `.proto` file:
  `grpc.reflection.v1`, then `v1alpha` when the server has not the first.
  A file the server leaves out is asked for by name; Google's own are
  known. The questions have 60 seconds together.
- **Proto files**, added with *Add Proto File…*, read without `protoc`.
  Imports are looked for in the folders of *Add Import Folder…*, then
  beside each file.

What was read is kept until the app closes, by environment and URL as
written, or by the files; *Reload Services* reads it again. The column at
the left lists the services with their methods, each method's messages
beside its name where they fit and on hover where not, and can be filtered
and hidden. Service and Method are also fields, filled from the list and open
to typing.

**The message** is written as protobuf's JSON, `{{variables}}` included:
64-bit numbers as text, bytes as Base64, a timestamp as `2026-01-01T00:00:00Z`.
A field the message has not, or a value of the wrong type, is refused by
name before anything is sent. *Fill Example* (Ctrl+Alt+Shift+F7) puts in
one with every field: one item in a list, the first choice of a oneof, and
a type inside itself left out. Picking a method does the same while the
editor is empty or holds an example that was not touched.

**The call.** Send makes it and Cancel (Ctrl+Alt+Shift+F6) ends it at the
server too. The lower half is the conversation of a WebSocket: the message
sent, the metadata, each message received, and the status with the
trailers (`5 NOT_FOUND: no such order`). Fields at their default are shown,
though proto3 does not send them. A single answer is opened beside the
table when the call ends. The same caps hold: 1,000 rows, 16 MB, and 16 MB
for one message. A unary call has the 60 seconds any request has; a stream
has no limit. Nothing of it is written to disk or to History.

**The connection** is the app's own HTTP client over HTTP/2, so a host's
client certificate and authority (Settings → API Client) apply. An
encrypted call goes through a proxy's tunnel. A plain one speaks HTTP/2
from its first byte, which an HTTP proxy does not pass on: it goes past
the system's proxy, and is refused when a proxy was set by hand.

**Protected environments.** Send asks first, whatever the method: its name
does not say whether it writes. Loading the services does not ask.

**Not run elsewhere.** The collection runner and Copy as cURL say so; the
OpenAPI export and the mock server leave it out.

**Not built:** client and two-way streaming, compression, deadlines of
one's own, the details of a rich error (`grpc-status-details-bin` is shown
as it came), gRPC-Web, scripts and assertions.

## 13. Mock server (P2)

Built 2026-12-28 (FEAT-0226, ADR-044). A local HTTP server that answers
with saved examples (the FEAT-0225 addendum), so a client can be written
before its API is there.

**Where it is.** *Mock Server* in the sidebar, in a collection's
right-click menu (*Mock Server…*) and in the palette (Ctrl+Shift+F6: the
collection of the request in front) opens a **Mock** tab. Its **Source** is
a collection of the workspace, or an OpenAPI file, which is read without
being imported. The tab has the port (4010 until changed, kept with the
tab), Start or Stop (also Ctrl+Alt+F6), the address to copy, and two
views: **Routes**, what is served, and **Requests**, the log.

**Routes.** Every request of the source is a route: its method and its
path, folders included. The host is left out, and so is a path that is
inside a variable: `{{base}}/orders` is `/orders` whatever `base` holds. A
collection's change is served at once; a file is read again by *Reload*.
WebSocket requests are not routes.

**Matching**, in this order:

1. The path, a segment at a time from the left: a written segment beats
   one that is part parameter (`{{id}}.json`), which beats a parameter
   (`{{id}}`, `{id}`, `:id`). A parameter takes one whole, non-empty
   segment. A trailing slash is ignored.
2. The method. `HEAD` is answered by the `GET` route, without the body.
3. Among routes of the same path and method, one whose enabled query
   parameters are all there beats one that misses any; then the one with
   more of them; then the one with more of its enabled headers there. A
   value holding a `{{variable}}` matches any value. Neither is required:
   the best route answers.
4. Still equal: the first in the sidebar.

No path matches: `404`. The path matches and the method does not: `405`
with `Allow`. The route has no example: `501`. Each says why in a JSON
`error`, and each is in the log.

**Which example.** The first with a 2xx status, else the first. The
caller picks another with the `Prefer` header: `Prefer: example=Sold Out`
or `Prefer: code=404`; one that is not there is a `404` that says so.

**Templates** in an example's body and header values:

| Written | Becomes |
|---|---|
| `{{$uuid}}`, `{{$ulid}}`, `{{$timestamp}}`, `{{$isoTimestamp}}`, `{{$randomInt(1,9)}}` | a new value, as in a request |
| `{{request.path.id}}` | the path's parameter `id` |
| `{{request.query.page}}`, `{{request.header.X-Trace}}` | the query parameter or header, the header's name in any case |
| `{{request.body}}`, `{{request.body.customer.name}}`, `{{request.body.items.0.sku}}` | the body, or a value in a JSON body |
| `{{request.method}}`, `{{request.url}}` | the method; the path with its query |

In a JSON example a value inside a string is escaped, and one outside is
written as JSON (`{"id": {{request.path.id}}}` gives `{"id": 7}`). What the
request did not send is empty (`null` outside a string). Any other
`{{name}}` stays as it is written: the workspace's variables are not
filled in, for they may hold secrets, and neither is `{{$env:NAME}}`,
which would let a file someone else wrote send out this computer's
environment.

**Who can reach it.** 127.0.0.1, this computer only. *Let Other Computers
Connect* listens on every address (0.0.0.0) instead, after a question that
says what it means: there is no sign-in and no encryption. It is off again
in every new tab, and is not kept. There are no CORS headers, so a web
page of another origin cannot read the answers.

**The log** keeps the last 500 requests, in memory only: the time, the
method, the path and query, the status, the route and example that
answered, and how long it took. A query value under a secret's name
(`token`, `api_key`) is `***`. Headers and bodies are not kept.

**Running** it is a Job named with its address, which the status bar
shows for as long as it is up; Stop, Cancel in the Jobs list and closing the tab all end it, close
its connections and free the port. A port in use is an error that names
it. A request body over 10 MB is `413`. After a restart of the app the tab
is there and the server is not started.

**An OpenAPI file's answers** are its responses' examples. A response that
has only a schema gets one made from it - `example`, `default`, the first
of `enum`, else a plain value of its type - with `$ref` followed inside
the file. The importer does the same.

Not built: HTTPS, delays, answers that differ by the request's body, and
recording from a real server.

## 14. Connections

`kind = "api"` profiles: base URL, default headers, default auth, proxy, TLS
(verify, CA, client cert + key as SecretRefs), cookie jar on/off, HTTP version
preference, timeout. A collection may reference a connection; otherwise the
environment's default `api` connection applies.

## 15. Keyboard (API scope)

| Shortcut | Action |
|---|---|
| Ctrl+Enter | send |
| Ctrl+S | save request |
| Ctrl+Shift+C | copy as curl |
| Ctrl+Shift+V | paste curl as new request |
| Ctrl+Alt+E | set variable from selected response value |
| Ctrl+Shift+D | duplicate request |
| Alt+1…6 | request sub-tabs |
| Ctrl+Alt+Shift+O | export the collection as OpenAPI |
| Ctrl+Alt+Shift+G | save the response as an example |
| Ctrl+Shift+F6 | the mock server of the collection |
| Ctrl+Shift+F7 | a new gRPC request |
| Ctrl+Alt+F8 | load the gRPC services |
| Ctrl+Alt+Shift+F7 | fill in an example gRPC message |
| Ctrl+Alt+Shift+F6 | cancel the gRPC call |
| Ctrl+Alt+F6 | start or stop the mock server |
| Ctrl+F6 | run collection (runner). Ctrl+Shift+R, first written here, is Database's Refresh Schema, and no two defaults share a key |

## 16. Tests

Importer fixtures for each format; URL/param/variable resolution tests;
auth signers (SigV4 known-answer tests, digest RFC vectors); script sandbox
limits; integration against a local `httpbin`-style test server; snapshot
tests of the response viewer.

## Addendum (2026-12-26): the proxy and the client cache (FEAT-0201)

Built 2026-12-26. Replaces what §5 and §14 say of a client per `api`
connection: there are no `api` connection profiles yet, so the proxy is
a setting of the app and a choice of the request.

**Settings → API Client → Proxy** (`[api.proxy]` in `settings.toml`):

| Setting | Values |
|---|---|
| Proxy | **System** (the default: the proxy the operating system or the `HTTP_PROXY` / `HTTPS_PROXY` / `NO_PROXY` variables name, as before this change), **None** (every request goes straight to its host), **Custom** |
| URL | Custom only: `http://host:port` or `https://host:port`. SOCKS is not built |
| User | Custom only, optional |
| Password | Custom only, optional: typed once, kept in the vault as `secret:<ulid>`, listed under Settings → Security → Stored Credentials. With a password stored and the vault locked a send fails with a sentence that says so; it is never sent without it |
| No Proxy | Custom only: hosts that are reached directly, separated by commas - a host (`localhost`), a domain and what is under it (`.example.com`), an address or a range (`10.0.0.0/8`) |

**A request's Settings tab** (the last of the request's tabs) has
**Proxy**: *Use Settings* (the default, and not written to the request's
file), *No Proxy*, or *This Proxy* with a URL. The URL takes
`{{variables}}`, so a proxy that needs a password takes it from a secret
variable (`http://user:{{proxy_password}}@host:3128`); nothing typed
there is put in the vault. The Settings page's No Proxy list does not
apply to a request's own proxy.

**The client cache.** A send no longer shares one HTTP client. What a
client is built with is a `ClientSpec` (`tool_api::client`): today the
proxy as resolved (kind, URL, user, password, No Proxy); the cookie jar
(FEAT-0202) and a host's certificates (FEAT-0203) join it. The first
send with a spec builds its client and later sends with an equal spec
reuse it and its connections; changed settings make a new spec. The
cache keeps the sixteen most recent and drops the rest. Send, the runner
and the token request of OAuth 2.0 all go through it. A proxy that
cannot be used (a URL that is not one, a scheme other than http or
https) fails the send with the reason, before anything is sent.

## Addendum (2026-12-26): the cookie jar (FEAT-0202)

Built 2026-12-26.

**The jar.** There is one jar per workspace and environment, and one for
no environment: a sign-in against Staging is not sent to Production's
hosts by name alone, and is not there after the environment is switched.
A cookie a response sets - the last response's and every redirect's on
the way to it - is kept, and sent with later requests it matches: the
host or its domain, the path, `Secure` only over https, and not after it
expires. A request that has a `Cookie` header of its own sends that
header as typed and the jar adds nothing to it.

**What is stored.** Cookies that have an expiry (`Expires` or `Max-Age`)
are kept across restarts: an environment's whole jar is one entry of the
vault, and `<workspace>/api/cookies.json` holds only which entry belongs
to which environment (`{"<environment id>": "secret:<ulid>"}`). No
cookie's value is written anywhere else. A cookie without an expiry (a
session cookie) lasts until the app closes, as in a browser. With the
vault locked the jar works for the session: what is stored is read, and
what changed is written, at the first send after the vault is unlocked,
or when the Cookies tab is opened.
A run of the collection runner writes once, when it ends.

**The Cookies tab** (the sidebar's **Cookies** button, or *API: Manage
Cookies* in the palette) shows the active environment's jar: a table of
Domain, Name, Value, Path, Expires and Flags (Secure, HttpOnly). Values
are covered until **Show Values** is ticked. **Remove** takes the
picked cookie out (also in the row's right-click menu); **Clear
Cookies** empties the jar and what is stored of it, behind a
confirmation. While the stored jar cannot be read or cleared because the
vault is locked, the tab says so.

**The switches.** Settings → API Client → Cookies → *Send and Keep
Cookies* (on by default; `[api] cookies` in `settings.toml`) turns the
jar off for every request. A request's Settings tab has *No Cookies for
This Request* (`settings.no_cookies` in its file, written only when
set): the request sends none from the jar and keeps none its response
sets.

**The client cache.** The jar is part of the `ClientSpec`, so requests
of one environment share a client and its jar, and a request with
cookies off uses a client that has none.

## Addendum (2026-12-26): client certificates per host (FEAT-0203)

A server that asks for a client certificate (mutual TLS) is given the
one Settings names for its host.

- **Settings → API Client → Client Certificates** is a list. Each entry
  has: **Host** - a host name or address, with `:port` to mean that port
  only (`api.example.com`, `10.0.0.5:8443`); **Certificate File** - a PEM
  file with the certificate and, after it, any chain, or a PKCS#12 file
  (`.pfx`, `.p12`) that holds certificate and key together; **Key
  File** - the PEM private key, left empty when the certificate file
  holds it (a PKCS#12 file always does); **Passphrase** - of the key or
  of the PKCS#12 file, kept in the vault as `secret:<ulid>` and never in
  `settings.toml`; **CA File** - optional, a PEM file of certificate
  authorities trusted in addition to the system's, for a server whose
  own certificate comes from a private authority. An entry may name the
  CA file alone, with no certificate: the host is then trusted and shown
  none.
- **Which entry a request takes.** The host of the request's URL, after
  variables, compared without case; an entry with a port matches that
  port only. The first entry that matches wins. A request to a host with
  no entry is sent as before.
- **Key formats.** PKCS#8 (`BEGIN PRIVATE KEY`), PKCS#1 (`BEGIN RSA
  PRIVATE KEY`) and SEC1 (`BEGIN EC PRIVATE KEY`), and an encrypted
  PKCS#8 key (`BEGIN ENCRYPTED PRIVATE KEY`) opened with the passphrase.
  The older encryption of a PEM key (`Proc-Type: 4,ENCRYPTED`) is not
  read; the message says to convert it to PKCS#8.
- **When the files are read.** At the send, off the UI thread, and again
  whenever a file's time or size changes, so a renewed certificate is
  used without a restart. The certificate is part of the `ClientSpec`:
  requests to one host share a client.
- **What a failure says.** A file that cannot be read, is not what its
  field says, holds no certificate or no key, a passphrase that does not
  open it, an encrypted key with no passphrase stored, and a locked
  vault when a passphrase is needed, each stop the send with a sentence
  that names the file. A server that asked for a certificate and got
  none: the send's error says so and points at this setting.
- **Redirects.** The client that holds the certificate follows the
  request's redirects, so a redirect to another server that asks for a
  client certificate is offered the same one. A certificate is public;
  the key never leaves the machine.
- **Remove Certificate** asks first, unless the entry is still empty,
  and deletes the stored passphrase from the vault with it.
- **Settings → Security → Credentials** lists each stored passphrase, by
  its host, to show, copy or replace.
- Server verification is unchanged: the server's certificate is always
  checked, against the system's authorities and the entry's CA file.
  There is no switch to turn verification off (the Verify TLS setting of
  §4 is not built).

## Addendum (2026-12-26): WebSocket requests (FEAT-0204)

- **What makes one.** Its method is **WS**, chosen in the method
  dropdown, which turns `https://` into `wss://` and back; typing a
  `ws://` or `wss://` URL chooses it too, and a URL whose variable holds
  one becomes one at Connect. There is no second kind of file: the URL,
  Params, Headers, Auth, Docs and Settings are the request's own, and it
  is saved, moved, duplicated and searched like any other. New WebSocket
  Request (command palette) starts one with `wss://`. Scripts and
  Assertions are not shown for it.
- **Not run elsewhere.** The collection runner and Copy as cURL say that
  a WebSocket request is opened and connected, not sent.
- **Saved with it:** `messages`, a list of `{name, kind, text}`, left out
  of the file while empty. `kind` is `text`, `json` or `binary`; binary
  is written as Base64. The composer's unsent text is not saved.
- **Connecting.** Connect resolves the request as Send does, scripts
  excepted: Pre-request and Tests scripts and Assertions are for an
  answer, and do not run. The handshake is a GET upgraded by the same
  cached client, so the proxy, client certificate, CA, cookies and
  authentication of the request apply. A `Sec-WebSocket-Protocol` header
  names subprotocols. A refused handshake shows its status and the start
  of its body as a sentence.
- **Protected environments.** Connect asks first there, since anything
  may be sent once the socket is open.
- **The conversation** is a table - direction, time, size, a one-line
  preview - with the picked message whole beside it, JSON laid out. Ping,
  pong and close are rows; a close shows its code and reason. A filter
  narrows it.
- **The cap.** The newest 1,000 messages and at most 16 MB are kept, the
  oldest dropped first with a line saying how many. A message over 16 MB
  closes the socket. The conversation lives in the tab only: nothing of
  it is written to disk or to History.
- **Ending.** Disconnect sends a close and waits two seconds for the
  answer; closing the tab, or opening another request in it, ends the
  socket at once.
- **Not yet:** automatic reconnection, `permessage-deflate`.

## Addendum (2026-12-26): Server-Sent Events (FEAT-0205)

- **When.** An answer to Send whose status is a success and whose type is
  `text/event-stream` is read as events as they arrive; nothing marks the
  request beforehand. The response pane then shows the conversation view
  of the WebSocket addendum with the columns time, event, ID, bytes and
  data, the same cap, filter, Clear and message pane. Cancel is **Stop**.
- **The parser** follows the HTML standard: CR, LF and CRLF line ends,
  data on several lines, comments, `id`, `retry`, a byte order mark; an
  event with no data is not shown, nor one cut off by the end. An event
  over 16 MB is left out.
- **Reconnection.** When the stream ends or drops it is asked for again
  after the server's `retry` (three seconds without one, five minutes at
  most), with the `Last-Event-ID` last seen, for as long as it takes; the
  state says so. A 204 ends it, and so does an answer that is neither a
  stream nor a 5xx, with its status in the sentence.
- **Time limits.** The 60 seconds of a request run to the headers and,
  for an ordinary answer, to the end of its body; a stream has no limit.
- **Scripts.** The pre-request script runs once; Tests scripts and
  Assertions do not run: there is no finished answer. History keeps the
  request with the answer's status; no event reaches it or the disk.
- **Closing.** Stop, a new Send and closing the tab end the connection; a
  tab in the background goes on reading.
- **The runner** does not follow a stream: the request fails with a
  sentence.

## Addendum (2026-12-26): GraphQL (FEAT-0206)

- **The body.** A kind of its own beside JSON: the query in the body
  editor, its variables in a field under it. Saved
  as `"kind": "graphql"` with the query in `text` and the variables, as
  typed, in `variables`. Sent as `{"query": …, "variables": …}` with
  `application/json`; empty variables are left out, and ones that are not
  a JSON object stop the send with the reason. `{{variables}}` work in
  both. Choosing the kind turns a GET into a POST.
- **The schema.** Fetch Schema sends the introspection query to the
  request's URL with its headers, authentication, cookies, proxy and
  certificate, as a Job with Cancel; no script runs. It only reads, so a
  protected environment does not ask. The answer is kept in memory for the
  environment and URL as written, for every tab, until the app closes;
  Refresh Schema asks again. A server with introspection off is reported
  with its own errors.
- **The explorer** is a column left of the query that the Schema toggle
  hides: the root types first, then the rest by name, each opening to its
  fields, arguments and values. The filter finds a type by its name or a
  field's. The picked row's signature, deprecation and description are
  under the tree, with the way to its type.
- **Errors.** A GraphQL server answers errors with a 200: the messages of
  the answer's `errors`, with their path, stand above the response, the
  first five of them.
- **Postman** collections import and export the `graphql` body as this
  kind; it was plain JSON before.
- **Not yet:** the query's colours (the editor's grammars have no GraphQL),
  completion and validation from the schema, an operation picker, building a query by ticking fields, subscriptions, a schema
  kept on disk.

## Addendum (2026-10-17): drag to reorder, at every level

The sidebar is a tree, so reordering happens **within a level**: a request
moves among its siblings, a folder among its siblings, a collection among
the collections. Dragging never moves an item into another folder — that
would be a different gesture with a different meaning, and the move people
want from a drag here is "put this one above that one".

- Each row carries the same six-dot grip as every other list in the app
  (`hs_ui::reorder`), so the row itself keeps its clicks and its context
  menu.
- One `Reorder` per level, keyed by collection and folder, so two levels
  on screen at once never read each other's drag.
- Items are stored in order inside the collection file, so a move is saved
  by writing that collection. Collections live one-per-file in a directory,
  which has no order of its own, so each carries an `order` field; the
  list falls back to the name when two are equal.

The folder and request context menus went through Fluent at the same time
— they had been written in English in the code, which the rest of the app
does not do.

### Across levels, and one tab per request (2026-10-17)

A row can also be dragged **out of its level into another** — out of a
folder, into one, or between a folder and its parent's siblings. Each
level names itself in the drag payload (`Reorder::scoped`), so the level
a row is dropped in knows where it came from and the tool takes it from
there and inserts it here. Dropping a folder inside itself would take the
branch out of the tree, so the item goes back where it was instead.

**Including into another collection** (2026-10-18). This was refused at
first - another collection is another file, and the move looked more like
a copy - but the owner reported it as the thing that did not work, and it
is: a request written in the wrong collection has to be able to leave it.
The move carries both ends now (`from_collection` → `to_collection`),
takes the row out of one file and inserts it in the other, and saves both;
a tab showing the moved request follows it, or it would save back into
the file it left. A **collection's own header** is a drop target as well,
so a collapsed or empty collection can be dropped into - the same reason
a folder's header is one.

**A name already in use where a row lands gets numbered**, the same way a
duplicate does: `List` arriving beside another `List` becomes `List 001`.

**Clicking a request opens it in its own window tab**, at most one per
request: the tab that already holds it is focused, a tab with nothing open
takes it rather than leaving a blank one behind, and otherwise a new tab
opens (`uri_affinity` claims an `api://` URI only while the tab is empty).
Owner's requirement, 2026-10-17.

### The method has a colour (2026-10-17)

Each HTTP method is shown in a fixed colour rather than a theme role —
**GET** green, **POST** blue, **PUT** amber, **PATCH** violet, **DELETE**
red — so the verb is picked out before the word is read. HEAD, OPTIONS and
TRACE have none of their own: they are rare enough that a colour would be
noise. The same colours are used in the sidebar, the method picker and the
**tab**, where only the method is coloured and the request's name keeps
the tab's own text colour (`TabItem::title_prefix`). Owner's requirement,
2026-10-17.

### The list is where requests live (2026-10-17)

Three paths could make a request and only one of them put it in the list,
which is why the sidebar's **New Request** button looked dead: it cleared
the editor to an unsaved draft, and nothing appeared. All three now write
into a collection on disk — the button (beside the open request, else the
first collection, offering to make one when there are none), a folder's
**New Request**, and **Duplicate** on a window tab. Each numbers its name
against the folder it lands in, so a second New Request is `New Request
001` rather than a collision.

Duplicate on a window tab used to copy the tab's state, which gave two
tabs claiming to be the same request. `Tool::duplicate_state` lets a tool
say what a duplicate *is*: the default copies the tab, and the API client
writes a numbered copy of the request into the same collection and folder
for the new tab to open.

A request is **renamed from the request itself**, in a name row above the
method and URL. The rename reaches the collection when the field is left
or Enter is pressed, so the list row and the tab title follow without a
separate Save, and a name already in use beside it is numbered.

**Dropping onto a folder** is its own kind of drop. Between-rows drops can
only reach a folder that is open and has rows to aim between, so moving a
request into a collapsed or empty one was impossible — which is what
"dragging into a folder does not work" turned out to mean.
`hs_ui::reorder::drop_onto` paints the folder as a target and reports the
source, and the folder's header suppresses the between-rows indicator so
only one is shown. Owner's requirements, 2026-10-17.

### Importers: Insomnia, Bruno, OpenAPI (2026-10-18)

The Import button takes more than Postman now (`tool-api::importers`):
Insomnia's v4 export (workspace → collection, request groups → folders,
the base environment → variables, ordered by `metaSortKey`), a **Bruno**
collection (pick any `.bru` file or `bruno.json`; the folder holding
`bruno.json` is the collection, sub-folders are folders, files are
requests in `seq` order, with `~` marking a disabled header or query), and
an **OpenAPI 3** document in JSON or YAML (one request per operation, the
first tag as its folder, `servers[0]` as a `baseUrl` variable, query and
header parameters with their examples, the first request-body example as
the body). The YAML reader is the same small subset the Devtools YAML tool
uses — the workspace carries no YAML crate, and an API description needs
no anchors or tags. Whatever a client stores that the model has no place
for is left behind rather than kept as opaque text. Postman v2.1 still
comes first, and an unrecognised file says which formats are accepted.

### Package libraries and Manage Collection (2026-10-22)

**Package libraries** are scripts shared by every collection of the
workspace, one JSON file each under `<workspace>/api/libraries/` (`id`,
`name`, `kind`, `source`, `code`, `enabled`). The sidebar's lower section
lists them under the collection tree (about 30 % of the column, scrolling
on its own); **+** creates one and opens it. A library opens in its own
tab (`api://library/<id>`): name, kind (Custom - typed in; Imported - read
from a `.js` file; Uploaded - fetched from a URL on the runtime), the
source, an Enabled switch and the code. A library saved or deleted in one
tab reaches every other open tab at once, as a collection does; only the
library a tab is itself editing keeps that tab's unsaved text (BUG-0113).

A script uses a library with a `// @library <name>` line at the top; the
Snippets menu above every pre-request and post-response script (request
and collection) inserts it under **Insert Package Library**. A collection
can also list libraries for every request under it (`library_refs` on
the collection). `inherited_scripts` gathers the collection's list and
every directive in the collection's, the folders' and the request's own
scripts, resolves each name once (case-insensitive, by name or id,
enabled only) and evaluates the code before the inline collection
libraries and the scripts, so the libraries' functions are in scope.

**Manage Collection…** on a collection's context menu opens
`api://manage/<id>`, a tab titled *Manage Collection - <name>* with a
gear glyph and no method badge (it holds no request). Its content is
**one category per tab** (owner's request, 2026-10-22; `ui::ManagePage`):
General (name); Variables (the collection variables scripts save with
`pm.collectionVariables`); Globals; Authentication (what requests inherit
when theirs is *Inherit*); Scripts (the pre-request and post-response
scripts that run around every request in the collection, before the
folder's and the request's own); Package Libraries; Documentation.
**Variables and Globals are written as they are typed** - the key and the
value are plain fields and every change saves the collection (or
`globals.json`) and announces it to the other tabs; the other categories
keep the Save Collection button.

## Dashboard (2026-10-29)

The activity's home tab wears the shape every activity now shares
(`hs_ui::dashboard::saved_dashboard`): a band with the activity's
mark, name and subtitle; the figures in equal rounded boxes;
**Start Here** with its first moves; **Saved Collections** - every collection over how many folders and requests it holds, opening its management page;
and the shared **Open Here** grid, each section ruled apart.

## Globals are application-wide (2026-10-29)

`pm.globals`, the Manage page's Globals tab and `set_variable
{scope: global}` all edit `HyperStackData/globals.json`
(`hs_core::globals`), not a file of this workspace. A global set here is
visible to every tool that accepts a `{{name}}`, in every workspace,
whatever environment is selected; Settings -> Environments edits the
same set, and an open tab notices a save made there on its next frame.

## Addendum (2026-11-05): the custom library's colour (CR-0048)

A package library the user wrote in the app (`LibraryKind::Custom`) is marked in amber (`tool_api::library_icon`), on its sidebar row and on its tab through `tab_icon_colour`; imported and fetched libraries keep the plain package glyph.

## Addendum (2026-11-06): clearing history (CR-0067)

Right-click the History heading for **Clear History** and a history row for **Remove from History**, each confirmed; the workspace's stored history changes, not only the view.

## Addendum (2026-11-07): Manage Collection's title (CR-0088)

The Manage Collection page's title wears the same gear, in the API
Client's colour, that its tab wears.

## Addendum (2026-11-07): variable tooltips, the method on Open Here, steady body buttons (FEAT-0107, CR-0089, BUG-0050)

Hovering a `{{variable}}` in the URL, Params, Headers or Body (the Body
editor through `EditorView::var_tips`) shows the reference and its value;
a secret shows masked and is never decrypted for the tooltip, a locked
vault or an unset name says so (`hs_ui::varpeek`). A request's Open Here
card shows its method in the method's colour before the title, as the tab
does. The body kinds (None, JSON, Text, XML, Form, Multipart, Binary
File), the API key's Header / Query choice and the folder picker are
`form::selectable_label`s, which do not grow under the pointer.

## Addendum (2026-12-11): a large response is read off the UI thread (BUG-0128)

Everything that reads a response's whole body is done once, in the task
that fetched it, on the blocking pool: the copy the Preview and Save
use, the body as text, the text laid out as JSON or XML, the editor's
buffer for the Pretty view (with its longest line measured) and the
tags stripped for a plain Preview (`ui::BodyShown::of`, carried in
`Outcome::shown`). The frame that takes the response in only moves
those into the viewer (`ResponseView::set`); it reads none of the body.
The history entry is in the list at once and its file is read and
written back on the blocking pool, one writer at a time
(`model::append_history` behind `HISTORY_FILE`; Clear History and Remove
take the same turn). An open response costs no pass over its body per
frame in Pretty and Preview: the picture's bytes are shared with egui,
not copied, and the previous response's picture is forgotten
(`ctx.forget_image`) when the next arrives. The assistant's context
reads the first 16,000 bytes of the body for its 4,000 characters.

**Not changed:** Read Aloud, when it is on, still asks the tab for the
response's text every frame. (The Raw view, one `TextEdit` over the
whole text when this was written, is BUG-0129's addendum below.)

## Addendum (2026-12-11): Raw and the plain Preview of a large response (BUG-0129)

egui lays a text out in one piece, whatever part of it is in sight. Raw
was one `TextEdit` over the whole body and the plain Preview one wrapped
label: one click held the window 13 s (Raw) and 8 s (Preview) for 16 MB
of JSON on one line, 47 s for a 15.7 MB picture's bytes, and took the
process to 4.4 GB.

- **Raw** is drawn through a second read-only editor view (plain text,
  no line numbers) over a buffer of the body's text as it came, made in
  the send's task with the rest of `BodyShown`. When Pretty could not
  lay the body out again its buffer is that text already, and Raw shows
  the same buffer. The editor draws the lines in sight, and of a line
  over 4,000 characters the columns in sight (docs/tools/editor.md), so
  a body on one line can be scrolled along. Raw has the editor's
  selection, right-click copy and Find.
- **The plain Preview** keeps the first 20,000 characters of the text
  with its tags stripped (`PREVIEW_CHARS`) and, when there was more,
  says so above it: "Showing the first 20,000 characters. Raw has the
  whole body." A picture's Preview is unchanged.
- **Copy** gives what Pretty shows: the text laid out again, or the body
  as it came (made from the bytes on the click).

**Not changed:** Find in Raw or Pretty searches the whole text on the UI
thread when the query changes, as the editor does everywhere. (On 16 MB
that held the window 15 s for a query with matches all through the body;
since BUG-0130 it is one copy and one search of the text, within a frame
for most queries - docs/tools/editor.md.) Very far
along one line (past about two million columns) positions are coarser
than a pixel, so the cursor can sit a few pixels off its character.

## Addendum (2026-12-28): a dropped body (FEAT-0223)

A Database result let go on a request becomes its body, as JSON or as
text, and the Body tab opens. A request that has a body asks first. A
GraphQL request and a WebSocket do not take one (docs/04).

## Addendum (2026-12-28): saved examples and the OpenAPI export (FEAT-0225)

### Saved examples

A request keeps **examples**: responses to show in the export and for the
mock server (§13) to answer with. One is a name, a status, headers and a
text body, in the request's `examples` (left out of the file while there
are none).

- **Save as Example** in the response panel keeps the response on screen,
  named after its status; the request's **Examples** tab lists them, adds
  one by hand and edits or removes them. Like every other field, they are
  written by Save.
- Headers that belong to one exchange are not kept (`Date`,
  `Content-Length`, `Content-Encoding`, `Transfer-Encoding`, `Connection`,
  `Server`, `Set-Cookie`). In a JSON body, a text value whose key names a secret
  (`hs_core::secrets::looks_secret`) is kept as `***`: the collection's
  file is plain text. Other bodies are kept as they came.
- A body that is not text, or is over 1 MB, is refused with a message.
- Postman's saved responses (`response` of an item) are read into examples
  and written back.

### Export as OpenAPI

**Export as OpenAPI…** is in a collection's and a folder's menu, beside
the Postman export, and in the palette (`api.export_openapi`). The file's
extension picks the format: `.json`, else YAML. The document is OpenAPI
3.0.3, which more tools read than 3.1.

| The collection's | In the document |
|---|---|
| name, docs | `info.title`, `info.description`; the version is `1.0.0` |
| the base most requests start with | `servers[0]`; a request with another base has its own `servers` |
| `{{variable}}` in a base | its value in the collection; one without a value there stays a server variable |
| folder path | the operation's tag, `Orders / Refunds`; its docs are the tag's |
| request | one operation: `summary`, `description`, an `operationId` made from the name, unique in the document |
| `{{id}}`, `:id` in the path | a path parameter `{id}` |
| query rows | query parameters; an unticked row is not `required` |
| ticked header rows | header parameters, without `Accept`, `Authorization`, `Content-Type` and `Cookie`, which OpenAPI says elsewhere |
| body | `requestBody` with the media type, a schema read from the example, and the example |
| saved examples | `responses` by status, with their headers and bodies; `default` when there are none |
| Basic, Bearer, API key, OAuth 2.0 | `components.securitySchemes` and `security`, resolved through the folders |

- **Two requests with one method and path** are one operation, since a
  document holds only one: the first gives its name, the others add their
  parameters, bodies and responses as further named examples, and a host of
  their own as a further server.
- **Left out**, having no place in OpenAPI: scripts, assertions, package
  libraries, a request's Settings, AWS signing, WebSocket requests and
  methods OpenAPI does not know. The message after the export says how many
  requests were left out or put together.
- **No secret goes out.** A credential is never written, only its scheme.
  A parameter or JSON value whose key names a secret goes out without its
  value, unless that is a `{{variable}}`. The active environment's values
  are not used either: an internal host is not put in a shared file.

### The importer reads back what the export writes

- YAML is read by `serde_norway`, as in Devtools and Automation; the small
  reader of 2026-10-18 misread quoted keys and flow mappings.
- `{id}` in a path becomes `{{id}}`, which a send fills in; its example
  becomes the collection's variable when there is none of that name.
- Form and multipart examples become rows; response examples become saved
  examples; `security` becomes the auth kind, its credentials empty.
- An exported collection comes back with the same requests. What changes:
  the base variable is called `baseUrl`, a nested folder is one folder
  named by its path, and what the table above leaves out.

## Addendum (2026-12-29): what is typed under Auth is kept in the vault (BUG-0205)

The secret fields of Auth - password, token, the API key's value, client
secret, AWS secret key and session token - were written as typed into the
collection's file, `history.jsonl` and `layout.json`, against docs/05.

- **Save** moves each typed secret into the vault (`Collection::seal`) and
  the file keeps `secret:<ulid>`. One value used by several requests of a
  save is one entry, labelled `API: <name>`. The field then says *Kept in
  the vault*, with **Replace** to type another. A `{{variable}}` is left as
  it is, and is shown unmasked.
- **With the vault locked** a save that would add a typed secret to the
  file is refused with the reason. One that adds none (a rename in a file
  from before) goes through.
- **Send** works with a typed secret that is not saved. The history entry,
  its URL and a restored draft never hold it: an unsaved request asks for
  it again after a restart.
- **Older files** are cleaned the first time the collection is saved with
  the vault open; older history entries at the next send. A toast says how
  many secrets moved. A file already committed to Git keeps them in its
  history: those secrets should be changed.
- **A reference is never sent.** With the vault locked, or with an entry it
  does not have (a colleague's file), the send stops with a sentence.
  `secret:<ulid>` itself went out before.
- **A Postman export** leaves these fields empty, unless they hold a
  variable.
- A secret typed anywhere else - a header, a parameter, the body - is still
  saved as text: use a secret variable there.

## Addendum (2026-12-29): compare a response (FEAT-0238)

A sixth response tab, **Compare**, puts the response beside another:

- **Compare With** offers *Previous Response* - the one this tab's request
  had before - and every saved example of the request.
- The status, the headers and the body are compared. A JSON body is
  compared by path, so the order of keys is no difference and an item put
  at the front of a list is one difference, not a shift of all after it;
  any other body is compared by line.
- Each difference is a row (Changed, Added or Removed; the field or line;
  both values), at most 5,000, with the clicked row's values whole under
  the table. A body over 4 MiB is only said to differ.
- The previous response is kept in memory with the tab and goes with it,
  or when the tab opens another request. Nothing is written to disk.
- An example holds its secrets masked, so the response is masked the same
  way before the two are compared: a masked value is no difference. What
  is shown goes through the log redactor.
- The work runs off the UI thread. `api.compare_response`
  (Ctrl+Alt+Shift+U) opens the tab.

The comparison is `hs_core::fielddiff` and the table `hs_ui::diffview`,
which NoSQL and Email use too.

## Addendum (2026-12-29): copy a request as code (FEAT-0239)

**More → Copy as Code** writes the request as a program for **Java** (its
own `HttpClient`), **JavaScript** (`fetch`), **Python** (`requests`) or
**Go** (`net/http`). It is made from the same prepared request as Copy as
curl: variables filled in, cookies left to the program.

- As with curl, a credential of the request is in what is copied. It goes
  to the clipboard only.
- What the generator cannot write as a program is said in a comment at
  its head: OAuth 2.0 and AWS signatures are made for one sending, and a
  file is read from the path given in the request.
- Headers the client sets itself (`Content-Length`, `Connection`,
  `Expect`, `Upgrade`, `Transfer-Encoding`) are left out.
- gRPC and WebSocket requests are not HTTP calls, and say so.
- A body over 65,535 bytes does not compile in Java, whose string
  constants end there.
- `api.copy_code` (Ctrl+Alt+Shift+Q) repeats the language used last.

## Addendum (2026-12-31): a deleted request takes its secrets with it (BUG-0231)

- Deleting a request, a folder or a collection used to remove it from its
  file and leave the vault entries its Auth had saved, for good.
- While the delete can be undone (FEAT-0262) the entries stay: Undo puts
  back an item whose references still resolve.
- When the Undo is over, each entry the deleted item named is deleted
  from the vault, unless a request, folder or collection of the
  workspace still names it (a duplicated request shares its original's
  entry) or another deleted item that can still be undone does.
- With the vault locked nothing is deleted then; it is done after the
  next delete once the vault is unlocked. Leaving the app inside the
  Undo time, or with the vault still locked, leaves the entries.
- It is done off the UI thread. Changing or clearing an Auth field still
  leaves its old entry in the vault; that is not part of this fix.
