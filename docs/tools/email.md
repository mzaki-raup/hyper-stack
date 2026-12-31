# Tool spec — Email

**Status:** built (FEAT-0148 to FEAT-0152), the gate open · **Last updated:** 2026-12-05 · **Phase:** S
(`docs/10-depth-programme.md`) · **Decisions:** ADR-038

## 1. Purpose

Read the test email a local **SMTP catcher** is holding - the sign-up
confirmation, the password reset, the nightly report an application just
"sent" in development - without leaving HyperStack: one tab per server,
the messages listed and searched, the picked one read beside the list
with its text, its HTML, its headers, its source and its attachments.

Five products, behind one provider trait: **Mailpit**, **MailCatcher**,
**MailHog**, **smtp4dev** and **Inbucket**. Each speaks its own HTTP API;
what they share is small (§4.1), and what only some of them have is a
capability the tab draws disabled, with the reason, where a server lacks
it.

It is **not** a mail client. It does not read a real mailbox (IMAP, POP3,
Exchange, Gmail), it does not compose or send mail, and it never relays a
caught message to a real SMTP server (§6). What it may change on a server
is narrow: delete messages and mark them read or unread.

## 2. User stories

- As a developer, I want the email my app just sent to show up beside my
  code, so that I can check its subject, its recipients and its link
  without switching to the catcher's web page.
- As a tester, I want to search the caught mail by recipient or subject,
  so that I can find the one message a test run produced.
- As a developer, I want a message's text, its HTML source and the links
  in it, so that I can copy a confirmation link or see why a template
  rendered wrongly.
- As a developer, I want the real rendering one click away, so that I can
  see the message as a mail client would.
- As a tester, I want to clear the catcher before a run, so that the next
  messages are the run's own.
- As anyone, I want new mail to appear by itself while I watch a flow.

## 3. Layout

### 3.1 Dashboard (the permanent home tab)

