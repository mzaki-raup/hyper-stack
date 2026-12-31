//! The native web views behind the browser tool (`tool-browser`). A web
//! view needs the window handle and must live on the UI thread, so the
//! shell owns them: one `wry` child view per page, positioned over the
//! rectangle the tool reports each frame, hidden while the tab is not on
//! screen or a modal covers it. Windows uses WebView2; other platforms get
//! a stub that tells the tool web views are unavailable in this build.

use tool_browser::SharedBrowser;

#[cfg(windows)]
mod imp {
    use std::collections::{HashMap, HashSet};
    use std::sync::Arc;

    use parking_lot::{Mutex, RwLock};
    use tool_browser::capture::{self, Captured};
    use tool_browser::{Cmd, HostEvent, INIT_SCRIPT, PageDesire, SharedBrowser, is_blocked};
    use webview2_com::Microsoft::Web::WebView2::Win32::ICoreWebView2DevToolsProtocolEventReceiver;
    use webview2_com::{
        CallDevToolsProtocolMethodCompletedHandler, CoTaskMemPWSTR,
        DevToolsProtocolEventReceivedEventHandler, take_pwstr,
    };

    struct View {
        webview: wry::WebView,
        /// Whether the child window is enabled - `false` while the
        /// address bar holds the keyboard. Kept here so every sync can
        /// re-apply it: WebView2 creates its child window a beat after
        /// `create` returns, and a disable sent before that lands on
        /// nothing (New Tab, 2026-10-29).
        keyboard: bool,
        javascript: bool,
        adblock: bool,
        dark: bool,
        zoom: f64,
        visible: bool,
        bounds: egui::Rect,
        url: String,
        /// Its requests are reported (FEAT-0257), and what they come from.
        capture: bool,
        receivers: Vec<ICoreWebView2DevToolsProtocolEventReceiver>,
    }

    pub struct BrowserHost {
        views: HashMap<u64, View>,
        /// Whether the address bar holds the keyboard right now. Every
        /// view is disabled while it does - and a view created in the
        /// same frame has to be born that way, or it takes the keyboard
        /// back before the field has typed a letter (New Tab, 2026-10-29).
        address_focused: bool,
        /// What the browser tool last said about its address bar; folded
        /// into `address_focused` with egui's own focus state.
        tool_address_focused: bool,
        /// Keep syncing for a moment after a view is created: its child
        /// window appears asynchronously, and the frame that created it
        /// is usually the last one egui paints before going idle.
        settle_until: Option<std::time::Instant>,
        events: Arc<Mutex<Vec<HostEvent>>>,
        blocklist: Arc<RwLock<Vec<String>>>,
        failed: Option<String>,
        /// The Chrome DevTools Protocol port the web views listen on, when
        /// the docked inspector is switched on. `None` keeps the port shut.
        debug_port: Option<u16>,
        /// The inspector web view docked under a page, by page id.
        inspectors: HashMap<u64, View>,
        /// Inspector front-end URLs found by the lookup thread.
        found: Arc<Mutex<HashMap<u64, String>>>,
        /// Pages whose lookup is in flight, so it is asked once.
        looking: HashSet<u64>,
        /// The shortcut keys the pages hand back (`TabDesire::keys`), as
        /// last told to them.
        keys: Arc<Vec<String>>,
        /// Pages whose new document asked which keys those are.
        asked: Arc<Mutex<HashSet<u64>>>,
    }

    impl Default for BrowserHost {
        fn default() -> Self {
            Self {
                views: HashMap::new(),
                address_focused: false,
                tool_address_focused: false,
                settle_until: None,
                events: Arc::new(Mutex::new(Vec::new())),
                blocklist: Arc::new(RwLock::new(Vec::new())),
                failed: None,
                debug_port: None,
                inspectors: HashMap::new(),
                found: Arc::new(Mutex::new(HashMap::new())),
                looking: HashSet::new(),
                keys: Arc::default(),
                asked: Arc::new(Mutex::new(HashSet::new())),
            }
        }
    }

    use wry::WebViewBuilderExtWindows as _;

