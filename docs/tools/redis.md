# Tool spec — Redis cache viewer

**Crate:** `tool-redis` · **Priority:** P0 (core), P1 (dashboard, streams, pub/sub) · **Status:** implemented 2026-10-16 (P0; see §11)

## 1. Purpose

Let developers, DBAs and SREs see what is actually in a Redis instance — keys,
values, TTLs, memory — and operate on it safely, without pasting `KEYS *` into
a production console. Covers Redis 6/7, Valkey, KeyDB, and any RESP-compatible
server (Dragonfly, Garnet) on a best-effort basis.

## 2. User stories

- As a developer I open the `staging` Redis, type `session:` and see the keys
  grouped by the next segment, click one and read the JSON inside with a TTL
  countdown.
- As a tester I delete every `cart:test-*` key before a run, with a dry-run
  count first.
- As an SRE I watch hit rate and memory on the dashboard while a deploy rolls,
  and find the three biggest keys.
- As an integration engineer I subscribe to `events.*` and watch messages
  arrive while I trigger a webhook from the API tab.

## 3. Layout

```
┌ sidebar ───────────────┬ main ──────────────────────────────────────────────────────┐
│ ● cache — staging   ▾  │ [ Keys ] [ Console ] [ Pub/Sub ] [ Info ]      db 0 ▾  ⟳    │
│ db: 0 (12,480 keys) ▾  │ ┌ user:1042:profile ─────────────────────────── string ─┐ │
│ 🔍 session:*            │ │ TTL 00:14:52 ⏱  ·  142 B  ·  encoding embstr  ·  idle 3s│ │
│ ▸ cart (1,201)          │ │ view: JSON ▾        [Edit] [Rename] [Set TTL] [Delete]│ │
│ ▾ session (8,990)       │ │ {                                                      │ │
│   ▸ 1042 (3)            │ │   "name": "Ada",                                       │ │
│     ● profile    string │ │   "plan": "pro",                                       │ │
│     ● tokens     set    │ │   "lastSeen": 1760102400                               │ │
│     ● history    list   │ │ }                                                      │ │
│ ▸ ratelimit (2,289)     │ └────────────────────────────────────────────────────────┘ │
│                         │ ┌ hash: cart:77 ───────── 24 fields ─ page 1/1 ─ 🔍 ──────┐ │
│ [+ New key]             │ │ field          │ value                        │ actions │ │
│                         │ │ sku:A1         │ 2                            │ ✎ ✕     │ │
└─────────────────────────┴────────────────────────────────────────────────────────────┘
```

- **Sidebar**: the connection list and nothing else — a header with an add
  button, a row per `redis` profile, and a note when there are none, the
  same as the SSH, S3 and database sidebars. Clicking a connection focuses
  the tab bound to it, or opens one: a connection has at most one tab.
- **Tab**: the database selector with key counts
  (`INFO keyspace`), pattern box, lazy key tree built with `SCAN` (never
  `KEYS`) grouped by delimiter (`:` default, configurable), type badges,
  "load more" nodes beyond the page size.
- **Main**: tabs for Keys (value viewer/editor for the selected key), Console,
  Pub/Sub, Info. Each tab in the strip is one connection; the main area
  sub-tabs are internal.

## 4. Key tree

- `SCAN cursor MATCH pattern COUNT 500` on a background job; results stream
  into the tree; a cancel button stops long scans. Cluster mode scans each
  master node. A scan stops at 200,000 keys and says so over the tree: a
  filter finds the others. Closing the tab ends its scan, its big-key
  search and its subscriptions (BUG-0215).
- The tree's rows are worked out when the keys, their types or the open
  groups change, and only those on screen are drawn (BUG-0216).
- Grouping is purely client-side on the delimiter; a group node shows the count
  of children discovered so far and a ≈ sign when the scan is incomplete.
- Flat list mode toggles grouping off. Sorting: name, type, TTL, size (size
  requires `MEMORY USAGE` sampling, opt-in).
- Context menu: open, copy key, rename, duplicate, set TTL, persist, delete,
  "delete all under this prefix…" (dry run → count → confirm by typing the
  prefix), "look up in DB tool" when the key looks like an id.

## 5. Value viewers and editors

| Type | Viewer | Editor |
|---|---|---|
| string | auto-detect JSON / text / number / hex / MessagePack / gzip-then-JSON; pretty JSON on `hs-editor` read-only with fold | `hs-editor` with validation for JSON; `SET` with `KEEPTTL` |
| hash | `DataTable` field/value, paged with `HSCAN`, filter | inline edit `HSET`, add, delete field |
| list | `DataTable` index/value, `LRANGE` paging from head or tail | push left/right, set index, remove by value, trim |
| set | `SSCAN` table | add, remove |
| zset | `ZSCAN` / `ZRANGE … WITHSCORES` table, score sort | add with score, update score, remove, range delete |
| stream | entries table (id, fields), consumer groups panel (pending, lag), `XRANGE` paging | `XADD`, `XACK`, `XDEL`, create group (P1) |
| HyperLogLog | `PFCOUNT` | `PFADD` |
| bitmap | `BITCOUNT`, bit viewer for small values | `SETBIT` |
| JSON (RedisJSON) | path tree | `JSON.SET` at path (P1) |

