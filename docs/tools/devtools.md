# Tool spec — Devtools drawer

**Crate:** `tool-devtools` · **Priority:** P0 (core utilities) · P1 (network tools, process viewer, snippets, .env editor, scratchpad) · **Status:** twenty-two utilities implemented (first set 2026-10-15, see §0; the latest five in the addendum of 2026-12-01)

## 0. What is implemented (2026-10-15)

One tool with the utilities listed in its sidebar by category; **each
utility has its own tab** (`devtools://<key>`): clicking a utility in the
sidebar, or its palette command, focuses the tab that shows it or opens one.
The utility list is a vertical scroll area under the fixed header, so a short
window or more utilities never hides the last group. Owner's request,
2026-10-19.
Inputs are part of the tab's `save_state` and come back after a restart,
with one rule: a key, password, token or service account is saved **only
when it is a `{{reference}}`** to an environment variable; a typed secret
is dropped (`for_save()` in each module, `keep_reference`). Every
computation is a pure function with known-answer tests.

Secret fields carry two helpers from `hs_ui::varpeek`:

- **Save to Environment…** moves the typed value into the vault as a
  variable of the active environment (`secrets.create` → `set_var`), leaves
  `{{name}}` in the field and publishes `EnvironmentsChanged`. It needs an
  unlocked vault and an active environment, and says so otherwise.
- **Peek** (the eye, shown when the text references a variable) lists each
  `{{name}}` with its value and a Copy button; vault secrets are masked
  until **Reveal**, and a locked vault is reported instead of a value.

Every output box (`util::output`) has Copy and **Download…**, which saves
the text as a `.json`, `.xml` or `.txt` file named after the box. A text
longer than 20,000 characters shows its first 20,000, with a note under
the box; Copy and Download take all of it (BUG-0167).

Values are expanded when a utility runs (`Services::expand`: `{{}}`
substitution through the environment chain, then `secret:<id>` resolution
through the vault), so a Firebase service account, a PEM key or a Jasypt
password can live in an environment and be shared by every utility. A
missing variable or a locked vault stops the operation with that message.