    impl BrowserHost {
        /// `silent` builds a view whose own navigation is not reported as
        /// the page's: the docked inspector loads a URL of its own, and the
        /// address bar must not follow it.
        fn create(
            &mut self,
            frame: &eframe::Frame,
            ctx: &egui::Context,
            page: &PageDesire,
            bounds: egui::Rect,
            ppp: f32,
            silent: bool,
        ) -> Result<View, String> {
            let events = self.events.clone();
            let blocklist = self.blocklist.clone();
            let id = page.id;
            let adblock = page.adblock;
            let mut builder = wry::WebViewBuilder::new()
                // Giving arguments replaces wry's own, so its two are
                // repeated here. The debugging port is only added when the
                // docked inspector is on.
                .with_additional_browser_args(match self.debug_port {
                    Some(port) => format!(
                        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection                          --remote-debugging-port={port}                          --remote-allow-origins=http://127.0.0.1:{port}"
                    ),
                    None => {
                        "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection".to_string()
                    }
                })
                .with_devtools(true)
                .with_hotkeys_zoom(true)
                .with_initialization_script(format!(
                    "{INIT_SCRIPT}\nwindow.__hs.ads({}); window.__hs.dark({});",
                    page.adblock, page.dark
                ))
                .with_bounds(to_bounds(bounds, ppp));
            if !silent {
                builder = builder
                    .with_document_title_changed_handler({
                        let events = events.clone();
                        move |title| events.lock().push(HostEvent::Title(id, title))
                    })
                    .with_on_page_load_handler({
                        let events = events.clone();
                        move |event, url| {
                            let loading = matches!(event, wry::PageLoadEvent::Started);
                            let mut ev = events.lock();
                            ev.push(HostEvent::Loading(id, loading));
                            ev.push(HostEvent::Url(id, url));
                        }
                    })
                    .with_navigation_handler({
                        let events = events.clone();
                        let blocklist = blocklist.clone();
                        move |url| {
                            if adblock && is_blocked(&url, &blocklist.read()) {
                                events.lock().push(HostEvent::Blocked(id, url));
                                false
                            } else {
                                true
                            }
                        }
                    })
                    .with_new_window_req_handler({
                        let events = events.clone();
                        move |url, _features| {
                            events.lock().push(HostEvent::NewWindow(id, url));
                            wry::NewWindowResponse::Deny
                        }
                    })
                    // The page's two messages (`INIT_SCRIPT`): which keys
                    // to hand back, and one of them pressed. Anything else
                    // a page posts is dropped; what a key may do is the
                    // tool's short list, not the page's say.
                    .with_ipc_handler({
                        let events = events.clone();
                        let asked = self.asked.clone();
                        let ctx = ctx.clone();
                        move |request| {
                            let body = request.body();
                            if body == "hs-keys?" {
                                asked.lock().insert(id);
                            } else if let Some(combo) = body.strip_prefix("hs-key:")
                                && combo.len() <= 40
                                && keys_are_down(combo)
                            {
                                events.lock().push(HostEvent::Key(id, combo.to_string()));
                            } else {
                                return;
                            }
                            ctx.request_repaint();
                        }
                    });
            }
            if !page.javascript {
                builder = builder.with_javascript_disabled();
            }
            if !page.url.is_empty() {
                builder = builder.with_url(&page.url);
            }
            let webview = builder
                .build_as_child(frame)
                .map_err(|e| format!("WebView2: {e}"))?;
            if (page.zoom - 1.0).abs() > 0.01 {
                let _ = webview.zoom(page.zoom);
            }
            Ok(View {
                keyboard: true,
                webview,
                javascript: page.javascript,
                adblock: page.adblock,
                dark: page.dark,
                zoom: page.zoom,
                visible: true,
                bounds,
                url: page.url.clone(),
                capture: false,
                receivers: Vec::new(),
            })
        }

