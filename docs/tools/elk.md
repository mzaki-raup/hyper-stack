# Tool spec — ELK (Elasticsearch, OpenSearch and Kibana)

**Status:** built - the connection and the client, the Logs source, the Search tab, Kibana and the health card (FEAT-0167 to FEAT-0171); seen in the running app against the bench Elasticsearch 8.15.3 and Kibana on 2026-12-04, OpenSearch untested here and Discover after a Kibana sign-in not seen · **Last updated:** 2026-12-04 (corrected on 2026-12-03 after a survey of the code) · **Phase:** M of `docs/10-depth-programme.md`

## 1. Purpose

ELK is not an activity of its own. It is one **connection kind**,
`elasticsearch`, that three places read: the **Logs** activity follows an
index pattern as a source, the **NoSQL** activity opens the cluster in a
**Search** tab (indices, mappings, a Query DSL editor), and both hand the
query on screen to **Kibana** in the Browser activity. One profile serves
all of it, through one client in `hs-core`, because tools never depend on
each other (ADR-004) - the arrangement the Grafana source already has
(`docs/tools/logs.md` §21).

It reads. The only requests it sends that are not `GET` are searches
(`POST …/_search`, which read) and the point-in-time open and close that
paging needs. Creating, deleting and re-indexing indices, index templates,
ingest pipelines, security and snapshots are not in this phase.

## 2. User stories

- As a developer whose application logs go to Elasticsearch, I add the
  cluster once, pick `app-logs-*` and a query in Add Source, and follow it
  in the Logs activity with the levels coloured, the fields in the record
  detail, filters, search and Load Older - without opening Kibana.
- As a DBA, I open the cluster in the NoSQL activity, see every index with
  its health, documents and size, read a mapping, and run a Query DSL
  search into the grid.
- As either, I press **Open in Kibana** and land in Discover with the same
  index pattern, query and time range.
- I glance at the dashboard and see whether the cluster is green.

## 3. The connection

Profile kind `elasticsearch` (already in `hs_core::connections::KINDS`,
with its mark in `hs_ui::icons`); it serves Elasticsearch 7.10 and later,
8.x, and OpenSearch 1.x and 2.x. Its fields are the profile's own
top-level `[elasticsearch]` table - the table named after the kind, as
the MongoDB, CouchDB and Qdrant profiles keep theirs - and
`hs_core::elastic` owns that table (§4): Settings, the Logs source and
the NoSQL tab all read its one definition, and none parses the table
itself.

| Field | What |
|---|---|
| **URL** | one node or the load balancer, `http` or `https` (`https://es.example.com:9200`); variables allowed |
| **Credential** | `hs_core::service_auth::Credential`, with the shared `AUTH_KINDS` less `ntlm`: **None**, **Username and Password** (basic), **Token** (bearer) and **API Key** - the encoded key Elasticsearch shows once, always sent as `Authorization: ApiKey <key>` (§4), so the form asks for no header name. The form shows only the chosen kind's fields; the secret is a `secret:<ulid>`; Use Saved Credential is offered as on the other connection forms |
| **Verify TLS**, **CA File** | `hs_core::service_http::Tls`, as the Identity and Analytics forms have them |
| **Kibana URL** | optional; the base of Kibana (or OpenSearch Dashboards), with its space path where there is one (`https://kibana.example.com/s/ops`). Empty leaves Open in Kibana drawn disabled, its tooltip saying why (ui.md: an action that cannot apply is drawn disabled, never left out; corrected 2026-12-04) |
| **Default Index Pattern** | optional; pre-fills the Logs source form and the Search tab (`logs-*`) |

- The profile is edited in **Settings → Connections**, where the
  MongoDB, CouchDB and Qdrant profiles are edited (`docs/tools/nosql.md`
  §11 already lists the kind). That is its one form: the Logs activity
  picks the same profiles and edits none. The kind gets a form of its
  own there - not the raw field box a kind without a form falls back to
  today, and not `nosql_form`, whose URL import, host, port and SSH
  tunnel rows do not apply. Its rows are the table above: the
  credential's kind as a dropdown, the secret as a `secret_field`,
  Verify TLS and CA File laid out as the Identity form's TLS section.
  (Corrected 2026-12-03 after a survey of the code: this said Settings →
  NoSQL. There is no such page; `settings_ui::page_for_kind` keeps every
  kind without a page of its own on Connections.)
- **Test Connection** asks `GET /` and says what answered: the product
  (**Elasticsearch** or **OpenSearch**, from `version.distribution`), its
  version and the cluster's name. A 401 and a TLS failure are sentences.
- **The mark** is Elasticsearch's, whichever product answers: it is the
  only logo of the three in the repository
  (`assets/icons/devicon/elasticsearch.svg`), the kind is one kind, and
  OpenSearch is only known at run time from `GET /`. Where the product
  matters it is said in words - Test Connection's answer, the Search
  tab's header. No OpenSearch or Kibana logo is vendored in this phase
  (`every_vendored_logo_is_an_svg_some_kind_uses` fails for a logo no
  kind draws).
- Cloud id, several node URLs, client certificates and an SSH tunnel
  (listed in nosql.md §11) are not in this phase.
- The saved profile appears in Settings → Security → Credentials, and the
  launcher opens the kind in the NoSQL activity, in its Search tab
  (since FEAT-0169, 2026-12-04; before that it opened nowhere).

**What the kind joins.** The kind's name, label, glyph and logo exist
(`hs_core::connections::KINDS` and `kind_label`, `hs_ui::icons`); no
family list is added, so it stays on Settings → Connections with no
change to `page_for_kind` or `kind_family`. Beside the new
`hs_core::elastic`, these are the places a builder touches to make the
profile a working one:

| Where | What |
|---|---|
| `hyperstack/src/settings_ui.rs` | `new_kind_draft` (the kind's defaults); the form's branch in `conn_detail`, before the raw-fields fallback; `save_draft` - the kind joins the forms that write `draft.fields` themselves, and its secret goes through `store_typed_secrets`, which must succeed before the profile is written (a locked vault is an error, never a dropped value); `apply_secret_edit`, so Settings → Security can change the secret. It does **not** join `is_nosql` or the `mongodb`, `couchdb`, `qdrant` arms, which read `NoSqlFields` |
| `hyperstack/src/credentials.rs` | a read arm in `row` and a write arm in `apply`; `accepts` follows from `apply`, and that is what offers Use Saved Credential on the form |
| `hyperstack/src/conn_test.rs` | `testable`, an arm in `probe`, and the kind in the test's list |
| `hyperstack/src/launcher.rs` | `tool_for_kind` answers `nosql` **once the NoSQL activity can open the kind** - with FEAT-0169, not before: until then it answered nothing, so Connect and a new profile's save led to no tab that could not open it. Its test now holds the two together: every kind `tool_nosql::ui::KINDS` lists is sent to `nosql` |
| `tool-nosql/src/ui.rs` | `KINDS` (§6, §10) |
| `locales/en.ftl` | the form's labels and hints |

## 4. The client — `hs_core::elastic`

On `hs_core::service_http::Http` (reqwest; ADR-008b: no vendor client).
Read on the runtime, never on the UI thread; every call has the client's
timeout and stops when its task is dropped.

The module also owns the profile: a fields struct for the
`[elasticsearch]` table with `from_table`, `write_into`, `secret_fields`
and `resolve` (fields, the environment's variables and the vault secret
into the client's config). `hs_core::grafana` is the model for the
client and for `resolve` only - it has no fields struct; the Grafana
profile's `from_table`, `write_into` and `secret_fields` live in
`tool-analytics`, and `tool-logs` reads the same table again by hand.
This kind has no activity crate of its own to hold them, and three
places read it, so they live here.

**The credential on the wire.** Basic for a username and password, and
`Authorization: Bearer <token>` for a token, are what `Http` sends
already. `Auth::ApiKey { header, key }` puts the key in the named header
exactly as given, and Elasticsearch wants a scheme word before it, so
the client builds its `Http` with the header `Authorization` and the
value `ApiKey <key>`, whatever header the profile holds - as
`Grafana::new` rewrites its token before it builds its own. `ntlm` is
not accepted: `resolve` narrows the credential to the four kinds of §3.

| Call | Request |
|---|---|
| `info` | `GET /` - product, version, cluster name |
| `health` | `GET /_cluster/health` - status, nodes, shards (active, relocating, initialising, unassigned) |
| `indices` | `GET /_cat/indices?format=json&bytes=b&expand_wildcards=all` - health, status, name, docs, deleted, size, primaries, replicas - and beside it `GET /_all/_settings/index.hidden?expand_wildcards=all&flat_settings=true`, for the indices the server hides whatever their name; a credential that may not read settings leaves the leading dot to decide (corrected 2026-12-04) |
| `mapping` | `GET /<index>/_mapping` |
| `aliases` | `GET /_cat/aliases?format=json` |
| `lifecycle` | `GET /<index>/_ilm/explain` (Elasticsearch) or `GET /_plugins/_ism/explain/<index>` (OpenSearch); a 400 or 404 means none |
| `search` | `POST /<index>/_search` with a body |
| `open_pit` / `close_pit` | `POST /<index>/_pit?keep_alive=1m` and `DELETE /_pit` (Elasticsearch 7.10+); `POST /<index>/_search/point_in_time?keep_alive=1m` and `DELETE /_search/point_in_time` (OpenSearch 2.4+) |

The product and version from `info` decide which of two spellings a call
uses; a server that has neither point-in-time API is paged by time alone
(§5).

**Errors in words.** The server's own explanation is the sentence shown,
not the raw body, and the client reads it itself:
`error.root_cause[0].reason`, else `error.reason`, with `error.type`
beside it where there is one; a refusal with neither is the status in
words, as `service_http::status_error` says it. `Http::send` cannot do
this - `status_error` looks only for a top-level string under `message`,
`detail`, `error` or `reason`, and Elasticsearch's `error` is an object,
so the first 200 characters of JSON would be shown. The client therefore
sends its requests raw and reads the status and the body, as the Grafana
client's `query` does for `results.<refId>.error`. A request that got no
answer is `service_http::transport_error`'s sentence.

## 5. Logs: the Elasticsearch source

A saved Logs source, `kind = "elasticsearch"`: `conn_id`, `index` (a
name, a pattern or a data stream), `query`, `time_field` (default
`@timestamp`) and `follow_secs`. Add Source offers **Elasticsearch
(Index Pattern)**; the form is the connection (the saved `elasticsearch`
profiles, picked with their mark), **Index Pattern** (a
`form::pick_field` filled from `indices`, plain text when the list is
empty), **Query**, **Time Field** (a `pick_field` of the pattern's date
fields from its mapping), **Follow** with its interval (1 to 30 s,
default 5; off reads once) and **History Lines** (1 to 10,000, default
2,000; the ceiling is deliberately Elasticsearch's default
`index.max_result_window`, the most one search returns, and not the
Grafana source's 5,000). Test Connection runs the query once and says
how many hits it matches; the Grafana form has no such button, so the
HTTP server source's test in the same form is the one to follow.

- **The query** is a Lucene query string (`level:error AND
  service:orders`), sent as `query_string`; empty matches everything. A
  query that starts with `{` is taken as a Query DSL object and sent as
  it is. A whole search body pasted there - Kibana's Inspect copies
  `size`, `sort`, `aggs` and more beside the `query` - is read as its
  query: an object with a top-level `query` and nothing else at the top
  but a search body's own keys; the rest of the body is left out. KQL
  is Kibana's language and Elasticsearch does not parse it; see §11.
- **Reading**: a search sorted by the time field, newest first, with a
  `range` filter on it, `size` = History Lines; the page is reversed and
  fed oldest first. The first read covers the last 24 hours, as the
  Grafana source does. History Lines sizes the first read and each Load
  Older; Follow has a page size of its own. The sort names the field's
  type for an index that does not map it (`unmapped_type`), so an index
  of the pattern without the time field does not fail its shard on
  every search: it has no document the range could match.
- **A record** is one hit. Its text is the `message` field where there is
  one (else `log`, `msg`, `event.original`, else the `_source` on one
  line); its time is the time field; its **fields** are the `_source`
  flattened to dotted paths (`host.name`, `kubernetes.pod.name`), plus
  `_index` and `_id`; its level is `log.level`, `level` or `severity`
  where present, else the shared parser's reading of the text
  (`hs_core::loglevel::level_span`, which `tool-logs` re-exports from
  its `parse` module). So the level colours, the structured view,
  statistics and highlights work as for any parsed source.
- **Following** polls, and each interval reads a **lag window** again.
  A document becomes searchable some time after its own timestamp -
  shards refresh a second apart, shippers batch, several hosts ship at
  once - so the hits "newer than the newest one held" are not all that
  is new. Each interval asks from 30 seconds before the newest line
  held (before now, when a line is dated in the future), oldest first,
  and drops the hits already read by `_index` and `_id`. **A document
  that becomes searchable up to 30 seconds late is still shown, once;
  one that turns up later than that is not, until the source is
  reopened.** A late line is appended where it arrives: it appears
  below newer ones, with its own time, and the window is not re-sorted
  for it. A document dated in the future is shown once and does not
  carry Follow ahead of the clock. The key is (`_index`, `_id`), which
  a document always has - not the Grafana source's (time, text), which
  would fold two different documents with the same line into one.
  - **Its own page size and bound**: an interval reads 500 documents a
    page and 20 pages at most (10,000 documents). When that is not the
    end of what arrived, the status line says the tab is behind, and
    the next interval goes on from where this one stopped.
  - **What it remembers is bounded**: the ids kept for the dedupe are
    those of the lag window (and of lines dated in the future), 100,000
    at most; past that the window is shortened for as long as it takes,
    and the status line says a late document may be missed.
- **A crowded millisecond is read whole.** Sorted by time alone, two
  documents of one millisecond have no order a next request could
  name - and where times are kept to the second, a whole second's
  documents share one millisecond. A page that ends inside a
  millisecond is continued *inside* it, by count (`from`), and only
  then past it, in Follow and in Load Older alike: **every document of
  a crowded millisecond is read, once, as long as that millisecond
  holds no more than the server's result window (10,000); beyond that
  the rest of it is passed over, and the status line says so.** Inside
  a point in time Elasticsearch adds a tiebreaker to every hit's sort,
  and `search_after` continues exactly, with nothing passed over.
- **A partial answer is said.** When shards fail while others answer,
  or the search runs out of time (`_shards.failed`, `timed_out`), **the
  lines that came are shown, the status line says in the warning colour
  that some shards did not answer and lines may be missing - with the
  first failure's reason - and that poll does not move Follow on: the
  next one reads from the same place, and what did arrive is not shown
  twice.** The note goes when a read is whole again. The first read
  and Load Older show what came and the same note.
- **Stopping**: every read of the follow loop and of Load Older is
  wrapped in the engine's `or_stop`, which the HTTP server source
  brought (FEAT-0161): the stop flag is looked at five times a second,
  the request in flight is dropped with its future, and an answer that
  comes back after the tab stopped or changed source is dropped rather
  than fed to a window that may hold something else. Load Older is an
  arm of `engine::older_page`, which already takes the tab's
  `stop: &AtomicBool`.
- **Load Older** (the toolbar's button, as for Grafana and the HTTP
  source) reads the page before the oldest hit held, inside a point in
  time where the server has one, so a page is not skewed by documents
  indexed meanwhile; it is put in front and the window renumbered. It
  starts inside the oldest millisecond held, past the documents of it
  that are held, then goes on below it, and never ends on a page that
  was full and brought nothing new. Whether the server has a point in
  time is found by opening one - Elasticsearch's spelling, then
  OpenSearch's - and falling back to paging by time when both are
  refused; the cluster's root (`GET /`) is not asked, so a read-only
  API key without the `monitor` privilege pages back as it reads. What
  was found is kept with the tab for the next click.
- **Errors** land in the tab's error state: a refused credential, an
  index pattern that matches nothing, a time field the pattern does not
  have, and the server's own parse error for a bad query. The server
  answers the second and the third without an error (no shards; an
  empty page), so the source says them itself: the third after an
  empty first read, by asking the pattern's mapping.
- **Guards**: the source only searches; a protected environment does not
  restrict it. The vault is read before the read starts, so a locked
  vault is the tab's sentence at once.
- **Sidebar and tab**: the source wears Elasticsearch's mark, whichever
  product answers (§3), and its rotating source colour (CR-0059) - on
  its sidebar row, its tab, the header band and its dashboard card, as a
  Grafana source wears Grafana's.
- The Logs toolbar gains **Open in Kibana** for this source when the
  profile has a Kibana URL (§7).

## 6. NoSQL: the Search tab

An `elasticsearch` connection opens in the NoSQL activity as a tab of its
own shape - not through `DocStore`, whose database → container →
document tree does not describe a cluster of indices. The tool's own
`KINDS` list (which fills its sidebar and its dashboard) gains the kind;
the kind has no `StoreKind`, so the tool's connect reads the profile
through `hs_core::elastic` and opens the Search tab instead of a
`DocStore`.

- **The browse column** (hidden by the first toggle of the toolbar,
  resizable): **Indices** - every index with its health dot, a filter
  field above, hidden (`.`-prefixed) indices behind a Show Hidden toggle -
  then **Aliases** and **Data Streams**, folders first then names. The
  column has its loading, empty and error states and Refresh in its head.
- **Overview** (no index picked): a `DataTable` of the indices - Health
  (coloured), Status, Name, Documents, Deleted, Size, Primaries,
  Replicas - sortable, with the filter.
- **An index picked** has sub-tabs:
  - **Search**: the Query DSL body in the editor (`hs-editor`, JSON; the
    body starts as `{"query": {"match_all": {}}, "size": 50}`), **Run**
    (Ctrl+Enter), a quick bar that takes a Lucene query string and writes
    the `query_string` body for it, and the hits in the shared
    table / tree / JSON views with `_id` and `_score` first and the
    `_source` flattened; the picked hit's JSON in the resizable column
    beside the list, as documents are shown (CR-0093). The status line
    says hits, the total (and whether it is a lower bound) and the time
    taken. **Next** pages with `search_after` when the body has a sort,
    else `from`, bounded by `max_result_window`. Aggregations in the
    answer are shown as a tree under an **Aggregations** view.
  - **Mappings**: the field tree - name, type, analyser and the options
    that differ from the defaults - with a filter, and the raw JSON.
  - **Aliases**: the aliases of this index with their filter and routing
    and which is the write index.
  - **Lifecycle**: read-only - the policy, the phase and action the index
    is in, its age and any step error.
- **Guards**: this tab reads. Delete, close, re-index and settings
  changes are not offered in this phase; the Search body is sent to
  `_search` only, whatever it says, so it cannot write.
- The tab's header band wears the Elasticsearch mark (§3) with the
  product's name (Elasticsearch or OpenSearch, from `info`), the
  server's version and the cluster's health as facts; the AI Assistant
  is the hard-right toolbar item, told the index, the mapping's field
  names and the body on screen, never the hits.
- **Before it connects** (a tab restored while the vault is locked) the
  tab's shape still comes from the profile's kind: the Elasticsearch
  mark on the tab and the header band with the connection's name, none
  of a document store's sub-tabs, and the "unlock the vault" note with
  Try Again. Unlocking the vault connects it, as it does the other
  activities' tabs (BUG-0137).

## 7. Kibana

With a Kibana URL on the profile:

- **Open in Kibana** (the Logs toolbar for an Elasticsearch source, the
  Search tab's toolbar) opens Discover in the Browser activity through an
  `OpenRequest::Url`, with the index pattern, the query and the time
  range on screen carried in the address (`…/app/discover#/?_g=(time:…)&_a=(query:…)`).
  The address never carries a credential; Kibana asks for its own
  sign-in in the Browser. Discover names a **data view**, not a pattern:
  the one whose pattern is the tab's, else for a plain index the closest
  data view that names it (the longest literal start, then the fewest
  wildcards, then the title; a `-` part of a data view excludes what it
  matches), read in a `_find` of the data views alone so a page full of
  dashboards cannot hide them; where there is none - or Kibana keeps more
  data views than one read brings - the tooltip says so and Discover
  opens on its default one. A Kibana URL pasted from the address bar
  (`https://k/s/team/app/home#/`) is cut back to its base, the space path
  kept. (Corrected 2026-12-04 after the review.)
- **Saved Objects** in the Search tab's browse column: Kibana's
  dashboards, saved searches and data views, read through
  `GET <kibana>/api/saved_objects/_find` with the profile's credential,
  each opened in the Browser. A Kibana that refuses the credential shows
  the section's error state; the rest of the tab is unaffected.
- OpenSearch Dashboards takes the same two calls under its own paths; if
  it does not on the version at hand, the section says so (§11).

## 8. Dashboards

- The NoSQL dashboard's Saved Connections card for an `elasticsearch`
  profile shows the cluster's **health** (green, yellow, red as a
  coloured dot with the word), nodes and unassigned shards. Its detail
  line is the URL's host, since the `host:port` the other kinds' cards
  show comes from `NoSqlFields`, which this kind does not have.
- **The read** is asked once per showing of the dashboard, again on
  Refresh, and - for the cards that said the vault was locked - after
  the vault is unlocked; never on a timer, and never holding the frame.
  A profile whose read is still on its way is not asked again (its
  answer is waited for), its card keeps its last answer marked as being
  refreshed until the new one lands, and a read waits 15 s at most. The dashboard
  keeps an "asked" flag: the first frame that finds it unset sets it and
  spawns one `health` read per saved profile on the runtime; the answers
  are kept in the tool's state and the runtime's waker repaints. That is
  how the Identity dashboard reads its Recent Changes (`DashState.asked`
  in `tool-idm`'s `ui/dashboard.rs`). Refresh clears the flag; it is the
  third Start Here button, after Add NoSQL and Add Elasticsearch, named
  Refresh Cluster Health as its palette command is, since the shared
  dashboard has no Refresh of its own. An unreachable cluster says so on its card, and so
  does a locked vault; the dashboard never asks for the master password.
  (Corrected 2026-12-03 after a survey of the code: this named the
  Identity dashboard's `Pending`, which is a confirmation waiting for
  its answer, not a read.)
- **The card**: `hs_ui::dashboard::Entry` has no status slot (its fields
  are `id`, `name`, `detail`, `icon`, `image`, `tint`) and does not gain
  one: it has no `Default` and is built as a literal naming every field
  in thirteen places across twelve tool crates, which would all change
  for a status one dashboard shows. Instead `hs_ui::dashboard` gains a
  sibling of `saved_dashboard`, `saved_dashboard_with_status`: the same
  arguments and the same page, plus an optional status per entry id - a
  dot in the theme's `success`, `warning`, `error` or `text_muted`
  colour and one short line of text, drawn under the card's detail
  line. Only the NoSQL dashboard calls it. The two share their code
  rather than copying it: `saved_dashboard` keeps its signature and
  becomes the sibling called with no statuses, and the card is still
  the private `item_button_art`, which takes the optional status. A grid
  that has statuses draws every card one line taller, so its rows line
  up: a card with a status centres its mark on its three lines, and one
  without (a document store's) centres its two lines in the taller card;
  a grid without statuses is drawn exactly as today, and no other
  dashboard changes. A status line cut to the card's width is read whole
  in the card's tooltip.
- **The status** is green in `success`, yellow in `warning` and red in
  `error`, each with the word, the nodes and the unassigned shards
  (`Yellow · 1 node · 3 unassigned`); a card with no health to show -
  still asking, unreachable, vault locked - has the `text_muted` dot and
  says which.
- The Logs dashboard lists Elasticsearch sources among Saved Sources like
  any other.

## 9. Work and progress

Every request runs on the runtime; a search that takes over 200 ms shows
the tab's loading state and can be cancelled (the task is dropped and
the point in time closed). Follow stops when the tab closes, the source
changes or Follow is turned off. A page is at most `max_result_window`
hits; the Logs window is the engine's 200 k records.

## 10. Implementation notes

- `crates/hs-core/src/elastic.rs`: the client and its types, and the
  profile's fields with `from_table`, `write_into`, `secret_fields` and
  `resolve` (§4). `hs_core::grafana` is the model for the client and for
  `resolve`; it has no fields struct to copy.
- `tool-logs`: `SourceSpec::Elasticsearch` with the arms the Grafana
  variant has (label, describe, icon, connection id, uri);
  `engine::start_elastic` and an arm in `engine::older_page`, both
  through `or_stop` (§5); a small `elastic` module beside its `grafana`
  one for the client from a saved profile and the hit → record mapping;
  the form's kind. `ui::source_mark` and `ui::source_icon` name
  `grafana` outright today and become the source's own kind.
- `tool-nosql`: the Search tab beside the `DocStore` tab, in a module of
  its own; `ui::KINDS` gaining `elasticsearch`. Its test
  `every_kind_the_tool_lists_is_one_it_can_open` asserts today that the
  list is exactly the three document stores and that each has a
  `StoreKind`; it changes with the list - the store check stays for the
  three, and the new kind is checked to open the Search tab.
- `hs-ui`: `dashboard::saved_dashboard_with_status` beside
  `saved_dashboard`, sharing its body and the card (§8); `Entry` and
  every other dashboard are untouched. No new logo (§3).
- `hyperstack`: the kind's form in Settings → Connections, `conn_test`,
  `credentials`, `launcher::tool_for_kind` and their tests - the table
  in §3.
- No new dependency: `tool-nosql` already has `hs-editor`.
- Tests: recorded answers through a local mock server (info for both
  products, indices, mapping, a search page, an error, a 401) -
  `hs-core` has none for its service clients today, the Grafana
  client's tests being inline JSON, so it is one shaped like
  `tool-tracker`'s `tests/mock.rs`, which records the method, the path,
  the `Authorization` header and the body; each credential kind's header
  on the wire; the hit → record mapping; the follow overlap and the
  dedupe; the Load Older cursor; a read that answers after the stop is
  dropped; a saved credential grepped clean from the data folder; a live
  test gated on `HS_ELASTIC`, `url|user|password`
  (`bench/README.md`, profile `elk`: Elasticsearch 8.15.3 and Kibana,
  indices `hs-logs`, `hs-orders`, `hs-products`).

## 11. Open questions

1. **KQL.** The programme's row says "a KQL / Lucene query". Kibana
   translates KQL to Query DSL in the browser; Elasticsearch itself takes
   Lucene (`query_string`) and Query DSL. This spec offers those two and
   leaves KQL out unless the bench server turns out to parse it.
2. **OpenSearch Dashboards.** Whether its saved-objects API and Discover
   address match Kibana's closely enough to share the code is checked
   against a server when one is at hand; the bench runs Elasticsearch and
   Kibana only.

Where the profile is edited was a third question here; it is answered in
§3: Settings → Connections, one form.

## What is implemented (2026-12-04)

The connection and the client (FEAT-0167, §3 and §4), the Logs source
(FEAT-0168, §5), the Search tab (FEAT-0169, §6), Kibana (FEAT-0170,
§7) and the health card (FEAT-0171, §8).

### As built (FEAT-0167, 2026-12-03)

The code is `hs_core::elastic` (`ElasticFields`, the `[elasticsearch]`
table; `ElasticConfig`; `Elastic`, the client) and, in the `hyperstack`
crate, `settings_ui::elastic_form` with the kind's arms in `save_draft`,
`apply_secret_edit`, `new_kind_draft`, `credentials`, `conn_test` and
`launcher::tool_for_kind`. It follows §3 and §4, with these differences
and additions:

- **`info` is asked once per client** and kept; it is what decides a
  spelling. `open_pit` answers *none* for Elasticsearch before 7.10,
  for its OSS build of any version (`version.build_flavor: "oss"`,
  which never had the API - the managed domains made from 7.10 are
  that build) and for OpenSearch before 2.4, without asking the server
  for one. The server has the last word all the same: one that is
  asked and answers 400, 404 or 405 has none either, and the caller
  pages by time as §5 says, rather than failing. `lifecycle` asks ILM
  or ISM by the product. A page inside a point in
  time is `search_pit`: `POST /_search` with the point in time's id and
  a keep-alive of a minute in the body. A root answer with no
  `version.number` is a sentence ("this address answered, but not as
  Elasticsearch or OpenSearch does"), so a wrong URL is not taken for a
  cluster.
- **The sentence of a refusal** is `reason (type)` - the root cause's
  where there is one, so a bad query says "Failed to parse query
  [level:(] (query_shard_exception)" and not "all shards failed". A 401
  is the server's own too ("unable to authenticate user [elastic] for
  REST request [/] (security_exception)"); a refusal with no such
  object - a proxy's page, OpenSearch's plain "Unauthorized" - is the
  status in words.
- **A certificate that was not accepted is told from a closed port.**
  Both are connect errors, and `service_http::transport_error` says
  "nothing answered" for both; this client says the certificate was not
  accepted and names the two ways out (a CA file, Verify TLS off).
- **Reads are capped**: an answer over 64 MiB is refused with a
  sentence rather than held, and a refusal's body is read only as far
  as 64 KiB.
- **An index name or pattern is checked, then made one path segment**
  (`index_seg`). Encoding alone does not keep a name in its place: `..`
  has nothing to encode, and the URL parser reads it as "one folder
  up", out of a base that has a path of its own (`https://gw/es`). So
  an empty pattern, an empty part of a comma-separated list, `.` and
  `..` as a whole name, and a name holding `/`, `\`, `?`, `#`, a space
  or a control character are refused with a sentence, before anything
  is sent. Date math (`<logs-{now/d}>`) holds a slash and is refused
  with them; the spec does not ask for it. What is left is
  percent-encoded but for `*` and `,`.
- **An address is not where a sign-in goes.** A URL or a Kibana URL
  that carries a user name or a password (`https://elastic:pw@es:9200`)
  would be written to the profile as plain text, shown as its host in
  Settings → Security, and sent as Basic by the HTTP client behind the
  form's back. The form says so under the field and refuses the save;
  `resolve` refuses it for a profile written by hand, so Test
  Connection and the Logs source do too; and the address the
  credentials page shows has any sign-in taken out
  (`without_sign_in`).
- **The Kibana URL is not part of the cluster's config.** It is
  resolved by `ElasticFields::kibana_url` where a link is built (§7),
  so a variable it names and the environment lacks does not stop the
  cluster from opening or Test Connection from passing.
- **The client is built on the runtime.** Building it reads the CA
  file; `resolve` reads nothing from disk, and Test Connection, the
  Logs source and its form all make the client inside the task they
  spawn, so a CA file on a share that does not answer cannot hold the
  window.
- **A reused credential keeps its kind.** Use Saved Credential sets the
  profile's credential kind to the saved one's (a password is not sent
  as an API key because the profile was set to API Key), and a saved
  token or API key of this kind is offered only to another
  Elasticsearch profile - anywhere else it would be taken for a
  password. The other kinds' forms keep the kind they had, as before.
- **A credential half filled in is refused before any request**
  ("Enter the username.", "Enter the token.", "Enter the API key.");
  `ntlm` in a hand-written profile reads as no credential.
- **A page says how many shards answered** (`Page::shards`). A wildcard
  pattern that matches no index is not a refusal - Elasticsearch
  answers 200 with no shards and no hits - so a caller that needs "no
  such index" for a pattern reads it there. `Page::shard_failure` is
  the first failed shard's reason when some failed and the rest
  answered.
- **An index's document count is Lucene's** (`Index::docs`, from
  `_cat/indices`): each nested object counts as a document, so the
  bench's `hs-orders` - 60 orders with nested items - reads 185. A
  search's total is the 60; §6's Overview should say which it shows.
- **`lifecycle` returns the server's explain answer as it is**, and
  `aliases` rows are typed; the Search tab (FEAT-0169) shapes the
  first.
- **The form** has four sections: Server (URL), Authentication (the
  credential's kind, then only that kind's rows - an API key has no
  header row), TLS and *Kibana and Index Pattern*. The TLS rows are the
  identity forms' (`tls_section`, which was `idm_tls_section` and now
  takes the sentence shown while Verify TLS is off, because this kind's
  tab has no TLS Not Verified badge to promise). Test Connection tests
  what is on the form and answers "Elasticsearch 8.15.3 ·
  docker-cluster".
- **Until FEAT-0169 no activity opens the kind as a connection**, and
  the launcher says so: `tool_for_kind("elasticsearch")` answers
  nothing, Connect is disabled with its reason, and saving a new
  profile opens no tab. The Logs activity reads the profile in Add
  Source. The arm moves to `nosql` with the Search tab; the launcher's
  test fails the day the NoSQL activity lists the kind and the arm has
  not moved.
- **Guards**: nothing in this item writes to a cluster, so a protected
  environment needs no guard here.
- **Tests**: `hs-core/tests/elastic_mock.rs` (a mock server over a real
  socket, with answers recorded from the bench's Elasticsearch 8.15.3;
  the OpenSearch answers and the older versions are written from the
  two API references, there being no OpenSearch here),
  `hs-core/tests/elastic_live.rs` behind `HS_ELASTIC` (and
  `HS_ELASTIC_API_KEY` for the API key), the module's own unit tests,
  and `hyperstack`'s `settings_tests` for the form and for a saved
  password and API key grepped clean from the data folder.

### As built (FEAT-0168, 2026-12-03)

The code is `tool_logs::elastic` (the client from a saved profile, the
`Search` a source reads with, a hit into a record, the three reads and
Test Connection's count) and, in `tool_logs::engine`, `start_elastic`,
`follow_elastic` and `older_elastic`, with `Shared::elastic` for what
Load Older needs. It follows §5, with these differences and additions:

- **The first read is the last 24 hours, and that can be nothing.** An
  index whose newest document is older opens with an empty window. The
  pane then says so ("No document of the last 24 hours matches. Load
  Older reads the ones before them."), and Load Older reads the page
  that ends where the first read's window started. **The bench's
  `hs-logs` is such an index**: its 360 lines are dated 2026-11-01 to
  2026-11-06 by a fixed seed, so on screen it opens empty and is read
  with Load Older. Test Connection says both figures for this reason:
  how many documents the query matches, and how many of them are in the
  last 24 hours.
- **An empty first read asks the query alone** (BUG-0135). A shard with
  nothing in the range is skipped before the query is parsed, so a
  query the server cannot parse answered 0 hits and no error, and the
  tab said no document matched. After an empty first read the source
  sends the query without the range (`size` 0, `terminate_after` 1);
  a refusal is the tab's error state, in the server's words. With the
  first read failed, Load Older stays disabled, so it never meets the
  bad query either.
- **Follow is the lag window of §5** (`Tail`; review of 2026-12-03 -
  the first build read from a millisecond before the newest line, and
  so never showed a document that became searchable late, and stood
  still behind a line dated in the future). The constants are
  `LAG_MS` 30,000, `POLL_PAGE` 500, `MAX_PAGES` 20, `MAX_SEEN` 100,000
  and `RESULT_WINDOW` 10,000. Where a first read was cut at History
  Lines, Follow starts after its oldest line's millisecond: what is
  older is Load Older's to bring, not a "late" line. A read that fails
  on the way is taken up at the same page by the next.
- **One way of paging for every read** (`step`, `Cursor`): from a time
  bound; inside one millisecond by count; after a hit by its whole
  sort, where the server gave a tiebreaker. Follow and Load Older both
  use it, so neither skips the rest of a crowded millisecond any more,
  and Load Older no longer stops on a page of documents it already
  holds. On OpenSearch, whose point in time adds no tiebreaker, the
  paging inside a millisecond is by count inside the point in time.
- **A partial answer** is `Partial` (the first failed shard's reason,
  or the search timing out), kept in `Shared::elastic` for the status
  line; a poll that was partial leaves `Tail::newest` where it was.
  **An index of the pattern that lacks the time field is not one**:
  the sort's `unmapped_type` keeps it from failing, which the bench's
  `hs-*` (two of three indices without `@timestamp`) showed would
  otherwise be a partial answer on every search for ever. The price is
  that a time field *no* index has is answered with an empty page
  rather than a refusal, so an empty first read asks the pattern's
  mapping and says "No index of … has the time field …" itself; where
  the mapping may not be read, the window is simply empty.
- **Load Older** starts at `Cursor::Inside` the oldest millisecond held
  (`from` = the documents of it that are held), then goes below it. It
  opens its point in time with `Elastic::open_pit_as`, trying each
  product's spelling, and keeps which one answered - or that none did -
  in `Shared::elastic` (`ElasticInfo::pit`); no read of the source asks
  `GET /`. The point in time is closed when the read ends, when a page
  inside it is refused, and when the read is dropped because its tab
  stopped.
- **Times are epoch milliseconds on the wire** (`"format":
  "epoch_millis"` on every range), so a `date` and a `date_nanos` field
  are bounded alike; a hit's time is its sort value, which is
  milliseconds for the one and nanoseconds for the other.
- **A pattern that matches no index is an error the tab words itself.**
  Elasticsearch answers 200 with no shards for it, which would read as
  an empty log; a plain name that does not exist is the server's 404
  sentence.
- **The query**: a pasted search body is told from a clause by its
  top-level keys (`BODY_KEYS` in `tool_logs::elastic`); an object with
  a `query` beside anything that is not a search body's key is sent as
  it is, for the server to refuse. A text that starts with a brace and
  is not a JSON object is refused in the tab before anything is sent.
- **A record's fields**: an object is flattened to dotted paths, an
  array or a number is its JSON text, a null is left out, and `_index`
  and `_id` come last. The text is parsed as any plain line is, so a
  time or a level written in the message is still read when the fields
  give none.
- **Errors**: the toolbar's chip says Failed with the sentence as its
  tooltip, and the pane shows the sentence in place of the list; once
  lines are in the list a later failure is in the status line, in the
  error colour - as the HTTP server source does (GOTCHAS, Logs). What
  is not a failure but should be known is in the status line in the
  warning colour: a partial answer with its reason, a tab that is
  behind, a lag window that was shortened, and a millisecond whose
  rest was passed over.
- **The form**: the Index Pattern's list is the cluster's open indices
  that are not the server's own (`.`-prefixed), read once per
  connection; the profile's Default Index Pattern starts the field.
  The Time Field's list is the pattern's `date` and `date_nanos`
  fields, read when the Index Pattern field is left rather than at
  every key. History Lines is 1 to 10,000. Editing the source forgets
  what Test Connection last said.
- **Names**: the tab is called by its pattern, the header band's facts
  are Index Pattern and Query, and a source's identity includes its
  time field, so the same pattern read by two time fields is two
  sources.
- **Guards**: the source sends searches and the point in time's open
  and close, nothing else; a protected environment does not restrict
  it. The vault is read before the read starts.
- **Not in this item**: Open in Kibana on the Logs toolbar (FEAT-0170,
  built 2026-12-04; see its note below).
- **Tests**: `tool-logs/tests/elastic_source.rs` on a mock server over
  a real socket. Most of it reads from a small index that answers a
  search by what it asks for (range, order, `from`, `size`,
  `search_after`), so a read is checked by what it ends up holding: a
  late document shown once, a future-dated one, the bounded memory, a
  crowded millisecond in Follow, the drain across intervals with
  History Lines 1 and 10,000, a partial poll, first read and Load
  Older, Load Older with Elasticsearch's point in time, OpenSearch's
  and none, a crowded second read back in each of the three, the
  cluster's root never asked, an empty window, the refusals, Query
  DSL, a read stopped in flight, an answer after the stop, a point in
  time closed on a stop and on a refusal, and the form's count.
  `tool-logs/tests/elastic_live.rs` behind `HS_ELASTIC` reads the
  bench's `hs-logs` whole, 360 records, page by page; the unit tests
  are in `elastic.rs`, `source.rs` and `ui.rs`.

### As built (FEAT-0169, 2026-12-04)

The code is `tool_nosql::search` (the session - the client, the slots
its reads land in, the search on screen - and the pure functions that
turn the cluster's answers into rows) and `tool_nosql::search_ui` (the
tab). `NoSqlTool::connect` opens the tab for a profile of kind
`elasticsearch`; `tool_nosql::ui::KINDS` lists the kind and
`launcher::tool_for_kind` sends it to `nosql`, so Connect, Home's pinned
chip and a new profile's Save all land in it. `hs_core::elastic` gained
`data_streams`, `ElasticFields::host`, and `user_query` with
`SEARCH_BODY_KEYS` - moved there from `tool_logs::elastic`, so the Logs
source's query and the quick bar are read by one function - and
`indices` now asks for hidden indices too (`expand_wildcards=all`).
`hs_ui::icons::dot_image` is the coloured dot a row leads with. It
follows §6, with these differences and additions:

- **The views are five toolbar tabs, not sub-tabs of a picked index**:
  Overview, Search, Mappings, Aliases, Lifecycle. The last four start
  with an **Index or Pattern** field (`form::pick_field`: typed, or
  chosen from the open indices, the aliases and the data streams), so a
  pattern such as `hs-*` can be searched and mapped, which a click on
  one index cannot say. A click on a row of the browse column or of the
  Overview fills the field, and from the Overview moves to Search. The
  profile's Default Index Pattern is what the field starts with. The
  text is taken as the target once the field is left or a name is
  chosen, so Mappings and Lifecycle are not asked for every letter.
- **The browse column** is three headed sections with their counts -
  Indices, Aliases, Data Streams - not folders that open and close. An
  index and a data stream lead with a dot in their health's colour
  (green, yellow and red in the theme's success, warning and error; a
  closed index, which has none, muted); an alias with a link glyph.
  Above them: Refresh, the filter, Show Hidden. Each section has its
  own loading, empty and error state, so a cluster that refuses data
  streams still lists its indices.
- **Which document count the Overview shows.** Documents is
  `docs.count` of `_cat/indices`: the index's own count, in which
  **every nested object is a document of its own**. The bench's
  `hs-orders` reads 185 for 60 orders. It is the number Kibana's Index
  Management shows and the only one the cluster gives for every index
  in one request; counting each index as a search counts it would be a
  request an index. The line under the table says so, and a search's
  status line gives the other number. Size is in bytes with the
  thousands apart, so the column sorts as numbers; a closed index has
  no health and empty figures, not zeros. The table has its own filter
  and shares Show Hidden with the column.
- **Search.** The quick bar has a **Size** (1 to 10,000) and a
  **Search** button: it writes the body - `{"query": …, "size": n}`,
  the query read exactly as the Logs source reads its query - and runs
  it; Enter in the bar does the same. **Run** sends whatever the editor
  holds and is on the rebindable Run key (Ctrl+Enter). A search is a
  Job: **Cancel** drops its request. An empty editor is the empty body.
- **Load More, not Next**: the next page is added to the hits on screen
  rather than replacing them, so the table can be sorted and read as
  one list. It goes on by `search_after` from the last hit's sort
  values when the body has a `sort`, and by `from` when it has none;
  without a sort it stops at `from` + `size` = 10,000 and says to add a
  sort. The aggregations are asked for once, with the first page. It is
  offered while the last page was full and the total is not reached.
  Two limits: 10,000 is the server's default `max_result_window`, not
  read from the index's settings; and a sort whose last value several
  documents share can skip some of them between pages - add a unique
  field or `_doc` to the sort. No point in time is opened here.
- **The hits** are a `DataTable` with `_id` and `_score` first, `_index`
  after them when the hits come from more than one index, then the
  `_source` flattened as the document stores' results are; Tree is an
  indented list (each hit's id, its fields under it) and Aggregations an
  indented list of the answer's aggregations, both laid out once per
  answer and drawn a screenful at a time, neither folding; JSON is the
  hits with `_index`, `_id`, `_score`, `_source` and `sort`. An array
  longer than 200 items is counted, not listed. A click on a hit opens
  it in the column to the right under its heading and its id. The
  status line says `50 of 360 hits · 3 ms`, `of at least 10,000` when
  the server stopped counting, shards that did not answer and a search
  that timed out.
- **Mappings** is a table - Field (the dotted path, a multi-field as
  `title.keyword`), Type (`object` where the mapping names none),
  Analyzer, Options (every other key the mapping sets, which is what
  differs from the defaults) - with a filter, an Index column when the
  target matched several indices, and the raw JSON beside it.
  **Aliases** lists the aliases of the target's indices and the alias
  of that very name, every alias while no target is given.
  **Lifecycle** is one row an index: Managed, Policy, Phase, Action,
  Step, Age and a failed step's reason, from `_ilm/explain`; OpenSearch's
  `_plugins/_ism/explain` is read into the same columns from its API
  reference, there being no OpenSearch on the bench. A server that
  manages no lifecycle says so in a sentence.
- **It reads.** The client has no index, delete, update or settings
  call. The body goes to `<target>/_search` and nowhere else, and the
  target is checked as an index pattern before it is put in a path, so
  `hs-orders/_delete_by_query` never leaves the machine. A protected
  environment has nothing to lock here, and the toolbar shows no
  Protected chip.
- **The header band** has four facts: Server (Elasticsearch or
  OpenSearch), Version, Cluster and Health. **The assistant** is told
  the connection, the product, the target, the mapping's field names
  (once Mappings has read them) and the body; a block it writes lands in
  the editor, formatted, for the user to run.
- **Palette**: `nosql.db_column` (Toggle Index Column), `nosql.run`
  (Run the Search, on the Run key), `nosql.search.more`,
  `nosql.search.cancel`, `nosql.refresh` (Refresh Indices),
  `nosql.reconnect`, `nosql.ai`.
- **The dashboard and the sidebar** show an Elasticsearch profile by
  its address's host and port, and both have **Add Elasticsearch**
  beside Add NoSQL.
- **Threads.** Every request runs on the runtime and lands in the
  session's slots under their lock; the client is built by the first
  read. Closing the tab or reconnecting stops the session: reads still
  on their way are dropped with their connections, and nothing is
  written after it. A mapping that answers for a target the tab has
  left is dropped, and so is a search that was cancelled or overtaken.
  The rows of every table and tree are laid out when a read lands, not
  in the frame.
- **Saved with the workspace**: the target, the body, the quick line,
  its size, the views in front, Show Hidden and the filter. Never a hit.
- **Not built**: completion in the body editor, `_sql`, KQL (§11), and
  Saved Objects and Open in Kibana, which are FEAT-0170 (built
  2026-12-04; see its note below).
- **Tests**: `tool_nosql::search`'s unit tests (the Overview's rows, the
  filter and Show Hidden, a mapping with a nested field and a
  multi-field, the quick bar's body, the next page's body, the hits'
  table and tree, the lifecycle rows); `tool-nosql/tests/search_mock.rs`
  on a mock cluster over a real socket (the slots filled, a body sent
  to `_search` only, both ways of paging on the wire, a refusal, a
  cancelled and an overtaken search, a read dropped when the tab moves
  on); `hyperstack`'s `nosql_tests` through `egui_kittest` (the
  loading, empty and error states, the header band, the commands, the
  Overview and the column, a locked vault);
  `tool-nosql/tests/search_live.rs` behind `HS_ELASTIC`.

- **The review of 2026-12-04** (the Rust review and the UI audit of
  this item, fixed in one commit):
  - **Load More holds the pages it read, shared**: an answer is its
    pages (`Answer::pages`, each an `Arc<[Hit]>`), so a next page is
    pushed beside them rather than every hit copied under the slots'
    lock, and the table, the tree and the JSON view add the new page
    alone (`HitTable::push`, `push_hits_outline`); the JSON view is
    built only when it is shown. A search holds **10,000 hits at most**
    (`MAX_HELD_HITS`), by `search_after` as by `from`: the page that
    would pass it is cut, and Load More is then disabled with the
    reason. Load More's answer is told from the same body run again by
    sharing the first page (`continues`), so a second Run lays the hits
    out anew.
  - **A search cancelled from the Jobs panel ends its run** (it stayed
    "Searching…" for ever): the job ends that run number on its cancel
    path (`spawn_search`, `Session::end_run_of`), from the tab's Cancel
    or the dock's, and leaves a later search alone.
  - **Hidden indices are the server's word** (`Index::hidden`): a name
    that starts with a dot, or `index.hidden` (§4's table). They are out
    of the column, the Overview and the Logs source's Index Pattern list
    while Show Hidden is off.
  - **Each part is laid out when its own input changed**: the slots
    keep a stamp for the cluster's lists, the search and the saved
    objects, and the theme's health colours are part of the key, so a
    switch to the light theme repaints the dots. A read of the cluster
    and one of the saved objects carry a number, and an answer to an
    earlier one - Refresh pressed twice - is dropped. The browse column
    draws only the rows on screen (`culled_rows`, by
    `form::list_row_height()`; not `show_rows`, since its headings and
    sentences are taller than its rows). `DataTable`'s own sort, older
    code in `hs-ui`, is left as it is.
  - **The UI audit**: Lifecycle's column floors add up to 1,040 px and
    Mappings' to 1,040 with its Index column (with the browse column
    open, the table scrolls sideways inside its column); a hit's line in
    the tree and an alias's row wear their kind's Material picture
    (`document`, `link`), and so do the Saved Objects rows (`view`,
    `saved-query`, `dataset`); the five views, the hit views, the
    mapping's two views, Show Hidden, the quick bar's Search and closing
    the preview are palette commands (`nosql.search.*`; no new default
    key); Run's tooltip names no key when none is bound; the AI
    assistant's label, a cancelled job's word and every connection
    sentence come from Fluent (`auth_sentence`, shared by the tab, its
    Kibana and the health card); a closed index reads Closed; a partial
    answer without a reason is a sentence of its own; the preview's id
    gives way to the index's name; shard and time-out warnings are
    notes. Keyboard navigation of the browse rows and the tree waits for
    a shared helper (FEAT-0169's Notes).
- **The split with the hit's preview** (found on screen 2026-12-04,
  690c4dd and 4df8fea): the view is drawn in a central panel of its own,
  laid out in the width the split leaves it and clipped to it, so
  nothing of it is drawn over the preview; the preview opens at 420 px
  and cannot be opened or dragged so wide that the view keeps less than
  `VIEW_MIN_WIDTH` (360 px: the quick bar's label and its field at their
  least on one row). The quick bar reads what is left of its row; where
  its field cannot fit beside Size and Search, the field takes the row
  and the two go to the next one whole. Seen on screen at 1736 x 900
  after the fix: every part of the view stays in its column.
- **Seen on screen 2026-12-04** against the bench's Elasticsearch 8.15.3:
  the header band, the Overview of four indices, a `status:paid` search
  on `hs-orders` (33 hits) with the preview, Mappings and Lifecycle.
  OpenSearch is untested here: there is none on the bench.

### As built (FEAT-0170, 2026-12-04)

The code is `hs_core::elastic::kibana` (the Discover address, the
saved-objects client, the data view of a pattern), with Open in Kibana
in `tool_logs::elastic` and `tool_logs::ui` (`KibanaLink`,
`start_kibana`, `open_kibana`) and in the Search tab
(`tool_nosql::search::KibanaSetup`, `Session::load_saved`,
`saved_rows`, `kibana_button`, `discover_address`). It follows §7, with
these differences and additions:

- **The address carries a data view, not a pattern.** Discover's state
  names a data view by its id; it has no place for an index pattern. So
  Kibana's data views are read (`GET <kibana>/api/saved_objects/_find`,
  dashboards, saved searches and data views, 1,000 at most) and the one
  whose own pattern is the tab's pattern is opened - or, for a plain
  index name, the first whose pattern covers it (`hs-*` for
  `hs-orders`). Where Kibana keeps none, Discover opens on its default
  data view with the query and the time range, and the button's tooltip
  says so beforehand. The id goes in as both `dataSource` (Kibana 8.14
  on) and `index` (before it); each version ignores the other's key.
- **The query**: a Lucene query string goes into Discover's query bar
  (`language:lucene`); a Query DSL clause, which the bar cannot hold,
  goes in as a custom filter; `match_all` is no query at all. The state
  is written in Rison with an object's keys sorted, and every character
  that is not Rison's own is percent-encoded, so a query's `&`, `#`,
  quotes and non-ASCII text stay in their place.
- **The time range.** The Logs tab opens Discover on what it has read:
  before its first read answered, the last 24 hours (`now-24h` to
  `now`); then from where the first read started - or from the oldest
  line held, once Load Older went further back - to where the first
  read ended, or until `now` while Follow is on. The Search tab's search
  is bounded by no time range, so Discover opens over all time (from
  1970 to `now`), which shows the documents the search reads; Kibana's
  own default of fifteen minutes would show none of the bench's.
- **Nothing is fetched on the click.** The data views are read when the
  Logs source starts and with the Search tab's Saved Objects; the click
  only builds the address. Open in Kibana is drawn **disabled with its
  reason** while it cannot act - no Kibana URL (§3 now says so too;
  ui.md draws an action that cannot apply disabled, never leaves it
  out), a Kibana URL that cannot be used, the data views
  still being read, OpenSearch Dashboards, and in the Search tab no
  target. A Kibana that refused the credential leaves the button working:
  Discover opens on its default data view, and Kibana asks for its own
  sign-in in the Browser. In the Logs tab the Kibana URL is read once a
  start, so one added in Settings shows there after Reopen; the Search
  tab reads it when it connects.
- **Where it is.** In the Logs tab, on the toolbar's third row (what
  leaves the tab), for an Elasticsearch source only; in the Search tab,
  after the views. Palette: `logs.open_kibana` and `nosql.kibana`.
- **Saved Objects** is the browse column's fourth section, under Data
  Streams: dashboards, then saved searches, then data views, each by
  name, with its glyph, filtered by the column's filter; a click opens a
  dashboard at `app/dashboards#/view/<id>`, a saved search at
  `app/discover#/view/<id>` and a data view as Discover on it. It has
  its own states: no Kibana URL (a hint saying where to add one), a
  Kibana URL that cannot be used, loading, the refusal, none to show,
  and "the first 1,000 of N" past one read. Refresh reads it again.
- **The credential and TLS are the cluster's**: Kibana is reached with
  the profile's credential (an API key in Elasticsearch's `ApiKey`
  scheme, as to the cluster) and its Verify TLS and CA File. A refused
  credential (401) and a missing privilege (403) are said in short
  sentences of our own: Kibana's own message for them is the cluster's
  exception, several lines long. A credential with no Kibana privilege
  is not refused - Kibana answers with no saved object - so the empty
  state says "that this connection's credential can see"; the bench's
  read-only API key is such a credential.
- **OpenSearch Dashboards** is told by the `osd-name` header it sends
  with every answer (from its documentation; none runs on the bench),
  and is said to be not supported yet - in the section and on the
  button - rather than read through Kibana's API (§11).
- **No credential in an address**: a Kibana URL with a sign-in in it is
  refused, never cleaned and used, and the address holds nothing of the
  profile's credential.
- **Guards**: Kibana is only read (`GET`); a protected environment has
  nothing to lock.
- **Tests**: `hs_core::elastic::kibana`'s unit tests (the address for a
  quoted query, a space path, a relative and an absolute range, a Query
  DSL clause, Rison quoting, no credential, the saved objects of the
  bench's answer, the data view of a pattern, the refusal sentences);
  `hs-core/tests/kibana_mock.rs` (the path under a space, each
  credential kind on the wire, the bench's recorded answer and 401,
  OpenSearch Dashboards, an address that is not Kibana); the Kibana part
  of `hs-core/tests/elastic_live.rs` behind `HS_KIBANA`; `tool-logs`'
  `discover_time` and `kibana_button`; `tool-nosql`'s `kibana_button`,
  `saved_rows` and `discover_address`, and in `tests/search_mock.rs` a
  refused Kibana that leaves the cluster's reads and a search working;
  `hyperstack`'s `nosql_tests` (the section without a Kibana URL, the
  rows, and the command handing Discover's address to the Browser).

- **The review of 2026-12-04** (fixed in one commit): Discover's data
  view is the closest that names the index, with `-` exclusions honoured
  (`data_view_for`); the data views are read in a `_find` of their own,
  and a page of them that is full is said in the tooltip
  (`Saved::views`, `views_full`); a Kibana URL pasted from the address
  bar is cut back to its base (`kibana_base`), and `Kibana::new` itself
  refuses an address with a sign-in; when Kibana is not reached the
  tooltip says so and why, the reason inside the sentence in lower case
  (`hs_core::fmt::in_sentence`); the Search tab's Refresh reads the
  profile's Kibana URL again, and its hint says so; Open in Kibana from
  the palette says in a toast why it cannot act; the Logs button's
  tooltip is worded when its state changes, not every frame; an
  undefined variable in the Logs source is a sentence of the locale's;
  the Saved Objects heading gives its count only once objects are read.

### As built (FEAT-0171, 2026-12-04)

The code is `hs_ui::dashboard::saved_dashboard_with_status` with
`CardStatus`, and `tool_nosql::health` (`Board`, `Read`, `card_status`)
with `NoSqlTool::ask_health`. It follows §8, with these differences and
additions:

- **The card.** `saved_dashboard` keeps its signature and calls the
  sibling with no statuses; the sibling takes
  `Option<&HashMap<id, CardStatus>>`. With `Some`, every card of the
  first grid is 16 px taller and one with a status draws its dot (the
  status's colour) and its line (muted text, cut with an ellipsis) under
  the detail; one without - a document store's - leaves the line blank.
  With `None` the page is drawn exactly as before; the NoSQL dashboard
  passes `None` while it has no Elasticsearch profile. The second grid
  (`Page::extra`) has no statuses. A card's status is part of its
  accessible label, since it is painted rather than a widget.
- **Once per showing**, by frame: the dashboard is shown anew on a frame
  that is not the one right after the last frame it was drawn in, and
  that frame asks (`Board::showing`); so does the first frame after
  Refresh. Every ask has a generation, and an answer to an earlier one
  is dropped. Each profile is resolved on the UI thread, as Connect
  resolves it (a locked vault, an undefined variable or a sign-in in the
  address is said at once); the client is built and `GET
  /_cluster/health` sent on the runtime, whose waker repaints.
- **The line**: `Yellow · 1 node · 3 unassigned` (green, yellow and red
  in the theme's success, warning and error; a status word the server
  names otherwise is muted, "Unknown health"); "Asking for the
  cluster's health…", "Vault locked: unlock it to see the health" and
  "No health: <sentence>" - the transport's ("Nothing answered at …")
  or the server's refusal - with the muted dot.
- **Refresh Health** is the third Start Here button, shown when there is
  a cluster to ask, and `nosql.health.refresh` in the palette.
- **Not touched**: `Entry`, and every other dashboard.
- **Tests**: `hs-ui`'s `a_card_shows_its_status_under_its_detail` (the
  dot and the line under the detail, the card beside it without one,
  and the page without statuses drawn exactly as `saved_dashboard`);
  `tool_nosql::health`'s unit tests (green, yellow, red, a refusal, a
  locked vault into the dot and the line; asked once per showing and
  after Refresh; an answer to an earlier ask dropped); `hyperstack`'s
  `the_dashboard_shows_each_clusters_health_once_per_showing` through
  `egui_kittest` (a mock cluster's yellow line, a locked vault's, no
  line on a MongoDB card, one request across frames and one more after
  Refresh).
- **The review of 2026-12-04** (fixed in one commit): cards that said
  the vault was locked are asked again once it is unlocked
  (`Event::VaultUnlocked`, `Board::unlocked`); a profile whose read is on
  its way is not asked again and keeps its last answer, marked
  "refreshing…", and a read waits `HEALTH_TIMEOUT` (15 s, Kibana's) where
  it waited the cluster client's 60 s; the cards' lines are worded when a
  read lands, the profiles change or the theme does, not every frame;
  cards are centred on the lines they have and a status is the card's
  tooltip too; the health colours are one mapping (`health::tone_of`),
  used by the cards and the Search tab's dots; the button and the
  palette both say Refresh Cluster Health. Tested in
  `tool_nosql::health`, in `hs-ui` against fixed card positions, and
  through `egui_kittest` with a cluster at a closed port.