Through `hs_ui::dashboard`, like the other activities: the band; the
summaries *Servers*, *Messages*, *Unread*, *Open Tabs* (the two middle
figures from the servers open in tabs, and *Unread* only from servers
that keep a read flag); **Start Here** with **Add Mail Server**; **Saved
Servers** (a grid, each with its product's mark); **Open Here**.

### 3.2 Sidebar

The saved servers, one list, each row its product's real mark (CR-0079;
a glyph in the product's colour for a product with no logo), its name
and its address; the grip to reorder; right-click Open, Edit, Delete
(confirmed, CR-0067).

### 3.3 A tab per server

```
┌ header band: [Mailpit mark] Local Mail · Mailpit 1.34.1 · http://127.0.0.1:8025 · 42 messages ┐
│ [⇤ List] [⟳ Refresh] [◉ Live] [🗑 Delete] [🧹 Delete All] [✓ Mark Read]            [✦ AI] │
├───────────────────────────────────────────┬──────────────────────────────────────────────────┤
│ [Search…                              ]   │ Message                                          │
│ ● From           Subject        Received  │ ──────────────────────────────────────────────── │
│ ● app@shop.test  Reset your pa… 10:42     │ ✉ Reset your password                            │
│   app@shop.test  Welcome, Ana   10:40  📎 │ ──────────────────────────────────────────────── │
│   cron@shop.test Nightly report 03:00  📎 │ From  app@shop.test     To  ana@example.test     │
│                                           │ [Text] [HTML] [Headers] [Raw] [Attachments (1)]  │
│ 42 messages · 1 unread                    │ Hello Ana, use the link below to …               │
│                                           │ [↗ Open in Browser] [⤓ Save .eml] [⧉ Copy Link…] │
└───────────────────────────────────────────┴──────────────────────────────────────────────────┘
```

- **Header band** (`hs_core::tool::ToolHeader`): the product's mark and
  colour, the server's name, the product and its version where the server
  tells it, its address and its message count. The same mark as the tab
  and the sidebar row (owner, 2026-11-06).
- **Toolbar** (main size): the **List** toggle first (CR-0073: it shows
  and hides the list column), then **Refresh**, **Live**, **Delete**,
  **Delete All**, **Mark Read** / **Mark Unread**; the AI assistant hard
  right through `toolbar::hard_right`. A verb the server cannot do is
  drawn disabled with the reason as its tooltip, never left out.
- **The list** (left, resizable, hideable): a search field, then a
  `DataTable` - the unread mark and the attachment mark first, where a
  narrow column still shows them, then Subject (the widest, what a reader
  scans by), From, Received, Size and To (the screen check of FEAT-0149:
  beside the message column, Subject behind From and To showed six
  letters) - newest first, with the status line under it (count
  and unread). A server with **mailboxes** (smtp4dev, Inbucket) has a
  `form::pick_field` for the mailbox above the search field (§4.2).
  The column opens at six tenths of the pane (420 px at least, and never
  past the cap) and can be dragged from 360 px up to the width that
  still leaves the message column room for its five sub-tabs with their
  labels (`message::min_width`, the rule of CR-0069); at the smallest
  window that cap is what sets its width, and the table's columns that
  no longer fit are reached by the `DataTable`'s own sideways scroll. A
  pane too narrow for
  both columns keeps the list's width apart, so the narrower first frame
  of a start-up does not set the width a restored tab keeps (BUG-0124).
- **The message** (right, beside the list, where long content has room -
  owner, 2026-11-07): the structured header (the heading, a rule, the
  subject led by a coloured envelope, a rule), the header facts in a
  `form::detail_table` (From, To, Cc, Bcc, Reply-To, Date, Size, Tags
  where the server has them), then the sub-tabs of §4.3 and the action
  row. Nothing picked says so ("Pick a message to read it here.").
  The action row wraps inside the column, each button whole, and the
  body above it gives up the height the row then takes, so its last row
  never sits on the pane's bottom edge. The HTML sub-tab scrolls in the
  body's room when its preview, links and source do not fit a short
  pane, rather than push the action row off it (BUG-0124).
- `hs_ui::env_banner` and the 2 px frame when the server's environment is
  protected; every write verb is then refused until Allow Writes (§6).

### 3.4 Settings → Email

The saved servers listed left and the form right, like Settings →
Tracker (§5). Below the list, the activity's settings: **Live Refresh
Every** (seconds, default 5), **Messages per Page** (default 50), and
**Largest Attachment Previewed** (default 5 MB).

### 3.5 Every screen keeps the layout standard

`.claude/rules/ui.md`'s *Layout and controls standard* applies to each
screen here, with the *Checking a screen* list before a screen is
reported done.

## 4. The sections

### 4.1 The provider trait

`MailProvider` is what every product answers to. The common part - what
all five can do, read from their own documentation and source on
2026-12-01 - is the trait's required half:

| All five can | Notes |
|---|---|
| list messages | sender, recipients, subject, received date, size |
| read one | its text body, its HTML body, its attachments |
| give the raw source | the `.eml` |
| download an attachment | by part |
| delete one, delete all | |
| tell new mail has arrived | a push channel each; this activity polls first (§4.5) |

The rest is a **capability** (`Caps`), asked of the provider and drawn
from it:

| Capability | Mailpit | MailCatcher | MailHog | smtp4dev | Inbucket |
|---|---|---|---|---|---|
| Server-side paging | yes | no (all, oldest first) | yes (v2) | yes | no |
| Server-side search | yes, with a query syntax | no | from / to / containing | yes, terms | no |
| Read flag | read and unread | no | no | read only | seen only |
| Parsed Cc and Bcc | yes | no | no (from headers) | yes | no (from headers) |
| Tags | yes | no | no | no | no |
| Mailboxes | no | no | no | listed by the server | named by the user |
| Version from the API | `/api/v1/info` | no | no | `/api/Version` | `/serve/status` (seen 2026-12-04) |
| A rendered-HTML address | `/view/{id}.html` | `/messages/{id}.html` | no | no: `/api/Messages/{id}/html` is served as `text/plain` (seen 2026-12-04) | `/serve/mailbox/{name}/{id}/html` (confirmed 2026-12-04) |

Where a server has no search or no paging, the tab searches and pages
what it listed, in memory, and says the search is local. Where it has no
read flag, the unread mark and its two verbs are not drawn disabled one
by one: the column is left out and the verbs are disabled with one
reason.

A provider reads its product's version where there is one and gates on
it; a missing or differently-shaped answer is a version fact, not an
error, as in `analytics.md` §8.3.

### 4.2 The list

- **Paging:** *Messages per Page* at a time, with the shared paging row;
  MailCatcher and Inbucket give everything at once and are paged here,
  capped at 5,000 messages with a note saying so.
- **Search:** the field's text goes to the server where it searches
  (Mailpit's own syntax - `from:`, `to:`, `subject:`, `is:unread`,
  `has:attachment`, `before:`, `after:` - passed through as typed, with
  the syntax in the field's tooltip), and is a local match over sender,
  recipients and subject elsewhere.
- **Mailboxes:** smtp4dev's are listed by the server and picked; an
  Inbucket server cannot list its mailboxes, so the connection carries
  the mailbox names to watch (§5) and the picker offers those, typed or
  chosen.
- **Selection:** a click reads a message; Ctrl and Shift select several
  for Delete and Mark Read. The list is keyboard-navigable; Delete is the
  list's own key.
- **States:** empty ("No mail caught yet."), loading and error through
  the shared helpers; an empty table shows its header and the hint
  (CR-0061).

### 4.3 The message

Sub-tabs, each keeping its own state:

- **Text** - the message's text part, in a `form::well`, selectable.
  With no text part, the HTML part with its tags stripped, and a note
  saying the text is derived.
- **HTML** - HyperStack draws no HTML layout itself, so this tab shows
  three things: a **sanitised preview** - the text, tags stripped and no
  script, with the message's **pictures where the sender put them**
  (FEAT-0178) - the **links** the message holds (each with Copy and
  Open in Browser), and the **source** in the read-only editor with HTML
  colours. With no HTML part the tab says so.
  - A picture embedded in the message shows at once: a `cid:` one is
    the inline part with that Content-ID, read from the server like an
    attachment's preview (one part at a time); a `data:image/…;base64`
    one is decoded in place. A `cid:` no part answers says so by its
    alt text.
  - A **remote** picture (an `http(s)` address) is not fetched. The
    preview says the message has pictures from the web and why they wait,
    and shows each as a stand-in with its alt text, until **Load Remote
    Images** is pressed. That loads them for this message only, as a
    cancellable Job, each capped at *Largest Attachment Previewed*; it is
    off again for every message opened, and never remembered.
- **Headers** - a `DataTable` of name and value, filterable.
- **Raw** - the `.eml` source in the read-only editor.
- **Attachments** - a `DataTable` (name, type, size, inline or attached)
  with **Save** through the shared download dialog and a preview for
  images under *Largest Attachment Previewed*; an empty one says "This
  message has no attachments."

The action row: **Open in Browser** - the server's own rendering of the
message (§4.1's rendered-HTML address) in the Browser activity, through
an `OpenRequest`; disabled with the reason on a server that has no such
address. Its tooltip says the page loads the message's remote images,
which the preview here never does. **Save .eml**, **Copy Link** (the
picked link), **Copy Message ID**.

Opening a message marks it read where the server keeps the flag. Mailpit
does that itself on the read; for smtp4dev and Inbucket the tab sends it.

### 4.4 Reading every product's mail the same way

MailHog returns a message as headers and an undecoded MIME body, and
every product's raw source is MIME: one decoder (§8.2) turns either into
the same `Message` - headers, text, HTML, attachments with their content
ids. A provider whose API already gives the parts uses them; MailHog's
goes through the decoder. A message that will not decode is shown by its
headers and its raw source, with the reason.

### 4.5 Live

**Live** re-lists the first page every *Live Refresh Every* seconds
while the tab is in front, and adds what is new at the top without
moving the selection. Polling is the first implementation on purpose:
the five push channels are five wire formats (two websockets with their
own event shapes, an EventSource, a SignalR hub, and one its vendor
calls unofficial), and a poll of one list call does the same job. A push
channel per provider is §4.7.

### 4.6 What every screen has

Refresh (`F5`), the loading and error states, and the AI assistant. The
assistant's context is the server's product and counts and the picked
message's **header facts only** - sender, recipients, subject, date,
sizes. A body is shared only while the message's **Share Body with AI**
toggle is on; it is off for every message when it is opened and is never
remembered (§6). Its prompt buttons (docs/04 §9.2) are **Summarise**,
**Draft a Reply**, **Check Before Sending** and **Review the HTML**
(FEAT-0179).

### 4.7 Later (not specified further now)

Push updates per provider instead of the poll. Mailpit's extras: tags,
the HTML compatibility check, the link check, the spam check, and its
chaos settings. smtp4dev's sessions and its IMAP folders. **Release**
(relay a caught message to a real SMTP server) and **Send Test Email**
were considered and left out by the owner's choice of scope (§10); they
would be their own items, behind typed confirmations.

## 5. Connections and credentials

Connection kinds `mailpit`, `mailcatcher`, `mailhog`, `smtp4dev` and
`inbucket` in `hs_core::connections` (an `EMAIL_KINDS` list with
`is_email_kind`, as the other activities have), each added with its
provider's item. The form, in Settings → Email:

- **Name**, **Kind**, **URL** (the server's HTTP address, with its web
  root where it has one), **Environment** (optional).
- **Credential** through `hs_core::service_auth`: **None** (the default:
  a catcher on localhost usually has none), **Username and Password**
  (basic auth - Mailpit, MailHog and smtp4dev have it), **Token** and
  **API Key** with its header name (for a catcher behind a gateway). The
  form shows only the chosen kind's fields; the secret is a
  `secret:<ulid>` in the vault; **Use Saved Credential** (FEAT-0125).
- **Verify TLS** and **CA File** (`hs_core::service_http::Tls`).
- **Mailboxes** (Inbucket only): the mailbox names to watch, since the
  server cannot list them.
- **Test Connection**: the product and, where the server tells it, the
  version; a server that answers as another product says which one it
  looks like.

## 6. Guards

- **What it may change:** delete messages and mark them read or unread
  (owner, 2026-12-01). Nothing else is offered.
- **Delete** asks first, naming the message or the count. **Delete All**
  takes a typed confirmation (the server's name) and says the mail
  cannot be brought back. Mark Read and Mark Unread are not confirmed:
  they are undone by the other.
- **Protected environments:** a server whose environment is protected is
  read-only until Allow Writes is set for the tab; Delete, Delete All
  and the mark verbs are refused before that, with the reason. Reading a
  message in Mailpit marks it read on the server by Mailpit's own
  design; the tab says so once on a protected server rather than
  pretending the read is free of effect. The guard follows the
  environment, it is not fixed when the tab connects: a tab that was
  open before the active environment was switched to a protected one,
  or that was restored at start, is read-only from the frame the
  environment is; and Allow Writes is given for the environment it
  named, so a switch to another protected one locks the tab again
  (BUG-0106).
- **It never sends mail.** No release, no relay, no compose, no reply:
  a catcher exists so that test mail goes nowhere, and one wrong click
  on Release delivers it to real people.
- **Mail is private, and often holds a secret.** A caught message can
  carry a reset link, a one-time code or a token. So:
  - a body, a subject, a recipient and a link are **never written to a
    log** - a log line names a message by its id and a count;
  - nothing of a message is cached on disk: the list and the picked
    message live in memory and go when the tab closes; an attachment or
    an `.eml` is written only where the user saves it;
  - the AI context carries header facts only, and a body only while
    **Share Body with AI** is on for that message (§4.6);
  - the preview never runs a script, and never fetches a remote image
    unless the user presses **Load Remote Images** for that message
    (FEAT-0178): reading a message tells no tracking server it was read
    until the user chooses to. The choice is per message and never
    remembered, and the Job's log names no address.
- **The server's password** is a `secret:<ulid>`; it is never put in a
  URL, so **Open in Browser** on a server with basic auth is answered by
  the Browser's own sign-in prompt.
- **Portability:** the activity stores its connections and settings
  under `HyperStackData/` and nothing else.

## 7. Work and progress

- Every call runs on the tokio runtime through `hs_core::service_http`;
  results reach the UI through bounded channels drained at frame start;
  nothing blocks the UI thread.
- **Jobs** with progress and cancel: Delete All, a delete of many
  selected messages, and an attachment or `.eml` download; cancel stops
  the request.
- A message is fetched when it is picked, and its raw source and each
  attachment only when their tab or their Save asks.
- Bounds, in Settings (§3.4): the page size, the live interval, the
  largest attachment previewed; and 5,000 messages listed from a server
  that cannot page.
- The list's rows and a message's parsed parts are built when they
  arrive, not per frame.

## 8. Implementation notes

### 8.1 Crate and files

`crates/tools/tool-email/` (`EmailFactory`, descriptor id `email`,
category Infra like Queue, rail after Queue):

```
provider.rs             MailProvider, Caps, ServerInfo, Summary, Message, Attachment
provider/mailpit.rs     /api/v1
provider/mailcatcher.rs the unversioned API
provider/mailhog.rs     /api/v1 and /api/v2
provider/smtp4dev.rs    /api
provider/inbucket.rs    /api/v1, per mailbox
mime.rs                 one decoder for raw source and MailHog's bodies
profile.rs              the connection's fields into a provider's config
runner.rs               the tab's session task
ui/{mod,tab,dashboard,sidebar,list,message}.rs
```

Depends on `hs-core`, `hs-ui` and `hs-editor` (the read-only editor for
the HTML source and the raw source); **no other tool crate**. **Open in
Browser** goes through `Services` and `OpenRequest`.

### 8.2 Shared pieces reused, and what is added

`hs_core::connections`, `hs_core::service_auth`, `hs_core::service_http`
(with its `Tls`), `hs_core::jobs`, `hs_core::runtime`,
`hs_core::download`, `hs_ui::{dashboard, table::DataTable, form,
toolbar, tabs, reorder, env_banner, ai_assistant, dialog}`.

- **Stripping tags:** the API Client's response preview already turns
  HTML into sanitised text (`strip_tags`, in `tool-api`). A tool may not
  depend on another, so the function moves to `hs-core` and both use it.
- **A MIME decoder:** the workspace has none. ADR-038 records the
  choice of a parsing crate for it, to be confirmed against `cargo deny`
  (licence and advisories) when FEAT-0151 adds it; nothing is added
  before the code that uses it.
- **The product marks:** each product's logo through `hs_ui::icons`
  (CR-0079), a coloured glyph where a product has none.

### 8.3 Version gating

Each provider reads what its server says about itself and gates on it:
Mailpit's `/api/v1/info`, smtp4dev's `/api/Version`; MailCatcher,
MailHog and Inbucket give no version over their APIs, so those are
recognised by the shape of their answers. Mailpit replaced its API
document's generator in 1.34.1, so the provider relies on the endpoints,
not on a document's address. MailHog's v2 list is used where the server
has it and its v1 list otherwise. An Inbucket older than 3.0 has no
`posix-millis` and one older than 2.0 no `seen`; each is a capability.

### 8.4 Bench

A new **`mail`** profile of the bench kit, started on demand: Mailpit
(`axllent/mailpit`), MailCatcher (`sj26/mailcatcher`), MailHog
(`mailhog/mailhog`), smtp4dev (`rnwood/smtp4dev`) and Inbucket
(`inbucket/inbucket`), each memory-capped, each on its own HTTP and SMTP
port so all five run together, and a seed script that sends the same
sample set to each over SMTP: a plain message, an HTML one with an
inline image, one with an attachment, a subject outside ASCII, one with
Cc and Bcc, and a password reset with a link. `HS_MAILPIT`,
`HS_MAILCATCHER`, `HS_MAILHOG`, `HS_SMTP4DEV` and `HS_INBUCKET` name
them for the live tests; `bench/README.md` gains their rows. No real
address and no real secret is in the seed.

### 8.5 Tests

Unit: each provider against recorded answers of its product (the list,
one message, an attachment, the version) with the fields mapped into the
shared types; the capability table of §4.1 per product; the decoder over
a plain message, an HTML one with an inline image, an attachment, an
encoded subject and a message that will not decode; local search and
paging; the guards (a write refused on a protected server until Allow
Writes; Delete All refused without its typed confirmation).

Secrets: a connection saved with a password - the data folder is grepped
afterwards (`.claude/rules/security.md`); and a test that a message's
subject, recipient, body and link reach no log line and that the AI
context holds no body until the toggle is on.

Widgets: `egui_kittest` over the list and the message - the empty, the
loading and the error state, a server with no read flag, and the
disabled verbs with their reasons.

Live: one test file per product, gated on its `HS_*` variable, against
the bench's seeded sample set.

## 9. Keyboard

| Command | Default | Palette |
|---|---|---|
| `email.refresh` | `F5` (`run.alt`) | Email: Refresh |
| `email.search` | to be chosen from the free combinations when FEAT-0148 is built | Email: Search… |
| `email.list` | — | Email: Show or Hide the List |
| `email.live` | — | Email: Live Refresh |
| `email.delete` | `Delete` (in the list) | Email: Delete Message |
| `email.delete-all` | — | Email: Delete All Messages… |
| `email.mark-read` | — | Email: Mark Read |
| `email.mark-unread` | — | Email: Mark Unread |
| `email.browser` | — | Email: Open in Browser |
| `email.save` | — | Email: Save Message as .eml… |
| `email.compare` | Ctrl+Alt+Shift+F12 | Email: Compare Message… |
| `email.width` | Ctrl+Alt+Shift+W | Email: Width View |
| `email.add` | — | Email: Add Mail Server… |
| `email.ai` | — | Email: AI Assistant |

`Delete` is handled only while the list has the keyboard, as the other
lists' own keys are. Nothing on Ctrl+C/V/X, Ctrl+Shift+V or
Shift+Insert.

## 10. Decisions (owner, 2026-12-01)

The owner asked for "Email activity where user can read email from
mailpit, mailcatcher, etc.". What the research and the owner's answers
settled:

1. **All five products** - Mailpit, MailCatcher, MailHog, smtp4dev and
   Inbucket (owner: "All five"), behind one provider trait from the
   start. Mailpit first: it has the richest API and is the most actively
   released. MailHog has had no release since 2020 and is supported
   because it is still widely installed.
2. **It may delete and mark read, and nothing more** (owner). No release
   and no sending (§6).
3. **HTML is a text preview with its pictures, with Open in Browser for
   the real rendering** (owner). HyperStack has no HTML renderer; the
   Browser activity's native web view does that job, from the server's
   own rendered-message address. The preview shows the message's
   pictures in order (owner, 2026-12-15: "All email that have image,
   please display it in the HTML tab, same with in browser"): embedded
   ones always, remote ones on a per-message click - the owner's choice
   of "Embedded + remote on click", FEAT-0178.
4. **The rail after Queue** (owner), category Infra.
5. **Polling before push** (§4.5): one list call on a timer instead of
   five wire formats. Push is a later item.
6. **No real mailboxes.** IMAP, POP3 and hosted services (Mailtrap) are
   out of scope: this activity reads catchers. Papercut-SMTP has no
   general REST API and is not a provider.
7. **A provider trait** (ADR-038), unlike ETL: five products is what a
   trait is for.

## What is implemented

Specified 2026-12-01; ledger FEAT-0148 to FEAT-0152 under task version
v0.12.0. All five are built (2026-12-04/05) as the paragraphs below say,
with all five providers live against the bench and seen on screen on
2026-12-05; the gate and part of the on-screen check (multi-select, a
protected environment, the message's Headers, Raw, saves and image
preview, the AI toggle, a narrow window) are still open. Push updates,
Mailpit's extras and smtp4dev's sessions stay as §4.7 says.

### As built (FEAT-0148, 2026-12-04)

`crates/tools/tool-email/` with `EmailFactory` (id `email`, Infra, on
the rail after Queue). `provider.rs` holds `MailProvider` with the part
this item draws - `info` and `list` - and the shared types (`ServerInfo`,
`Summary`, `Address`, `ListQuery`, `Listing`); reading a message, its
raw source, an attachment, delete and the read flag are methods the
items that draw them add (FEAT-0149, FEAT-0150). The whole capability
table of §4.1 is there now, as `Product::caps` for all five products,
tested row by row; Inbucket's rendered-HTML address reads as absent until
FEAT-0152 confirms it. `Message` and `Attachment` come with FEAT-0149,
the first code that fills them. The Mailpit provider reads
`/api/v1/info` (sent raw: a 401 or 403 fails, a 404 or an odd answer
leaves the version empty), lists with `/api/v1/messages?start=&limit=`
and searches with `/api/v1/search?query=` - the text percent-encoded
whole, so Mailpit's syntax arrives as typed - reading `messages_count`
and `messages_unread` and falling back to `total` and `unread`; the
shapes are those of Mailpit's OpenAPI document, read 2026-12-04.
Test Connection says "Mailpit 1.34.1"; a server with no version that
also refuses the list is probed for the other four products' shapes and
said to look like the one that answers. A failure is a `MailError` (refused,
closed, timed out, TLS, unreachable, 401, 403, another status with the
server's own words, not a message list, looks like another product)
worded from Fluent as "Mailpit at 127.0.0.1:8025 did not answer: …" in
the tab and in Test Connection - never with the request's URL, which
holds the search (screen check, 2026-12-04). The profile is the `[email]`
table (url, tls_verify, ca_file and the `service_auth` credential:
none, password, token, api-key - an API key with no header named is
refused in words); the client, which reads the CA file, is
built on the runtime, in the session task or inside the test. The tab's
session (`runner.rs`) is one task fed through a bounded channel, Refresh
coalesced, the answer taken once at frame start; the list's rows are
built when a page arrives, the selection follows the message's id, a
page for a query since replaced is dropped, the arrow keys, Home and End
walk the list once it has been clicked. The list is a `DataTable` (the
unread mark only where the server keeps the flag, the attachment mark -
both first since the screen check, where the attachment mark had been
past the column's edge - then From, To, Subject, Received written so
that text order is time order, Size in KB) with the status line and the paging row
(`hs_ui::table::paging`, new: the shared paging row this activity's
later providers use too). The message column beside the list shows the
picked row's facts (From, To, Cc, Bcc, Date, Size, Tags) under its
structured header until FEAT-0149 reads the message itself. Live and
the write verbs are FEAT-0150's; the toolbar has List and Refresh, and
the AI assistant hard right with the server's product and counts as its
context. `email.search` is Ctrl+Alt+Shift+E. **Not as specified:** no
product logo is vendored, so the Mailpit mark is the envelope glyph in
Mailpit's green (#00b786, from its own favicon); the dependency on
`hs-editor` waits for FEAT-0149, its first user.

### As built (FEAT-0149, 2026-12-04)

The trait gained `message`, `headers`, `raw`, `part` and
`rendered_url`; `Message` and `Attachment` are the shared types (an
attachment's part id, file name, type, Content-ID, size and whether it
is inline). Mailpit: `/api/v1/message/{id}` (which marks the message
read - the list drops its unread mark and the counts lose one at once),
`/headers` (rows of name and value, a header with two values two rows),
`/raw` and `/part/{partID}`, and `/view/{id}.html` under the server's
web root for Open in Browser, never with a credential. An image the HTML
names by `cid:` counts as inline though Mailpit lists it under
`Attachments` (seen on the bench). The message column follows the list's
pick by id; the message and its headers are read when it is picked, the
source when Raw is opened, a part when its preview is shown; everything
is laid out when it arrives. Text shows the text part in a well, or the
HTML's text with a note that it is derived; HTML shows the sanitised
preview (`hs_core::html::to_text`: each block on its own line, a
paragraph set apart by one blank line - the API Client keeps
`strip_tags`' one line), the links (`hs_core::html::links`: an `<a>`'s http, https and
mailto addresses, decoded, each once - each with Copy, Open in Browser
and a pick for Copy Link) and the source in the read-only editor;
Headers is a filterable `DataTable`; Raw the source in the read-only
editor; Attachments a `DataTable` (Name, Type, Size, Disposition) with
Save Attachment and an image preview up to Largest Attachment Previewed.
`strip_tags` moved from `tool-api` to `hs_core::html` and both use it.
The action row - Open in Browser (disabled with the reason where the
server has no page of its own or the message no HTML), Save .eml, Copy
Link, Copy Message ID, Share Body with AI - sits under the sub-tab's
content. Save .eml and Save Attachment read the bytes in a Job with
cancel (its title names no message), then the save dialog of
`hs_core::download`. The AI context (`context::ai_context`) is the
server, its counts and the picked message's header facts; its body only
while Share Body with AI is on, which is off for every message when it
is opened. Log lines name a message by its id.

### As built (FEAT-0150, 2026-12-04)

The trait gained `delete(ids)`, `delete_all()` and `mark(ids, read)`.
Mailpit's are `DELETE /api/v1/messages` with `{"IDs": [...]}` and
`PUT /api/v1/messages` with `{"IDs": [...], "Read": ...}` - and Mailpit
reads **no IDs as every message**, so `delete` and `mark` with an empty
list send nothing; only `delete_all` sends the empty body. The list
selects several messages: a click one, Ctrl+click adds or takes one out,
Shift+click a range from the row last clicked; the arrow keys likewise
(Shift to extend), Ctrl+A every row of the page, and Delete is the
list's own key while it has the keyboard (`hs_ui::table::DataTable`
gained `show_marked` for the rows drawn selected). The toolbar has Live,
Delete, Delete All…, Mark Read and Mark Unread after Refresh, each drawn
disabled with its reason as its tooltip (`guard::Guard::why_not`: the
capability table - no read flag, or a flag set only - a read-only
profile, a protected environment until Allow Writes, nothing selected),
and Allow Writes on a protected server, behind a confirmation naming the
environment, for this tab until it reconnects. Delete asks first, naming
the message's subject or the count; Delete All takes the server's name
typed back (`hs_ui::dialog::typed_confirm`) and says the mail cannot be
brought back; the mark verbs are not confirmed. Every write runs as a
Job with cancel (its title names no message), asks the guard again
before it is sent, then toasts what it did and reads the list again.
On a protected Mailpit the first message opened brings one note that
Mailpit marks it read on the read. **Live** sends the session's Refresh
(the facts and the page on screen) every *Live Refresh Every* seconds
from the tab's own frame - a tab not shown gets no frame, so it stops -
and the page's new mail lands at the top with the selection following
its messages by id. **Not as specified:** Live re-lists the page on
screen, not always the first (on a later page it keeps that page); the
list's scroll offset is kept in pixels, so new mail at the top moves the
rows under a list scrolled down.

### As built (FEAT-0151, 2026-12-04)

`mime.rs` is the one decoder (`mail-parser`, ADR-038's addendum): a raw
source becomes the same `Message` - addresses, subject (encoded words
decoded), date, the text and HTML **parts** (not the parser's
conversions), and the attachments with their part ids, Content-IDs and
whether they are inline (by disposition, or because the HTML names them
by `cid:`). A source with no header the decoder can read comes back with
`Message::undecoded` and its header rows read plainly; the column then
says why and shows the headers and the raw source. **MailCatcher**
(sj26/mailcatcher 0.11.0): `GET /messages` is the whole list, oldest
first; the tab reverses it, caps it at 5,000 (the status line says so)
and pages and searches it here (`provider/common.rs`: every word of the
search in the sender, a recipient or the subject; the status line says
"searched here"). Its sender carries the SMTP parameters (`<a@b>
size=384`) and its time is UTC without a zone. A message, its headers,
its parts and its raw text are one read of `/messages/{id}.source`, kept
for the message on screen. `/messages/{id}.html` is Open in Browser.
Delete is `DELETE /messages/{id}`, Delete All `DELETE /messages`. Its list
has no attachment count, so its rows wear no paperclip. **MailHog**
(1.0.1): `/api/v2/messages?start=&limit=` pages; a search is
`/api/v2/search?kind=from|to|containing&query=` - `from:` and `to:` in the
field pick the kind, anything else is content (the field's tooltip says
so); the mailbox's count during a search is one more `limit=1` read. A
server without v2 (404) is listed by `/api/v1/messages` and paged and
searched here. Every row is decoded from the item's `Raw.Data`, so it has
the decoded subject, the Cc and the attachment mark. A message is
`/api/v1/messages/{id}` (its `Raw.Data`, decoded); delete
`DELETE /api/v1/messages/{id}` and Delete All `DELETE /api/v1/messages`.
No rendered-HTML address. Neither keeps a read flag: no unread column,
and the mark verbs disabled with one reason. Both kinds are in Settings →
Email's Kind list with their products' default addresses
(MailCatcher `:1080`, MailHog `:8025`), Test Connection ("MailCatcher",
"MailHog"), Use Saved Credential, the launcher and the marks (an
envelope in Ruby red and in MailHog's pink).

### As built (FEAT-0152, 2026-12-04)

A list query carries its **mailbox**; on a server with mailboxes the
list has a Mailbox field above the search (`form::pick_field`): smtp4dev's
listed by the server (`/api/Mailboxes`, read once when the tab
connects), Inbucket's named on the connection - Settings → Email has a
**Mailboxes** field for Inbucket only, names separated by commas. An
empty mailbox is the server's first (smtp4dev's `Default`, Inbucket's
first named), and the page says which it is. Picking or typing another
reads it from its first page. Delete All on such a server empties the
mailbox on screen, and its typed confirmation says so. **smtp4dev**
(3.16.1): `/api/Messages?mailboxName=&page=&pageSize=&searchTerms=` (pages
numbered from 1, so the list asks at multiples of its page size), the
rows' `isUnread` and `attachmentCount`; the version from `/api/Version`
(`3.16.1.0` shown as `3.16.1`). A message is its whole source from
`/api/Messages/{id}/raw` - **`/source` is only the body** - through the
MIME decoder. Mark Read is `POST /api/Messages/{id}/markRead`; it has no
unread (Mark Unread disabled with the reason). Delete is
`DELETE /api/Messages/{id}`, Delete All `DELETE /api/Messages/*?
mailboxName=` (from smtp4dev's API; not tried on the bench, which keeps
its six). Its HTML endpoint answers `text/plain`, so the capability table
now says no rendered address for smtp4dev. **Inbucket** (3.2.0): a named
mailbox's whole list (`/api/v1/mailbox/{name}`), paged and searched here;
a message's id is `{mailbox}/{id}` inside the tab, since Inbucket's ids
are per mailbox. The version is `/serve/status`'s, the rendered HTML
`/serve/mailbox/{name}/{id}/html` (both confirmed on the bench, so the
capability table changed for Inbucket). Its `seen` flag is set with
`PATCH /api/v1/mailbox/{name}/{id} {"seen":true}`; before 2.0 there is no
`seen` (the row has no read flag) and before 3.0 no `posix-millis` (the
row's time is its `date`). Delete is `DELETE …/{name}/{id}`, Delete All
purges the mailbox (`DELETE /api/v1/mailbox/{name}`). On both, opening a
message marks it read by a write the tab sends, so only where the guard
lets writes through (a protected server keeps the flag as it was). Both
kinds are in Settings → Email with their default addresses (`:5000`,
`:9000`), Test Connection with their versions, the launcher and the marks
(an envelope in smtp4dev's blue and Inbucket's orange).

## Addendum (2026-12-29): compare two messages (FEAT-0241)

**Compare** in a message's action row puts it beside another message of
the list's page.

- **Headers** are compared by name (a second `Received` with the second).
- **Links** are named by their address without the query, so a changed
  token is one changed link and a new page an added one.
- **The text** is compared by line; a message with no text part by the
  text of its HTML.
- The other message is read from the mail server when it is picked, which
  marks it read on Mailpit as opening it does. Nothing the messages link
  to is loaded, pictures included.
- `email.compare` is Ctrl+Alt+Shift+F12.

## Addendum (2026-12-30): the width view (FEAT-0241, ADR-046)

The owner's decision: "Build it, all blocked. Draws it with scripts,
forms, links and everything remote blocked." It changes §10 item 3 for
this view only; the preview stays cleaned text with pictures.

**Width View** in the HTML tab (`email.width`, Ctrl+Alt+Shift+W) shows
the mail's own HTML in place of the preview, at **Phone** (375 px) or
**Desktop** (1024 px). It is off for every message when it is opened and
is not remembered. A column narrower than the width shows the page
smaller, so the mail's own width rules still answer for the width chosen.
The table of From, To and Date is left out while it is on, for the room.

| Shown | Not shown |
|---|---|
| the layout, colours and text; styles written in the mail | style sheets and fonts of the web |
| pictures that came with the mail (`cid:`, `data:`) | pictures of the web: an empty box, also after Load Remote Images |

**What stops the rest,** each layer on its own (docs/06):

1. **The page's policy** (`width::POLICY`, sent with every answer): a
   sandbox with nothing allowed and `default-src 'none'`. No script, form,
   frame, new window, download or fetch.
2. **The view:** scripts are off, it goes to the mail's one address and to
   no other (a link does nothing; links are opened from the Links list),
   new windows and downloads are refused, no context menu, and the
   keyboard stays with the app.
3. **Its browser process:** started without a way to a network, in a
   folder of its own (`HyperStackData/cache/mail-view`) and in private
   mode, apart from the Browser activity. The folder is cleared before the
   first view of a run.

A picture is served by what its bytes are, never by the type the mail
gives it. The mail is in memory only. The view is made on the first press,
which holds the window as a new page of the Browser does, and ended half a
minute after it was last seen. It is hidden under menus and dialogs. Where
there is no web view (Linux, macOS, no WebView2) the tab says so.