        /// Turn the docked inspector on or off. The web views listen for the
        /// DevTools protocol only while it is on, and the port is chosen once
        /// per run; flipping it rebuilds the views, because the arguments a
        /// web view starts with cannot be changed afterwards.
        pub fn set_devtools_panel(&mut self, on: bool) {
            match (on, self.debug_port) {
                (true, None) => {
                    // A free port, asked for by binding and letting go.
                    let port = std::net::TcpListener::bind("127.0.0.1:0")
                        .ok()
                        .and_then(|l| l.local_addr().ok())
                        .map(|a| a.port());
                    match port {
                        Some(p) => {
                            tracing::info!("browser: devtools protocol on 127.0.0.1:{p}");
                            self.debug_port = Some(p);
                            self.views.clear();
                        }
                        None => tracing::warn!("browser: no free port for the inspector"),
                    }
                }
                (false, Some(_)) => {
                    self.debug_port = None;
                    self.inspectors.clear();
                    self.found.lock().clear();
                    self.looking.clear();
                    self.views.clear();
                }
                _ => {}
            }
        }

        /// Ask the web view's debugging port which target is this page, and
        /// remember the inspector URL for it. One short-lived thread: the UI
        /// thread never waits on the network (ADR-013).
        fn start_lookup(&mut self, page_id: u64, url: String) {
            let Some(port) = self.debug_port else {
                return;
            };
            if !self.looking.insert(page_id) {
                return;
            }
            let found = self.found.clone();
            std::thread::spawn(move || {
                // Up to a few seconds: the target appears once the page has
                // loaded, which may be after the button was pressed.
                for _ in 0..20 {
                    if let Some(u) = super::inspector_url(port, &url) {
                        found.lock().insert(page_id, u);
                        return;
                    }
                    std::thread::sleep(std::time::Duration::from_millis(250));
                }
                tracing::warn!("inspector: gave up looking for the target of {url}");
            });
        }

        /// The page's rectangle, and the inspector's under it when it is open.
        fn split(rect: egui::Rect) -> (egui::Rect, egui::Rect) {
            let line = rect.top() + (rect.height() * 0.6).max(80.0).min(rect.height() - 80.0);
            (
                egui::Rect::from_min_max(rect.min, egui::pos2(rect.max.x, line)),
                egui::Rect::from_min_max(egui::pos2(rect.min.x, line), rect.max),
            )
        }