Every viewer shows: TTL with live countdown (pulled every 5 s, decremented
locally), `MEMORY USAGE`, `OBJECT ENCODING`, `OBJECT IDLETIME`, length/cardinality.
Values over 1 MB load the first 256 KB with a "load full" button.

## 6. Console

- Input line with completion from the `COMMAND DOCS` catalogue (cached per
  server version), argument hints, history (↑/↓, Ctrl+R search), multi-line
  paste runs sequentially.
- Output rendered per RESP type (arrays as tables, maps as key/value, errors
  red). "Open as key" on any string that is an existing key.
- Guards: `FLUSHALL`, `FLUSHDB`, `KEYS`, `EVAL`, `EVALSHA`, `FCALL`, `DEBUG`, `SHUTDOWN`, `CONFIG SET`
  require confirmation, and on a protected environment the confirmation asks
  for the environment's name to be typed. `MONITOR` is allowed with a warning
  banner and a stop button.
- **Allow Writes asks first** (CR-0111). On a protected environment the
  toolbar's unlock opens a question that names the environment and says
  what it allows. Only its **Allow Writes** unlocks the tab; Cancel leaves
  it read-only. A question still open when the tab's environment changes
  is dropped, because it named another one, and the question is drawn
  whatever the connection's state, as the button is. A read-only profile
  has no unlock.

## 7. Pub/Sub (P1)

Subscribe to channels and patterns (`PSUBSCRIBE`), see messages with time and
channel in a live table with pause and filter; publish form; sharded pub/sub
for cluster.

## 8. Info dashboard (P1)

Refreshes every 2 s (configurable): memory used/peak/fragmentation, clients,
ops/sec, hit/miss ratio, evicted/expired keys, keyspace per db, replication
role and lag, persistence (RDB/AOF status), uptime, version. `SLOWLOG GET` and
`CLIENT LIST` tables with kill-client action (guarded). Small sparklines keep
the last 5 minutes.

## 9. Connections

`kind = "redis"` profile: host, port, user/ACL, password (SecretRef), db, TLS
(CA, client cert), mode `standalone | sentinel { master_name, nodes } | cluster
{ nodes }`, SSH tunnel, read-only flag, protected via environment. Import from
a `redis://` / `rediss://` URI.

### 9a. Valkey (2026-10-24)

`kind = "valkey"` is the same tool. Valkey is a fork of Redis that speaks
the same protocol, so one driver serves both and
`connections::REDIS_KINDS` is the list every call site asks rather than
keeping its own. The kind exists for **discoverability**: someone
running Valkey should find it by name when adding a connection instead
of having to know it is "a Redis".

A Valkey profile carries the same `[redis]` table rather than one of its
own — the fields are identical, so a second table would be the same
reader twice, and switching a profile between the kinds keeps its
settings instead of silently losing them.

Two places the difference is real and is honoured:

- **The version.** Valkey reports *both* `valkey_version` (what it is)
  and `redis_version` (what it claims compatibility with): 8.1.10
  reports 7.2.4. Showing the compatibility number beside the name
  "Valkey" states a version the server does not have, so the flavour
  decides which field is read.
- **The name.** `RedisFields::label_for(kind)` writes "Valkey ·
  host:port/db", because a Valkey connection describing itself as a
  Redis defeats the point of the kind.

Import also accepts `valkey://` and `valkeys://`, which Valkey's own
tooling writes.

Verified against Valkey 8.1.10: the whole `tests/live.rs` suite — every
type round-tripping and SCAN paging — passes against it unchanged.

## 10. Implementation notes

- `redis` crate with `tokio-comp`, `tls-rustls`, `cluster-async`, `sentinel`
  features; one multiplexed connection per tab for commands plus a dedicated
  connection for pub/sub and for `MONITOR`.
- All scans and pagers are Jobs with cancel tokens.
- Delimiter grouping is a pure function with unit tests (`a:b:c`, trailing
  delimiter, empty segment, Unicode).
- Bulk delete uses `SCAN` + `UNLINK` in batches of 500 with a progress Job and
  a dry-run pass first.
- Key tree and value viewers share `hs-ui::Tree`/`DataTable`; JSON view uses
  `hs-editor` read-only mode.

## 11. Keyboard