| Category | Utility | What it does |
|---|---|---|
| Encoding | **Base64** | Decode standard/URL-safe with or without padding or a `data:` URI, auto-detected; the result is shown as a picture, as text, or named as a document (PDF, ZIP/Office, …) with Save As; hex dump; encode text or a file (URL-safe, no padding) with the data URI; Basic authentication header from user and password |
| Encoding | **URL** | Percent-encode and decode in three scopes: **Component** (one query value or path segment: everything outside `A-Za-z0-9-._~` escaped), **Full URL** (the delimiters `:/?#&=@` kept so a link typed with spaces or accented letters becomes usable, existing escapes left alone) and **Form** (`application/x-www-form-urlencoded`, space as `+`); an optional strict mode escapes `-._~` too; invalid escapes are left as they are rather than dropped; a parts table splits a URL into scheme, host, path, each query parameter and the fragment with their values decoded |
| Encoding | **YAML** | Check a document and report each mistake with its line (tabs used to indent, a line that is not `key: value`, a key set twice in one block, an over-indented line, an unclosed quote), and convert **YAML → Properties** and **Properties → YAML**. The supported subset is the one configuration files use: comments, nested blocks, sequences (including lists of maps), quoted and plain scalars, block scalars (`|`, `>`), simple flow sequences and `---`. Anchors, aliases, tags and flow maps are reported instead of guessed at, so a conversion never invents a value. Lists become `key[0]`, `key[1]`; Java's `=`, `:`, space and bare-key forms are all read back. The three tabs keep their own text, so checking a document does not replace what is waiting in a converter |
| Encoding | **Hashes** | MD5, SHA-1, SHA-256/384/512, SHA3-256/512, BLAKE3, CRC32 of text (optionally minified JSON) or a file, as hex or Base64, HMAC with a key, compare field that turns the matching row green; a column table with bit lengths and copy buttons |
| Tokens | **JWT** | Decode with claim explanations (`exp`/`iat`/`nbf` as local time, expired / not yet valid), verify with an HMAC secret or a public key (PEM or Java's Base64), sign a token for testing: HS256/384/512, RS256/384/512, ES256 |
| Tokens | **Firebase Tokens** | From a service-account JSON: custom token for a uid with claims (offline), OAuth 2 access token for the Google APIs (one request), ID token by signing in with the custom token and the Web API key (one request) |
| Cryptography | **Jasypt** | `PBEWithMD5AndDES` (PBKDF1-MD5, DES-CBC) and `PBEWITHHMACSHA512ANDAES_256` (PBKDF2-HMAC-SHA512, AES-256-CBC) with jasypt's `salt ‖ IV ‖ ciphertext` layout (salt and IV each the cipher's block size, 8 for DES and 16 for AES, as `StandardPBEByteEncryptor` sizes them; an IV Generator choice of `RandomIvGenerator` or `NoIvGenerator`, AES only with the first; checked against known answers from Java's SunJCE), Base64 or hex, `ENC(…)` wrapper; plus the legacy `DataEncryptor` (DES/ECB with the first 8 bytes of a key string, AES/ECB with a 16-character key, MD5 as Base64) |
| Cryptography | **PKI Messages** | The gateway flow: sign with the sender's RSA key (`SHA256withRSA`) and encrypt with AES-256-GCM under `SHA-256(sharedKeyUuid)` (12-byte IV prepended); decrypt and verify on the other side. Flow 1 (device → server) and Flow 2 (server → device) with the device/target key pairs, producing and reading the `{deviceId, bucketUri, encryptedMsg, signatureStr}` payload |

Text handed over from another tool (`OpenRequest::Text`) lands in the open
utility's input.

## 1. Purpose

The small utilities developers otherwise do on random websites — with
production tokens. Everything runs locally, offline, in a tab or in a quick
popover from the palette, and each utility accepts input from and sends output
to the other tools. Each utility is a tiny `Tool` registered under the
`devtools.*` id prefix so it appears in the launcher and palette
individually ("JWT", "Cron") and can be pinned.

## 2. Catalogue

### Data formats (P0)

| Utility | What it does |
|---|---|
| **JSON** | format (indent options, sort keys), minify, validate with error position, tree view with path copy, JSONPath / jq-like query (`jaq` crate), convert to YAML/TOML/XML/CSV (when array of flat objects), escape/unescape string, JSON ↔ JSON lines, JSON Schema validate (schema paste), generate JSON Schema / TypeScript / Rust `serde` struct from a sample |
| **YAML / TOML / XML** | format, validate, convert among each other and JSON, XPath query for XML, YAML multi-document split |
| **CSV / TSV** | table view with header detection, delimiter sniffing, convert to JSON/Markdown/SQL `INSERT`, column stats |
| **Diff** | two-pane text diff on `hs-editor` Diff mode, char/word/line, ignore whitespace, JSON-aware diff (sorted keys), copy as unified patch |
| **Markdown** | editor + live preview with a native Mermaid subset (flowchart, sequence), export HTML |

### Encoding and crypto (P0)

| Utility | What it does |
|---|---|
| **JWT** | decode header/payload with claim explanations, `exp`/`iat`/`nbf` as local time with validity status, verify with HMAC secret or public key/JWKS URL (fetched with consent), create/sign a token for testing (HS256/RS256/ES256) |
| **Base64 / Base64url / Hex / URL / HTML entities / Unicode escapes / Punycode** | encode/decode with auto-detect, binary file ↔ Base64, data URI builder |
| **Hash / HMAC / checksum** | MD5, SHA-1/256/512, SHA-3, BLAKE3, CRC32, of text or files (streamed), compare against an expected value, HMAC with key |
| **Encrypt / decrypt (P1)** | AES-GCM / ChaCha20 for test vectors, RSA key pair generation, PEM/DER inspect, X.509 certificate decode (subject, SAN, validity, chain) |
| **Password / random** | passwords with rules, random bytes/hex, passphrase (diceware) |

### Identifiers and time (P0)

| Utility | What it does |
|---|---|
| **UUID / ULID / NanoID / Snowflake** | generate (v4, v7, v1/v5 with namespace), decode (version, timestamp from v1/v7/ULID), bulk generate |
| **Timestamp** | Unix s/ms/µs ↔ ISO-8601 ↔ RFC 2822 ↔ human; time zone converter with a pinned list of zones; "now" button; relative time; duration calculator; week number; business days |
| **Cron** | parse 5/6/7-field expressions (Unix, Quartz, AWS, Kubernetes aliases like `@hourly`), English explanation, next 10 runs in a chosen zone, builder with dropdowns, validate against the selected flavour |
| **Number base / units** | dec/hex/oct/bin with bit view, byte sizes (KiB vs KB), colour values |

### Text (P0/P1)

| Utility | What it does |
|---|---|
| **Regex** | Rust `regex` and PCRE-ish (`fancy-regex`) flavours, live highlighting of matches and groups, replace preview, explanation tree, flags, cheat sheet, test strings saved with the pattern, generate code snippet for Rust/JS/Python/Go (P1) |
| **Case / lines** | snake/camel/kebab/title/upper/lower, sort/unique/reverse/shuffle lines, trim, remove duplicates, number lines, word/char counts |
| **SQL formatter (P1)** | format and minify SQL per dialect (`sqlformat`), keyword case — done 2026-12-01 as part of **Format** (FEAT-0157; one dialect-agnostic layout, see the addendum) |
| **Lorem / fake data (P1)** | names, emails, addresses, phone numbers, UUIDs, dates, JSON fixtures from a template (`fake` crate) — Lorem Ipsum done 2026-12-01 in **Generators** (FEAT-0154); names, emails, addresses and JSON fixtures are not built |
| **Colour (P1)** | picker, hex/rgb/hsl/oklch conversion, contrast ratio (WCAG), palette shades |
| **String escape** | shell (bash/PowerShell), SQL, JSON, C, regex escaping |

### Network (P1)

| Utility | What it does |
|---|---|
| **DNS** | A/AAAA/CNAME/MX/TXT/NS/SRV/PTR lookups against system or chosen resolver (`hickory-resolver`), DoH option |
| **Ping / TCP / HTTP check** | ICMP where allowed, TCP connect latency, HTTP(S) HEAD/GET with status and timing, repeat mode with sparkline |
| **Port scan (single host, user-owned)** | common ports or range on a host the user names; rate-limited |
| **TLS certificate viewer** | connect and show the chain, SANs, expiry, cipher, protocol, OCSP status |
| **whois / IP info** | whois lookup, IP → ASN/geo via offline database (P2) |
| **Local processes and ports** | what is listening on which port (`netstat`/`ss`/Win32 APIs), process name/PID/cwd, kill (guarded), "open in API client" for HTTP ports |
| **HTTP echo server** | local listener that logs incoming requests (webhook testing), with ngrok-style tunnel integration left to the user |

### Workspace helpers (P1)

| Utility | What it does |
|---|---|
| **Snippets** | code/SQL/shell/command snippets with language, tags, `{{var}}` placeholders, search from quick-open, insert into editor/terminal/console |
| **.env editor** | table view of `KEY=VALUE`, masking for secret-looking keys, compare two `.env` files, import as environment variables (secrets to the vault), export environment as `.env` (non-secret) |
| **Scratchpad** | implemented as its own tool, see [scratchpad.md](scratchpad.md): per-workspace Markdown notes, preview, autosave, pinning, AI assistant |
| **Clipboard history (P2)** | last N text items (opt-in, excluded for secrets copied from the app) |

## 3. Interaction model

A utility tab draws a toolbar row (2026-10-29): the utility's icon and
name on the left, the hard-right corner reserved for an AI Assistant
control (`hs_ui::toolbar::hard_right`) once a utility has one. The
dashboard home tab draws no toolbar.

A utility's tab shows its **whole name** beside its icon (2026-11-07,
CR-0086): the names are fixed, so `Tool::tab_title_whole()` is true and
the strip widens every Devtools tab to the longest name and wraps rows
rather than eliding one (docs/04 §2.2). Other activities still elide.