        /// Once per frame, after the tools drew: place, show, hide, create
        /// and drop views to match what the browser tabs asked for.
        pub fn sync(
            &mut self,
            frame: &eframe::Frame,
            ctx: &egui::Context,
            hub: &SharedBrowser,
            overlay: bool,
            blocklist: &[String],
        ) {
            {
                let mut bl = self.blocklist.write();
                if bl.as_slice() != blocklist {
                    *bl = blocklist.to_vec();
                }
            }
            let ppp = ctx.pixels_per_point();
            let mut hub = hub.lock();
            if let Some(e) = &self.failed {
                hub.available = Some(false);
                hub.host_error = Some(e.clone());
            } else {
                hub.available = Some(true);
            }
            let mut wanted: HashSet<u64> = HashSet::new();
            let mut creations: Vec<(PageDesire, egui::Rect)> = Vec::new();
            // (page, where its inspector goes) for this frame.
            let mut inspector_wanted: Vec<(u64, Option<egui::Rect>)> = Vec::new();
            let mut shown: HashSet<u64> = HashSet::new();
            let mut keys: Option<Arc<Vec<String>>> = None;
            for tab in hub.tabs.values_mut() {
                if tab.rect.is_some() {
                    keys = Some(tab.keys.clone());
                }
                for cmd in tab.commands.drain(..) {
                    let (id, js) = match &cmd {
                        Cmd::Navigate(id, url) => {
                            if let Some(v) = self.views.get_mut(id) {
                                v.url = url.clone();
                                let _ = v.webview.load_url(url);
                            }
                            continue;
                        }
                        Cmd::Back(id) => (*id, "history.back()"),
                        Cmd::Forward(id) => (*id, "history.forward()"),
                        Cmd::Reload(id) => {
                            if let Some(v) = self.views.get(id) {
                                let _ = v.webview.reload();
                            }
                            continue;
                        }
                        Cmd::Stop(id) => (*id, "window.stop()"),
                        Cmd::Script(id, js) => {
                            if let Some(v) = self.views.get(id) {
                                let _ = v.webview.evaluate_script(js);
                            }
                            continue;
                        }
                        Cmd::DevTools(id) => {
                            if let Some(v) = self.views.get(id) {
                                v.webview.open_devtools();
                            }
                            continue;
                        }
                        Cmd::Print(id) => {
                            if let Some(v) = self.views.get(id) {
                                let _ = v.webview.print();
                            }
                            continue;
                        }
                        Cmd::AddressFocus(on) => {
                            // Recorded here, applied below to every view
                            // on every sync - see `enforce_keyboard`.
                            if self.tool_address_focused != *on {
                                tracing::debug!(on, "browser host: address bar focus");
                            }
                            self.tool_address_focused = *on;
                            continue;
                        }
                        Cmd::ClearData(id) => {
                            if let Some(v) = self.views.get(id) {
                                let _ = v.webview.clear_all_browsing_data();
                            }
                            continue;
                        }
                    };
                    if let Some(v) = self.views.get(&id) {
                        let _ = v.webview.evaluate_script(js);
                    }
                }
                for page in &tab.pages {
                    wanted.insert(page.id);
                    let is_active = tab.active_page == Some(page.id);
                    let whole = tab.rect.filter(|_| is_active && !overlay);
                    // With the inspector open the page keeps the top of the
                    // area and the inspector takes the bottom of it.
                    let docked = page.devtools && self.debug_port.is_some();
                    let (rect, dev_rect) = match (whole, docked) {
                        (Some(r), true) => {
                            let (top, bottom) = Self::split(r);
                            (Some(top), Some(bottom))
                        }
                        (r, _) => (r, None),
                    };
                    if docked {
                        if !self.inspectors.contains_key(&page.id) {
                            self.start_lookup(page.id, page.url.clone());
                        }
                    } else {
                        self.inspectors.remove(&page.id);
                        self.looking.remove(&page.id);
                        self.found.lock().remove(&page.id);
                    }
                    inspector_wanted.push((page.id, dev_rect));
                    match self.views.get_mut(&page.id) {
                        Some(v) => {
                            if v.javascript != page.javascript {
                                // JavaScript is fixed at creation: rebuild.
                                self.views.remove(&page.id);
                                if let Some(r) = rect {
                                    creations.push((page.clone(), r));
                                }
                                continue;
                            }
                            // Only while it shows: nobody takes what a
                            // page behind another reports.
                            let capture = page.capture && is_active && tab.rect.is_some();
                            if v.capture != capture {
                                v.capture = capture;
                                if let Err(e) = set_capture(v, page.id, &self.events, ctx) {
                                    tracing::warn!("browser host: requests: {e}");
                                    let e = HostEvent::Error(page.id, e.to_string());
                                    self.events.lock().push(e);
                                }
                            }
                            if v.adblock != page.adblock {
                                v.adblock = page.adblock;
                                let _ = v.webview.evaluate_script(&format!(
                                    "window.__hs && window.__hs.ads({})",
                                    page.adblock
                                ));
                            }
                            if v.dark != page.dark {
                                v.dark = page.dark;
                                let _ = v.webview.evaluate_script(&format!(
                                    "window.__hs && window.__hs.dark({})",
                                    page.dark
                                ));
                            }
                            if (v.zoom - page.zoom).abs() > 0.001 {
                                v.zoom = page.zoom;
                                let _ = v.webview.zoom(page.zoom);
                            }
                            match rect {
                                Some(r) => {
                                    if r != v.bounds {
                                        v.bounds = r;
                                        let _ = v.webview.set_bounds(to_bounds(r, ppp));
                                    }
                                    if !v.visible {
                                        v.visible = true;
                                        let _ = v.webview.set_visible(true);
                                    }
                                    shown.insert(page.id);
                                }
                                None => {
                                    if v.visible {
                                        v.visible = false;
                                        let _ = v.webview.set_visible(false);
                                        refocus_parent(frame);
                                        ctx.request_repaint();
                                    }
                                }
                            }
                        }
                        None => {
                            if let Some(r) = rect
                                && self.failed.is_none()
                            {
                                creations.push((page.clone(), r));
                            }
                        }
                    }
                }
                tab.rect = None;
            }
            // A page that is gone, or no longer the one in front, is not
            // about to be made.
            hub.making
                .retain(|id, _| creations.iter().any(|(page, _)| page.id == *id));
            for (page, rect) in creations {
                // Said, then drawn as Loading, then made: the view is
                // made on the frame after the one that shows Loading, so
                // that line is on screen for the hold that follows.
                if !tool_browser::make_now(&mut hub.making, page.id) {
                    ctx.request_repaint();
                    continue;
                }
                hub.making.remove(&page.id);
                match self.create(frame, ctx, &page, rect, ppp, false) {
                    Ok(v) => {
                        shown.insert(page.id);
                        self.views.insert(page.id, v);
                        self.settle_until = Some(
                            std::time::Instant::now() + std::time::Duration::from_millis(1500),
                        );
                    }
                    Err(e) => {
                        tracing::warn!("browser host: {e}");
                        self.failed = Some(e.clone());
                        hub.available = Some(false);
                        hub.host_error = Some(e);
                    }
                }
            }
            // The inspector views: one under each page that asked for one.
            for (page_id, dev_rect) in inspector_wanted {
                let Some(r) = dev_rect else {
                    if let Some(v) = self.inspectors.get_mut(&page_id)
                        && v.visible
                    {
                        v.visible = false;
                        let _ = v.webview.set_visible(false);
                    }
                    continue;
                };
                match self.inspectors.get_mut(&page_id) {
                    Some(v) => {
                        if r != v.bounds {
                            v.bounds = r;
                            let _ = v.webview.set_bounds(to_bounds(r, ppp));
                        }
                        if !v.visible {
                            v.visible = true;
                            let _ = v.webview.set_visible(true);
                        }
                    }
                    None => {
                        let url = self.found.lock().get(&page_id).cloned();
                        if let Some(url) = url {
                            let page = PageDesire {
                                id: page_id,
                                url,
                                javascript: true,
                                adblock: false,
                                dark: false,
                                zoom: 1.0,
                                devtools: false,
                                capture: false,
                            };
                            match self.create(frame, ctx, &page, r, ppp, true) {
                                Ok(v) => {
                                    self.inspectors.insert(page_id, v);
                                }
                                Err(e) => tracing::warn!("inspector: {e}"),
                            }
                        }
                    }
                }
            }
            let gone: Vec<u64> = self
                .views
                .keys()
                .filter(|id| !wanted.contains(id))
                .copied()
                .collect();
            for id in gone {
                self.views.remove(&id);
                self.inspectors.remove(&id);
                self.looking.remove(&id);
                self.found.lock().remove(&id);
            }
            // Tell the pages which keys to hand back: every page when the
            // list changes, and a page whose new document asked.
            let asked: HashSet<u64> = std::mem::take(&mut *self.asked.lock());
            let mut changed = false;
            if let Some(k) = keys
                && !Arc::ptr_eq(&k, &self.keys)
            {
                changed = *k != *self.keys;
                self.keys = k;
            }
            if changed || !asked.is_empty() {
                let script = format!(
                    "window.__hs && window.__hs.keys({})",
                    serde_json::to_string(&*self.keys).unwrap_or_else(|_| "[]".into())
                );
                for (id, v) in &self.views {
                    if changed || asked.contains(id) {
                        let _ = v.webview.evaluate_script(&script);
                    }
                }
            }
            let mut hid_any = false;
            for (id, v) in self.views.iter_mut() {
                if !shown.contains(id) && v.visible {
                    v.visible = false;
                    let _ = v.webview.set_visible(false);
                    hid_any = true;
                }
            }
            if hid_any {
                refocus_parent(frame);
                ctx.request_repaint();
            }
            // Who should have the keyboard. A WebView2 child that holds
            // native focus makes winit report the *main window* as
            // unfocused, and egui then refuses to give any widget focus
            // - so a click on the address bar drew a field that could
            // not be typed into, and the tool's own "address bar is
            // focused" signal never fired at all. The host reads egui's
            // state directly: a click landing on egui rather than on a
            // view takes native focus back, and while any egui text
            // field holds focus the views are kept disabled so the child
            // cannot take it again on its next message (2026-10-29).
            let typing = ctx.egui_wants_keyboard_input();
            let (pressed, at) = ctx.input(|i| (i.pointer.any_pressed(), i.pointer.interact_pos()));
            let over_view = at.is_some_and(|p| {
                self.views
                    .values()
                    .any(|v| v.visible && v.bounds.contains(p))
            });
            let window_focused = ctx.input(|i| i.focused);
            self.address_focused = typing || self.tool_address_focused;
            self.enforce_keyboard(frame);
            if takes_focus_back(pressed && !over_view, typing, window_focused, || {
                in_front(frame)
            }) {
                refocus_parent(frame);
                ctx.request_repaint();
            }
            if let Some(until) = self.settle_until {
                if std::time::Instant::now() < until {
                    // While a new view settles, keep the keyboard on the
                    // main window if the address bar wants it: the child
                    // takes it on creation and again when its first
                    // navigation completes.
                    if self.address_focused {
                        refocus_parent(frame);
                    }
                    ctx.request_repaint_after(std::time::Duration::from_millis(50));
                } else {
                    self.settle_until = None;
                }
            }
            // A key counts only from a page that is showing now. One sent
            // while the Browser is not drawn, or by a page behind another,
            // is dropped here rather than kept for when it is next looked
            // at.
            let mut news = std::mem::take(&mut *self.events.lock());
            news.retain(|e| !matches!(e, HostEvent::Key(id, _) if !shown.contains(id)));
            hub.events.append(&mut news);
            if !hub.events.is_empty() {
                ctx.request_repaint();
            }
        }

