//! The web view that shows a mail's own HTML at a width (FEAT-0241,
//! ADR-046). A mail is a stranger's page: what it may do is
//! `tool_email::width::POLICY`, and this view adds what a policy cannot
//! say. It runs no script, goes to one address, opens and downloads
//! nothing, keeps nothing, and its browser process has no network. It
//! shares no process, profile or folder with the Browser's views.

#[cfg(windows)]
mod imp {
    use std::path::Path;
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use parking_lot::Mutex;
    use tool_email::width::{BROWSER_ARGS, POLICY, Page, SCHEME, Want};
    use wry::WebViewBuilderExtWindows as _;

    use crate::browser_host::{in_front, refocus_parent, to_bounds};

    /// How long a view nobody looks at is kept: long enough to go to
    /// another tab and back, since making one holds the window.
    const KEEP: Duration = Duration::from_secs(30);

    struct View {
        webview: wry::WebView,
        page: Arc<Page>,
        bounds: egui::Rect,
        zoom: f64,
        visible: bool,
        seen: Instant,
    }

    #[derive(Default)]
    pub struct MailView {
        view: Option<View>,
        /// The mail the view answers for.
        shown: Arc<Mutex<Option<Arc<Page>>>>,
        /// Frames a view has been wanted, so the one that says Loading is
        /// on screen before the window is held.
        waited: u8,
        /// The folder was cleared of what an earlier run left.
        cleared: bool,
        failed: bool,
    }

    impl MailView {
        /// Once a frame, after the tools drew. `covered`: something of
        /// egui's is over the page, which a native view would hide.
        pub fn sync(
            &mut self,
            frame: &eframe::Frame,
            ctx: &egui::Context,
            covered: bool,
            dir: &Path,
        ) {
            let want = tool_email::width::take(ctx).filter(|_| !covered && !self.failed);
            let Some(want) = want else {
                self.waited = 0;
                self.rest(frame, ctx);
                return;
            };
            // CSS pixels are the screen's, egui's are the interface zoom's.
            let ppp = ctx.pixels_per_point();
            let native = ctx.native_pixels_per_point().unwrap_or(ppp);
            let zoom = f64::from(want.rect.width() * ppp / (want.width * native));
            let Some(v) = &mut self.view else {
                self.waited += 1;
                if self.waited < 3 {
                    ctx.request_repaint();
                    return;
                }
                self.waited = 0;
                match self.create(frame, &want, zoom, ppp, dir) {
                    Ok(v) => self.view = Some(v),
                    Err(e) => {
                        tracing::warn!("mail view: {e}");
                        self.failed = true;
                        tool_email::width::set_failed(ctx, e);
                        ctx.request_repaint();
                    }
                }
                return;
            };
            v.seen = Instant::now();
            if !Arc::ptr_eq(&v.page, &want.page) {
                v.page = want.page.clone();
                *self.shown.lock() = Some(want.page.clone());
                let _ = v.webview.load_url(&want.page.url());
            }
            if v.bounds != want.rect {
                v.bounds = want.rect;
                let _ = v.webview.set_bounds(to_bounds(want.rect, ppp));
            }
            if (v.zoom - zoom).abs() > 0.001 {
                v.zoom = zoom;
                let _ = v.webview.zoom(zoom);
            }
            if !v.visible {
                v.visible = true;
                let _ = v.webview.set_visible(true);
            }
            // There is nothing to type in a mail, and a view with the
            // keyboard would swallow the app's shortcuts.
            if !ctx.input(|i| i.focused) && in_front(frame) {
                refocus_parent(frame);
                ctx.request_repaint();
            }
        }

        /// Nobody looks: hide the view, and end it after a while.
        fn rest(&mut self, frame: &eframe::Frame, ctx: &egui::Context) {
            let Some(v) = &mut self.view else {
                return;
            };
            if v.visible {
                v.visible = false;
                let _ = v.webview.set_visible(false);
                refocus_parent(frame);
            }
            let left = KEEP.saturating_sub(v.seen.elapsed());
            if left.is_zero() {
                self.view = None;
                *self.shown.lock() = None;
            } else {
                // Asked on every frame: a frame drawn for something else
                // forgets what an earlier one asked for.
                ctx.request_repaint_after(left);
            }
        }