| Shortcut | Action |
|---|---|
| Ctrl+K | focus pattern box |
| F5 | rescan / refresh value |
| Ctrl+E | edit value |
| Delete | delete key (confirm) |
| Ctrl+Shift+T | set TTL |
| Ctrl+` | focus console |
| Ctrl+Enter | run console command |

## 12. Open questions

- Should `tool-redis` also serve Memcached (text protocol, far simpler)? A
  separate tiny `tool-memcached` is probably cleaner. Deferred.
- RedisJSON / RediSearch module support depth. Start with detection and raw
  commands.

## 11. What is implemented (2026-10-16)

The P0 core of this spec is in `tool-redis` and exercised against a live
server (`HS_REDIS=127.0.0.1:6379 cargo test -p tool-redis --test live`):

- **Connection** (§9): standalone, TLS with an optional private CA, ACL user
  and password from the vault, SSH tunnel, read-only flag, `redis://` and
  `rediss://` import. Sentinel and cluster are stored by the form and refused
  by the session with a clear message; neither opens a connection yet.
- **Connections list** (§3): the sidebar lists every `redis` profile with
  the open one highlighted, through the shared sidebar header that SSH, S3
  and the database tool use; the key list and the value sit in the tab.
- **Key tree** (§4): `SCAN` on a background job with a cancel button, grouped
  on the profile's separator, type badges from a pipelined `TYPE`, counts per
  group, the context menu (open, copy, rename, set TTL, delete, delete all
  under a prefix with a count first). Sorting by size and `MEMORY USAGE`
  sampling across the tree are not there; the open key shows its own memory.
- **Viewers and editors** (§5): string (JSON, number, text and binary
  detected, gzip expanded, pretty JSON that keeps key order, a hex dump for
  bytes, the first 256 kB of a large value with **Load the Whole Value**),
  hash, list, set and sorted set as paged tables with add, edit and remove,
  and streams as a read-only entry table with `XDEL`. RedisJSON, HyperLogLog
  and bitmap viewers, and stream consumer groups, are not written yet.
- **Console** (§6): `redis-cli` argument splitting (quotes, `\xhh`), replies
  rendered per RESP type, history on ↑/↓, and the guards — a read-only
  profile or a protected environment refuses anything that writes, and
  `FLUSHALL`, `KEYS`, `CONFIG SET`, `MONITOR` and the rest ask first, typing
  the environment name on a protected one. Completion from `COMMAND DOCS` is
  not there yet.
- **Info** (§8): `INFO` parsed into its sections as tables, refreshed on
  demand. The live dashboard with sparklines, `SLOWLOG` and `CLIENT LIST`
  is still to do, and so is Pub/Sub (§7).

## Addendum (2026-10-17): the AI assistant

Redis has the shared review-only assistant (ADR-019), in the same column
every other tool uses and behind the same hard-right button.

- **What it is told**: the connection and server version, the database and
  key pattern, the key that is open (type, TTL, encoding, size) and the
  last console command with its first 20 lines of output. What is on
  screen, nothing more — never the whole keyspace and never a value the
  user has not opened.
- **Review only.** A command it writes can be **inserted** into the
  console's input, where the user presses Enter; the assistant never runs
  anything itself, and the console's own guards (the dialog for a
  destructive command) still apply because the command goes through them.
- Quick actions: Explain This Key, Suggest a Command, Memory and Keyspace.
- `redis.ai` in the palette toggles it, and Read Aloud can read its last
  answer.

## Depth, phase A (2026-10-30)

The depth programme's first phase (`docs/10-depth-programme.md`)
delivered §7 and §8 and three things the spec had not named:

- **Info dashboard** (`depth::info_dashboard`): `runner::parse_sample`
  reads one `Sample` out of every `INFO everything`; the runner keeps
  150 of them (`Shared::samples`, five minutes at one every two
  seconds) and the Info tab asks for a new one every two seconds while
  it is on screen (`Shared::info_at`). Cards for memory, clients,
  ops/s, hit rate, keys and uptime; sparklines of ops, memory and
  clients; peak, fragmentation, role (with replica count), persistence
  (AOF + RDB / RDB), evicted and expired. The raw sections fold under
  **All Sections**. A refresh is a `Cmd::RefreshInfo`, never a second
  connection.
- **Tools** tab (`depth::tools_tab`): **Slowlog** (`SLOWLOG GET 128`,
  `client::parse_slowlog`), **Client List** (`CLIENT LIST`,
  `client::parse_client_list`; **Kill** opens `Popup::Kill`, runs
  `CLIENT KILL ID` and is refused on read-only / protected), **Big
  Keys** (`runner::big_keys`: SCAN pages with one `MEMORY USAGE ...
  SAMPLES 0` pipeline per page, the top N kept, then `key_info` for
  those only; `Shared::bigkeys_stop` cancels at the next page; a row
  opens the key) and **Bulk Ops** (`Cmd::BulkPreview` runs
  `count_prefix` capped at 10 000; `Popup::Bulk` confirms, typed-back
  pattern on a protected environment; `Cmd::Bulk` deletes, `EXPIRE`s or
  `PERSIST`s in pipelines, or renames by swapping the pattern's literal
  prefix - `runner::rename_pairs`; the tree is fixed up afterwards).