        /// Hold the keyboard where the address bar wants it.
        ///
        /// Asking politely does not work: `SetFocus` on the parent and
        /// wry's own `focus_parent` both hand the keyboard over and the
        /// WebView2 child takes it straight back on its next message, so
        /// the address bar could never be typed into. A *disabled*
        /// window cannot be focused at all, which is the only thing that
        /// holds; it is enabled again the moment the field gives the
        /// keyboard up. Done every sync rather than once per request,
        /// because a view's child window may not exist yet when the
        /// request comes - the New Tab case - and a disable sent then
        /// lands on nothing (owner's report, 2026-10-29).
        fn enforce_keyboard(&mut self, frame: &eframe::Frame) {
            let want = !self.address_focused;
            let mut took_back = false;
            for v in self.views.values_mut() {
                if v.keyboard != want {
                    enable_webview(&v.webview, want);
                    // Only count it applied once the child exists.
                    use wry::WebViewExtWindows;
                    let hwnd = v.webview.hwnd().0 as isize;
                    if hwnd != 0 {
                        v.keyboard = want;
                        if !want {
                            let _ = v.webview.focus_parent();
                            took_back = true;
                        }
                    }
                }
            }
            if took_back {
                refocus_parent(frame);
            }
        }
    }

    /// Whether the keys a page says were pressed are held down on the
    /// keyboard right now. A page's script can post `hs-key:` without any
    /// key being pressed; it cannot press the user's Ctrl or Alt. Every
    /// modifier the combination names has to be down; one with no
    /// modifier is a function key, which has to be down itself; anything
    /// else is refused.
    fn keys_are_down(combo: &str) -> bool {
        unsafe extern "system" {
            fn GetAsyncKeyState(key: i32) -> i16;
        }
        // SAFETY: a plain user32 call that reads the keyboard's state.
        let down = |key: i32| unsafe { GetAsyncKeyState(key) } < 0;
        let mut named = false;
        for part in combo.split('+') {
            let key = match part {
                "Shift" => 0x10,
                "Ctrl" => 0x11,
                "Alt" => 0x12,
                _ => continue,
            };
            named = true;
            if !down(key) {
                return false;
            }
        }
        named
            || combo
                .strip_prefix('F')
                .and_then(|n| n.parse::<i32>().ok())
                .filter(|n| (1..=12).contains(n))
                .is_some_and(|n| down(0x6F + n))
    }

