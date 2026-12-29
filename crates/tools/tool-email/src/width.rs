//! The width view (docs/tools/email.md, FEAT-0241): a mail's own HTML at
//! the width of a phone or a desktop. A mail is a stranger's page, so what
//! it may do is decided here and nowhere else: it may be looked at.
//!
//! egui draws no HTML. The tab asks for a [`Page`] at a place, each frame
//! it wants it, and the shell's web view (`hyperstack::mail_view`) shows
//! it under [`POLICY`]. Where the build has no web view, [`failed`] says so.

use std::sync::Arc;

use egui::load::Bytes;

/// The widths offered, in CSS pixels.
pub const PHONE: f32 = 375.0;
pub const DESKTOP: f32 = 1024.0;

/// The scheme the view serves a mail under, and the address WebView2 makes
/// of it. It is answered inside the program; there is no such host.
pub const SCHEME: &str = "hs-mail";
pub const ORIGIN: &str = "http://hs-mail.localhost";

/// What a mail may do. `sandbox` with nothing allowed stops scripts,
/// forms, new windows, downloads and leaving the page; `default-src
/// 'none'` stops every fetch but the pictures that came with the mail and
/// the styles written in it.
pub const POLICY: &str = "default-src 'none'; img-src http://hs-mail.localhost data:; \
     style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'; \
     frame-ancestors 'none'; sandbox";

/// The arguments its browser process starts with: no way out to a network,
/// for what a policy does not cover (a `preconnect`, a name looked up).
pub const BROWSER_ARGS: &str = "--disable-features=msWebOOUI,msPdfOOUI,msSmartScreenProtection \
     --proxy-server=http://127.0.0.1:1 --proxy-bypass-list=<-loopback> \
     --host-resolver-rules=\"MAP * ~NOTFOUND\" --disable-background-networking \
     --disable-component-update";

/// One mail as the view serves it. In memory only.
pub struct Page {
    id: u64,
    html: String,
    pictures: Vec<Bytes>,
}

impl Page {
    /// `pictures` are the mail's own: the `Content-ID` the HTML names each
    /// by, and its bytes.
    pub fn new(html: &str, mut pictures: Vec<(String, Bytes)>) -> Page {
        static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
        let id = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        // The longest name first: one may begin with another.
        pictures.sort_by_key(|(cid, _)| std::cmp::Reverse(cid.len()));
        let mut html = html.to_string();
        for (i, (cid, _)) in pictures.iter().enumerate() {
            html = replace_cid(&html, cid, &format!("{ORIGIN}/{id}/{i}"));
        }
        Page {
            id,
            html,
            pictures: pictures.into_iter().map(|(_, b)| b).collect(),
        }
    }

    /// The one address the view may go to.
    pub fn url(&self) -> String {
        format!("{ORIGIN}/{}", self.id)
    }

    /// The answer to a request of the page: its type and its bytes, or
    /// nothing for anything that is not this mail's.
    pub fn answer(&self, path: &str) -> Option<(&'static str, &[u8])> {
        let path = path.trim_start_matches('/');
        let (id, rest) = path.split_once('/').unwrap_or((path, ""));
        if id.parse() != Ok(self.id) {
            return None;
        }
        if rest.is_empty() {
            return Some(("text/html; charset=utf-8", self.html.as_bytes()));
        }
        let bytes = self.pictures.get(rest.parse::<usize>().ok()?)?;
        Some((picture_type(bytes)?, bytes))
    }
}

/// The type of a picture by its first bytes, never by what the mail calls
/// it: a part named a picture that is a page stays unanswered.
fn picture_type(b: &[u8]) -> Option<&'static str> {
    Some(match b {
        [0x89, b'P', b'N', b'G', ..] => "image/png",
        [0xff, 0xd8, 0xff, ..] => "image/jpeg",
        [b'G', b'I', b'F', b'8', ..] => "image/gif",
        [
            b'R',
            b'I',
            b'F',
            b'F',
            _,
            _,
            _,
            _,
            b'W',
            b'E',
            b'B',
            b'P',
            ..,
        ] => "image/webp",
        [b'B', b'M', ..] => "image/bmp",
        _ => {
            let head = String::from_utf8_lossy(&b[..b.len().min(512)]).to_lowercase();
            let head = head.trim_start_matches('\u{feff}').trim_start();
            if !(head.starts_with("<svg") || head.starts_with("<?xml") && head.contains("<svg")) {
                return None;
            }
            "image/svg+xml"
        }
    })
}

