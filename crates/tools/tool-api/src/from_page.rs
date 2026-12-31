//! A request a page made, handed over by the Browser (FEAT-0257).

use hs_core::tool::HttpRequest;

use crate::model::{Auth, AuthKind, BodyKind, Kv, Request};

/// The request to edit, the text of its body, and the headers whose values
/// were left out.
pub struct FromPage {
    pub request: Request,
    pub body: String,
    pub left_out: Vec<String>,
}

/// The headers a client writes by itself.
fn automatic(name: &str) -> bool {
    const OWN: [&str; 5] = [
        "host",
        "connection",
        "content-length",
        "accept-encoding",
        "transfer-encoding",
    ];
    name.starts_with(':') || name.starts_with("sec-") || OWN.contains(&name)
}

/// A credential goes to Auth, which never writes a typed secret to disk and
/// keeps it in the vault when the request is saved. A header is written as
/// it is, so any other secret in one stays behind.
pub fn read(from: HttpRequest) -> FromPage {
    let mut request = Request {
        method: from.method,
        url: from.url,
        ..Default::default()
    };
    let mut left_out = Vec::new();
    let mut content_type = String::new();
    let authorized = (from.headers.iter()).any(|(k, _)| k.eq_ignore_ascii_case("authorization"));
    for (name, value) in from.headers {
        let lower = name.to_ascii_lowercase();
        if automatic(&lower) {
            continue;
        }
        if lower == "content-type" {
            content_type = value.to_ascii_lowercase();
        }
        if !hs_core::secrets::looks_secret(&name) {
            request.headers.push(Kv::new(&name, &value));
            continue;
        }
        let auth = if lower == "authorization" {
            authorization(&value)
        } else if !authorized && lower != "cookie" && request.auth.kind == AuthKind::Inherit {
            Some(Auth {
                kind: AuthKind::ApiKey,
                key: name.clone(),
                value,
                add_to: "header".into(),
                ..Default::default()
            })
        } else {
            None
        };
        match auth {
            Some(a) => request.auth = a,
            None => left_out.push(name),
        }
    }
    let mut body = from.body.unwrap_or_default();
    let is = |what: &str| content_type.contains(what);
    request.body.kind = if body.is_empty() {
        BodyKind::None
    } else if is("x-www-form-urlencoded") {
        let decode = crate::send::urldecode;
        request.body.form = (body.split('&').filter(|p| !p.is_empty()))
            .map(|p| p.split_once('=').unwrap_or((p, "")))
            .map(|(k, v)| Kv::new(&decode(k), &decode(v)))
            .collect();
        body.clear();
        BodyKind::Form
    } else if is("json") {
        BodyKind::Json
    } else if is("xml") {
        BodyKind::Xml
    } else {
        BodyKind::Text
    };
    FromPage {
        request,
        body,
        left_out,
    }
}

fn authorization(value: &str) -> Option<Auth> {
    use base64::Engine;
    let (scheme, rest) = value.split_once(' ')?;
    if scheme.eq_ignore_ascii_case("bearer") {
        return Some(Auth {
            kind: AuthKind::Bearer,
            token: rest.trim().to_string(),
            ..Default::default()
        });
    }
    if !scheme.eq_ignore_ascii_case("basic") {
        return None;
    }
    let plain = base64::engine::general_purpose::STANDARD
        .decode(rest.trim())
        .ok()?;
    let plain = String::from_utf8(plain).ok()?;
    let (user, password) = plain.split_once(':')?;
    Some(Auth {
        kind: AuthKind::Basic,
        username: user.to_string(),
        password: password.to_string(),
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn page(headers: &[(&str, &str)], body: Option<&str>) -> FromPage {
        read(HttpRequest {
            method: "POST".into(),
            url: "https://api.example.com/orders?page=2".into(),
            headers: (headers.iter())
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            body: body.map(String::from),
        })
    }

    #[test]
    fn a_request_with_a_body_and_headers_is_the_same_request() {
        let p = page(
            &[
                ("Content-Type", "application/json"),
                ("X-Trace", "7"),
                ("sec-ch-ua", "x"),
                ("Content-Length", "9"),
            ],
            Some("{\"n\": 1}"),
        );
        assert_eq!(p.request.method, "POST");
        assert_eq!(p.request.url, "https://api.example.com/orders?page=2");
        let headers = [
            Kv::new("Content-Type", "application/json"),
            Kv::new("X-Trace", "7"),
        ];
        assert_eq!(p.request.headers, headers);
        assert_eq!(
            (p.request.body.kind, p.body.as_str()),
            (BodyKind::Json, "{\"n\": 1}")
        );
        assert!(p.left_out.is_empty());

        let form = page(
            &[("content-type", "application/x-www-form-urlencoded")],
            Some("name=Ada+L&city=%C3%9Fen"),
        );
        assert_eq!(form.request.body.kind, BodyKind::Form);
        let fields = [Kv::new("name", "Ada L"), Kv::new("city", "ßen")];
        assert_eq!(form.request.body.form, fields);
    }

    #[test]
    fn a_credential_goes_where_the_vault_takes_it() {
        let p = page(
            &[
                ("authorization", "Bearer tok-1"),
                ("X-CSRF-Token", "c-2"),
                ("Cookie", "sid=3"),
            ],
            None,
        );
        assert_eq!(
            (p.request.auth.kind, p.request.auth.token.as_str()),
            (AuthKind::Bearer, "tok-1")
        );
        assert_eq!(p.left_out, ["X-CSRF-Token", "Cookie"]);
        assert!(p.request.headers.is_empty());
        let auth = page(&[("Authorization", "Basic YWRhOnB3")], None)
            .request
            .auth;
        assert_eq!(
            (auth.username.as_str(), auth.password.as_str()),
            ("ada", "pw")
        );
        let auth = page(&[("X-Api-Key", "k-9")], None).request.auth;
        assert_eq!(
            (auth.kind, auth.key.as_str(), auth.value.as_str()),
            (AuthKind::ApiKey, "X-Api-Key", "k-9")
        );
        // One no kind of Auth can say.
        let p = page(&[("Authorization", "Digest x=1")], None);
        assert_eq!(p.left_out, ["Authorization"]);
        // None of it in what the tab writes.
        let kept = page(&[("Authorization", "Bearer tok-1")], None).request;
        let kept = Request {
            auth: kept.auth.clone().without_typed(),
            ..kept
        };
        assert!(!serde_json::to_string(&kept).unwrap().contains("tok-1"));
    }
}
