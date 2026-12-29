//! Request steps of a runbook (docs/tools/scratchpad.md §7), written as
//! HTTP is: the method and address, headers, an empty line, the body.
//! They follow the active environment, as a request in a tab does.

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::runbook::{Answer, Ready, Runner, Step, TEXT_MAX, refusal};

use crate::model::{Body, BodyKind, Globals, Kv, Request};
use crate::plan::{self, Plan};
use crate::send;

pub struct Http;

impl Runner for Http {
    fn langs(&self) -> &'static [&'static str] {
        &["http"]
    }

    fn handles(&self, _kind: &str) -> bool {
        false
    }

    fn needs_connection(&self) -> bool {
        false
    }

    fn ready(
        &self,
        s: &Services,
        step: &Step,
        _on: Option<&ConnectionProfile>,
    ) -> Result<Ready, String> {
        let request = parse(&step.code).ok_or_else(|| s.t("runbook-not-a-request"))?;
        let mut scopes = plan::scopes(&Globals::load(&s.paths.globals_file()), None, s);
        let writes = crate::runner::writes(&request.method);
        let plan = Plan {
            request: &request,
            collection: None,
            folders: Vec::new(),
            saved: true,
            libraries: &[],
        };
        let (prepared, _) = plan.prepare(s, &mut scopes, &mut Vec::new(), &mut None)?;
        // Every secret a variable leads to, not only what the step uses:
        // a server may answer with one it was given another time.
        let secrets = plan::secret_values_in(s, vec![step.code.clone()], &scopes);
        let hide = move |t: &str| hs_core::secrets::redact(t, &secrets);
        let shown = hide(&prepared.url);
        // Where it goes: no query, and no name or password in the address.
        let target = match reqwest::Url::parse(&prepared.url) {
            Ok(u) => hide(&format!("{}{}", u.host_str().unwrap_or_default(), u.path())),
            Err(e) => return Err(format!("{shown}: {e}")),
        };
        let audit = s.audit_scope("api", "");
        let verb = request.method.to_lowercase();
        if writes && let Some(why) = refusal(s, None) {
            audit.refused(&verb, &target, "", &why);
            return Err(why);
        }
        // A read that carries a secret is asked about too: the note says
        // where the secret goes, and the note may be somebody else's.
        let body = match &prepared.body {
            send::BodyData::Text { text, .. } => text.as_str(),
            _ => "",
        };
        let carries = [prepared.url.as_str(), body]
            .into_iter()
            .chain(prepared.headers.iter().map(|(_, v)| v.as_str()))
            .any(|t| hide(t) != t);
        let ask = (writes || carries).then(|| {
            let mut text = format!("{} {shown}", request.method);
            for (k, v) in &prepared.headers {
                text.push_str(&format!("\n{k}: {}", hide(v)));
            }
            if !body.is_empty() {
                text.push_str(&format!("\n\n{}", hide(body)));
            }
            text
        });
        let i18n = s.i18n.clone();
        Ok(Ready {
            ask,
            stops: true,
            run: Box::new(move |cancel| {
                Box::pin(async move {
                    let sent = tokio::select! {
                        r = send::send_prepared(&prepared, &i18n) => r.map_err(|e| hide(&e)),
                        () = cancel.cancelled() => Err(i18n.t("runbook-stopped")),
                    };
                    if writes {
                        let recorded = match &sent {
                            Ok(ex) if ex.status >= 400 => Err(ex.status.to_string()),
                            Ok(_) => Ok(()),
                            Err(e) => Err(e.clone()),
                        };
                        audit.done(&verb, &target, "", &recorded);
                    }
                    let ex = sent?;
                    // Hidden before it is cut, or half a secret is left at
                    // the end; `* 4` bytes hold the characters kept.
                    let more = ex.body.len() > TEXT_MAX * 4;
                    let head = &ex.body[..ex.body.len().min(TEXT_MAX * 4)];
                    let text = match serde_json::from_slice::<serde_json::Value>(&ex.body) {
                        Ok(v) if !more => serde_json::to_string_pretty(&v).unwrap_or_default(),
                        _ => String::from_utf8_lossy(head).into_owned(),
                    };
                    Ok(Answer {
                        summary: format!("{} {}", ex.status, ex.status_text),
                        text: hide(&text),
                        cut: more,
                        failed: ex.status >= 400,
                        ..Default::default()
                    })
                })
            }),
        })
    }
}

/// A request as HTTP writes it; an address alone is a GET.
fn parse(text: &str) -> Option<Request> {
    let mut lines = text.trim_start().lines();
    let first = lines.next()?.trim();
    let mut words = first.split_whitespace();
    let (method, url) = match (words.next()?, words.next()) {
        (url, None) => ("GET", url),
        (m, Some(url)) => (m, url),
    };
    let rest = words.next();
    if !method.chars().all(|c| c.is_ascii_alphabetic())
        || rest.is_some_and(|w| !w.starts_with("HTTP/"))
        || words.next().is_some()
    {
        return None;
    }
    let mut headers = Vec::new();
    for line in lines.by_ref() {
        if line.trim().is_empty() {
            break;
        }
        let (k, v) = line.split_once(':')?;
        headers.push(Kv {
            key: k.trim().into(),
            value: v.trim().into(),
            enabled: true,
            ..Default::default()
        });
    }
    let body = lines.collect::<Vec<_>>().join("\n");
    let kind = match body.trim() {
        "" => BodyKind::None,
        b if b.starts_with(['{', '[']) => BodyKind::Json,
        _ => BodyKind::Text,
    };
    Some(Request {
        method: method.to_ascii_uppercase(),
        url: url.into(),
        headers,
        body: Body {
            kind,
            text: body,
            ..Default::default()
        },
        ..Default::default()
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_is_read_as_http_writes_it() {
        let r = parse("post https://shop.test/orders HTTP/1.1\nX-A: b: c\n\n{\"n\":1}\n").unwrap();
        assert_eq!(
            (r.method.as_str(), r.url.as_str()),
            ("POST", "https://shop.test/orders")
        );
        assert_eq!(
            (r.headers[0].key.as_str(), r.headers[0].value.as_str()),
            ("X-A", "b: c")
        );
        assert_eq!(r.body.kind, BodyKind::Json);
        assert_eq!(r.body.text, "{\"n\":1}");
        let r = parse("{{base_url}}/health").unwrap();
        assert_eq!(
            (r.method.as_str(), r.url.as_str()),
            ("GET", "{{base_url}}/health")
        );
        assert_eq!(r.body.kind, BodyKind::None);
        assert!(parse("GET /a /b").is_none());
        assert!(parse("GET /a\nnot a header").is_none());
        assert!(parse("").is_none());
    }
}