    /// Let the web view take the keyboard, or hold it off. Disabling the
    /// child window is what actually keeps WebView2 from grabbing focus
    /// back; nothing gentler survives its next message.
    fn enable_webview(webview: &wry::WebView, enabled: bool) {
        use wry::WebViewExtWindows;
        unsafe extern "system" {
            fn EnableWindow(hwnd: isize, enable: i32) -> i32;
        }
        let hwnd = webview.hwnd().0 as isize;
        if hwnd == 0 {
            return;
        }
        // SAFETY: a plain user32 call with the view's own child handle.
        unsafe {
            EnableWindow(hwnd, i32::from(enabled));
        }
    }

    /// Whether the main window should take the keyboard back from a page.
    /// Only while it is the window in front: behind another program it is
    /// without the focus as well, and asking then drew a frame after a
    /// frame for as long as the cursor was in a field (BUG-0217).
    fn takes_focus_back(
        pressed: bool,
        typing: bool,
        focused: bool,
        in_front: impl FnOnce() -> bool,
    ) -> bool {
        (pressed || typing) && !focused && in_front()
    }

    /// Whether the main window is the one the user has in front.
    pub(crate) fn in_front(frame: &eframe::Frame) -> bool {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        unsafe extern "system" {
            fn GetForegroundWindow() -> isize;
        }
        // SAFETY: a plain user32 call without arguments.
        let front = unsafe { GetForegroundWindow() };
        frame
            .window_handle()
            .is_ok_and(|h| matches!(h.as_raw(), RawWindowHandle::Win32(w) if w.hwnd.get() == front))
    }

