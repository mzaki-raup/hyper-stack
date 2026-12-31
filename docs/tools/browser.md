# Tool spec — Browser

**Crate:** `tool-browser` (chrome) + `hyperstack::browser_host` (native views) · **Priority:** P1 (owner's request, 2026-10-15) · **Status:** implemented on Windows (WebView2); other platforms build the tool without a page area

## 1. Purpose

A small, secured browser inside the workspace: look at a deployed web app
or its docs without leaving HyperStack, open links from the terminal, and
keep the pages with the workspace. It is deliberately not a general-purpose
browser: no bookmarks sync, no extensions, no profiles. What it has is what
a developer needs next to the tools: tabs, an address bar, an ad and tracker
blocker, a JavaScript switch, forced dark rendering, zoom, developer tools
and print.

## 2. Layout

```
┌ page tabs (multi-row, same strip as the editor's file tabs) ───────── + ┐
│ ◀ ▶ ⟳ ⌂ [ https://…                                   ] → │ JS 🛡 ☾ 🔍- 🔍+ 🐞 🖨 │
│ Loading… · Blocked 3: https://ads.example.net/…                       │
│ ┌─────────────────────────────────────────────────────────────────┐ │
│ │                        native web view                           │ │
│ └─────────────────────────────────────────────────────────────────┘ │
```

- **Page tabs** use `hs_ui::tabs::TabStrip` in compact mode, so they wrap
  onto more rows like every other strip; close, close others, duplicate,
  copy URL in the context menu; drag to reorder.
- **Address bar**: Enter navigates; text without a scheme becomes `https://`
  when it looks like a host, otherwise a DuckDuckGo search.
- **Per-page switches** (each page remembers its own): JavaScript (off
  rebuilds the page without scripts), ad blocker, forced dark.
- **Zoom** in and out, **Inspect** (WebView2 developer tools in their own
  window), **Print** (the page's own print dialog, to paper or PDF).
- A status line shows loading, the number of blocked navigations and the
  last blocked URL, and errors from the host.

## 3. How the page area works

An egui application cannot draw HTML, so the page is a **native child web
view** (`wry` over WebView2) owned by the shell, not by the tool:

1. Each frame the tool reports, through `tool_browser::SharedBrowser`,
   the rectangle where its active page should appear, the list of pages
   with their switches, and commands (navigate, back, forward, reload,
   stop, devtools, print, clear data).
2. After the tools drew, `hyperstack::browser_host::BrowserHost::sync`
   creates a view per page on first use, moves it to the rectangle
   (physical pixels from egui points × `pixels_per_point`), shows the
   active page and hides the rest, rebuilds a page whose JavaScript
   switch changed, injects the dark/ad styles, and drops views whose page
   closed.
3. The host hides every view while a modal, the palette or the
   notification popup is open, because a native window always paints over
   egui. Menus that drop over the page area are the known exception.
4. Events flow back the same way: document title, URL and loading state
   per page, blocked navigations, requests for a new window (opened as a
   new page), errors.

The `wry` dependency is Windows-only in `crates/hyperstack/Cargo.toml`;
Linux and macOS compile the tool and show "the page area needs a native
web view" until those targets get one (webkit2gtk / WKWebView come with
`wry` too, but are untested here).

## 4. Blocking

- **Navigation blocklist**: a bundled list of ad and tracker hosts
  (`tool_browser::DEFAULT_BLOCKLIST`, about sixty domains) plus
  Settings → Browser → Extra Blocked Hosts. A navigation to a listed host
  or any of its subdomains is refused by the view's navigation handler and
  counted on the page's status line.
- **Cosmetic hiding**: an initialization script runs at document start on
  every page and defines `window.__hs.ads(on)`, which hides the usual ad
  containers (`.adsbygoogle`, `[id^="div-gpt-ad"]`, Taboola/Outbrain
  widgets, third-party ad iframes) by style. The host cannot filter
  subresource requests, so an ad that loads is hidden rather than never
  fetched; the blocklist above stops the top-level trackers.
- **JavaScript off** is a WebView2 setting fixed at creation, so flipping
  it rebuilds the page.
- **Forced dark**: `window.__hs.dark(on)` inverts the page with a hue
  rotation and inverts pictures back, and sets `color-scheme: dark`.

## 5. Links from other tools

`OpenRequest::Url { url }` opens a page in the existing browser tab (or a
new one). The terminal and the dock terminal send it on **Shift+click** of
a URL; a plain click still opens the system browser. Home → Browser and
the launcher open the home page from Settings → Browser.

## 6. Persistence and privacy

Pages (URL, title, switches, zoom) are saved in the tab's layout state and
restored with the workspace. WebView2 keeps its own cookies and cache in
the user data folder it chooses (WebView2's default profile folder under
the executable's name); **Clear Browsing Data** empties it. Nothing about
browsing is written to `HyperStackData/` except the page list in
`layout.json`.

## 7. Settings → Browser

(The favourites bar toggle is described in the 2026-10-18 addendum at the end.)

Home page, default ad blocker / JavaScript / forced-dark state for new
pages, extra blocked hosts (one per line).

## 8. Tests

`tool_browser::is_blocked` (hosts, subdomains, extras, non-URLs) and the
address normaliser have unit tests. The host is exercised in the running
app (docs/screenshots: `browser.png`).

## Addendum (2026-10-16): Inspect docked under the page

WebView2 has no way to dock its developer tools: `OpenDevToolsWindow` opens
a window and that is the whole API. The docked panel is therefore built on
the Chrome DevTools Protocol, which the web view speaks when it is started
with `--remote-debugging-port`:

- Settings → Browser → **Dock Inspect Under the Page** turns it on. The
  port is chosen when the setting is switched on (a free one, bound to
  127.0.0.1), and the open pages are rebuilt, because the arguments a web
  view starts with cannot be changed afterwards.
- Inspect then splits the tab: the page keeps the top, and a second web
  view under it loads the DevTools front end that the web view itself
  serves on that port (`/devtools/inspector.html?ws=…`). Nothing is
  fetched from the network for it.
- `--remote-allow-origins` names the front end's own origin. Without it
  Chromium refuses the WebSocket and the panel shows "Debugging connection
  was closed".
- The inspector's own navigation is not reported as the page's, so the
  address bar keeps showing the page.
- The page to inspect is matched by its URL. Two tabs on the same URL may
  attach the inspector to the other one.

**The cost, and why it is off by default.** While the setting is on, every
web view in the session listens for the DevTools protocol on that local
port. Any program running as this user can then drive the browser tabs:
read their cookies, navigate them, read page content. That is why the
setting is off until it is asked for, and why Inspect opens WebView2's own
window otherwise.

## Addendum (2026-10-17): favicons on page tabs

A page tab shows the site's **favicon** instead of a globe. wry exposes no
favicon API on Windows, so the icon is fetched the way the web has always
offered it: `GET {origin}/favicon.ico` (`hs_core::favicon`). What comes back
is decoded and re-encoded as one 32-pixel PNG, because a favicon can be an
ICO holding several sizes and a tab wants one bitmap.

- **One fetch per origin**, not per tab: every page on a site shares the
  icon, and a site with none is asked once and remembered as having none.
- The glyph is still drawn while a page is **loading** — the spinner says
  more than a stale icon — and for anything without an origin to ask (a
  local file, `about:blank`, a data URL).
- The bytes reach egui as a `bytes://hs-favicon/{origin}.png` image URI,
  registered on the UI thread because the context cannot cross to the
  runtime's tasks. A tab draws it at the glyph's size, so nothing shifts
  when the icon arrives.
- Nothing is written to disk, and the request carries no cookies: it is a
  plain GET from the app's own HTTP client, not from the page's session.

### The address bar can be typed into (2026-10-17)

A WebView2 child window takes keyboard focus back the moment it is allowed
to, which is why `SetFocus` on the parent and wry's own `focus_parent()`
both failed and the address bar could never be used. **A disabled window
cannot be focused at all**, and that is what holds: while the address bar
has egui focus the host calls `EnableWindow(child, FALSE)` on every view,
and enables them again the moment the field gives the keyboard up
(`Cmd::AddressFocus`). The tool sends that state every frame rather than
once, because the web view only has to win one message to take the
keyboard back.

The host takes the focus back only while HyperStack is the window in front.
Behind another program it is without the focus too, and asking for it drew
frame after frame for as long as the cursor was in any field (BUG-0217).

One consequence worth knowing: while the address bar is focused the page is
not clickable, so the first click on the page is the one that returns the
keyboard to it and the second reaches the page. That is the same two-step
the app already has after a native dialog closes.

### Forced dark mode covers the whole page (2026-10-17)

Inverting `html` inverts its **own background** too, so the `#111` the
script set came out as `#eee` and every part of the viewport the page did
not cover showed up light — a short page looked half dark. The filter is
on `body` now, with `html` left dark and un-inverted, so the canvas behind
a short page is dark and the body's own white inverts to black:

```css
html { background: #111 !important }
body { filter: invert(1) hue-rotate(180deg) !important;
       background: #fff !important; min-height: 100vh !important }
```

Images, video, canvases and inline backgrounds are inverted a second time
so they come back to their own colours, as before.


### Favourites, passwords, and one browser per workspace (2026-10-17)

The browser is **one window tab per workspace**, carrying the workspace's
logo and name. Its pages were always its own inner tabs, so a second window
tab was a second browser for the same project; `Tool::single_tab` focuses
the one that exists and hands it the request instead.

The sidebar — where the application's tagline used to sit, which said
nothing about the browser — holds two lists, both stored under
`<workspace>/browser/` so each project keeps its own:

**Favourites** is a tree. Folders nest, each site shows its own favicon
unless an icon is set for it, right-click offers Open/Edit/Delete on a site
and New Folder/Rename/Delete on a folder, and deleting asks first — saying
how many items go with a folder. Rows drag into order, and onto a folder:
a between-rows drop cannot reach a folder that is collapsed or empty, so
`reorder::drop_onto` makes the folder itself a target.

**Passwords** keeps a login's name, URL, icon and username in the workspace
file, and **every secret in the vault** as a `secret:<ulid>` reference —
password, passkey and API key (`docs/06-security.md`). The file can be
copied, committed or synced without carrying a password with it, and the
cost is that revealing or filling one needs the vault unlocked, which the
pane says plainly.

The editor for either list opens **beside the page, not over it**. A native
web view paints above everything egui draws, so the browser narrows the
rectangle it reports for the view and the pane takes the space — the same
move the AI assistant makes in the other tools. For the same reason a
dialog a tool opens for itself has to tell the host to hide the view:
`TabDesire::overlay` does that, because the shell only knew about its own
modals and an Add to Favorites dialog was otherwise invisible.

**Add to Favorites** saves the open page to the top level, an existing
folder, or a new one. **Fill in Password** finds the logins saved for the
page's host and fills the page's own fields through a script, dispatching
`input` and `change` so a framework that mirrors the field notices. It
anchors on the password input and takes the text field before it, which is
what a login form looks like, falling back to what a field calls itself.
Values are serialised as JSON before being put in the script, so a password
holding a quote or a backslash cannot end the string it sits in.

Two things it deliberately cannot do: **HTTP basic authentication** is a
native WebView2 dialog outside the page, which no script can answer, and a
**passkey** is a WebAuthn exchange between the browser and an authenticator
that a stored string cannot stand in for. The passkey field is a place to
keep recovery material. Owner's requirements, 2026-10-17.

### The favourites bar (2026-10-18)

A row of the workspace's favourites under the address bar, where Chrome
keeps its bookmarks bar, shown or hidden from **Settings → Browser →
Favorites Bar** (on by default) or the palette (*Browser: Show or Hide
the Favorites Bar*). Chrome's rules, because that is what hands already
know: a click opens the site in the current page; a middle click or a
Ctrl+click opens it in a new page behind this one; a folder is a menu and
a sub-folder a sub-menu; a long name is cut; what does not fit at the
window's width goes behind a » at the right; the right-click menu offers
Open in New Page, Edit (which selects it in the sidebar's editor) and
Remove. A chip shows the site's favicon: the favicon fetch that page tabs
use runs for every favourite's origin as well (`store::link_urls`), so the
bar and the sidebar show real icons without a visit, and a globe only for a
site that has none. Chips sit 10 px apart with padding of their own, so
neighbours do not read as one word (owner's request, 2026-10-18). `tool-browser::favbar`. Owner's requirement,
2026-10-18.

## Keyboard focus and the web view (2026-10-29)

WebView2 draws in a child window that takes native keyboard focus for
itself, and winit then reports the *main window* as unfocused - at which
point egui refuses to give any of its widgets focus. The host
(`browser_host`) therefore owns the policy: a click that lands on egui
rather than on a page puts native focus back on the main window; while
any egui text field holds focus every web view is disabled, so the child
cannot take the keyboard back on its next message; and the state is
re-applied on every sync, because a view's child window appears a beat
after the view is created (New Tab).

## Addendum (2026-11-05): sidebar tab icons (CR-0048)

The sidebar's Favorites and Passwords tabs wear a star and a key beside their names.

## Addendum (2026-12-01): the tab keys, and keys inside a page (FEAT-0159)

The Browser is one window tab holding pages, so the shell's tab keys
mean its pages here:

- **Ctrl+T** (`tab.new`) and **Ctrl+N** (`file.new`) open a new page at
  the home address with the address bar ready to type in - the + of the
  page strip. (Ctrl+N used to open an Editor file from here.)
- **Ctrl+Tab** and **Ctrl+Shift+Tab** (and Ctrl+PageDown / Ctrl+PageUp)
  turn the pages, round the ends.

**While a page has the keyboard** the web view swallows every key, so
none of the app's shortcuts would work exactly where a browser's are
expected. The page hands a short list of them back:

- The list is `PAGE_ACTIONS`: New Tab, New, the four tab-turning actions,
  the two activity ones and Maximize or Restore the Inner Tab
  (BUG-0183) (docs/04 §7) - as they are **bound now**, so
  a rebound key follows. Nothing else: a page can post any message it
  likes, and this list is all a message can make the app do. None of the
  nine changes or sends anything; the most one does is open a tab.
- A page's script could still post one of them with no key pressed, so
  three more things stand in its way. The host takes a key only while
  the keys it names are **held down on the keyboard** at that moment
  (every modifier of the combination; a function key itself when it has
  none - `keys_are_down`), which a script cannot arrange. A key counts
  only from the page that is **showing** in a Browser that is drawn: one
  sent from a page behind another, or while another activity is in front,
  is dropped, not kept. And the tool acts on **one key a frame**.
- `INIT_SCRIPT` listens for `keydown` in the capture phase, builds the
  combination's name the way `KeyCombo::display` does, and for one on
  the list stops the page from seeing it and posts `hs-key:<combo>`. The
  host turns that into `HostEvent::Key`, the tool looks the combination
  up in the keymap and asks the shell to run the action, as if the main
  window had seen the key. A letter or a digit is named as the layout
  types it, as the app's own window reads it.
- Each new document asks which keys those are (`hs-keys?`), and the host
  tells every page again when the list changes, so a key rebound in
  Settings reaches a page that was already open.
- A page with JavaScript switched off runs no script and keeps its keys;
  so does a frame from another site while it has the keyboard. Click the
  address bar or the strip first there.

## Addendum (2026-12-02): Loading before a web view is made (BUG-0095)

Making a WebView2 view has to happen on the UI thread and waits for the
web view's own start-up: 670 ms measured for the first of a run, 100 to
130 ms for each after. It cannot be moved to another thread. The host
therefore says first which page it is about to make
(`BrowserHub::making`), the pane's next frame draws **Loading…** where
the page will be, and the view is made on the frame after that one - a
frame is not on screen until it ends, so making the view in the frame
that draws Loading would hold that very frame back. The window explains
the wait before it starts; the hold itself is as long as before.

A web view is not made ahead of time while the app is idle: one kept
warm costs on the order of a hundred megabytes for a Browser that may
never be opened in that run.

## Addendum (2026-12-31): a page's requests, for the API client (FEAT-0257)

**Whether the web view gives them** was looked at first. WebView2 does: the
DevTools protocol can be asked inside the process
(`CallDevToolsProtocolMethod`, `Network.enable`), with no debugging port, and
names each request's method, address, headers and body, and the status it was
answered with. Linux and macOS have no page area in this app yet; their web
views (webkit2gtk, WKWebView) offer no such report, so this stays with
WebView2.

- **Requests** in the address bar's row (`browser.requests`, Ctrl+Alt+R)
  opens a panel beside the page, in place of the favourite's or login's
  editor. It lists the requests of the page in front from then on, newest
  first: method, status and address, with a filter. What scripts ask for and
  the forms a page sends are listed; *Every Request* adds the page, its
  scripts, styles and pictures.
- A picked request shows its headers and body under the list, a header that
  names a secret masked. **Open in API Client**, or a double-click, opens the
  same request in a new API tab: method, address, headers and body, without
  the headers a client writes by itself (`Host`, `Content-Length`, `sec-*`).
- **What is kept:** at most 500 requests and 32 MB, in memory, the oldest
  going first, and only while the panel is open: closing it forgets them and
  turns the report off, and a page that is not in front reports nothing.
  Bodies over 1 MB and uploaded files are not passed on, which is said.
- **Nothing is written to disk.** In the API client an `Authorization` header
  (Bearer or Basic), or else the first header that names a secret, becomes
  the request's Auth, which goes to the vault when it is saved. The values of
  other such headers and cookies are left out, and named. Until it is saved
  the request is in no tab state and not in History.
- **Not there:** cookies (the web view does not name them here), requests of
  a frame from another site or of a worker, WebSockets, and the answers'
  bodies.