- Each utility is a tab or a **popover** (from the palette: "JWT: decode
  clipboard") that shows the result and offers "Open in tab".
- Input sources: paste, type, drop a file, "from selection" of the active
  editor/response/cell/log record (`OpenRequest::Text`), chain output of one
  utility into another (Base64 decode → JSON format → JSONPath).
- Output targets: copy, save to file, send to editor, send to API body, insert
  into terminal, replace selection in the editor.
- All conversions are pure functions in a `devtools-core` module with unit
  tests and known-answer vectors; the UI is thin.

## 4. Privacy

Everything runs locally. The only network calls are the network utilities and
JWKS fetches, which say so before running. Inputs are not saved to history
unless the user pins them; secret-looking inputs (JWTs, keys) are never
written to disk.

## 5. Keyboard

Palette-first: `Ctrl+Shift+P` → type `jwt`, `cron`, `uuid`. In a utility tab:
Ctrl+Enter to run/convert, Ctrl+Shift+C copy output, Ctrl+Shift+O open in
editor, Ctrl+Shift+S swap input/output.

## 6. Crates

`serde_json`, `serde_yaml`/`serde_yml`, `toml`, `quick-xml`, `jaq`, `csv`,
`similar`, `pulldown-cmark` (+ our own Mermaid subset renderer), `jsonwebtoken`,
`base64`, `data-encoding`, `md-5`/`sha1`/`sha2`/`sha3`/`blake3`/`crc32fast`,
`hmac`, `aes-gcm`, `chacha20poly1305`, `rsa`, `x509-parser`, `uuid`, `ulid`,
`chrono`/`jiff`, `chrono-tz`, `cron` / `croner`, `regex`, `fancy-regex`,
`heck`, `sqlformat`, `fake`, `palette`, `hickory-resolver`, `surge-ping`,
`sysinfo`/`netstat2`, `rustls` for TLS inspection.

## Addendum (2026-10-17): generators, TOML and XML

**Generators** (`generate.rs`) covers four jobs behind one page: UUIDs,
random numbers, passwords and passphrases. Everything is a plain function
over its inputs, so the rules are testable without a UI and there is one
visible place that decides what a password is made of.

- **UUID** v4 (122 random bits), v7 (a millisecond timestamp then random
  bits, so ids sort in creation order — what you want for a database key)
  and the nil UUID. The clock is passed in rather than read inside, which
  is what makes v7 testable.
- **Number** takes bounds and a count; bounds the wrong way round are
  swapped rather than refused.
- **Password** guarantees at least one character from every class that was
  ticked — a rule that says "include digits" and then produces none is a
  rule that lied — then shuffles, so those characters are not always in
  the same places. Look-alike characters can be excluded.
- **Passphrase** draws from a 323-word list written here rather than taken
  from a published one, so no licence rides along.

A **seed** makes any generator repeatable, which is the point of offering
one. Leave it empty for fresh randomness.

**Each generator keeps its own result.** The result card is titled with the
generator that produced it ("Password Result") and is stored per mode, so
moving to another generator to make something else does not throw away what
you just generated, and coming back shows it again. One shared card meant a
passphrase replaced the UUIDs you were still copying from. Owner's
requirement, 2026-10-17.

**Entropy is shown, not a word like "strong".** A password's is
`length × log2(pool)`; a passphrase's is `words × log2(list)`. The word
list is worth about 8.3 bits a word against a 7776-word diceware list's
12.9, and the page says so, because a passphrase from a short list looks
far stronger than it is.

**TOML** and **XML** (`markup.rs`) each check first and format second. XML
indents with 2 spaces, 4 spaces or a tab (`fmt::pretty_xml_with`); TOML has
no indent to choose, because it is not an indentation-based format, and the
page says that instead of offering a setting that does nothing. The XML
check is **well-formedness only** — every tag closed and properly nested,
no DTD or schema consulted — and it reports the line and column, naming
which tag is unclosed or which close matches nothing. Broken markup is
never reformatted: tidy-looking output would hide the break.

### Cron (2026-10-17)

`cron.rs` builds an expression from a description of when a job runs — a
frequency, a time, days or a date — and writes it in **all three dialects
at once**: Unix cron, Spring and Quartz. Showing all three is the point,
because the usual reason to open such a page is needing the other
dialect's version of the one you already have.

The differences it handles so nobody has to remember them:

- Spring and Quartz lead with a **seconds** field; Unix cron has none.
- **Quartz refuses `*` in both day fields** — exactly one of day-of-month
  and day-of-week must be `?`. The builder puts it in whichever is not
  being used, and the checker rejects an expression with neither or both.

A pasted expression is checked against each dialect in a three-column
grid — **Cron Type**, **Match** and **Details of Scheduler** — so one look
says which dialects accept it and, for those that do, when it actually
runs: `explain()` reads the expression back as English ("At 09:30, on day
of the week MON,WED,FRI."), and the dialects that reject it say why on the
same row. What is checked is field counts and ranges, including lists,
ranges and steps. Names and modifiers (`MON`,
`JAN`, `L`, `W`, `#`) pass through unchecked, because the dialects differ
on which they accept and refusing them here would be wrong more often than
right — so this says an expression is plausible, not that a given
scheduler will take it.

One test asserts that **every expression the builder writes passes its own
checker**, for all six frequencies in all three dialects. It caught a real
bug: the daily and every-N cases were emitting `*` in both Quartz day
fields, so Quartz output failed Quartz validation.

### Unit Conversion (2026-10-17)

Five panes, each with **its own inputs and its own result**: switching from
Time to Numbers must not leave a figure on screen that the other pane
produced, which is the same rule the generators follow.

- **Time** converts between nanoseconds and weeks. Months and years are
  deliberately absent: neither has a fixed length, so "1 month in hours"
  would have to invent an answer.
- **Epoch** converts a timestamp to an ISO-8601 instant in UTC and back,
  in seconds or milliseconds, with **Now** to stamp the current moment.
  Either field can be the question; the other is the answer, and a date on
  its own is read as midnight UTC.
- **Numbers** reads a value in decimal, binary, octal or hex and shows all
  four, plus the character when the value is a printable code point — a
  hex dump is easier to read when 0x41 says `A`. Grouping underscores are
  ignored, and a `0x`/`0o`/`0b` prefix is accepted only when it agrees with
  the base being read, so `0x10` typed as decimal is a mistake rather than
  silently sixteen.
- **Data Size** keeps the two families apart: kB/MB/GB count in powers of
  ten, KiB/MiB/GiB in powers of two. It opens on GB → GiB, because "why is
  my 1 TB disk 931 GiB?" is the question that brings people to a converter.
- **Duration** reads `1d2h3m4s`, `90m` or a plain number of seconds and
  writes it back as something readable, with the total in seconds, minutes,
  hours and days. A number with a unit missing (`1h30`) is refused rather
  than guessed at.

Time and Data Size also list **every unit at once**, since the conversion
that was not asked for is often the one wanted next. The arithmetic is
plain functions over their inputs, so the rounding rules live in one place
and are covered by tests without a UI. Owner's requirement, 2026-10-17.

### Regex Tester and Text Diff (2026-10-18)

The last two of M5's core utilities, under a **Text** category:

- **Regex Tester** (`regex_tool`): a pattern with the `regex` crate's
  flags (ignore case, multi-line, dot-all, ignore whitespace), text to try
  it on, the text with every match marked, a list of matches with their
  groups by index and name, and a replacement preview with `$1`/`$name`
  expansion. The engine is the one HyperStack's own filters and highlight
  rules use, so a pattern that works here works there; its RE2-like
  syntax (no backreferences or look-around) is what the crate reports
  when one is typed. Pasted text (Accept::Text) lands in the text field.
- **Text Diff** (`diff_tool`): two texts side by side with optional names,
  a line diff from `similar` with deleted and inserted lines marked and
  numbered on both sides, a whitespace-and-blank-lines-insensitive mode,
  Swap Sides, and Copy as Unified Diff. Pasted text fills the empty side.

Both keep their state with the tab. Tests cover groups, flags, errors,
line marking, the whitespace mode and the unified header.

## Depth, phase G (2026-10-30)

The depth programme's seventh phase (`docs/10-depth-programme.md`)
delivered the §2 Network rows that do not need a raw socket, and the
two Workspace helpers that were still pending:

- **Network Check** (`tool-devtools::net`): one pane with four checks.
  DNS goes through `hickory-resolver`'s system configuration and one
  generic `lookup` per record type, printing each answer as its record
  type and data. TCP opens a connection with an 8 s bound and reports
  the peer and the connect time. HTTP does a GET through
  `hs_core::ai::http_client` (15 s) and shows status, version, timing,
  the final URL and the headers worth seeing. TLS connects with
  `tokio-rustls` and the platform verifier, then reads the leaf
  certificate with `x509-cert`: protocol, cipher, chain length, subject,
  issuer, serial, validity and the subject alternative names. Every
  check is started by its button and runs on the runtime, writing into a
  slot the UI drains at frame start. ICMP ping, port scanning, whois and
  the HTTP echo server are still not done.
- **Listening Ports** (`tool-devtools::ports`): `netstat -ano` plus
  `tasklist /fo csv` on Windows, `ss -ltnp` elsewhere, both through
  `hs_core::paths::background_command` and parsed by functions that are
  tested against captured output. The table shows port, address,
  protocol, PID and process with a filter; **Kill Process** asks first
  and names what it would end (docs/06-security.md §3).
- **Snippets** (`tool-devtools::snippets`): `<workspace>/snippets.toml`
  holds name, language, tags and body. The language comes from the
  shared `hs_ui::language` list (the project languages of
  `hs_core::projects` plus SQL, the shells and the config formats), not
  from free text, so other activities can offer the same choices. Search looks at all four.
  `{{name}}` placeholders are listed when a snippet is opened and filled
  in before Copy. A new snippet whose name is taken gets ` 001`, ` 002`
  and so on, the same mechanism the rest of the app uses. Inserting into
  the editor or a terminal is not done yet: Copy is the route out.
- **.env Editor** (`tool-devtools::envfile`): the file is parsed into
  pairs and "other" lines, so comments and blank lines come back exactly
  where they were; `export` and the quote style are kept per line, and a
  value that grows a space or a `#` gains quotes on the way out. Keys
  that look like secrets (SECRET, PASSWORD, TOKEN, KEY, …) are masked
  until revealed. Comparing two files and importing into the vault are
  not done.

## Dashboard (2026-10-29)

The activity's home tab wears the shape every activity now shares
(`hs_ui::dashboard::saved_dashboard`): a band with the activity's
mark, name and subtitle; the figures in equal rounded boxes;
**Start Here** with its first moves; **Tools** - every utility over the category the sidebar files it in;
and the shared **Open Here** grid, each section ruled apart.

## Addendum (2026-11-06): deleting a snippet (CR-0067)

A saved snippet has **Delete Snippet** in its right-click menu, confirmed. Ports with nothing listening show a hint instead of an empty table.

## Addendum (2026-11-07): every form to the layout standard (CR-0062)

Every utility follows `.claude/rules/ui.md` → *Layout and controls
standard*:

- **Fields** - inputs sit in `form::field_grid`s (Hashes' options, Cron's
  When, Unit Conversion, Network Check) or on one middle line through the
  crate's `util::line`; a secret is `util::secret_line` - the password, its
  peek and **Save to Environment** on one row (Jasypt and the others with a
  key). Labels are Title Case, hints sentence case on their own row; the
  Result box has `ROW_GAP` under it.
- **Buttons** - every button is a standard-size `form::button` with an
  icon and a label, in rows that wrap (`util::button_row`, `button_if`
  for one that is disabled when it cannot act).
- **Tables** - Hashes' results, Cron's tables, Regex matches, Snippets,
  .env entries, JWT claims and URL parts are `table::edit_table`s or
  `DataTable`s (Every Unit, Network Check) with the header band and an
  empty hint; the crate no longer uses `egui_extras` directly.
- **Listening Ports** - Kill is drawn disabled until a row is selected,
  and asks through `dialog::confirm`.

A test, `no_bare_text_field_button_or_table_is_left_in_the_crate`, fails
if a bare `TextEdit::singleline`, `ui.button`, `small_button`,
`TableBuilder` or `egui::Grid` comes back in the crate.

## Addendum (2026-11-07): titles with the tool's picture (CR-0088)

Every tool's page opens with its title led by the tool's own coloured
picture - the one its tab and dashboard card wear - and a one-line
description; Network Check, Listening Ports, Snippets and .env Editor
gained theirs. A tool's page is as wide as its cards
(`form::CARD_MAX_WIDTH`), so hints wrap there; Text Diff keeps the full
width for its two sides. TOML and XML with nothing pasted show a muted
hint, not an error.

## Addendum (2026-11-07): what the .env Editor masks, variable tooltips (BUG-0049, FEAT-0107)

The .env Editor masks a value when its key looks secret, decided by the
key's **whole words** (`hs_core::secrets::looks_secret`, shared with ETL since FEAT-0141): the key is split on `_`,
`-`, `.` and camelCase. `PASSWORD`, `SECRET`, `TOKEN` and their kin mark
it wherever they appear, even run together (`DBPASSWORD`); `PASS`, `PWD`,
`KEY`, `SALT` and the like only as a word of their own (`PASS`, not
`BYPASS`); `AUTH` only as the last word (`SMTP_AUTH`, not
`AUTH_PROVIDER`). So `SMTP_PASS` is masked and `AUTH_LOCKOUT_THRESHOLD` /
`AUTH_LOCKOUT_DURATION_MINUTES` are not.
Devtools inputs that take `{{variables}}` show the hover tooltip of
docs/04 (FEAT-0107).

## Addendum (2026-12-01): JSON and YAML, QR codes, Lorem Ipsum, delimited text, Format (FEAT-0153 to FEAT-0157)

The owner's list of 2026-12-01: "JSON to YAML, Yaml to json converter; QR
Code generator for different type; Lorem Ipsum generator with option of
text length; Text delimiter converter - csv to table/text, other
text/char delimiter; Text formatter/minifier/prettifier for JSON, SQL,
XML", added "where applicable". Two join a tab that already does their
kind of work, three are tabs of their own. Everything runs locally and
nothing is sent anywhere, as with every other utility here (§4).

### YAML ↔ JSON, in the YAML tab (FEAT-0153)

Two more modes beside Check and the `.properties` converters: **YAML to
JSON** and **JSON to YAML**, each with its own buffer.

- These two read **all of YAML**, through `serde_norway` (already in the
  workspace): anchors and aliases, flow maps, tags, block scalars. The
  tab's own reader stays for Check and `.properties`, where it reports
  the subset it understands; the subset hint is shown only there.
- **Key order is kept** both ways: the document is read into
  `serde_norway`'s ordered value, never through a sorted map.
- A YAML stream of several documents (`---`) becomes a JSON array, one
  element per document; one document becomes that document, and nothing
  but comments becomes `null`.
- **What YAML has and JSON has not** is carried over where it can be and
  refused where it cannot: a merge key (`<<: *base`) is applied, the
  map's own keys winning; a tag becomes an object of one key
  (`!Ref foo` is `{"!Ref": "foo"}`); `.inf` and `.nan`, which a JSON
  writer would silently turn into `null`, are an error.
- JSON has only text keys: a YAML key that is a number or a boolean is
  written as its text, and a key that is a sequence, a map or null is an
  error that says so. A parse error says its line and column.
- **JSON to YAML quotes what an older reader would misread.** YAML 1.2
  takes `yes`, `no`, `on`, `off` and their capitalised forms for text;
  YAML 1.1 readers - SnakeYAML under Spring Boot, PyYAML, Ansible - take
  them for booleans. A text value that is one of those words is written
  quoted (`country: 'NO'`). Keys and the lines of a block scalar are
  left as they are.
- A whole number wider than 64 bits is read as a float by both formats'
  readers here, and loses digits; nothing can be done about that short
  of another parser, so it is said here.
- Options: the JSON indent (2, 4, Tab, or Minified).
- More than 4 MB of text is said to be too large and is not converted:
  these pages work on the frame the text changes (the same guard is on
  Delimited Text and Format).

### Lorem Ipsum, in the Generators tab (FEAT-0154)

A fifth generator. **Length** is a count of a unit - **Paragraphs**,
**Sentences**, **Words** or **Characters** - so "option of text length"
is exact in whichever measure is wanted: 3 paragraphs, 40 words, or 280
characters to the character. **Start with "Lorem ipsum dolor sit amet"**
is on by default. **Generate** draws a new text; the text on screen
stays until then, and the same settings with the same seed give the same
text (tests). The words are the classic passage's; nothing is fetched.

### QR Code, a tab of its own (FEAT-0155)

Category Identifiers and time's neighbour in the sidebar: Generators.
The **kind** of code sets the form and builds the payload:

| Kind | Fields | Payload |
|---|---|---|
| Text | text | as typed |
| URL | address | as typed |
| Wi-Fi | network name, password, security (WPA, WEP, None), hidden | `WIFI:S:…;T:…;P:…;H:true;;` with `\`, `;`, `,`, `:` and `"` escaped; an open network is `T:nopass` with no password |
| Contact | name, organisation, phone, email, website | a vCard 3.0 |
| Email | address, subject, body | `mailto:` with the subject and body percent-encoded |
| SMS | number, message | `SMSTO:number:message` |
| Phone | number | `tel:` |
| Location | latitude, longitude | `geo:lat,lon` |

- Options: **Error Correction** (Low, Medium, Quartile, High), **Module
  Size** in pixels, **Quiet Zone** on or off.
- The code is drawn as it is typed, dark on white whatever the theme (a
  scanner needs the contrast) on a white card of its own, never wider
  than the pane, with the payload under it. **Save PNG**, **Save SVG**
  and **Copy Payload**. A saved PNG is at most 4,096 pixels a side: the
  module size is lowered for a large code.
- Text too long for a QR code at the chosen error correction says so,
  with its size and the limit in bytes (2,953, 2,331, 1,663 and 1,273);
  nothing is drawn rather than a code that will not scan.
- A `{{variable}}` in any field is resolved before the code is made. One
  that cannot be resolved - the vault is locked, the variable is not set
  - is an error: a code carrying the literal `{{name}}` would scan as a
  wrong value.
- The Wi-Fi password is a secret field: masked, never saved with the tab
  unless it is a `{{reference}}` (as the other secret inputs here), and
  a Wi-Fi code's payload is neither shown under the code nor kept after
  the frame that drew it.
- Dependency: a QR encoding crate (`qrcode`, its image and SVG renderers
  off - the tab draws the modules itself and writes the PNG with the
  workspace's `image`).

### Delimited Text, a tab of its own (FEAT-0156)

Category Text. Pasted rows in, the same rows out another way.

- **Input delimiter:** Detect (the default: the candidate - comma, tab,
  semicolon, pipe - that gives the most columns and the same count on
  every row), Comma, Tab, Semicolon, Pipe, Space, or a custom character.
  **First Row Is a Header** (on by default). Quoted fields follow CSV's
  rule (`"a ""quoted"" value"`); rows of different lengths are read and
  said, not refused.
- **Output:** **Table** (a `DataTable`: sort, copy a row), **Delimited**
  with another delimiter (fields quoted only where they must be),
  **Markdown** table (a pipe and a backslash escaped, a line break as
  `<br>`), **JSON** (objects keyed by the header, or arrays without one;
  every value text). The three text outputs have Copy and Download, as
  the other outputs here. A column with no name is `Column N`.
- The status line says rows and columns, the delimiter detected, and
  how many rows had another length.
- Bounds: the table shows the first 5,000 rows and says so; the text
  outputs are whole.

### Format, a tab of its own (FEAT-0157)

Category Data formats (the sidebar's Encoding group). One input, one
**language** - JSON, XML or SQL, or **Detect** - and two verbs:
**Prettify** and **Minify**.

- JSON: re-indented or minified by `hs_core::fmt`, which rewrites the
  text and so keeps key order and number spelling; a parse error says
  its line and column.
- XML: re-indented by `hs_core::fmt::pretty_xml_with`. **Minified
  without changing what it says:** only indentation is dropped - a text
  node that is nothing but white space and holds a line break. Every
  other text node (the inline spaces of mixed content among them), a
  tag, CDATA, a comment and a processing instruction stay exactly as
  written; nothing at all is dropped inside `xml:space="preserve"`; a
  `>` inside an attribute does not end its tag. XML that is not
  well-formed says so (without a position: the reader here does not
  keep one).
- SQL: prettified by `sqlformat`, the Database activity's formatter,
  moved to `hs_core::fmt::pretty_sql` so both use one; **Keywords**
  Upper, Lower or As Written.
- SQL is **minified without changing what it means in any dialect**:
  runs of white space outside strings, quoted names and comments become
  one space, and wherever the dialects disagree about what a piece of
  text is, that text and its line break are left as written -
  - a `--` comment becomes a `/* */` one (on one line it would comment
    out what follows), unless it holds a comment mark or has no space
    after the dashes (arithmetic in MySQL): then it keeps its own line;
  - a block comment is kept whole, nested ones too (it may be a hint);
  - `'…'`, `"…"`, `` `…` ``, `[…]` and PostgreSQL's `$tag$…$tag$` are
    kept as written;
  - a backslash before a quote ends a string in MySQL and not in
    standard SQL: from that string on, nothing is touched;
  - a line with a `#` on it (a comment in MySQL, an operator or a
    temporary table elsewhere) keeps its line break;
  - `GO`, a `\` meta-command and `DELIMITER` keep a line of their own.
- Options: indent 2, 4 or Tab.
- The XML tab keeps its check and its re-indent; this tab does not
  replace it.

## Addendum (2026-12-31): Chains (FEAT-0258)

A tab of its own in the Text group (`devtools://chain`): the output of one
tool into the next.

- **Steps that take and give text or bytes:** Base64, Hex and URL (decode and
  encode), Gzip (decompress and compress), JSON (format, minify), XML and SQL
  (format), YAML to JSON and back, Delimited Text to JSON, JWT Claims (read,
  not verified) and SHA-256. Each uses its tool's own code. Tools that need a
  key, a file, a pattern or the network, and those with no single input
  (Diff, Generators, QR, Ports), are not steps.
- Between steps go bytes, so Base64 to gzip to JSON works. A step that needs
  text says so when it gets something else.
- Each step shows how much it gave. **One that fails names itself** - its
  number, its name and why - and nothing runs after it. An output that is no
  text is shown in hexadecimal.
- Steps are dragged by their grip, changed in place and removed.
- **Saved** under a name in the workspace's `chains.toml`: the name and the
  steps, never the input, which is not kept with the tab either (it is often
  a token). A saved chain is found by Go to Anything. A file that cannot be
  read is said and not written over.
- Run off the UI thread, one run at a time. No step gives more than 64 MB, so
  a small gzip that unpacks without end stops there.