    /// Give keyboard focus back to the main window: a WebView2 child keeps
    /// it even when hidden, and every keystroke would vanish into it.
    pub(crate) fn refocus_parent(frame: &eframe::Frame) {
        use raw_window_handle::{HasWindowHandle, RawWindowHandle};
        if let Ok(h) = frame.window_handle()
            && let RawWindowHandle::Win32(w) = h.as_raw()
        {
            unsafe extern "system" {
                fn SetFocus(hwnd: isize) -> isize;
            }
            // SAFETY: a plain user32 call with the window's own handle.
            unsafe {
                SetFocus(w.hwnd.get());
            }
        }
    }

    /// Have the web view report the page's requests, or stop it. They come
    /// over the DevTools protocol inside the process: no port is opened.
    fn set_capture(
        v: &mut View,
        page: u64,
        events: &Arc<Mutex<Vec<HostEvent>>>,
        ctx: &egui::Context,
    ) -> webview2_com::Result<()> {
        use wry::WebViewExtWindows;
        let core = v.webview.webview();
        let text = |t: &str| CoTaskMemPWSTR::from(t);
        if v.capture && v.receivers.is_empty() {
            for name in ["Network.requestWillBeSent", "Network.responseReceived"] {
                let sent = name.ends_with("Sent");
                let (events, ctx) = (events.clone(), ctx.clone());
                let handler =
                    DevToolsProtocolEventReceivedEventHandler::create(Box::new(move |_, args| {
                        let Some(args) = args else {
                            return Ok(());
                        };
                        let mut json = Default::default();
                        // SAFETY: a call on the live arguments of this
                        // event; the string it gives is ours to free, which
                        // `take_pwstr` does.
                        let json = unsafe {
                            args.ParameterObjectAsJson(&mut json)?;
                            take_pwstr(json)
                        };
                        let event = if sent {
                            Captured::from_event(&json)
                                .map(|c| HostEvent::Request(page, Box::new(c)))
                        } else {
                            capture::answered(&json)
                                .map(|(id, status)| HostEvent::Answered(page, id, status))
                        };
                        if let Some(event) = event {
                            events.lock().push(event);
                            ctx.request_repaint();
                        }
                        Ok(())
                    }));
                let mut token = 0;
                // SAFETY: calls on the view's own COM object, on the UI
                // thread it lives on; the strings outlive the calls.
                unsafe {
                    let receiver =
                        core.GetDevToolsProtocolEventReceiver(*text(name).as_ref().as_pcwstr())?;
                    receiver.add_DevToolsProtocolEventReceived(&handler, &mut token)?;
                    v.receivers.push(receiver);
                }
            }
        }
        let (method, params) = if v.capture {
            let max = capture::MAX_BODY;
            ("Network.enable", format!("{{\"maxPostDataSize\":{max}}}"))
        } else {
            ("Network.disable", "{}".to_string())
        };
        let (method, params) = (text(method), text(&params));
        let done = CallDevToolsProtocolMethodCompletedHandler::create(Box::new(|_, _| Ok(())));
        // SAFETY: as above.
        unsafe {
            core.CallDevToolsProtocolMethod(
                *method.as_ref().as_pcwstr(),
                *params.as_ref().as_pcwstr(),
                &done,
            )?;
        }
        Ok(())
    }