/// `html` with every `cid:<name>` made `to`, `cid:` in any case.
fn replace_cid(html: &str, name: &str, to: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut from = 0;
    while let Some(at) = lower[from..].find("cid:").map(|i| i + from) {
        let end = at + 4;
        out.push_str(&html[from..at]);
        if !name.is_empty() && html[end..].starts_with(name) {
            out.push_str(to);
            from = end + name.len();
        } else {
            out.push_str(&html[at..end]);
            from = end;
        }
    }
    out.push_str(&html[from..]);
    out
}

/// A mail wanted on screen this frame.
#[derive(Clone)]
pub struct Want {
    pub page: Arc<Page>,
    pub rect: egui::Rect,
    /// In CSS pixels. A place narrower than this shows the page smaller.
    pub width: f32,
}

fn want_id() -> egui::Id {
    egui::Id::new("email-width-want")
}

fn failed_id() -> egui::Id {
    egui::Id::new("email-width-failed")
}

pub fn ask(ctx: &egui::Context, want: Want) {
    ctx.data_mut(|d| d.insert_temp(want_id(), Some(want)));
}

/// For the shell, once a frame: what is wanted, asked anew each time.
pub fn take(ctx: &egui::Context) -> Option<Want> {
    ctx.data_mut(|d| d.remove_temp::<Option<Want>>(want_id()))
        .flatten()
}

/// For the shell: there is no web view, and why.
pub fn set_failed(ctx: &egui::Context, why: String) {
    ctx.data_mut(|d| d.insert_temp(failed_id(), why));
}

pub fn failed(ctx: &egui::Context) -> Option<String> {
    ctx.data(|d| d.get_temp(failed_id()))
}

#[cfg(test)]
mod tests {
    use super::*;

    const PNG: &[u8] = b"\x89PNG\r\n\x1a\nrest";

    #[test]
    fn a_page_answers_for_its_own_mail_and_nothing_else() {
        let page = Page::new(
            r#"<img src="CID:logo@shop"><img src='cid:logo@shop.test'><p>cid: is a word</p>"#,
            vec![
                ("logo@shop".into(), Bytes::Static(PNG)),
                (
                    "logo@shop.test".into(),
                    Bytes::Static(b"<html><script>1</script>"),
                ),
            ],
        );
        let id = page.id;
        assert_eq!(page.url(), format!("{ORIGIN}/{id}"));
        let (kind, html) = page.answer(&format!("/{id}")).unwrap();
        assert_eq!(kind, "text/html; charset=utf-8");
        assert_eq!(
            String::from_utf8_lossy(html),
            format!(
                r#"<img src="{ORIGIN}/{id}/1"><img src='{ORIGIN}/{id}/0'><p>cid: is a word</p>"#
            )
        );
        assert_eq!(page.answer(&format!("/{id}/1")), Some(("image/png", PNG)));
        // A page sent as a picture, another mail, a path upwards.
        for path in [
            format!("/{id}/0"),
            format!("/{id}/2"),
            format!("/{}", id + 1),
            "/".into(),
            format!("/{id}/../secrets.vault"),
        ] {
            assert!(page.answer(&path).is_none(), "{path}");
        }
    }

    /// The owner's decision of 2026-12-30: scripts, forms, links and
    /// everything remote blocked. A word added to the policy that lets one
    /// of them through fails here.
    #[test]
    fn the_policy_lets_nothing_run_send_or_load() {
        let rules: Vec<Vec<&str>> = POLICY
            .split(';')
            .map(|r| r.split_whitespace().collect())
            .collect();
        assert_eq!(rules[0], ["default-src", "'none'"]);
        assert!(
            rules.contains(&vec!["sandbox"]),
            "a sandbox with nothing allowed"
        );
        for name in ["form-action", "base-uri", "frame-ancestors"] {
            assert!(rules.contains(&vec![name, "'none'"]), "{name}");
        }
        for rule in &rules[1..] {
            for source in &rule[1..] {
                assert!(
                    ["'none'", "'unsafe-inline'", "data:", ORIGIN].contains(source),
                    "{rule:?}"
                );
            }
            assert!(!rule[0].starts_with("script") && !rule[0].starts_with("connect"));
        }
        assert!(BROWSER_ARGS.contains("--proxy-server=") && BROWSER_ARGS.contains("~NOTFOUND"));
    }
}
