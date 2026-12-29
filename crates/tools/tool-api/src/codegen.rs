//! A request as code (docs/tools/api-client.md, FEAT-0239): Java,
//! JavaScript, Python and Go beside `send::as_curl`, from the same prepared
//! request. Secrets are resolved in it, as they are in the curl command.

use crate::send::{BodyData, DynamicAuth, Prepared, form_body};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Lang {
    Java,
    #[default]
    JavaScript,
    Python,
    Go,
}

impl Lang {
    pub const ALL: [Lang; 4] = [Lang::Java, Lang::JavaScript, Lang::Python, Lang::Go];

    pub fn name(self) -> &'static str {
        match self {
            Lang::Java => "Java",
            Lang::JavaScript => "JavaScript",
            Lang::Python => "Python",
            Lang::Go => "Go",
        }
    }

    /// A file of this language, whose picture its menu row wears.
    pub fn file(self) -> &'static str {
        match self {
            Lang::Java => "Main.java",
            Lang::JavaScript => "main.js",
            Lang::Python => "main.py",
            Lang::Go => "main.go",
        }
    }

    pub fn command(self) -> &'static str {
        match self {
            Lang::Java => "api.copy_java",
            Lang::JavaScript => "api.copy_javascript",
            Lang::Python => "api.copy_python",
            Lang::Go => "api.copy_go",
        }
    }

    fn comment(self) -> &'static str {
        if self == Lang::Python { "#" } else { "//" }
    }
}

/// What the libraries work out themselves; Java refuses to have it set.
const OWN: [&str; 5] = [
    "content-length",
    "connection",
    "expect",
    "upgrade",
    "transfer-encoding",
];

/// A part's name, file name, media type and bytes.
type Part = (String, Option<String>, String, Vec<u8>);

enum Body<'a> {
    None,
    Text(String),
    File,
    Parts(&'a [Part]),
}

struct Call<'a> {
    method: String,
    url: &'a str,
    headers: Vec<(&'a str, &'a str)>,
    body: Body<'a>,
    /// What the code does not do that the app does.
    notes: Vec<&'static str>,
}

fn call(p: &Prepared) -> Call<'_> {
    let mut headers: Vec<(&str, &str)> = p
        .headers
        .iter()
        .map(|(k, v)| (k.as_str(), v.as_str()))
        .filter(|(k, _)| !OWN.iter().any(|o| k.eq_ignore_ascii_case(o)))
        .collect();
    let is_type = |k: &str| k.eq_ignore_ascii_case("content-type");
    let typed = headers.iter().any(|(k, _)| is_type(k));
    let mut notes = Vec::new();
    let body = match &p.body {
        BodyData::None => Body::None,
        BodyData::Text { content_type, text } => {
            if !typed {
                headers.push(("Content-Type", content_type));
            }
            Body::Text(text.clone())
        }
        BodyData::Form(fields) => {
            if !typed {
                headers.push(("Content-Type", "application/x-www-form-urlencoded"));
            }
            Body::Text(form_body(fields))
        }
        BodyData::Multipart(parts) => {
            // The boundary is the library's to choose, and it goes in here.
            headers.retain(|(k, _)| !is_type(k));
            if parts.iter().any(|p| p.1.is_some()) {
                notes.push("Put each file beside this program, or write its path.");
            }
            Body::Parts(parts)
        }
        BodyData::Binary { content_type, .. } => {
            if !typed {
                headers.push(("Content-Type", content_type));
            }
            notes.push("Write the path of the body's file in place of \"file\".");
            Body::File
        }
    };
    if p.auth != DynamicAuth::None {
        notes.push("HyperStack signs in when it sends; add that header here yourself.");
    }
    Call {
        method: p.method.to_uppercase(),
        url: &p.url,
        headers,
        body,
        notes,
    }
}