    pub(crate) fn to_bounds(r: egui::Rect, ppp: f32) -> wry::Rect {
        wry::Rect {
            position: wry::dpi::Position::Physical(wry::dpi::PhysicalPosition::new(
                (r.left() * ppp).round() as i32,
                (r.top() * ppp).round() as i32,
            )),
            size: wry::dpi::Size::Physical(wry::dpi::PhysicalSize::new(
                (r.width() * ppp).round().max(1.0) as u32,
                (r.height() * ppp).round().max(1.0) as u32,
            )),
        }
    }

    #[cfg(test)]
    mod tests {
        use super::takes_focus_back;

        /// BUG-0217: with the cursor in a field, the focus is taken back
        /// from a page, not from another program.
        #[test]
        fn the_focus_is_taken_back_only_while_the_window_is_in_front() {
            assert!(takes_focus_back(false, true, false, || true));
            assert!(takes_focus_back(true, false, false, || true));
            assert!(!takes_focus_back(false, true, false, || false));
            assert!(!takes_focus_back(false, true, true, || true));
            assert!(!takes_focus_back(false, false, false, || true));
        }
    }
}

#[cfg(not(windows))]
mod imp {
    use tool_browser::SharedBrowser;

    #[derive(Default)]
    pub struct BrowserHost;

    impl BrowserHost {
        /// There is no web view to inspect on this platform.
        pub fn set_devtools_panel(&mut self, _on: bool) {}

        pub fn sync(
            &mut self,
            _frame: &eframe::Frame,
            _ctx: &egui::Context,
            hub: &SharedBrowser,
            _overlay: bool,
            _blocklist: &[String],
        ) {
            let mut hub = hub.lock();
            hub.available = Some(false);
            hub.host_error = Some(
                "Native web views are built on Windows (WebView2) only in this release.".into(),
            );
            for tab in hub.tabs.values_mut() {
                tab.commands.clear();
                tab.rect = None;
            }
        }
    }
}

pub use imp::BrowserHost;
#[cfg(windows)]
pub(crate) use imp::{in_front, refocus_parent, to_bounds};

/// Convenience for the shell.
pub fn new_hub() -> SharedBrowser {
    SharedBrowser::default()
}

/// Ask the debugging port for the page target that is showing `url`, and
/// build the front-end URL for it. The front end is served by the web view
/// itself, so nothing leaves the machine.
#[cfg(windows)]
fn inspector_url(port: u16, url: &str) -> Option<String> {
    use std::io::{Read, Write};
    let mut stream = std::net::TcpStream::connect(("127.0.0.1", port)).ok()?;
    stream
        .set_read_timeout(Some(std::time::Duration::from_secs(2)))
        .ok()?;
    stream
        .write_all(b"GET /json/list HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")
        .ok()?;
    // Read what arrives rather than waiting for the close: the server may
    // hold the connection open, and a read timeout would then throw away a
    // reply that is already here.
    let mut raw: Vec<u8> = Vec::new();
    let mut buf = [0u8; 4096];
    loop {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => {
                raw.extend_from_slice(&buf[..n]);
                if raw.trim_ascii_end().ends_with(b"]") {
                    break;
                }
            }
            Err(_) => break,
        }
    }
    let body = String::from_utf8_lossy(&raw).into_owned();
    let json = body.split_once("\r\n\r\n").map(|(_, b)| b)?;
    let targets: serde_json::Value = serde_json::from_str(json.trim()).ok()?;
    let list = targets.as_array()?;
    let pick = list
        .iter()
        .find(|t| {
            t.get("type").and_then(|v| v.as_str()) == Some("page")
                && t.get("url").and_then(|v| v.as_str()) == Some(url)
        })
        .or_else(|| {
            list.iter()
                .find(|t| t.get("type").and_then(|v| v.as_str()) == Some("page"))
        })?;
    let id = pick.get("id").and_then(|v| v.as_str())?;
    Some(format!(
        "http://127.0.0.1:{port}/devtools/inspector.html?ws=127.0.0.1:{port}/devtools/page/{id}"
    ))
}
