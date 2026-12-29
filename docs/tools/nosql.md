# Tool spec — NoSQL / document database client

**Crate:** `tool-nosql` · **Priority:** P0 (MongoDB, CouchDB browse/edit) · P1 (Elasticsearch/OpenSearch, DynamoDB, indexes, schema inference, import/export, CouchDB views) · P2 (Cassandra/ScyllaDB) · **Status:** implemented 2026-10-16 (P0; see §12)

## 1. Purpose

View and manipulate document and key-document stores the way DBAs and
developers actually need: browse containers, query in the store's native
language with completion, read documents as a tree or a flattened table, edit
them as JSON with the store's types preserved, and run bulk changes with a
dry-run count first. One UI, several back-ends, same environments and guards
as the SQL and Redis tools. Replaces MongoDB Compass, Fauxton, Kibana Dev
Tools and NoSQL Workbench for daily work.

## 2. Stores

| Store | Phase | Driver | Query front-end | Notes |
|---|---|---|---|---|
| **MongoDB** (4.4+, Atlas, DocumentDB, Cosmos Mongo API, FerretDB) | P0 | `mongodb` crate (tokio, rustls) | filter / projection / sort / limit form + raw filter editor; aggregation pipeline editor | Extended JSON v2 relaxed and canonical; change streams viewer (P2) |
| **CouchDB** (3.x, PouchDB Server, Cloudant basics) | P0 browse/edit, P1 views + replication | HTTP API via `reqwest` (no maintained crate) | Mango `_find` editor; `_all_docs` paging; view query form (key ranges, reduce, group) | `_rev` conflict handling first-class; attachments |
| **Elasticsearch / OpenSearch** (7.x, 8.x, OpenSearch 2.x) | P1 | HTTP via `reqwest` | Query DSL editor with completion; KQL/Lucene quick bar; `_sql` where available | hits as table/tree with `_score`; mappings, aliases, `_cat` dashboards |
| **DynamoDB** (AWS, DynamoDB Local) | P1 | SigV4 + `reqwest` (reuse S3 signer) | key-condition builder (PK/SK, GSI/LSI), filter expressions, PartiQL console | capacity units shown per operation; scan warnings |
| **Cassandra / ScyllaDB** | P2 | `scylla` crate | CQL console with completion, paged results | keyspaces/tables tree, token-aware paging |
| Firestore, Cosmos DB SQL API, Neo4j, ArangoDB, Couchbase | Idea | — | — | evaluate after Phase 2 |

## 3. User stories

- Open `shop — staging` MongoDB, expand `orders`, type `{ status: "failed",
  createdAt: { $gt: ISODate("2026-10-01") } }`, see 42 documents as a table
  with `customer.email` flattened, open one as a tree, fix a typo in a field,
  save; the tool shows the generated `updateOne` before applying.
- Build an aggregation pipeline stage by stage and see the output of each
  stage with 20 sample documents.
- In CouchDB, open a document that has conflicts, see the `_conflicts` list,
  pick the winner, delete the losers.
- Run `deleteMany({ test: true })` on staging: the dialog shows "this will
  delete 1,204 documents on *staging*", on production it is refused unless
  the environment is unprotected.
- Copy the `products` collection from `prod` (read-only) to `dev`, streamed,
  with progress and an option to anonymise email fields (P1).
- Infer the shape of a collection: field names, types, frequency, example
  values; export a JSON Schema for the API tests.

## 4. Layout

```
┌ sidebar: containers ─────┬ main ───────────────────────────────────────────────────────────┐
│ ● shop — staging  ▾      │ ▌staging▐  orders  ·  Find ▾ | Aggregate | Indexes | Schema | Stats   │
│ 🔍 filter                │ filter   { status: "failed", createdAt: { $gt: ISODate("2026-10-01") } } │
│ ▾ shop (db)              │ project  { customer: 1, total: 1, status: 1 }    sort { createdAt: -1 } │
│   ▾ Collections (14)     │ limit 50   skip 0        ▶ Run (Ctrl+Enter)   Explain   Count: 42      │
│     ● orders    1.2M     ├──────────────────────────────────────────────────────────────── │
│     ● customers 88k      │ view: [Table] [Tree] [JSON]        42 documents · 61 ms · page 1 │
│     ● products  5.1k     │ _id            │ status │ total  │ customer.email        │ createdAt │
│   ▸ Views (2)            │ 68e8…a1 (OID)  │ failed │ 129.90 │ ada@example.com       │ 2026-10-… │
│   ▸ Indexes              │ 68e8…b4 (OID)  │ failed │  40.00 │ …                     │ …         │
│ ▸ admin                  ├──────────────────────────────────────────────────────────────── │
│ ▸ History                │ Document 68e8…a1                           [Edit] [Duplicate] [Delete] │
│ ▸ Saved queries          │ ▾ { 11 fields }                                                       │
│                          │   _id: ObjectId("68e8…a1")   status: "failed"   total: Decimal128(…)│
└──────────────────────────┴──────────────────────────────────────────────────────────────── ┘
```

A tab = one container (collection / database / index / table) on one
connection, with sub-tabs for the store's operations. The CouchDB and
Elasticsearch sidebars show databases/indices directly (no nesting); DynamoDB
shows tables with their GSIs/LSIs as children.

## 5. `DocStore` abstraction

```rust
#[async_trait]
trait DocStore: Send + Sync {
    fn kind(&self) -> StoreKind;
    async fn containers(&self, scope: Scope) -> Result<Vec<ContainerInfo>>;         // dbs › collections, indices, tables
    async fn stats(&self, c: &ContainerRef) -> Result<ContainerStats>;             // count (exact/estimate), size, indexes
    async fn find(&self, c: &ContainerRef, q: NativeQuery, page: Page, sink: &mut dyn DocSink, cancel: CancelToken) -> Result<FindSummary>;
    async fn get(&self, c: &ContainerRef, id: &DocId) -> Result<Document>;
    async fn put(&self, c: &ContainerRef, doc: Document, mode: PutMode) -> Result<PutResult>;   // Insert | Replace{rev/version} | Patch(ops)
    async fn delete(&self, c: &ContainerRef, ids: &[DocId], guard: GuardToken) -> Result<u64>;
    async fn bulk(&self, c: &ContainerRef, op: BulkOp, dry_run: bool, cancel: CancelToken) -> Result<BulkSummary>;  // updateMany / deleteMany / _bulk_docs / batch-write
    async fn explain(&self, c: &ContainerRef, q: NativeQuery) -> Result<serde_json::Value>;
    fn extensions(&self) -> &dyn StoreExtensions;    // indexes, views, aliases, mappings, change streams, replication …
    fn query_language(&self) -> &dyn QueryLanguage;  // completion, validation, examples, formatting
}
```

`Document` is a typed JSON tree (`serde_json::Value` plus a side table of
store types: ObjectId, Decimal128, DateTime, Binary, UUID, Timestamp, RegEx,
Long vs Int for Mongo; `_id`/`_rev`/`_attachments` for CouchDB; `_index`,
`_score`, `_source` for Elasticsearch; attribute types S/N/B/SS/M/L for
DynamoDB). Editing round-trips through Extended JSON (Mongo), raw JSON
(CouchDB, ES) or DynamoDB JSON, with a plain-JSON "simplified" view that is
read-only when it would lose types.