- **Pub/Sub** tab (`depth::pubsub_tab`): `Session::pubsub` opens a
  second connection from the kept `redis::Client` (a subscribed
  connection can do nothing else); `runner::subscribe` reads it on its
  own task until the UI drops the `oneshot` stop handle; messages are
  kept to the last 2 000. Publish is a plain `PUBLISH` on the session,
  guarded like every write.
- **Streams** tab (`depth::streams_tab`): `Session::stream_view` runs
  `XINFO STREAM`, `XINFO GROUPS` and `XREVRANGE ... COUNT n` (shown
  oldest first); the picker lists the stream keys the scan found
  (`KeyTree::keys_with_kind`), or a key is typed.

Verified 2026-10-30 against Redis 8.6.3 in WSL (the live test
`the_depth_helpers_answer_against_a_server` and on screen). Not done:
pause / filter in the Pub/Sub table and sharded Pub/Sub (§7), the
configurable refresh period and replication lag (§8), `XPENDING` per
consumer (groups show their pending count).

## Dashboard (2026-10-29)

The activity's home tab wears the shape every activity now shares
(`hs_ui::dashboard::saved_dashboard`): a band with the activity's
mark, name and subtitle; the figures in equal rounded boxes;
**Start Here** with its first moves; **Saved Connections** - every server over its `host:port / db`;
and the shared **Open Here** grid, each section ruled apart.

## Addendum (2026-11-05): the spacing pass (CR-0031)

Every gap in the work pane is `hs_ui::form::PANE_GAP` (8 px), the one
number the Redis, S3 and Queue panes now share: under the toolbar before
the Database row, between the Database row and the filter row, between
the filter row and the key list, under the value pane's header rule
before its action buttons (which take the toolbar's padding), between
those buttons and the collection table, and in Pub/Sub, Streams and
Tools between every row and the content under it. The key filter row
puts **Scan** and **New Key** with their words beside the field, at the
field's height, with air before the window's edge. In Tools, **Client
List** and **Big Keys** are `DataTable`s like every other list (sortable,
filterable, Copy Row); a client is killed by selecting its row and
pressing **Kill Client**, and a big key still opens on a click. The Bulk
Ops preview sits in a `form::scroll_well`.

## Addendum (2026-11-05): folders first in the key list (CR-0037)

`KeyTree::rows` lists a node's groups before its bare keys, each set in
name order - one stable partition of the already-ordered map, not a sort
per frame - so a database of mixed `app:*` prefixes and bare keys reads as
folders, then files, like every other list in the app.

## Addendum (2026-11-07): the Slow Log table, a hideable key list (CR-0092, CR-0091)

Tools → **Slow Log** is a `DataTable` (Id, Time, Duration, Command,
Client) with the clicked entry's detail - its duration in microseconds
and the whole command - under it, and loading, empty and error states.
The Duration cell wears the shared log-level colours through
`DataTable::show_coloured` and `slow_level`: under 10 ms DEBUG, under
100 ms INFO, under 1 s WARN, otherwise ERROR (owner's thresholds,
2026-11-07). Only that cell is coloured.

The Keys tab's key list is a resizable column that can be hidden from
the toolbar's first item (palette **Redis: Toggle Key Column**).

## Addendum (2026-12-29): what Compare Environments reads (FEAT-0233)

`compare::Keys` reads the names and types of the first 20,000 keys of the
connection's database, with `SCAN` and `TYPE`. A scan that stopped there says
so, and a key missing on that side is Not Known. No value is read.

## Addendum (2026-12-29): watch a key (FEAT-0237)

**Watch** beside the open key's buttons reads the key again every 1, 2
(the default), 5, 10 or 30 seconds: its type, its TTL and the first page
of its value.

- A line under the buttons says when it last changed and how many fields,
  members or entries were changed, added and removed; the rows of a
  collection that changed are coloured (green for added, amber for
  changed). A string is shown as a comparison, before and now.
- Fields are matched by name and members by value, so the order a server
  returns them in is no change. Of a key larger than one page only the
  first page is watched, and nothing is said to be removed from it.
- One read is out at a time. Nothing is read while the tab is not in
  front, while a value is being edited or a dialog is open. Opening
  another key starts afresh; a failed read stops the watch and says why.
- It only reads, so it runs on a protected environment too.
- `redis.watch` (Ctrl+Alt+Shift+Z) turns it on and off.