        fn create(
            &mut self,
            frame: &eframe::Frame,
            want: &Want,
            zoom: f64,
            ppp: f32,
            dir: &Path,
        ) -> Result<View, String> {
            if !self.cleared {
                self.cleared = true;
                let _ = std::fs::remove_dir_all(dir);
            }
            *self.shown.lock() = Some(want.page.clone());
            let served = self.shown.clone();
            let going = self.shown.clone();
            let mut context = wry::WebContext::new(Some(dir.to_path_buf()));
            let webview = wry::WebViewBuilder::new_with_web_context(&mut context)
                .with_additional_browser_args(BROWSER_ARGS)
                .with_scroll_bar_style(wry::ScrollBarStyle::FluentOverlay)
                .with_default_context_menus(false)
                .with_browser_accelerator_keys(false)
                .with_theme(wry::Theme::Light)
                .with_incognito(true)
                .with_javascript_disabled()
                .with_devtools(false)
                .with_hotkeys_zoom(false)
                .with_clipboard(false)
                .with_focused(false)
                .with_custom_protocol(SCHEME.into(), move |_, request| {
                    answer(served.lock().as_deref(), request.uri().path())
                })
                .with_navigation_handler(move |url| {
                    let ok = going.lock().as_ref().is_some_and(|p| goes_to(&url, p));
                    if !ok {
                        // The address may carry a token: it is not logged.
                        tracing::info!("mail view: refused to leave the mail");
                    }
                    ok
                })
                .with_new_window_req_handler(|_, _| wry::NewWindowResponse::Deny)
                .with_download_started_handler(|_, _| false)
                .with_bounds(to_bounds(want.rect, ppp))
                .with_url(want.page.url())
                .build_as_child(frame)
                .map_err(|e| format!("WebView2: {e}"))?;
            let _ = webview.zoom(zoom);
            Ok(View {
                webview,
                page: want.page.clone(),
                bounds: want.rect,
                zoom,
                visible: true,
                seen: Instant::now(),
            })
        }
    }

    /// The view goes to the mail it shows and nowhere else.
    fn goes_to(url: &str, page: &Page) -> bool {
        url.split('#').next() == Some(page.url().as_str())
    }

    fn answer(
        page: Option<&Page>,
        path: &str,
    ) -> wry::http::Response<std::borrow::Cow<'static, [u8]>> {
        let found = page.and_then(|p| p.answer(path));
        let (status, kind, body) = match found {
            Some((kind, bytes)) => (200, kind, bytes.to_vec()),
            None => (404, "text/plain", Vec::new()),
        };
        let mut r = wry::http::Response::new(body.into());
        *r.status_mut() = wry::http::StatusCode::from_u16(status).unwrap_or_default();
        for (name, value) in [
            ("content-type", kind),
            ("content-security-policy", POLICY),
            ("x-content-type-options", "nosniff"),
            ("referrer-policy", "no-referrer"),
            ("x-dns-prefetch-control", "off"),
            ("cache-control", "no-store"),
        ] {
            r.headers_mut()
                .insert(name, wry::http::HeaderValue::from_static(value));
        }
        r
    }

    #[cfg(test)]
    mod tests {
        use super::*;
        use tool_email::width::ORIGIN;

        #[test]
        fn every_answer_carries_the_policy_and_only_the_mail_is_gone_to() {
            let page = Page::new("<p>Hello</p>", Vec::new());
            let url = page.url();
            let path = url.strip_prefix(ORIGIN).unwrap();
            for (path, status) in [(path, 200), ("/0", 404), ("/secrets.vault", 404)] {
                let r = answer(Some(&page), path);
                assert_eq!(r.status(), status, "{path}");
                assert_eq!(r.headers()["content-security-policy"], POLICY);
                assert_eq!(r.headers()["x-content-type-options"], "nosniff");
            }
            assert_eq!(answer(None, path).status(), 404, "no mail, no answer");
            assert!(goes_to(&url, &page) && goes_to(&format!("{url}#part-2"), &page));
            for other in [
                "https://shop.test/reset?t=1",
                "mailto:ada@shop.test",
                "file:///C:/Windows/win.ini",
                "ms-settings:",
                "about:blank",
                "data:text/html,<p>x",
                &format!("{url}0"),
                &format!("{ORIGIN}/"),
            ] {
                assert!(!goes_to(other, &page), "{other}");
            }
        }
    }
}

#[cfg(not(windows))]
mod imp {
    #[derive(Default)]
    pub struct MailView;

    impl MailView {
        pub fn sync(
            &mut self,
            _frame: &eframe::Frame,
            ctx: &egui::Context,
            _covered: bool,
            _dir: &std::path::Path,
        ) {
            if tool_email::width::take(ctx).is_some() {
                tool_email::width::set_failed(ctx, "WebView2 is on Windows only".into());
                ctx.request_repaint();
            }
        }
    }
}

pub use imp::MailView;
