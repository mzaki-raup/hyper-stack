# Tool spec — ELK (Elasticsearch, OpenSearch and Kibana)

**Status:** draft, **not built yet** (FEAT-0167 to FEAT-0171) · **Last updated:** 2026-12-03 · **Phase:** M of `docs/10-depth-programme.md`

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
8.x, and OpenSearch 1.x and 2.x. Its fields, in the profile's
`elasticsearch` table:

| Field | What |
|---|---|
| **URL** | one node or the load balancer, `http` or `https` (`https://es.example.com:9200`); variables allowed |
| **Credential** | `hs_core::service_auth`: **None**, **Username and Password** (basic), **Token** (bearer), **API Key** - sent as `Authorization: ApiKey <key>`, the key being the encoded form Elasticsearch shows once. The form shows only the chosen kind's fields; the secret is a `secret:<ulid>`; Use Saved Credential is offered as on every connection form |
| **Verify TLS**, **CA File** | `hs_core::service_http::Tls`, as the Identity and Analytics forms have them |
| **Kibana URL** | optional; the base of Kibana (or OpenSearch Dashboards), with its space path where there is one (`https://kibana.example.com/s/ops`). Empty hides Open in Kibana |
| **Default Index Pattern** | optional; pre-fills the Logs source form and the Search tab (`logs-*`) |

- The form is a kind of **Settings → NoSQL** (`docs/tools/nosql.md` §11
  already lists the kind); the Logs activity picks the same profiles.
- **Test Connection** asks `GET /` and says what answered: the product
  (**Elasticsearch** or **OpenSearch**, from `version.distribution`), its
  version and the cluster's name. A 401 and a TLS failure are sentences.
- Cloud id, several node URLs, client certificates and an SSH tunnel
  (listed in nosql.md §11) are not in this phase.
- The saved profile appears in Settings → Security → Credentials, and the
  launcher opens the kind in the NoSQL activity.

## 4. The client — `hs_core::elastic`

On `hs_core::service_http::Http` (reqwest; ADR-008b: no vendor client).
Read on the runtime, never on the UI thread; every call has the client's
timeout and stops when its task is dropped.

| Call | Request |
|---|---|
| `info` | `GET /` - product, version, cluster name |
| `health` | `GET /_cluster/health` - status, nodes, shards (active, relocating, initialising, unassigned) |
| `indices` | `GET /_cat/indices?format=json&bytes=b&expand_wildcards=open,closed` - health, status, name, docs, deleted, size, primaries, replicas |
| `mapping` | `GET /<index>/_mapping` |
| `aliases` | `GET /_cat/aliases?format=json` |
| `lifecycle` | `GET /<index>/_ilm/explain` (Elasticsearch) or `GET /_plugins/_ism/explain/<index>` (OpenSearch); a 400 or 404 means none |
| `search` | `POST /<index>/_search` with a body |
| `open_pit` / `close_pit` | `POST /<index>/_pit?keep_alive=1m` and `DELETE /_pit` (Elasticsearch 7.10+); `POST /<index>/_search/point_in_time?keep_alive=1m` and `DELETE /_search/point_in_time` (OpenSearch 2.4+) |

The product and version from `info` decide which of two spellings a call
uses; a server that has neither point-in-time API is paged by time alone
(§5). The server's own error (`error.root_cause[0].reason`, with
`error.type`) is the sentence shown, not the raw body.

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
2,000 - Elasticsearch's own `index.max_result_window`). Test Connection
runs the query once and says how many hits it matches.

- **The query** is a Lucene query string (`level:error AND
  service:orders`), sent as `query_string`; empty matches everything. A
  query that starts with `{` is taken as a Query DSL object and sent as
  it is. KQL is Kibana's language and Elasticsearch does not parse it;
  see §11.
- **Reading**: a search sorted by the time field, newest first, with a
  `range` filter on it, `size` = History Lines; the page is reversed and
  fed oldest first. The first read covers the last 24 hours, as the
  Grafana source does.
- **A record** is one hit. Its text is the `message` field where there is
  one (else `log`, `msg`, `event.original`, else the `_source` on one
  line); its time is the time field; its **fields** are the `_source`
  flattened to dotted paths (`host.name`, `kubernetes.pod.name`), plus
  `_index` and `_id`; its level is `log.level`, `level` or `severity`
  where present, else the shared parser's reading of the text
  (`hs_ui::log_levels`). So the level colours, the structured view,
  statistics and highlights work as for any parsed source.