## 6. Querying

- **Form + raw**: every store gets a small form for the common case (filter,
  projection, sort, limit/skip or page size) and a raw editor (`hs-editor` in
  JSON/JS-ish mode) with store-specific completion: operator names
  (`$gt`, `$regex`, `$lookup`; `bool.must`, `match_phrase`; `begins_with`),
  field names sampled from the container, enum-like values when the schema
  inference has run.
- **MongoDB aggregation**: stages as a vertical list; each stage is a JSON
  editor; "preview" runs the pipeline up to that stage with `$limit: 20` and
  shows output beside it; stages can be disabled, reordered, saved; export as
  shell, Node, Python, Rust code (P1).
- **CouchDB**: `_all_docs`/`_find` with Mango selector editor and index hints;
  view runner with start/end key, descending, reduce/group level, include_docs.
- **Elasticsearch**: Query DSL with `_search` options (size, from, sort,
  aggregations), results as hits table with `_score` and highlight, aggregation
  results as tree/table; quick bar accepts Lucene/KQL translated to
  `query_string`.
- **DynamoDB**: Query (key conditions on table or index) vs Scan (with a
  warning and projected RCU estimate), filter expression, pagination by
  `LastEvaluatedKey`; PartiQL console.
- **Paging** is cursor-based where the store supports it (Mongo cursors with
  `batchSize`, ES `search_after`/PIT, Dynamo keys, CouchDB `startkey`/
  `skip`), streamed into the view; "count" is a separate, cancellable action
  that uses estimates where exact counts are expensive.
- **Explain**: Mongo `explain("executionStats")` rendered as a plan tree with
  index usage and docs examined; ES `_validate/query?explain` and
  `_explain`; Dynamo shows consumed capacity and whether a Scan was used.

## 7. Viewing documents

- **Table**: documents flattened to dotted paths (`customer.email`), arrays
  shown as `[3 items]` with expand-in-cell, columns from the union of fields
  in the page (or from the inferred schema), type badges, nulls and missing
  distinguished, sort/filter client-side, pin columns, copy as CSV/JSON/TSV.
- **Tree**: collapsible with types and lengths, search within document, copy
  path, copy value, "filter by this value", "exclude", "add as column".
- **JSON**: `hs-editor` read-only with folding and Extended JSON toggle.
- Attachments (CouchDB) and binary fields: size, content type, download,
  image preview.

## 8. Editing and manipulation

| Action | Behaviour |
|---|---|
| Edit document | opens in `hs-editor` as Extended JSON / raw JSON; validation on save; diff of changes shown; applies as replace (with `_rev`/optimistic version where the store has one) or as a minimal `$set/$unset` patch (Mongo, configurable) |
| Field-level edit | inline in the tree for scalars; type can be changed via a menu (string → int, string → ObjectId, etc.) |
| Insert | from template (empty, copy of selected, from JSON clipboard, from inferred schema), single or batch (JSON array / lines) |
| Duplicate | copies without `_id`/`_rev` |
| Delete | selected documents, confirm with count; on protected environments requires typing the container name |
| Bulk update / delete by query | `updateMany` / `deleteMany` / `_bulk_docs` / batch-write composed in the query editor; **dry run** shows the matched count and 10 sample documents before the real run; progress Job with cancel |
| Rename / drop container, create container, create database | guarded; drop refused on protected environments |
| Indexes (P1) | list with usage stats (`$indexStats`, ES mappings), create (fields, order, unique, sparse, TTL, partial filter, text/geo/wildcard), drop; CouchDB Mango indexes; Dynamo GSIs read-only |
| CouchDB conflicts (P0) | `_conflicts` listed; side-by-side diff of revisions; pick winner, delete losers |
| CouchDB views (P1) | design document editor with JavaScript map/reduce in `hs-editor`, run with parameters, save |
| Replication (P1) | CouchDB `_replicator` docs and `_active_tasks` status; start one-shot/continuous replication |
| Change streams / `_changes` (P2) | live tail of changes in a container, feeding the log viewer |

## 9. Schema inference (P1)

Sample N documents (default 1,000, random or latest) and produce a field
report: path, types seen with percentages, presence %, min/max/length, example
values, nested arrays. Rendered as a tree with a histogram per field; export as
JSON Schema draft 2020-12 (for API tests), as a Mongo `$jsonSchema` validator,
or as TypeScript/Rust types (P2). The inferred field list powers completion
and table columns.

## 10. Import, export, copy (P1)

Built for MongoDB and CouchDB (export for every store): see the addendum
*Export, Import and Copy To* (2026-12-27) for what is there and what is not.

- Export container or query result: JSON array, JSON lines, Extended JSON,
  CSV (flattened with a chosen column set), ndjson for Elasticsearch `_bulk`.
  Streams all documents as a Job.
- Import: JSON/JSON lines/CSV with field type mapping, upsert key choice,
  batch size, error handling (skip/stop), dry run.
- Copy container between connections and environments (Mongo → Mongo,
  CouchDB → CouchDB, and cross-store JSON copy for simple documents),
  streamed, resumable by `_id` cursor, optional field transforms (drop,
  mask, rename) for anonymising production data into dev.

## 11. Connections

Profile kinds `mongodb`, `couchdb`, `elasticsearch`, `dynamodb`, `cassandra`:

| Kind | Fields |
|---|---|
| mongodb | URI (`mongodb://`, `mongodb+srv://`) with SecretRef placeholders or host list + options; auth mechanism (SCRAM, X.509, AWS IAM, LDAP), auth source, TLS (CA, client cert), read preference, default database, SSH tunnel, read-only flag |
| couchdb | base URL, auth (basic, cookie session, JWT), TLS, default database, SSH tunnel |
| elasticsearch | node URLs, auth (basic, API key, bearer), TLS/CA, cloud id, default index pattern, SSH tunnel |
| dynamodb | region, endpoint (for Local), access key, secret key, session token, or an AWS CLI profile to fill them from (read as S3's import does) |
| cassandra | contact points, port, keyspace, credentials, TLS, datacenter |

Test connection button, import from URI paste, Compass connection strings,
`~/.aws` for DynamoDB.

## 12. Guards and safety

- Protected environments: read-only by default; writes need the per-tab
  toggle with confirmation; `drop`, `deleteMany` with empty filter,
  `DELETE /<db>` (CouchDB), `DELETE /<index>` (ES), `DeleteTable` (Dynamo),
  `TRUNCATE`/`DROP` (CQL) are refused.
- Every bulk operation offers a dry run first; the real run shows the exact
  matched count from the dry run and requires confirmation when it exceeds a
  threshold (default 100).
- Scans on DynamoDB and `_all_docs` on large CouchDB databases warn about
  cost/time and page conservatively.
- History records queries and write operations with document counts, never
  document contents.

## 13. Integration

- Document → editor (`OpenRequest::Text`), → API client request body, →
  devtools JSON tool; API response or SQL row → insert as document.
- Log viewer: a log line with an `ObjectId`-looking token offers "open in
  MongoDB" when a connection in the current environment has a matching `_id`
  (looked up lazily on click).
- Quick-open (`#` prefix) lists saved document queries alongside SQL ones.

## 14. Keyboard (NoSQL scope)

| Shortcut | Action |
|---|---|
| Ctrl+Enter | run query / stage preview |
| Ctrl+Shift+Enter | count |
| Ctrl+E | edit selected document |
| Ctrl+N | new document |
| Delete | delete selected (confirm) |
| Ctrl+1/2/3 | table / tree / JSON view |
| Ctrl+Shift+Q | explain |
| Ctrl+Shift+I | the Schema tab |
| Ctrl+Alt+E | Export |
| Ctrl+Alt+I | Import |
| Ctrl+Alt+O | Copy To |
| Ctrl+Alt+Shift+N | New Index |
| Ctrl+Alt+W | the Views tab (CouchDB) |
| Ctrl+Alt+Shift+W | New View (CouchDB) |
| Ctrl+Alt+Y | the Replication tab (CouchDB) |
| Ctrl+Alt+Shift+Y | New Replication (CouchDB) |
| Alt+→ / Alt+← | next / previous page |

## 15. Tests

Extended JSON round-trip property tests; flattening and column union on
nested/array documents; dry-run counting; `_rev` conflict flows against a
CouchDB container; Mongo 7, CouchDB 3, OpenSearch 2, DynamoDB Local
integration via `testcontainers`; guard classifier for each store's
destructive operations; snapshot tests of the table/tree views.

## 12. What is implemented (2026-10-16)

The P0 core of this spec is in `tool-nosql` and exercised against MongoDB 7
and CouchDB 3 in containers (`HS_MONGO=127.0.0.1:27017
HS_COUCH=http://admin:…@127.0.0.1:5984 cargo test -p tool-nosql --test live`):

- **One tool, two stores.** `DocStore` (§5) is implemented by the MongoDB
  driver (`mongodb` crate) and the CouchDB driver (HTTP through `reqwest`).
  The sidebar lists both kinds of connection together, through the same
  header every other tool's sidebar uses, and a connection has at most one
  tab.
- **Containers** (§4): the tree lists databases and, under each, its
  collections with an estimated document count. A CouchDB database holds
  documents directly, so it appears as its own container.
- **Find** (§6): filter, projection and sort as JSON, with a page size and
  skip. MongoDB reads Extended JSON, so `{"_id": {"$oid": "…"}}` addresses a
  document by its real type. CouchDB uses `_all_docs` when there is no
  selector and Mango `_find` when there is. **Count** is a separate action,
  because an exact count is expensive.
- **Views** (§7): Table flattens documents to dotted paths with `_id` first,
  missing fields left blank rather than shown as null, and arrays as their
  length; Tree lists each document's paths; JSON shows them laid out.
- **Editing**: clicking a row opens the document as JSON. Save replaces it
  (CouchDB sends `_rev`, so a stale edit is refused as a conflict rather
  than overwriting), and New Document inserts one.
- **Guards** (§6 of docs/06-security.md): a read-only profile, and a
  protected environment until the tab unlocks writes, refuse every write.
  **Delete Matching** counts first and, on a protected environment, asks for
  the environment's name to be typed.
- **Allow Writes asks first** (CR-0111). On a protected environment the
  toolbar's unlock opens a question that names the environment and says
  what it allows. Only its **Allow Writes** unlocks the tab (a Cassandra session reconnects
  without its read-only flag, and the tab keeps what it showed: the open
  keyspaces, the picked table read again and the row editor with its
  text - BUG-0155); Cancel leaves
  it read-only. A question still open when the tab's environment changes
  is dropped, because it named another one, and the question is drawn
  whatever the connection's state, as the button is. A read-only profile
  has no unlock.
- **Aggregation** (§6): a pipeline as a JSON array, run with the page limit
  appended. MongoDB only.
- **Indexes**: name, definition and whether it is unique.

Not written yet, and left in the spec above: attachments, change streams, and the explain plan rendered as a tree rather than JSON.
A document's fields are shown in the order the store keeps them in, and
saved, exported and copied in it: the workspace builds `serde_json` with
`preserve_order` (BUG-0191; until then they were sorted by name).

## Addendum (2026-10-17): the AI assistant

The NoSQL tool has the shared review-only assistant (ADR-019), in the same
column and behind the same hard-right button as everywhere else.

- **What it is told**: the connection, the store and its version, the open
  database and container, the query on screen (filter, projection, sort,
  limit and skip — or the pipeline on the Aggregate tab) and how the last
  run went. Not the documents: the query is the thing being worked on.
- **Review only.** A filter or pipeline it writes lands in the field it
  belongs to and the user presses Run, so the tool's guards on a protected
  environment are untouched.
- Quick actions: Write a Filter, Explain This Query, Suggest an Index.
- `nosql.ai` in the palette toggles it, and Read Aloud can read its last
  answer.

## 13. Qdrant (2026-10-24)

`kind = "qdrant"` opens in this activity: a **collection** is a
container and a **point** is a document with an id, so the tree, Find,
the table/tree/JSON views, paging and the guards all serve it
unchanged.

Two things do not line up, and both change what the pane may do.

**There are no databases.** One pseudo-scope, `qdrant`, stands in so the
tree has a root.

**A point is `{id, payload, vector}`**, and a vector can be hundreds of
floats. Listing them would make the viewer unreadable and the response
large, so a scroll asks for payloads **with `with_vector: false`**.

That decides how writing works, and it is the one real hazard. Qdrant's
upsert *requires* a vector: sending back a point that was read without
one would be refused, or — worse — replace a real vector with nothing.
So a save whose document carries no vector goes to `/points/payload`,
which sets the payload and leaves the vector alone; only a document
that actually carries a vector is upserted whole. **Editing what you
can see cannot destroy what you cannot.**

Smaller things the driver is careful about:

- **Id types.** `1` and `"1"` are different points. A numeric id goes
  back as a number and a UUID as a string, including for a document
  typed by hand where only the display id is available.
- **The filter language is Qdrant's own**, not Mongo's:
  `{"must": [{"key": "author", "match": {"value": "ada"}}]}`. Each
  store now shows its own example, because a Mongo filter over a Qdrant
  box is an instruction that does not work.
- **No projection and no sort.** A scroll returns whole points in id
  order, so those two boxes are hidden rather than left to be typed
  into and ignored.
- **Indexes** are the collection's `payload_schema`. A payload index is
  not a uniqueness constraint, so `unique` is never claimed.
- **Delete Matching** counts first and always; a dry run touches
  nothing.

Verified against Qdrant 1.20.0: both seeded collections listed with
their point counts, all five points of `articles` returned with their
payload columns flattened, and the header band reporting the server
version (it moved out of the toolbar on 2026-10-26, with the container
path following it over the right column on 2026-10-27; the container
tree's reload button carries its label rather than a bare glyph).

## Dashboard (2026-10-29)

The activity's home tab wears the shape every activity now shares
(`hs_ui::dashboard::saved_dashboard`): a band with the activity's
mark, name and subtitle; the figures in equal rounded boxes;
**Start Here** with its first moves; **Saved Connections** - every store over its `host:port`;
and the shared **Open Here** grid, each section ruled apart.

## Addendum (2026-11-05): the spacing pass (CR-0039)

Find, Aggregate and Index breathe by `hs_ui::form::PANE_GAP`: under the
header rule before the criteria (or the pipeline), between the criteria
and the buttons, between the buttons and the result-format row, and
under that row before the results. The document editor keeps the gap
between the id row and the text, and between the text and Save / Delete /
Cancel, which are padded buttons with an icon each. The Index pane is a
`DataTable` (Name, Definition, Unique) rather than a bare grid.

## Addendum (2026-11-07): the document beside its results, a hideable database column (CR-0093, CR-0091)

In Find and Aggregate a click on a result opens the document's JSON in a
resizable column right of the results instead of under them, so the list
stays in view while one document is read or edited. The database column
is a resizable panel that can be hidden from the toolbar's first item
(palette **NoSQL: Toggle Database Column**).

## Addendum (2026-12-04): what depth phase I changed for every store

Three changes made for Cassandra apply to MongoDB, CouchDB and Qdrant
too: a failed **Find** is said in the pane as its error state (the
store's sentence) rather than as a toast over an empty list; each
container keeps **its own filter**, restored when it is picked again,
so one collection's filter is never run on another; and a read in
flight - the tree, a page, Count, Indexes, an aggregation - can be
cancelled (**Cancel** beside the spinner, **NoSQL: Cancel the Read**, and
on closing the tab), the driver no longer waited for. A view in the tree
wears an eye glyph, and **NoSQL: Next Page** / **Previous Page** are
palette commands for every store.

## Addendum (2026-12-26): create and drop an index (FEAT-0207)

- **The Indexes tab** has New Index, Drop Index and Refresh above its
  table. The list belongs to the collection it was read from: another
  collection's is read before anything is shown, so a drop never lands on
  the wrong one. Unique says Yes or No, and nothing for CouchDB and Qdrant,
  which have no such thing (it said no for every CouchDB index).
- **New Index** is one form that shows what the store has, and under it
  the command it makes, which is what runs:

| Store | The form | The command |
|---|---|---|
| MongoDB | fields in their order, each ascending or descending; unique, sparse, a time to live in seconds (one date field), a partial filter | `createIndexes`, shown as the shell's `createIndex` |
| CouchDB | fields in their order, all one way; a partial filter (a selector) | `POST /<db>/_index`, type `json` |
| Cassandra | one column | `CREATE INDEX` |
| Qdrant | not offered: its payload indexes are read only here | |

  With no name typed, MongoDB's and CouchDB's is made of the fields and their
  direction, as MongoDB's shell does it (`status_1_at_-1`): CouchDB's own is
  a 40-character hash, which nobody could type to drop it. Cassandra names
  its own (`orders_status_idx`). A server that refuses says why in the
  dialog, which stays open; what it says is its own sentence, not the
  driver's debug text (BUG-0187).
- **Drop** asks for the index's name typed. `_id_`, `_all_docs` and a
  primary key cannot be dropped, so the button is off for them.
- **Guards:** both are writes: refused on a read-only connection, and on a
  protected environment until the tab unlocks writes.
- **Not yet:** text, geo and wildcard keys, usage figures (`$indexStats`),
  storage-attached (SAI) indexes with their options.

## Addendum (2026-12-27): Explain (FEAT-0208)

**Explain** stands beside Run on Find (Ctrl+Shift+Q while a NoSQL tab is in
front, **NoSQL: Explain the Query** in the palette). It asks the server how it
runs the query on screen - the filter, projection, sort, skip and limit Run
would send - and shows the answer as **Plan**, a fourth view after Table, Tree
and JSON. Run, or another view, goes back to the documents; opening another
collection forgets the plan.

What leads, from the top:

1. **How the documents are found**: the index by name, or a warning that
   every document is read. One scanned part of the plan (one side of an
   `$or`) makes it a scan, whatever index serves the rest.
2. **The figures**, where the server counts them (MongoDB): returned,
   documents examined, index keys examined, milliseconds.
3. **The steps** as a tree, each in plain words with the server's own word
   beside it, its figures, and its filter, key pattern and bounds.
4. **Indexes left out** (CouchDB), each with the server's reason.

The server's JSON is in a resizable column on the right, with **Copy JSON**.

| Store | Asked | Notes |
|---|---|---|
| MongoDB | `explain`, `executionStats` | It runs the query. On the slot-based engine the steps come from `queryPlan`, without figures of their own; a sharded cluster has a plan a shard |
| CouchDB | `_explain` | Nothing runs, so there are no figures. `_all_docs` is a scan unless the selector gives `_id` a range |
| Cassandra, Qdrant | - | The button is disabled and says so |

A read in flight is cancelled like any other; a refusal is said in the pane;
a reply of a shape HyperStack does not know is shown as JSON alone.

## Addendum (2026-12-27): the Schema tab (FEAT-0209)

**Schema** stands after Indexes (Ctrl+Shift+I while a NoSQL tab is in front,
**NoSQL: Read the Schema From a Sample** in the palette). It reads a sample of
the collection and says what its documents hold:

| Column | |
|---|---|
| Field | the dotted path; `lines[].sku` for a field of an array's documents |
| Types | each type with its share of the values, the commonest first; one type alone has no share. MongoDB's own types are named (`objectId`, `date`, `decimal`, `long`) |
| Present | how many of the objects that could hold the field do: of a customer's fields, the share of customers. `>99%` and `<1%` are never rounded to all or none |
| Example | the first value that was not null, cut at 80 characters |

- **The sample** is 1,000 documents unless another number is set (at most
  50,000): at random on MongoDB (`$sample`; off, the first ones), the first
  ones on the other stores. CouchDB's design documents are not data and are
  left out.
- It runs as a **Job** on a session of its own, so the tab stays free, with
  its progress and Cancel in the strip and in the Jobs panel. The first look
  at a collection reads it; what was read stays until Refresh.
- At most 2,000 fields are kept, over the whole tree. A collection whose keys
  are data has more, and the strip says that the rest were left out.
- **Export JSON Schema** writes draft 2020-12. A field every object had is
  required; nothing is closed to more fields, since a sample is not
  everything; a typed MongoDB value is an object with its `$` key required, as
  the document's JSON has it.
- **Not yet:** the histogram per field, lengths and ranges, a MongoDB
  `$jsonSchema` validator, TypeScript and Rust types, and feeding completion.

## Addendum (2026-12-27): Export, Import and Copy To (FEAT-0210, FEAT-0211, FEAT-0212)

Three buttons in Find's row, each with a dialog, a palette command and a key
(§14). Each runs as a **Job** on a session of its own, 500 documents at a
time, with progress and Cancel in the Jobs panel, so neither the tab nor the
collection is held.

### Export (every store)

**Everything**, or **What the Filter Matches** (with its projection and
sort; off when Find has no filter).

| Format | A type JSON lacks | |
|---|---|---|
| JSON Array | its text: a date as ISO 8601, an ObjectId as its hex, a decimal as its digits | one array |
| JSON Lines | the same | one document a line |
| MongoDB Extended JSON | kept (`$oid`, `$date`, `$numberDecimal`, `$numberLong`) | one a line, what `mongoimport` reads; offered on MongoDB only |
| CSV | its text | a row per document, nested documents as dotted columns, an array as its JSON; the columns are every field of every document, `_id` first |

- The file is written beside its name as `<name>.part` and takes its name when
  it is whole, so an export that fails never replaces what was there. One that
  is cancelled leaves a whole file with what was read, and says how many.
- In a CSV a null and a field that is not there are both an empty cell.

### Import (MongoDB, CouchDB)

From a JSON array, JSON Lines, documents laid out one after another, or CSV
(comma, semicolon or tab). The dialog shows the first documents as they would
be written, a row that cannot be read in its place.

- **Into Collection**: a name that is not there makes a new one.
- **A CSV column's type** is guessed from its first rows and can be changed:
  Text, Number, True or False, JSON, Date and ObjectId (MongoDB), or Not
  Imported. A dotted column becomes a nested document; an empty cell writes no
  field.
- **Write As**: New Documents, or Replace What Matches - the whole document
  with the same value in the field **Match On** (MongoDB) or the same `_id`
  (CouchDB, whose current revision is looked up); one that matches nothing is
  added.
- **On a Bad Row**: Leave It Out, or Stop. A bad row is one that cannot be
  read or that the server refuses; the message counts them and says the
  first's row and reason, and the job's log holds the first 20. Documents go
  to the server a batch at a time (1 to 10,000), so Stop stops after the
  batch the row is in.
- **Dry Run** reads and checks the whole file and writes nothing. It does not
  ask the server, so an `_id` that is there already is not seen.
- Refused before the file is asked for, and again when it is about to run, on
  a read-only connection and a protected environment until Allow Writes.
- CouchDB: `_id` has to be text, `_rev` in the file is ignored, and a document
  whose attachments are only stubs is left out.

### Copy To (MongoDB and CouchDB, either way)

The whole collection, to a saved connection, a database and a name.

- **Changed Fields**: Masked (text becomes `***`, a number 0, true false; an
  object or an array keeps its shape; a typed value becomes `***`), Left Out,
  or Renamed. A field is a dotted path, also inside an array (`lines.price`).
  `_id` cannot be changed. A rename never writes over another field: that
  document is left out.
- **The target's environment decides**, not the one the tab is in: a
  protected one asks for its name to be typed, for this one copy. A read-only
  connection refuses. The collection itself is refused as its own target, also
  through another saved connection to the same server.
- Read in `_id` order, over `_id`s of every type. A copy that stops -
  cancelled, or an error - keeps what it wrote, and Copy To offers **Go On
  Where It Stopped** while the target is the same, with the same changed
  fields. The tab remembers that point until it is closed.
- MongoDB to CouchDB writes the types JSON lacks as their text. CouchDB
  documents get a new revision, and design documents are not copied; nor are a
  MongoDB collection's indexes and options.

**Not yet:** an Elasticsearch `_bulk` file, choosing a CSV's columns (a
projection does it for a filtered export), import into Cassandra and Qdrant,
and copying what a filter matches.

## Addendum (2026-12-27): CouchDB views (FEAT-0213)

**In the browse column** an open CouchDB database lists its views under its
documents, as `design/view`, in order of name. A design document that holds no
view one can ask (a Mango index's, a validation function's) is not listed; the
Indexes tab has the first. Picking a view opens it in **Views**, a tab only
CouchDB has.

**The query**: Key, Start Key and End Key are JSON (`"open"`, `["a", 1]`),
since that is how CouchDB compares them, and text without its quotes is told
so before anything is sent. **Reduce** is offered for a view that has one, and
**Group** (a row per key) while it is on; **Descending**, a limit, and Next and
Previous Page. The first look at a view runs it, reduced only when asked. The
rows are a table of Document, Key and Value; a click on one shows the document
it came from in the column beside it, read when it is clicked. A reduced row
has none.

**New View** and **Edit View** open its design document's name, its name, its
map and its reduce (a function, or `_sum`, `_count`, `_stats`,
`_approx_count_distinct`) in the editor engine.

- A save writes the design document back whole: its other views, their options,
  shared code and validation function stay as they were.
- It is sent with the revision that was read. A document changed on the server
  since is refused: the dialog stays with what was typed and says so, and the
  newer one is read for the next Edit View.
- What the server says about a function that does not compile is shown in the
  dialog.
- **Delete View** asks first. A design document left with nothing in it goes
  with its last view.
- New, Edit and Delete follow the write guard: refused on a read-only
  connection and a protected environment until Allow Writes. A view of another
  language than JavaScript is queried but not edited.
- A saved view is built by the server at its first query, which on a large
  database takes a while; the query can be cancelled, and the server goes on
  building.

**Not yet:** `group_level`, `keys`, `stale`/`update` options, list, show and
update functions, and renaming a design document.

## Addendum (2026-12-27): CouchDB replication (FEAT-0214)

**Replication**, a tab only CouchDB has, is what the server's
`_scheduler/docs` says of every document in `_replicator`: State, Source,
Target, Kind (Once or Continuous), Documents (written, and refused when any
were), Last Change, and the server's reason when it has one. It is read when
the tab opens and on Refresh, and every five seconds while one is starting or
running and the tab is in front. The state wears its colour: failed and
crashing (shown as Retrying) as errors, pending (Waiting) as a warning. A click
on one shows it whole above the table with the server's reason, and stays on
that replication when the list is read again in another order. Documents counts
deletions too, which CouchDB copies as documents.

**New Replication**

| Field | |
|---|---|
| Source, Target | this connection, or another saved CouchDB connection |
| Address | where **the server** finds that side, not this computer: filled from the connection, to be changed when the server sits in a container or behind a tunnel. CouchDB 3 takes no bare database name, not even its own |
| Database | chosen or typed |
| Kind | Once, or Continuous (goes on as the source changes, also after a restart of the server) |
| Create the Target Database | on unless the target is there |

- **Passwords.** Each side logs in as its saved connection does, with the
  password from the vault, so none is typed here and none is kept by the form;
  an address with a user or a password in it is refused, naming a saved
  connection as the place for it. CouchDB itself keeps the password **in plain
  text** in the `_replicator` document, where that server's administrators can
  read it. The dialog says so above Start.
- The target's environment decides, as in Copy To: a protected one asks for
  its name to be typed, and a read-only connection is refused as a target. The
  server that runs the replication is written to as well (`_replicator`), so
  the tab's own write guard holds too.
- The same database on both sides is refused.

**Cancel Replication** asks first, then deletes the `_replicator` document with
the revision just read. What was copied stays. On one that has ended it is
**Remove**, and takes the record away.

**Not yet:** a filter, a selector or a list of documents, proxies, and
replications another server runs.

## Addendum (2026-12-27): DynamoDB (FEAT-0215)

A connection kind of its own, `dynamodb`, over HTTP signed with SigV4 by the
signer S3 uses (ADR-008b), not the AWS SDK.

**Connection**

| Field | |
|---|---|
| Region | `us-east-1` unless changed; signed with, and names the tree's one top row |
| Endpoint | empty for AWS (`https://dynamodb.<region>.amazonaws.com`); an address for DynamoDB Local |
| Access Key, Secret Key, Session Token | the last two in the vault; Import From AWS Profile fills all of them as S3's form does |

**The tree**: the region, its tables under it, each with its key in the
tooltip and the item count AWS keeps, which it renews about every six hours.

**Find.** The filter is a JSON object, `{"customer": "c-1", "total": {"$gte": 10}}`:
a value is equality; `$ne`, `$lt`, `$lte`, `$gt`, `$gte`, `$between`, `$begins`,
`$contains`, `$exists` and `$in` are the operators. Names and values travel as
placeholders, so a reserved word needs nothing special.

- **Query or Scan** is decided from the filter, never asked: the table's
  partition key with equality is a Query on the table; else an index's is a
  Query on that index; else it is a Scan. An index whose sort key is in the
  filter too comes before the table. The sort key joins the key condition; a
  Query takes one condition on it, so a range is `$between`.
- **An index answers only a filter it covers.** One that holds a part of each
  item (`KEYS_ONLY`, `INCLUDE`) reads the rest as missing, and would leave
  items out unsaid, so it is passed over when the filter names an attribute it
  does not hold. A global index that does cover it is completed by reading the
  whole items by their keys. An item without an index's sort key is not in
  that index, as DynamoDB keeps it; the line over the results names the index.
- `a.b` is `b` inside `a`. The line over the results says Query or Scan, the
  index, and the read capacity units it took.
- **A Scan is billed for what it reads, not for what it returns.** A
  filtered one, and Count, of a table over 10 MB ask first, once per table
  and session, with the table's size and the units a whole read takes. A
  page of an unfiltered one ends with the server's first answer, 1 MB at
  most, so it may be shorter than the limit with a page after it.
- Sort is `1` or `-1` on the sort key of what is queried; anything else is
  refused with the reason. A projection is
  `{"name": 1}`; the key comes along, and the key of the index that is read.
- Pages go forward by the key the last one ended on, as Cassandra's do.

**Items** are shown as plain JSON. What JSON cannot say keeps a mark, both
ways: `{"$ss": […]}`, `{"$ns": […]}`, `{"$bs": […]}` for the sets,
`{"$b": "<base64>"}` for binary, `{"$n": "…"}` for a number that a JSON
number would round (DynamoDB keeps 38 digits), and `{"$m": {…}}` around a map
that would read as one of these.

**Writing.** New is refused when the key is taken, Save when the item is gone;
changing a key attribute is refused, since that is another item. Both and
Delete follow the write guard. DynamoDB has no revision: Save sends the
attributes that changed and no others, on condition that they still are as they
were read. So one changed by someone else since is refused rather than
overwritten, and an item shown through a projection keeps the rest.

**Also:** Indexes lists the global and local ones with their keys and
projection, read only; Schema reads its sample from the start of the table and
no further; Export reads all that matches, and its dialog says that this is
billed. **Not offered:** DeleteTable, creating a table or an
index, Import, Copy To and Delete Matching. **Not yet:** a PartiQL console,
transactions, TTL and streams. Checked against DynamoDB Local only, never
against AWS.

## Cassandra / ScyllaDB (depth phase I, 2026-12-03)

**This section is the design; the connection (FEAT-0172), the
keyspaces, tables and rows (FEAT-0173) and the CQL console (FEAT-0174)
are built, see the *As built* notes at its end.**
`kind = "cassandra"` opens in this activity for Apache Cassandra 3.11
and later and for ScyllaDB, through the `scylla` crate (ADR-008b; pinned,
with its TLS feature, by an ADR written with FEAT-0172 once `cargo deny`
has passed with it). A **keyspace** is a database, a **table** is a
container and a **row** is a document, so the tree, the table / tree /
JSON views and the guards serve it; three things do not line up, and
each changes what the pane may do.

**The connection.** The form shows only what this store needs:
**Contact Points** (one or several `host` or `host:port`, separated by
commas), **Port** (9042, for the points that name none), **Datacenter**
(optional: the local datacenter the driver prefers; empty lets it take
the first contact point's), **Keyspace** (optional: opened first),
**Username** and **Password** (the password a `secret:<ulid>`), **TLS**
with **CA File**. Test Connection says the release version and the
cluster's name from `system.local`. No SSH tunnel in this phase: the
driver reaches every node it discovers, which one forwarded port does
not carry.

**Address Translation** (FEAT-0175, owner's request 2026-12-04). After
the first connect the driver reaches each node at the address the node
advertises (`broadcast_rpc_address`), not at the contact point. A node
in a container, behind NAT or in another network advertises an address
this machine cannot reach, and the session then fails although the
contact point answered. The form gains an **Address Translation** list
under Server: rows of **Advertised Address** → **Reachable Address**
(an editable table, one row per node), each `host:port` with the port
optional (the profile's Port when left out). The advertised side is an
IP address, as the node reports it; the reachable side is a host name or
an IP address, resolved when the session opens, and either side may hold
`{{variables}}`. The driver's address translator maps a node whose
advertised address is in the list to its reachable one; a node not in the
list is reached as it advertises. An empty list changes nothing.
When Test Connection or a connect fails because a node's advertised
address does not answer, the error names that address and offers **Add
a Translation**, which adds a row from it to the first contact point
(the usual fix for one node in Docker on this machine) for the user to
check and save. Rows that do not parse are said under the list and
block Save; the list is saved in the profile, never a secret.

**There is no skip.** CQL pages forwards with a paging state, never by
an offset. The page size stays; **Next** asks for the page after the
state the last one returned, **Previous** shows a page already read
(the tab keeps the pages it has walked, bounded), and the skip field is
hidden for this store, as projection and sort are for Qdrant.

**The filter is CQL, not JSON.** The filter box takes what follows
`WHERE` (`customer_id = 42 AND day >= '2026-12-01'`), with this store's
own example under it. The driver sends the statement as written; when
the server refuses a restriction that needs `ALLOW FILTERING`, its
sentence is shown with the reason - the pane never adds
`ALLOW FILTERING` by itself, because that is a full scan.

- **The tree**: keyspaces (the `system*` ones after the user's, muted),
  and under each its tables and materialised views with their kind's
  icon. A table's tooltip names its partition key and clustering
  columns.
- **A row as a document**: every column by name, with the primary key
  columns first and marked. `text`, the integer and floating types and
  `boolean` are JSON's own; `uuid` and `timeuuid`, `timestamp` (ISO
  8601, UTC), `date`, `time`, `duration` and `inet` are strings;
  `decimal` and `varint` are strings so no digit is lost; a `blob` is
  its length and its first bytes in hex; `list` and `set` are arrays, a
  `map` an object (keys as strings), a `tuple` an array and a
  user-defined type an object; a `counter` is a number and read-only.
- **Editing**: a row opened as JSON is saved with an `UPDATE … WHERE`
  on its whole primary key, the statement shown in the review before it
  runs; **New Row** is an `INSERT`, and the review says in words that
  CQL's insert overwrites a row with the same key. A primary key column
  cannot be edited (the row would be a different row), nor can a
  counter. **Delete** is `DELETE … WHERE` on the whole key, behind a
  confirmation.
- **Count** is a separate action, as for every store, with a note that
  `COUNT(*)` reads the whole table and may time out on a large one.
- **Delete Matching is not offered**: there is no dry-run count that is
  not itself a full scan. It is drawn disabled with that reason.
- **Indexes**: the primary key (partition and clustering columns, in
  order) and the table's secondary indexes with their target and kind.
- **The CQL console** (a sub-tab, FEAT-0174): one statement in the
  editor with completion from the schema - keywords, keyspaces, tables,
  the columns of the table after `FROM` or `INTO`, functions - **Run**
  (Ctrl+Enter), the rows in the shared grid, paged by the driver. Before
  it is sent a statement is classified by its first keyword: `SELECT`,
  `DESCRIBE` and `LIST` read; `INSERT`, `UPDATE`, `DELETE` and `BATCH`
  write and ask first; `TRUNCATE`, `DROP`, `ALTER`, `CREATE`, `GRANT`
  and `REVOKE` ask with a typed confirmation (the keyspace's or the
  table's name). On a protected environment every write is refused
  until the tab's Allow Writes, and `TRUNCATE` and `DROP` are refused
  outright (§12). History keeps the statement and the row count, never
  the rows.
- **Work**: every statement runs on the runtime with the page as its
  bound; Cancel drops the paging in flight.
- **Testing**: the bench gains a `cassandra` profile (one node, password
  authentication, a seeded keyspace with every column type above) and
  `HS_CASSANDRA`; the type mapping and the statement classifier are unit
  tests; a saved password is grepped clean from the data folder.

**As built (FEAT-0172, 2026-12-04).** The connection. `scylla` 1.10 with
`rustls-023` only (ADR-040); TLS is `hs_core::tls::client_config` (ring),
built inside the connect future because it reads the CA file. The
profile is `[cassandra]` in the shared NoSQL table: `host` holds the
contact points (`10.0.0.1, 10.0.0.2:9043`, IPv6 as `[::1]:9042` or bare
`::1`), `port` (9042) is for the points that name none, `database` is
the keyspace, and `datacenter`, `tls_verify` and `ca_file` are written
for this kind only. The Settings form shows Contact Points, Port,
Keyspace, Datacenter, User, Password and TLS, with Verify TLS and CA
File while TLS is on, and no URL import or SSH tunnel; Keyspace and
Datacenter are pick fields filled from the keyspaces and datacenters the
last successful Test Connection of the form listed (plain text before
one). The session is
token-aware; a named datacenter is the only one it sends to, and one the
cluster lacks is refused naming the ones it has; with none named, the
datacenter of the node that answered `system.local` becomes the
preferred one, with the others as a fallback (the design above says the
first contact point's: the node that answers is a contact point, but the
one the driver picked, not necessarily the first). **Test Connection** runs
`SELECT release_version, cluster_name, data_center FROM system.local`
and shows `product release · cluster · datacenter` (`Cassandra 5.0.9 ·
hs-bench · dc1`), worded by Fluent. ScyllaDB is the same kind,
told apart by `system.versions` (a table only it has) and shown as
`ScyllaDB <version>`; no ScyllaDB server was at hand to see it. The tab
names the version in its header and lists the keyspaces, the user's
first and the `system*` ones last (not yet muted), in a column headed
**Keyspaces** (toolbar toggle **Keyspaces**, **Reload Keyspaces**); an
expanded keyspace says in a muted note that its tables come in a later
version, and asks the driver for nothing. Find, Count, editing and
Indexes answer that they cannot be browsed in this version yet, until
FEAT-0173. The driver queries a node at the address
the node advertises (`broadcast_rpc_address`), not at the contact point:
a node in a container that advertises its container address opens a
session whose queries then fail, and the error names the advertised
addresses. The bench's node does exactly that (`172.19.0.9`); with a
temporary address translator, removed again, the live test read
`5.0.9 · hs-bench · dc1` and the keyspaces from it.

**As built (FEAT-0173, 2026-12-04).** Keyspaces, tables and rows. This
replaces FEAT-0172's note under an expanded keyspace: it now lists its
tables and views.

- **The tree** reads tables and views from the session's schema metadata
  (read again once when a table is not there yet); a table's tooltip names
  its partition key and clustering columns, a view wears an eye glyph
  (for every store's views), and Cassandra's own keyspaces (`system` and
  `system_…`, not a user's `systems`) come after the user's, muted. The runner no
  longer sorts Cassandra's keyspaces, which had put a keyspace named `zoo`
  after them.
- **Find** is `SELECT * FROM "ks"."table"` with the filter box after
  `WHERE`. A `;` outside a string in the filter is refused (it would start
  another statement); `ALLOW FILTERING` is never added, and the server's
  refusal is said in the pane as its error state (the server's own
  sentence, without the driver's framing, and for a filter that needs
  `ALLOW FILTERING` why the pane does not add it). Projection, Sort and
  Skip are hidden for this store. A filter belongs to its table: picking
  another table brings that table's own filter (or none), and coming back
  restores it (every store). The status line counts rows ("1 row", "50
  rows"), and a page with no rows keeps its table's header with "This
  table has no rows that match." under it.
- **Paging** is the driver's: one `query_single_page` per page with the
  page size as the limit (at most 10 000), **Next** from the state the
  page returned, **Previous** by reading a walked page again from the
  state it started at (the tab keeps up to 200 starts, on the tab and
  never in the saved state), and **Page n** in place of the skip count. A
  page that ends at the last row may hand back a state whose next page is
  empty; that is an empty page. A page state belongs to its query, so the
  walk keeps the filter and page size it started with: editing the boxes
  and pressing Next or Previous goes on with the walk's query, and Run
  starts a new one.
- **A row as a document** follows the type table above. A `time` keeps
  its nanoseconds; a `timestamp` reads `2026-12-01T13:30:54.234Z`;
  `decimal` and `varint` are converted from their bytes without a big
  number crate; `NaN` and `±Infinity` are strings; a `vector` is an
  array and read-only. The table view puts the columns in the server's
  order (the key first) and marks the key columns with a key glyph; the
  JSON editor has them in the same order (*What is implemented*, above).
- **Writes are statements, reviewed.** Save asks the session for the
  statement and shows it in **Review the Statement** - an `UPDATE … SET`
  of only the columns that changed, on the whole primary key, or for
  **New Row** an `INSERT` with the sentence that it overwrites a row with
  the same key - and **Run** sends that same text. **Delete** is a
  `DELETE … WHERE` on the whole key in the same review, whose Delete
  button is the confirmation. A column taken out of the JSON is left as
  it is, never set to null. Refused in words: an edited key column, an
  edited counter, `INSERT` into a table with counters, a column the
  table does not have, any write to a materialised view, and a `blob`
  edited as shown (it is shown shortened; a new value typed as `0x…` hex
  is taken). The guard (read-only profile, protected environment until
  Allow Writes) is checked before the statement is asked for and again
  before it runs; the session itself refuses a reviewed write on a
  read-only profile and anything that is not an `INSERT`, `UPDATE` or
  `DELETE`.
- **Count** is `SELECT COUNT(*)`, with the full-scan note as its tooltip;
  **Delete Matching** is drawn disabled with its reason.
- **Indexes**: `PRIMARY KEY` with its partition and clustering columns
  and their clustering order (`((customer_id), placed_at DESC, order_id
  ASC)`), then each secondary index's target and kind
  (`stock · sai` for a storage-attached index on Cassandra 5,
  `category · COMPOSITES` for a legacy one).
- **Cancel**: the tab's reads (the tree, a page, Count, Indexes) can be
  cancelled - the Cancel button beside the spinner, or **NoSQL: Cancel
  the Read** - and so can whatever is in flight when the tab closes or
  reconnects; the driver stops waiting for it. A cancelled page or count
  leaves what was on screen and raises no error; a cancelled tree or
  Indexes read says "Cancelled.". A write is not cancelled. The Cancel
  button shows for every store's reads, a MongoDB aggregation included.
  **NoSQL: Next Page** and **NoSQL: Previous Page** are palette commands
  for every store.

**As built (FEAT-0174, 2026-12-04).** The CQL console.

- A **CQL Console** sub-tab beside Find, Aggregate and Indexes, for a
  Cassandra connection only (palette **NoSQL: Open the CQL Console**).
  One statement in the shared editor engine (SQL highlighting), **Run**
  on the rebindable `run` shortcut (Ctrl+Enter by default; palette
  **NoSQL: Run the CQL Statement**), the rows in the shared `DataTable`
  in the server's column order, a page at a time by the driver's paging
  state with **Previous**, **Page n** and **Next** as in Find, and
  **Cancel** for a read in flight. A statement that returns no rows (a
  write, a schema change) says so; a refusal is the pane's error state
  with the server's own sentence. The console's results are its own, not
  Find's.
- **One statement**: a `;` may end it; anything after it is refused,
  except inside `BEGIN BATCH … APPLY BATCH`.
- **Classified by its first keyword**, comments (`--`, `//`, `/* */`) and
  leading whitespace skipped and strings kept whole: `SELECT`,
  `DESCRIBE`, `LIST` and `USE` run at once; `INSERT`, `UPDATE`, `DELETE`
  and `BATCH` are asked first, the statement shown; `TRUNCATE`, `DROP`,
  `ALTER`, `CREATE`, `GRANT`, `REVOKE` - and any keyword not known - are
  asked with the object's name typed (the keyspace's or table's as
  written, `hstest.scratch`; the keyword itself when none is named). A
  read-only profile runs only reads, also in the session itself. On a
  protected environment every non-read is refused until Allow Writes,
  and `TRUNCATE` and `DROP` are refused whatever the toggle says. The
  guard is asked again when the confirmed statement runs. After a schema
  change the tree and completion read the schema again.
- **Completion** (Ctrl+Space, or two letters typed) from the session's
  schema metadata: after `FROM`, `INTO`, `UPDATE`, `TABLE` or `TRUNCATE`
  the connection keyspace's tables and the keyspaces; after `ks.` that
  keyspace's tables; after `KEYSPACE` or `USE` the keyspaces; elsewhere
  the columns of the statement's table, then CQL functions and keywords.
  A name CQL would fold is offered quoted.
- **History** under the editor: the statements run in this tab, newest
  first, each with its row count and whether it ran - never the rows; a
  `PASSWORD '…'` is masked. A click puts one back in the editor; its rows
  have Open in the Editor and Remove, its heading Clear History behind a
  confirmation. It lives with the tab and is not saved.

**As built (FEAT-0175, 2026-12-04).** Address Translation.

- The profile keeps the rows under `[cassandra]` as `translations`, an
  array of `{ advertised, reachable }` tables, written for this kind only
  and read back empty when absent; either side may hold `{{variables}}`.
- The advertised side is an IP address with an optional port
  (`172.19.0.9`, `172.19.0.9:9043`, `[::1]:9042`, a bare `::1`); a host
  name is refused there. The reachable side is one host or IP with an
  optional port, as a contact point is written. A port left out is the
  profile's Port.
- When the session opens, on the runtime, each reachable name is
  resolved - an IPv4 address first where a name has both, so `localhost`
  stays 127.0.0.1 on a machine that forwards only that - and the
  driver's address translator maps a node advertised at a listed address
  to it. A node not in the list is reached as it advertises (the
  driver's own map translator would refuse it, so the tool has its
  own). A name that does not resolve is refused naming it.
- The form shows the rows in an editable table under Server
  (**Advertised Address**, **Reachable Address**, a remove button per
  row, **Add Translation**, the hint under it). Each row that does not
  parse is said under the table, and Save is refused with a toast until
  it does; a row with a variable is checked when the session opens.
- When the connect fails because a node does not answer, the error
  names each node as it advertised and, when a translation moved it,
  where it was reached (`127.0.0.1:9042 (reached at 127.0.0.1:1)`).
  Test Connection's result and the tab's connect error then offer **Add
  a Translation for** that address: in Settings it adds the row (from it
  to the first contact point, replacing a row for the same address) to
  the form; in the tab it opens the connection's form with the row
  added. Either way the user saves.
- Fix round (seen on screen): Test Connection tries the form as it
  stands - Add a Translation's row, unsaved, is what gets tested (it
  tried the saved profile, for every NoSQL kind: BUG-0104); and in the
  tab's connect error **Try Again** and **Add a Translation for …** are
  one wrapping row of standard buttons.

## Elasticsearch / OpenSearch (depth phase M, 2026-12-03)

`kind = "elasticsearch"` opens in this activity in a **Search** tab of
its own shape - indices, mappings, a Query DSL editor, aliases and
lifecycle - rather than through `DocStore`. Its design, with the
connection, the Logs source and Kibana, is
[`docs/tools/elk.md`](elk.md). The Search tab is built (FEAT-0169,
2026-12-04: `tool_nosql::search` and `search_ui`, with `KINDS` listing
the kind and the sidebar and the dashboard offering Add Elasticsearch);
it reads and never writes, so the guards of §12 have nothing to lock in
it. Its browse column lists Kibana's saved objects and its toolbar has
Open in Kibana where the profile names a Kibana URL (FEAT-0170,
2026-12-04; elk.md §7). The dashboard's card for an Elasticsearch
profile shows the cluster's health, asked once per showing and on
Refresh Health (FEAT-0171, 2026-12-04; elk.md §8).

## Addendum (2026-12-29): large results (BUG-0218)

The documents of a run are shared, not copied, and what the Table, Tree and
JSON views show of them is worked out once for each run. The JSON view and
the CQL console draw only the lines on screen.

## Addendum (2026-12-29): compare two documents (FEAT-0236)

**Compare** beside the open document's Save puts it, as it stands in its
editor, beside another: any document of the results on screen, or one
that is pasted. Fields are compared by path, so the order of keys is no
difference; the table is the API Client's (`hs_ui::diffview`). It reads
nothing from the server and writes nothing. Pasted text is compared once
it is complete JSON. `nosql.compare` (Ctrl+Alt+Shift+F8) opens it.
