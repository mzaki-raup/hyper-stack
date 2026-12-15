//! HTML export for "Print…": every tool can hand the shell a title and an
//! HTML body (`Tool::printable`), and the shell wraps it in a standalone
//! page with a light/dark switch and a Print button, writes it under the
//! data folder's `tmp/` and opens it in the browser, which prints to paper
//! or PDF. No script runs apart from the page's own two buttons.

pub fn escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' => out.push_str("&quot;"),
            '\'' => out.push_str("&#39;"),
            _ => out.push(c),
        }
    }
    out
}

/// `<pre>` with escaped text, for console output and plain code.
pub fn pre(text: &str) -> String {
    format!("<pre class=\"hs-pre\">{}</pre>", escape(text))
}

/// A table from a header row and cell rows (all escaped).
pub fn table(headers: &[String], rows: &[Vec<String>]) -> String {
    let mut out = String::from("<table class=\"hs-table\"><thead><tr>");
    for h in headers {
        out.push_str(&format!("<th>{}</th>", escape(h)));
    }
    out.push_str("</tr></thead><tbody>");
    for r in rows {
        out.push_str("<tr>");
        for c in r {
            out.push_str(&format!("<td>{}</td>", escape(c)));
        }
        out.push_str("</tr>");
    }
    out.push_str("</tbody></table>");
    out
}

