//! Why a request to a mail catcher failed, as a kind the tab words from
//! Fluent (`docs/tools/email.md` §6). A failure never carries the request's
//! URL: it holds the search text, which is what the user looked for and
//! stays out of error lines and logs. The sentence names the product and
//! the server by its address alone.

use hs_core::i18n::I18n;

use crate::provider::Product;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MailError {
    /// Nothing listens there: the connection was refused.
    Refused,
    /// It took the connection and closed it before answering.
    Closed,
    TimedOut,
    /// The TLS handshake failed: a certificate not accepted, or TLS
    /// spoken to a plain-HTTP port.
    Tls,
    /// No answer for another reason (a name that does not resolve …).
    Unreachable,
    /// 401.
    Credentials,
    /// 403.
    Forbidden,
    /// Another refusal, with what the server said where it said something.
    Status {
        code: u16,
        said: String,
    },
    /// It answered, but not as the product does.
    NotAList,
    /// It answers as another product.
    LooksLike(Product),
    /// What the profile or the client could not do (a CA file that cannot
    /// be read); its words hold no URL.
    Other(String),
}

/// Every error in a chain, outermost first.
fn chain<'a>(
    e: &'a (dyn std::error::Error + 'static),
) -> Vec<&'a (dyn std::error::Error + 'static)> {
    let mut out = vec![e];
    let mut at = e.source();
    while let Some(next) = at {
        out.push(next);
        at = next.source();
    }
    out
}

impl MailError {
    /// A request that never got an answer, by what its error chain says.
    pub fn from_transport(e: &reqwest::Error) -> MailError {
        let links = chain(e);
        let io = links
            .iter()
            .find_map(|x| x.downcast_ref::<std::io::Error>())
            .map(std::io::Error::kind);
        let words = links
            .iter()
            .map(|x| x.to_string().to_lowercase())
            .collect::<Vec<_>>()
            .join(" | ");
        use std::io::ErrorKind as K;
        if e.is_timeout() || io == Some(K::TimedOut) {
            MailError::TimedOut
        } else if words.contains("certificate")
            || words.contains("tls")
            || words.contains("ssl")
            || words.contains("handshake")
        {
            MailError::Tls
        } else if io == Some(K::ConnectionRefused) {
            MailError::Refused
        } else if matches!(
            io,
            Some(K::ConnectionReset | K::ConnectionAborted | K::UnexpectedEof | K::BrokenPipe)
        ) || words.contains("connection closed")
            || words.contains("incomplete")
        {
            MailError::Closed
        } else if e.is_connect() {
            MailError::Refused
        } else {
            MailError::Unreachable
        }
    }

    /// A refusal, from its status and body. The server's own words come
    /// from a JSON `message`/`error`, or a short plain-text body; an HTML
    /// page says nothing useful.
    pub fn from_status(code: u16, body: &str) -> MailError {
        match code {
            401 => return MailError::Credentials,
            403 => return MailError::Forbidden,
            _ => {}
        }
        let said = serde_json::from_str::<serde_json::Value>(body)
            .ok()
            .and_then(|v| {
                ["message", "error", "Error", "detail"]
                    .iter()
                    .find_map(|k| v.get(*k).and_then(|m| m.as_str()).map(String::from))
            })
            .unwrap_or_else(|| {
                let t = body.trim();
                if t.starts_with('<') {
                    String::new()
                } else {
                    t.chars().take(200).collect()
                }
            });
        MailError::Status {
            code,
            said: said.trim().trim_end_matches('.').to_string(),
        }
    }

    /// The sentence the tab and Test Connection show: `product` at
    /// `server` (an address without its scheme), never a URL.
    pub fn sentence(&self, i18n: &I18n, product: &str, server: &str) -> String {
        let at = [("product", product), ("server", server)];
        let key = match self {
            MailError::Refused => "email-error-refused",
            MailError::Closed => "email-error-closed",
            MailError::TimedOut => "email-error-timeout",
            MailError::Tls => "email-error-tls",
            MailError::Unreachable => "email-error-unreachable",
            MailError::Credentials => "email-error-credentials",
            MailError::Forbidden => "email-error-forbidden",
            MailError::NotAList => "email-error-not-a-list",
            MailError::Status { code, said } => {
                let code = code.to_string();
                let mut args = at.to_vec();
                args.push(("code", code.as_str()));
                if said.is_empty() {
                    return i18n.t_args("email-error-status", &args);
                }
                args.push(("said", said.as_str()));
                return i18n.t_args("email-error-status-said", &args);
            }
            MailError::LooksLike(other) => {
                return i18n.t_args(
                    "email-error-looks-like",
                    &[("other", other.name()), ("product", product)],
                );
            }
            MailError::Other(detail) => {
                let mut args = at.to_vec();
                args.push(("detail", detail.as_str()));
                return i18n.t_args("email-error-other", &args);
            }
        };
        i18n.t_args(key, &at)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_refusal_keeps_the_servers_own_words() {
        assert_eq!(MailError::from_status(401, "x"), MailError::Credentials);
        assert_eq!(MailError::from_status(403, ""), MailError::Forbidden);
        assert_eq!(
            MailError::from_status(400, r#"{"Error":"invalid search."}"#),
            MailError::Status {
                code: 400,
                said: "invalid search".into()
            }
        );
        assert_eq!(
            MailError::from_status(500, "<html><body>oops</body></html>"),
            MailError::Status {
                code: 500,
                said: String::new()
            }
        );
        assert_eq!(
            MailError::from_status(404, "404 page not found\n"),
            MailError::Status {
                code: 404,
                said: "404 page not found".into()
            }
        );
    }

    /// Every kind is a sentence from the locale that names the server and
    /// holds no URL (E2 of the FEAT-0148 screen check).
    #[test]
    fn every_kind_is_a_sentence_naming_the_server() {
        let i = I18n::load("en");
        let s = |e: MailError| e.sentence(&i, "Mailpit", "127.0.0.1:8025");
        assert_eq!(
            s(MailError::Refused),
            "Mailpit at 127.0.0.1:8025 did not answer: the connection was refused."
        );
        assert_eq!(
            s(MailError::TimedOut),
            "Mailpit at 127.0.0.1:8025 did not answer: the request timed out."
        );
        assert_eq!(
            s(MailError::Status {
                code: 400,
                said: "invalid search".into()
            }),
            "Mailpit at 127.0.0.1:8025 answered 400: invalid search."
        );
        assert_eq!(
            s(MailError::LooksLike(Product::MailHog)),
            "This server looks like MailHog, not Mailpit."
        );
        for e in [
            MailError::Refused,
            MailError::Closed,
            MailError::TimedOut,
            MailError::Tls,
            MailError::Unreachable,
            MailError::Credentials,
            MailError::Forbidden,
            MailError::NotAList,
            MailError::Status {
                code: 502,
                said: String::new(),
            },
            MailError::Other("the CA file ca.pem could not be read".into()),
        ] {
            let t = s(e.clone());
            assert!(t.contains("127.0.0.1:8025"), "{e:?}: {t}");
            assert!(!t.contains("email-error"), "{e:?} has no message");
            assert!(!t.contains("://"), "{e:?}: {t}");
            assert!(t.ends_with('.') || t.ends_with('?'), "{e:?}: {t}");
        }
    }
}