/// A string literal, with escapes that mean the same in all four languages.
fn quote(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            // Control characters, the two line ends JavaScript had trouble
            // with, the marks that turn text around, and Go's forbidden BOM.
            c if (c as u32) < 0x20
                || matches!(c as u32, 0x7f..=0x9f | 0x200e | 0x200f | 0x2028..=0x202e | 0x2066..=0x2069 | 0xfeff) =>
            {
                out.push_str(&format!("\\u{:04x}", c as u32));
            }
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// A text of several lines as a literal for each, joined by `glue`.
fn quote_lines(s: &str, glue: &str) -> String {
    if s.is_empty() {
        return quote(s);
    }
    s.split_inclusive('\n')
        .map(quote)
        .collect::<Vec<_>>()
        .join(glue)
}

pub fn generate(lang: Lang, p: &Prepared) -> String {
    let c = call(p);
    let mut out = String::new();
    for n in &c.notes {
        out.push_str(&format!("{} {n}\n", lang.comment()));
    }
    out.push_str(&match lang {
        Lang::Java => java(&c, p.timeout_secs),
        Lang::JavaScript => javascript(&c, p.timeout_secs),
        Lang::Python => python(&c, p.timeout_secs),
        Lang::Go => go(&c, p.timeout_secs),
    });
    out
}

/// The bytes of a part that is not a file, as text.
fn text_of(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn java(c: &Call, secs: u64) -> String {
    let mut o = String::from(
        "import java.net.URI;\nimport java.net.http.HttpClient;\nimport java.net.http.HttpRequest;\nimport java.net.http.HttpResponse;\n",
    );
    if matches!(c.body, Body::Parts(_)) {
        o.push_str(
            "import java.io.ByteArrayOutputStream;\nimport java.nio.charset.StandardCharsets;\n",
        );
    }
    if matches!(c.body, Body::File | Body::Parts(_)) {
        o.push_str("import java.nio.file.Files;\nimport java.nio.file.Path;\n");
    }
    o.push_str("import java.time.Duration;\n\npublic class Main {\n    public static void main(String[] args) throws Exception {\n");
    let body = match &c.body {
        Body::None => "HttpRequest.BodyPublishers.noBody()".to_string(),
        Body::Text(t) => {
            o.push_str(&format!(
                "        String body = {};\n",
                quote_lines(t, "\n            + ")
            ));
            "HttpRequest.BodyPublishers.ofString(body)".into()
        }
        Body::File => "HttpRequest.BodyPublishers.ofFile(Path.of(\"file\"))".into(),
        Body::Parts(parts) => {
            o.push_str("        String boundary = \"----\" + java.util.UUID.randomUUID();\n        ByteArrayOutputStream body = new ByteArrayOutputStream();\n");
            for (name, file, kind, bytes) in *parts {
                let mut head = format!("Content-Disposition: form-data; name=\"{name}\"");
                if let Some(f) = file {
                    head.push_str(&format!("; filename=\"{f}\"\r\nContent-Type: {kind}"));
                }
                head.push_str("\r\n\r\n");
                o.push_str(&format!(
                    "        body.write((\"--\" + boundary + \"\\r\\n\" + {}).getBytes(StandardCharsets.UTF_8));\n",
                    quote(&head)
                ));
                o.push_str(&match file {
                    Some(f) => format!(
                        "        body.write(Files.readAllBytes(Path.of({})));\n",
                        quote(f)
                    ),
                    None => format!(
                        "        body.write({}.getBytes(StandardCharsets.UTF_8));\n",
                        quote(&text_of(bytes))
                    ),
                });
                o.push_str("        body.write(\"\\r\\n\".getBytes(StandardCharsets.UTF_8));\n");
            }
            o.push_str("        body.write((\"--\" + boundary + \"--\\r\\n\").getBytes(StandardCharsets.UTF_8));\n");
            "HttpRequest.BodyPublishers.ofByteArray(body.toByteArray())".into()
        }
    };
    if c.headers
        .iter()
        .any(|(k, _)| k.eq_ignore_ascii_case("host"))
    {
        o.push_str("        // Run with -Djdk.httpclient.allowRestrictedHeaders=host\n");
    }
    o.push_str(&format!(
        "        HttpRequest request = HttpRequest.newBuilder(URI.create({}))\n            .timeout(Duration.ofSeconds({secs}))\n",
        quote(c.url)
    ));
    for (k, v) in &c.headers {
        o.push_str(&format!(
            "            .header({}, {})\n",
            quote(k),
            quote(v)
        ));
    }
    if matches!(c.body, Body::Parts(_)) {
        o.push_str(
            "            .header(\"Content-Type\", \"multipart/form-data; boundary=\" + boundary)\n",
        );
    }
    o.push_str(&format!(
        "            .method({}, {body})\n            .build();\n",
        quote(&c.method)
    ));
    o.push_str("        HttpResponse<String> response = HttpClient.newHttpClient()\n            .send(request, HttpResponse.BodyHandlers.ofString());\n        System.out.println(response.statusCode());\n        System.out.println(response.body());\n    }\n}\n");
    o
}

fn javascript(c: &Call, secs: u64) -> String {
    let mut o = String::new();
    if matches!(c.method.as_str(), "GET" | "HEAD") && !matches!(c.body, Body::None) {
        o.push_str("// fetch refuses a body with GET or HEAD.\n");
    }
    let body = match &c.body {
        Body::None => None,
        Body::Text(t) => Some(quote_lines(t, " +\n    ")),
        Body::File => {
            o.push_str("import { readFile } from \"node:fs/promises\";\n\n");
            Some("await readFile(\"file\")".to_string())
        }
        Body::Parts(parts) => {
            if parts.iter().any(|p| p.1.is_some()) {
                o.push_str("import { readFile } from \"node:fs/promises\";\n\n");
            }
            o.push_str("const form = new FormData();\n");
            for (name, file, kind, bytes) in *parts {
                o.push_str(&match file {
                    Some(f) => format!(
                        "form.append({}, new Blob([await readFile({f})], {{ type: {} }}), {f});\n",
                        quote(name),
                        quote(kind),
                        f = quote(f)
                    ),
                    None => format!(
                        "form.append({}, {});\n",
                        quote(name),
                        quote(&text_of(bytes))
                    ),
                });
            }
            o.push('\n');
            Some("form".to_string())
        }
    };
    o.push_str(&format!(
        "const response = await fetch({}, {{\n  method: {},\n",
        quote(c.url),
        quote(&c.method)
    ));
    if !c.headers.is_empty() {
        o.push_str("  headers: [\n");
        for (k, v) in &c.headers {
            o.push_str(&format!("    [{}, {}],\n", quote(k), quote(v)));
        }
        o.push_str("  ],\n");
    }
    if let Some(b) = body {
        o.push_str(&format!("  body: {b},\n"));
    }
    o.push_str(&format!(
        "  signal: AbortSignal.timeout({}),\n}});\nconsole.log(response.status);\nconsole.log(await response.text());\n",
        secs * 1000
    ));
    o
}

fn python(c: &Call, secs: u64) -> String {
    let mut o = String::from("import requests\n\n");
    // A dictionary holds a header once; a repeated one is joined, as HTTP
    // reads it.
    let mut headers: Vec<(&str, String)> = Vec::new();
    for (k, v) in &c.headers {
        match headers.iter_mut().find(|(h, _)| h.eq_ignore_ascii_case(k)) {
            Some((_, have)) => {
                have.push_str(if k.eq_ignore_ascii_case("cookie") {
                    "; "
                } else {
                    ", "
                });
                have.push_str(v);
            }
            None => headers.push((k, (*v).to_string())),
        }
    }
    let body = match &c.body {
        Body::None => String::new(),
        Body::Text(t) => {
            o.push_str(&format!(
                "body = (\n    {}\n)\n\n",
                quote_lines(t, "\n    ")
            ));
            "    data=body.encode(\"utf-8\"),\n".into()
        }
        Body::File => "    data=open(\"file\", \"rb\"),\n".into(),
        Body::Parts(parts) => {
            o.push_str("parts = [\n");
            for (name, file, kind, bytes) in *parts {
                o.push_str(&match file {
                    Some(f) => format!(
                        "    ({}, ({f}, open({f}, \"rb\"), {})),\n",
                        quote(name),
                        quote(kind),
                        f = quote(f)
                    ),
                    None => format!(
                        "    ({}, (None, {})),\n",
                        quote(name),
                        quote(&text_of(bytes))
                    ),
                });
            }
            o.push_str("]\n\n");
            "    files=parts,\n".into()
        }
    };
    o.push_str(&format!(
        "response = requests.request(\n    {},\n    {},\n",
        quote(&c.method),
        quote(c.url)
    ));
    if !headers.is_empty() {
        o.push_str("    headers={\n");
        for (k, v) in &headers {
            o.push_str(&format!("        {}: {},\n", quote(k), quote(v)));
        }
        o.push_str("    },\n");
    }
    o.push_str(&body);
    o.push_str(&format!(
        "    timeout={secs},\n)\nprint(response.status_code)\nprint(response.text)\n"
    ));
    o
}

fn go(c: &Call, secs: u64) -> String {
    let mut imports = vec!["fmt", "io", "log", "net/http", "time"];
    let mut before = String::new();
    let fail = "\tif err != nil {\n\t\tlog.Fatal(err)\n\t}\n";
    let body = match &c.body {
        Body::None => "nil".to_string(),
        Body::Text(t) => {
            imports.push("strings");
            before.push_str(&format!("\tbody := {}\n", quote_lines(t, " +\n\t\t")));
            "strings.NewReader(body)".into()
        }
        Body::File => {
            imports.push("os");
            before.push_str(&format!(
                "\tfile, err := os.Open(\"file\")\n{fail}\tdefer file.Close()\n"
            ));
            "file".into()
        }
        Body::Parts(parts) => {
            imports.extend(["bytes", "mime/multipart"]);
            before.push_str("\tvar body bytes.Buffer\n\tform := multipart.NewWriter(&body)\n");
            for (name, file, kind, bytes) in *parts {
                match file {
                    Some(f) => {
                        for i in ["net/textproto", "os"] {
                            if !imports.contains(&i) {
                                imports.push(i);
                            }
                        }
                        let says = format!("form-data; name=\"{name}\"; filename=\"{f}\"");
                        before.push_str(&format!(
                            "\t{{\n\t\tdata, err := os.ReadFile({})\n\t\tif err != nil {{\n\t\t\tlog.Fatal(err)\n\t\t}}\n\t\tpart, err := form.CreatePart(textproto.MIMEHeader{{\n\t\t\t\"Content-Disposition\": {{{}}},\n\t\t\t\"Content-Type\":        {{{}}},\n\t\t}})\n\t\tif err != nil {{\n\t\t\tlog.Fatal(err)\n\t\t}}\n\t\tpart.Write(data)\n\t}}\n",
                            quote(f),
                            quote(&says),
                            quote(kind)
                        ));
                    }
                    None => before.push_str(&format!(
                        "\tform.WriteField({}, {})\n",
                        quote(name),
                        quote(&text_of(bytes))
                    )),
                }
            }
            before.push_str("\tform.Close()\n");
            "&body".into()
        }
    };
    imports.sort_unstable();
    let mut o = String::from("package main\n\nimport (\n");
    for i in imports {
        o.push_str(&format!("\t\"{i}\"\n"));
    }
    o.push_str(")\n\nfunc main() {\n");
    o.push_str(&before);
    o.push_str(&format!(
        "\treq, err := http.NewRequest({}, {}, {body})\n{fail}",
        quote(&c.method),
        quote(c.url)
    ));
    for (k, v) in &c.headers {
        // Go reads Host from the request, not from its headers.
        o.push_str(&if k.eq_ignore_ascii_case("host") {
            format!("\treq.Host = {}\n", quote(v))
        } else {
            format!("\treq.Header.Add({}, {})\n", quote(k), quote(v))
        });
    }
    if matches!(c.body, Body::Parts(_)) {
        o.push_str("\treq.Header.Set(\"Content-Type\", form.FormDataContentType())\n");
    }
    o.push_str(&format!(
        "\tclient := &http.Client{{Timeout: {secs} * time.Second}}\n\tresp, err := client.Do(req)\n{fail}\tdefer resp.Body.Close()\n\tanswer, err := io.ReadAll(resp.Body)\n{fail}\tfmt.Println(resp.StatusCode)\n\tfmt.Println(string(answer))\n}}\n"
    ));
    o
}

#[cfg(test)]
mod tests {
    use super::*;

    fn prepared(body: BodyData) -> Prepared {
        Prepared {
            method: "POST".into(),
            url: "http://127.0.0.1:18099/orders?q=a%20b&tag=x".into(),
            headers: vec![
                ("X-Say".into(), "it's \"quoted\" \\ here".into()),
                ("Content-Length".into(), "3".into()),
            ],
            body,
            timeout_secs: 30,
            auth: DynamicAuth::None,
            client: Default::default(),
        }
    }

    const ODD: &str =
        "{\n  \"a\": \"it's \\\"x\\\" \\\\ $b ${c} %d\",\n\t\"é\": \"日本 😀\u{2028}\u{1}\"\n}";

    fn json() -> BodyData {
        BodyData::Text {
            content_type: "application/json".into(),
            text: ODD.into(),
        }
    }

    fn parts() -> BodyData {
        BodyData::Multipart(vec![
            ("note".into(), None, "text/plain".into(), "hé \"y\"".into()),
            (
                "doc".into(),
                Some("part.bin".into()),
                "application/x-odd".into(),
                vec![1, 2, 3],
            ),
        ])
    }

    /// Every language says the method, the address, the headers, and leaves
    /// out what its library works out.
    #[test]
    fn each_language_says_the_request() {
        for lang in Lang::ALL {
            let t = generate(lang, &prepared(json()));
            for say in [
                "\"POST\"",
                "\"http://127.0.0.1:18099/orders?q=a%20b&tag=x\"",
                "\"X-Say\"",
                r#""it's \"quoted\" \\ here""#,
                "\"application/json\"",
                r#"\u2028\u0001"#,
            ] {
                assert!(t.contains(say), "{lang:?} lacks {say}:\n{t}");
            }
            assert!(!t.contains("Content-Length"), "{t}");
            assert!(!t.contains('\u{1}') && !t.contains('\u{2028}'));
        }
    }

    #[test]
    fn a_form_is_encoded_and_typed_once() {
        for lang in Lang::ALL {
            let mut p = prepared(BodyData::Form(vec![("a b".into(), "1&2=é".into())]));
            let t = generate(lang, &p);
            assert!(t.contains("\"a+b=1%262%3D%C3%A9\""), "{t}");
            assert_eq!(t.matches("Content-Type").count(), 1, "{t}");
            p.headers.push(("content-type".into(), "text/odd".into()));
            let t = generate(lang, &p);
            assert!(t.contains("text/odd") && !t.contains("urlencoded"), "{t}");
        }
    }

    /// What the code cannot hold is said at its head, never silently left
    /// out: a file's bytes, and a sign-in made when it is sent.
    #[test]
    fn what_is_left_out_is_said() {
        for lang in Lang::ALL {
            let mut p = prepared(BodyData::Binary {
                content_type: "image/png".into(),
                bytes: vec![1],
            });
            p.auth = DynamicAuth::SigV4 {
                access_key: "id".into(),
                secret_key: "made-up".into(),
                session_token: String::new(),
                region: String::new(),
                service: String::new(),
            };
            let t = generate(lang, &p);
            assert!(t.starts_with(lang.comment()), "{t}");
            assert!(t.contains("HyperStack signs in when it sends"), "{t}");
            assert!(!t.contains("made-up"), "{t}");
        }
    }

    /// Writes one program a language and body into `HS_CODEGEN` to be run
    /// by hand against a server that echoes.
    #[test]
    fn written_out_to_be_run() {
        let Ok(dir) = std::env::var("HS_CODEGEN") else {
            return;
        };
        let form = BodyData::Form(vec![("a b".into(), "1&2=é".into())]);
        for (kind, body) in [("json", json()), ("form", form), ("parts", parts())] {
            for lang in Lang::ALL {
                let at = std::path::Path::new(&dir).join(format!("{kind}-{}", lang.name()));
                std::fs::create_dir_all(&at).unwrap();
                let name = lang.file().replace(".js", ".mjs");
                std::fs::write(at.join(name), generate(lang, &prepared(body.clone()))).unwrap();
                std::fs::write(at.join("part.bin"), [1, 2, 3]).unwrap();
            }
        }
    }
}