/// A full page around `body`. `dark` picks the initial scheme; the page
/// keeps a Light/Dark switch and a Print button in a bar that is hidden
/// when printing.
pub fn document(title: &str, subtitle: &str, body: &str, dark: bool) -> String {
    let title = escape(title);
    let subtitle = escape(subtitle);
    let scheme = if dark { "dark" } else { "light" };
    format!(
        r##"<!doctype html>
<html lang="en" data-scheme="{scheme}">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>{title}</title>
<style>
:root {{ --bg:#f6f6f8; --panel:#ffffff; --text:#1e1e24; --muted:#6a6a76; --border:#d4d4dc; --accent:#7200ca; --code:#eeeef2; }}
html[data-scheme="dark"] {{ --bg:#15151a; --panel:#1c1c23; --text:#e6e6ea; --muted:#9a9aa6; --border:#34343f; --accent:#9a4df0; --code:#24242d; }}
* {{ box-sizing:border-box; }}
body {{ margin:0; background:var(--bg); color:var(--text); font:14px/1.5 -apple-system, "Segoe UI", Ubuntu, Roboto, sans-serif; }}
.bar {{ position:sticky; top:0; display:flex; gap:8px; align-items:center; padding:8px 16px; background:var(--panel); border-bottom:1px solid var(--border); }}
.bar .title {{ font-weight:600; margin-right:auto; }}
.bar button {{ padding:6px 12px; border:1px solid var(--border); border-radius:6px; background:var(--bg); color:var(--text); cursor:pointer; }}
.bar button:hover {{ border-color:var(--accent); }}
main {{ max-width:1100px; margin:0 auto; padding:20px 24px 40px; }}
h1 {{ font-size:20px; margin:0 0 2px; }}
.sub {{ color:var(--muted); margin:0 0 18px; }}
.hs-pre, pre {{ background:var(--code); border:1px solid var(--border); border-radius:6px; padding:12px; overflow:auto; font:12.5px/1.45 "JetBrains Mono", Consolas, "Fira Code", monospace; white-space:pre-wrap; word-break:break-word; }}
.hs-table {{ border-collapse:collapse; width:100%; font-size:13px; }}
.hs-table th, .hs-table td {{ border:1px solid var(--border); padding:4px 8px; text-align:left; vertical-align:top; font-family:"JetBrains Mono", Consolas, monospace; }}
.hs-table th {{ background:var(--code); }}
.md img {{ max-width:100%; }}
.md table {{ border-collapse:collapse; }}
.md th, .md td {{ border:1px solid var(--border); padding:4px 8px; }}
.md code {{ background:var(--code); padding:1px 4px; border-radius:3px; }}
.md blockquote {{ border-left:3px solid var(--accent); margin:0; padding:2px 12px; color:var(--muted); }}
@media print {{ .bar {{ display:none; }} body {{ background:#fff; color:#000; }} main {{ max-width:none; padding:0; }} .hs-pre, pre {{ border:none; background:#f3f3f3; }} }}
</style>
</head>
<body>
<div class="bar">
  <span class="title">{title}</span>
  <button onclick="document.documentElement.dataset.scheme='light'">Light</button>
  <button onclick="document.documentElement.dataset.scheme='dark'">Dark</button>
  <button onclick="window.print()">Print…</button>
</div>
<main>
<h1>{title}</h1>
<p class="sub">{subtitle}</p>
{body}
</main>
</body>
</html>
"##
    )
}

/// HTML as sanitised plain text: tags dropped, `<script>` and `<style>`
/// with their content dropped, whitespace collapsed. Nothing is fetched
/// and nothing runs. The API Client's response preview and the Email
/// activity's HTML preview share it (moved here from `tool-api`, FEAT-0149).
pub fn strip_tags(html: &str) -> String {
    let mut out = String::with_capacity(html.len());
    let mut in_tag = false;
    let mut skip_block: Option<&str> = None;
    let lower = html.to_lowercase();
    let mut i = 0;
    let bytes: Vec<char> = html.chars().collect();
    let lower_chars: Vec<char> = lower.chars().collect();
    while i < bytes.len() {
        let c = bytes[i];
        if let Some(end) = skip_block {
            let tail: String = lower_chars[i..].iter().take(end.len()).collect();
            if tail == end {
                i += end.len();
                skip_block = None;
                in_tag = false;
            } else {
                i += 1;
            }
            continue;
        }
        if c == '<' {
            let tail: String = lower_chars[i..].iter().take(8).collect();
            if tail.starts_with("<script") {
                skip_block = Some("</script>");
                i += 1;
                continue;
            }
            if tail.starts_with("<style") {
                skip_block = Some("</style>");
                i += 1;
                continue;
            }
            in_tag = true;
        } else if c == '>' && in_tag {
            in_tag = false;
            out.push(' ');
        } else if !in_tag {
            out.push(c);
        }
        i += 1;
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// HTML as sanitised text that keeps its blocks apart (FEAT-0149, the
/// mail preview): a heading, a paragraph, a list, a quote, a table or a
/// rule is set apart by one blank line; a line break, a list item and a
/// table row start a new line (an item led by "• "); inline markup stays
/// in its line. `<head>`, `<script>` and `<style>` are dropped with their
/// content, character references are decoded, and nothing is fetched or
/// run. [`strip_tags`] keeps the API Client's one-line preview.
pub fn to_text(html: &str) -> String {
    const PARAGRAPH: &[&str] = &[
        "p",
        "div",
        "h1",
        "h2",
        "h3",
        "h4",
        "h5",
        "h6",
        "ul",
        "ol",
        "table",
        "blockquote",
        "hr",
        "pre",
        "section",
        "article",
        "header",
        "footer",
        "dl",
    ];
    const LINE: &[&str] = &["br", "tr", "dt", "dd"];
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len());
    let mut at = 0;
    while at < html.len() {
        let Some(lt) = html[at..].find('<').map(|i| at + i) else {
            push_text(&mut out, &html[at..]);
            break;
        };
        push_text(&mut out, &html[at..lt]);
        let Some(gt) = html[lt..].find('>').map(|i| lt + i) else {
            break;
        };
        let tag = &lower[lt + 1..gt];
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|c| c.is_ascii_alphanumeric())
            .collect();
        at = gt + 1;
        // A block whose content is never text: skip to its end tag.
        if !closing && matches!(name.as_str(), "head" | "script" | "style" | "title") {
            let end = format!("</{name}");
            match lower[at..].find(&end) {
                Some(i) => {
                    let close = at + i;
                    at = lower[close..]
                        .find('>')
                        .map_or(html.len(), |j| close + j + 1);
                }
                None => break,
            }
            continue;
        }
        if PARAGRAPH.contains(&name.as_str()) {
            out.push_str("\n\n");
        } else if LINE.contains(&name.as_str()) {
            out.push('\n');
        } else if name == "li" && !closing {
            out.push_str("\n• ");
        } else if name == "li" || name == "td" || name == "th" {
            out.push(' ');
        }
    }
    // Source whitespace is a space; only the blocks above break lines.
    let mut lines: Vec<String> = Vec::new();
    for line in unescape(&out.replace("&nbsp;", " ")).split('\n') {
        let line = line.split_whitespace().collect::<Vec<_>>().join(" ");
        let blank = line.is_empty();
        if blank && lines.last().is_none_or(|l: &String| l.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(String::is_empty) {
        lines.pop();
    }
    lines.join("\n")
}

/// Text between tags: its line breaks and tabs are spaces, since in HTML
/// only the markup breaks a line.
fn push_text(out: &mut String, text: &str) {
    out.extend(
        text.chars()
            .map(|c| if c.is_whitespace() { ' ' } else { c }),
    );
}

/// The common character references, decoded: what an `href` written in
/// HTML holds (`&amp;` between query parameters above all).
pub fn unescape(text: &str) -> String {
    text.replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&#x2F;", "/")
        .replace("&amp;", "&")
}

/// One piece of an HTML text in reading order (FEAT-0178): a run of its
/// text, as [`to_text`] gives it, or a picture.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Block {
    Text(String),
    /// An `<img>`: its `src` decoded (`cid:…`, `data:…` or an address)
    /// and its `alt`. Nothing is fetched here.
    Image {
        src: String,
        alt: String,
    },
}

/// An HTML text as text and pictures in order: what an email's preview
/// shows, its images where the sender put them. Text runs that hold
/// nothing are left out.
pub fn blocks(html: &str) -> Vec<Block> {
    let lower = html.to_ascii_lowercase();
    let mut out = Vec::new();
    let mut text_from = 0;
    let mut from = 0;
    let text_run = |out: &mut Vec<Block>, piece: &str| {
        let text = to_text(piece);
        if !text.trim().is_empty() {
            out.push(Block::Text(text));
        }
    };
    while let Some(at) = lower[from..].find("<img") {
        let start = from + at;
        let Some(end) = lower[start..].find('>').map(|e| start + e) else {
            break;
        };
        from = end + 1;
        // `<img` must be the tag's name, not `<imgx`.
        if !lower[start + 4..]
            .starts_with(|c: char| c.is_ascii_whitespace() || c == '/' || c == '>')
        {
            continue;
        }
        let tag = &html[start..end];
        let Some(src) = attr(tag, "src").filter(|s| !s.is_empty()) else {
            continue;
        };
        text_run(&mut out, &html[text_from..start]);
        out.push(Block::Image {
            src,
            alt: attr(tag, "alt").unwrap_or_default(),
        });
        text_from = from;
    }
    text_run(&mut out, &html[text_from..]);
    out
}

/// One attribute's value in a tag (`<img src="…" alt=…>`), decoded.
fn attr(tag: &str, name: &str) -> Option<String> {
    let lower = tag.to_ascii_lowercase();
    let mut from = 0;
    while let Some(at) = lower[from..].find(name) {
        let start = from + at;
        from = start + name.len();
        // The whole name, not the end of another (`data-src`).
        let before = lower[..start].chars().next_back();
        if !before.is_some_and(|c| c.is_ascii_whitespace()) {
            continue;
        }
        let Some(rest) = tag[from..].trim_start().strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest
                .split(|c: char| c.is_ascii_whitespace() || c == '>')
                .next()
                .unwrap_or(""),
        };
        return Some(unescape(value.trim()));
    }
    None
}

/// The bytes of a `data:image/…;base64,…` address, decoded here with no
/// fetch; `None` for any other address.
pub fn data_image(src: &str) -> Option<Vec<u8>> {
    use base64::Engine as _;
    let rest = src.trim().strip_prefix("data:")?;
    let (head, body) = rest.split_once(',')?;
    let head = head.to_ascii_lowercase();
    if !head.starts_with("image/") || !head.ends_with(";base64") {
        return None;
    }
    let body: String = body.chars().filter(|c| !c.is_ascii_whitespace()).collect();
    base64::engine::general_purpose::STANDARD.decode(body).ok()
}

/// The links an HTML text holds: every `href` of an `<a>` that is an
/// `http`, `https` or `mailto` address, decoded, in order, each once.
/// Nothing is fetched.
pub fn links(html: &str) -> Vec<String> {
    let lower = html.to_ascii_lowercase();
    let mut out: Vec<String> = Vec::new();
    let mut from = 0;
    while let Some(at) = lower[from..].find("<a") {
        let start = from + at;
        let Some(end) = lower[start..].find('>').map(|e| start + e) else {
            break;
        };
        let tag = &html[start..end];
        let tag_lower = &lower[start..end];
        from = end;
        // `<a` must be the tag's name, not `<abbr` or `<area`.
        if !tag_lower[2..].starts_with(|c: char| c.is_ascii_whitespace()) {
            continue;
        }
        let Some(h) = tag_lower.find("href") else {
            continue;
        };
        let rest = tag[h + 4..].trim_start();
        let Some(rest) = rest.strip_prefix('=') else {
            continue;
        };
        let rest = rest.trim_start();
        let value = match rest.chars().next() {
            Some(q @ ('"' | '\'')) => rest[1..].split(q).next().unwrap_or(""),
            _ => rest
                .split(|c: char| c.is_ascii_whitespace())
                .next()
                .unwrap_or(""),
        };
        let url = unescape(value.trim());
        let scheme = url.to_ascii_lowercase();
        if (scheme.starts_with("http://")
            || scheme.starts_with("https://")
            || scheme.starts_with("mailto:"))
            && !out.contains(&url)
        {
            out.push(url);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// FEAT-0178: an email's HTML reads as its text and its pictures in
    /// the order the sender put them; `data-src` is not `src`, an `<img>`
    /// with no `src` is no picture, and nothing is fetched.
    #[test]
    fn html_reads_as_text_and_pictures_in_order() {
        let html = r#"<style>p{color:red}</style><h1>Weekly report</h1>
            <img src="cid:chart@bench.test" alt="Chart"><p>Sales &amp; costs</p>
            <IMG data-src="x" SRC='https://cdn.example.com/logo.png?a=1&amp;b=2'>
            <img alt="no source"><p>Bye</p>"#;
        assert_eq!(
            blocks(html),
            vec![
                Block::Text("Weekly report".into()),
                Block::Image {
                    src: "cid:chart@bench.test".into(),
                    alt: "Chart".into()
                },
                Block::Text("Sales & costs".into()),
                Block::Image {
                    src: "https://cdn.example.com/logo.png?a=1&b=2".into(),
                    alt: String::new()
                },
                Block::Text("Bye".into()),
            ]
        );
        assert_eq!(
            blocks("<p>Only text</p>"),
            vec![Block::Text("Only text".into())]
        );
        assert!(blocks("").is_empty());
    }

    #[test]
    fn a_data_image_is_decoded_here_and_nothing_else_is() {
        assert_eq!(
            data_image("data:image/png;base64,iVBO Rw0K"),
            Some(vec![0x89, b'P', b'N', b'G', 0x0d, 0x0a])
        );
        assert_eq!(data_image("data:text/html;base64,PGI+"), None);
        assert_eq!(data_image("https://example.com/a.png"), None);
        assert_eq!(data_image("cid:chart"), None);
    }

    #[test]
    fn preview_strips_tags_and_scripts() {
        let t = strip_tags(
            "<html><head><style>b{}</style><script>alert(1)</script></head><body><h1>Hi</h1> <p>there</p></body></html>",
        );
        assert_eq!(t, "Hi there");
    }

    #[test]
    fn the_text_keeps_blocks_apart_and_inline_markup_in_line() {
        assert_eq!(
            to_text(
                "<h1>Weekly report</h1>\n<p>Orders: <b>42</b>\n and   more</p><p></p><ul><li>A</li><li>B &amp; C</li></ul>x<br/>y<script>z()</script>"
            ),
            "Weekly report\n\nOrders: 42 and more\n\n• A\n• B & C\n\nx\ny"
        );
        assert_eq!(to_text("plain"), "plain");
        assert_eq!(to_text(""), "");
    }

    #[test]
    fn links_are_the_anchors_web_and_mail_addresses_decoded_once_each() {
        let html = r#"<p><a href="https://shop.test/reset?t=1&amp;u=ana">Reset</a>
            <A HREF='mailto:help@shop.test'>Help</A> <a name="x">no href</a>
            <abbr href="https://no.test">x</abbr> <a href=javascript:alert(1)>bad</a>
            <a href = "https://shop.test/reset?t=1&amp;u=ana">again</a>
            <img src="https://tracker.test/pixel.png"></p>"#;
        assert_eq!(
            links(html),
            vec![
                "https://shop.test/reset?t=1&u=ana".to_string(),
                "mailto:help@shop.test".to_string(),
            ]
        );
        assert!(links("no links").is_empty());
    }

    #[test]
    fn escapes_and_builds_tables() {
        assert_eq!(
            escape("<a href=\"x\">&'</a>"),
            "&lt;a href=&quot;x&quot;&gt;&amp;&#39;&lt;/a&gt;"
        );
        let t = table(&["id".into()], &[vec!["<1>".into()]]);
        assert!(t.contains("<th>id</th>") && t.contains("<td>&lt;1&gt;</td>"));
        let doc = document("T<", "sub", "<p>b</p>", true);
        assert!(doc.contains("data-scheme=\"dark\"") && doc.contains("<title>T&lt;</title>"));
        assert!(doc.contains("<p>b</p>"));
    }
}