- **Following** polls: each interval asks for the hits newer than the
  newest one held, overlapping by a millisecond and dropping the hits
  already held by `_index` and `_id`, so a burst within one millisecond
  is neither missed nor shown twice.
- **Load Older** (the toolbar's button, as for Grafana and the HTTP
  source) reads the page before the oldest hit held with `search_after`
  from that hit's sort values, inside a point in time where the server
  has one, so a page is not skewed by documents indexed meanwhile; it is
  put in front and the window renumbered. Where the server has no
  point-in-time API the page is asked for by time (`lt` the oldest) and
  duplicates dropped by id.
- **Errors** land in the tab's error state: a refused credential, an
  index pattern that matches nothing, a time field the pattern does not
  have, and the server's own parse error for a bad query.
- **Guards**: the source only searches; a protected environment does not
  restrict it. The vault is read before the read starts, so a locked
  vault is the tab's sentence at once.
- **Sidebar and tab**: the source wears Elasticsearch's mark (OpenSearch's
  where `info` said so) and its rotating source colour (CR-0059).
- The Logs toolbar gains **Open in Kibana** for this source when the
  profile has a Kibana URL (§7).

## 6. NoSQL: the Search tab

An `elasticsearch` connection opens in the NoSQL activity as a tab of its
own shape - not through `DocStore`, whose database → container →
document tree does not describe a cluster of indices.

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
- The tab's header band wears the product's mark with the server's
  version and the cluster's health as a fact; the AI Assistant is the
  hard-right toolbar item, told the index, the mapping's field names and
  the body on screen, never the hits.

## 7. Kibana

With a Kibana URL on the profile:

- **Open in Kibana** (the Logs toolbar for an Elasticsearch source, the
  Search tab's toolbar) opens Discover in the Browser activity through an
  `OpenRequest::Url`, with the index pattern, the query and the time
  range on screen carried in the address (`…/app/discover#/?_g=(time:…)&_a=(query:…)`).
  The address never carries a credential; Kibana asks for its own
  sign-in in the Browser.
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
  coloured dot with the word), nodes and unassigned shards, asked once
  when the dashboard is shown and on Refresh - never on a timer, and
  never holding the frame (the Identity dashboard's `Pending` shape).
- The Logs dashboard lists Elasticsearch sources among Saved Sources like
  any other.

## 9. Work and progress

Every request runs on the runtime; a search that takes over 200 ms shows
the tab's loading state and can be cancelled (the task is dropped and
the point in time closed). Follow stops when the tab closes, the source
changes or Follow is turned off. A page is at most `max_result_window`
hits; the Logs window is the engine's 200 k records.

## 10. Implementation notes

- `crates/hs-core/src/elastic.rs`: the client and its types; the
  profile's fields with `from_table`, `write_into`, `secret_fields` and
  `resolve`, as `hs_core::grafana` has them.
- `tool-logs`: `SourceSpec::Elasticsearch`, `engine::start_elastic`, the
  Load Older page, the form's kind; `tool-nosql`: the Search tab beside
  the `DocStore` tab, `KINDS` gaining `elasticsearch`.
- `hyperstack`: the Settings → NoSQL form for the kind, `conn_test`,
  `credentials`, `launcher::tool_for_kind` (and its test, which today
  asserts no tool opens the kind).
- No new dependency.
- Tests: recorded answers through a local mock server (info for both
  products, indices, mapping, a search page, an error); the hit → record
  mapping; the follow overlap and the dedupe; the Load Older cursor; a
  saved credential grepped clean from the data folder; a live test gated
  on `HS_ELASTIC` (`bench/README.md`, profile `elk`: Elasticsearch
  8.15.3 and Kibana, indices `hs-logs`, `hs-orders`, `hs-products`).

## 11. Open questions

1. **KQL.** The programme's row says "a KQL / Lucene query". Kibana
   translates KQL to Query DSL in the browser; Elasticsearch itself takes
   Lucene (`query_string`) and Query DSL. This spec offers those two and
   leaves KQL out unless the bench server turns out to parse it.
2. **OpenSearch Dashboards.** Whether its saved-objects API and Discover
   address match Kibana's closely enough to share the code is checked
   against a server when one is at hand; the bench runs Elasticsearch and
   Kibana only.
3. **Where the profile is edited.** Settings → NoSQL (this spec), with
   the Logs form picking it - or a row in Settings → Logs as well. One
   place is proposed so a profile has one form.

## What is implemented (2026-12-03)

Nothing yet. The connection kind's name, label and mark exist; no tool
opens it.
