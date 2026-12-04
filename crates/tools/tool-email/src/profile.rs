//! The `[email]` table of a mail catcher's connection profile
//! (`docs/tools/email.md` §5), its credential through the shared
//! `hs_core::service_auth` (ADR-028), and its resolution into a
//! [`ConnectConfig`].

use std::path::PathBuf;
use std::time::Duration;

use hs_core::secrets::SecretStore;
use hs_core::service_auth::{Auth, AuthError, Credential, TokenAs};
use hs_core::service_http::{Http, Tls};

/// The credential kinds a catcher's form offers, the first the default: a
/// catcher on localhost usually has no login; Mailpit, MailHog and
/// smtp4dev take basic auth; a token or an API key is for one behind a
/// gateway (§5).
pub const AUTH_KINDS: &[&str] = &["none", "password", "token", "api-key"];

/// How long one request may take before it is reported.
pub const TIMEOUT: Duration = Duration::from_secs(15);

/// Where a product listens out of the box.
pub fn default_url(kind: &str) -> &'static str {
    match kind {
        "mailpit" | "mailhog" => "http://127.0.0.1:8025",
        "mailcatcher" => "http://127.0.0.1:1080",
        "smtp4dev" => "http://127.0.0.1:5000",
        "inbucket" => "http://127.0.0.1:9000",
        _ => "",
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmailFields {
    /// The server's HTTP address, with its web root where it has one.
    pub url: String,
    pub tls_verify: bool,
    /// A PEM file of extra roots (a company CA); empty for none.
    pub ca_file: String,
    pub credential: Credential,
    /// Inbucket: the mailboxes to watch, since the server cannot list
    /// them (§5).
    pub mailboxes: Vec<String>,
}

impl Default for EmailFields {
    fn default() -> Self {
        EmailFields {
            url: String::new(),
            tls_verify: true,
            ca_file: String::new(),
            credential: Credential {
                auth: "none".into(),
                ..Default::default()
            },
            mailboxes: Vec::new(),
        }
    }
}

/// A profile resolved: what a provider is built from. `Auth`'s `Debug`
/// never prints the secret, so this can be logged - but nothing logs it.
#[derive(Debug, Clone)]
pub struct ConnectConfig {
    pub kind: String,
    pub url: String,
    pub auth: Auth,
    pub tls: Tls,
    pub timeout: Duration,
    /// Inbucket: the mailboxes named on the connection.
    pub mailboxes: Vec<String>,
}

impl ConnectConfig {
    /// The HTTP client. It reads the CA file, so it is built on the
    /// runtime, never on the UI thread.
    pub fn http(&self) -> Result<Http, String> {
        Http::with_tls(
            &self.url,
            self.auth.clone(),
            TokenAs::Bearer,
            self.timeout,
            &self.tls,
        )
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ProfileError {
    Auth(AuthError),
    MissingVariables(Vec<String>),
    Invalid(String),
}

impl std::fmt::Display for ProfileError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ProfileError::Auth(e) => e.fmt(f),
            ProfileError::MissingVariables(v) => write!(f, "undefined variables: {}", v.join(", ")),
            ProfileError::Invalid(e) => f.write_str(e),
        }
    }
}

impl EmailFields {
    pub fn from_table(kind: &str, fields: &toml::Table) -> Self {
        let t = fields
            .get("email")
            .and_then(|v| v.as_table())
            .cloned()
            .unwrap_or_default();
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let url = s("url");
        Self {
            url: if url.is_empty() {
                default_url(kind).to_string()
            } else {
                url
            },
            tls_verify: t
                .get("tls_verify")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            ca_file: s("ca_file"),
            credential: Credential::from_table(&t).allowed(AUTH_KINDS),
            mailboxes: t
                .get("mailboxes")
                .and_then(|v| v.as_array())
                .into_iter()
                .flatten()
                .filter_map(|v| v.as_str().map(|s| s.trim().to_string()))
                .filter(|s| !s.is_empty())
                .collect(),
        }
    }

    pub fn write_into(&self, fields: &mut toml::Table) {
        let mut t = toml::Table::new();
        t.insert("url".into(), toml::Value::String(self.url.clone()));
        t.insert("tls_verify".into(), toml::Value::Boolean(self.tls_verify));
        t.insert("ca_file".into(), toml::Value::String(self.ca_file.clone()));
        self.credential.write_into(&mut t);
        if !self.mailboxes.is_empty() {
            t.insert(
                "mailboxes".into(),
                toml::Value::Array(
                    self.mailboxes
                        .iter()
                        .map(|m| toml::Value::String(m.clone()))
                        .collect(),
                ),
            );
        }
        fields.insert("email".into(), toml::Value::Table(t));
    }

    /// "Mailpit · 127.0.0.1:8025", for a row's second line.
    pub fn label_for(&self, kind: &str) -> String {
        format!(
            "{} · {}",
            hs_core::connections::kind_label(kind),
            short(&self.url)
        )
    }

    /// Variables and the secret resolved, on the UI thread (the vault and
    /// the environments are there); the client itself is built later, on
    /// the runtime ([`ConnectConfig::http`]).
    pub fn resolve(
        &self,
        kind: &str,
        secrets: &dyn SecretStore,
        lookup: &dyn Fn(&str) -> Result<String, Vec<String>>,
    ) -> Result<ConnectConfig, ProfileError> {
        let mut missing = Vec::new();
        let mut sub = |v: &str| match lookup(v) {
            Ok(s) => s,
            Err(m) => {
                missing.extend(m);
                v.to_string()
            }
        };
        let url = sub(&self.url);
        let ca_file = sub(&self.ca_file);
        if !missing.is_empty() {
            missing.sort();
            missing.dedup();
            return Err(ProfileError::MissingVariables(missing));
        }
        let url = url.trim().trim_end_matches('/').to_string();
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(ProfileError::Invalid(format!(
                "“{url}” is not an http(s) URL"
            )));
        }
        // A password in the address would travel in every URL the tab
        // builds, Open in Browser's among them (§6).
        if url
            .split_once("://")
            .map(|(_, rest)| rest.split('/').next().unwrap_or("").contains('@'))
            .unwrap_or(false)
        {
            return Err(ProfileError::Invalid(
                "the URL holds a sign-in; put it in the credential instead".into(),
            ));
        }
        if self.credential.auth == "api-key" && self.credential.header.trim().is_empty() {
            return Err(ProfileError::Invalid(
                "the API key has no header to travel in; name it in the Header field".into(),
            ));
        }
        let auth = self
            .credential
            .resolve(secrets, lookup)
            .map_err(|e| match e {
                AuthError::MissingVariables(v) => ProfileError::MissingVariables(v),
                other => ProfileError::Auth(other),
            })?;
        let ca_file = ca_file.trim();
        Ok(ConnectConfig {
            kind: kind.to_string(),
            url,
            auth,
            tls: Tls {
                verify: self.tls_verify,
                ca_file: (!ca_file.is_empty()).then(|| PathBuf::from(ca_file)),
            },
            timeout: TIMEOUT,
            mailboxes: self.mailboxes.clone(),
        })
    }
}

/// A URL without its scheme, for a row's second line.
pub fn short(url: &str) -> &str {
    url.split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(url)
        .trim_end_matches('/')
}

#[cfg(test)]
mod tests {
    use super::*;

    struct NoVault;
    impl SecretStore for NoVault {
        fn is_locked(&self) -> bool {
            false
        }
        fn exists(&self) -> bool {
            false
        }
        fn unlock(&self, _: &secrecy::SecretString) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn lock(&self) {}
        fn get(
            &self,
            _: &hs_core::secrets::SecretRef,
        ) -> hs_core::secrets::Result<secrecy::SecretString> {
            unreachable!("plain values only")
        }
        fn set(
            &self,
            _: &hs_core::secrets::SecretRef,
            _: &str,
            _: &secrecy::SecretString,
        ) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn delete(&self, _: &hs_core::secrets::SecretRef) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn list(&self) -> hs_core::secrets::Result<Vec<(hs_core::secrets::SecretRef, String)>> {
            Ok(Vec::new())
        }
    }

    fn same(v: &str) -> Result<String, Vec<String>> {
        Ok(v.to_string())
    }

    #[test]
    fn a_new_profile_has_the_default_address_and_no_credential() {
        let f = EmailFields::from_table("mailpit", &toml::Table::new());
        assert_eq!(f.url, "http://127.0.0.1:8025");
        assert_eq!(f.credential.auth, "none");
        assert!(f.tls_verify);
        assert_eq!(f.label_for("mailpit"), "Mailpit · 127.0.0.1:8025");
    }

    #[test]
    fn fields_round_trip() {
        let f = EmailFields {
            url: "https://mail.example.test/mailpit".into(),
            tls_verify: false,
            ca_file: "company-ca.pem".into(),
            credential: Credential {
                auth: "password".into(),
                user: "dev".into(),
                secret: "secret:01J0000000000000000000000".into(),
                ..Default::default()
            },
            mailboxes: vec!["ada".into(), "barbara".into()],
        };
        let mut t = toml::Table::new();
        f.write_into(&mut t);
        assert_eq!(EmailFields::from_table("mailpit", &t), f);
    }

    #[test]
    fn resolve_trims_the_address_and_keeps_tls() {
        let f = EmailFields {
            url: " http://127.0.0.1:8025/ ".into(),
            tls_verify: false,
            ca_file: "ca.pem".into(),
            credential: Credential {
                auth: "password".into(),
                user: "dev".into(),
                secret: "pw".into(),
                ..Default::default()
            },
            mailboxes: Vec::new(),
        };
        let c = f.resolve("mailpit", &NoVault, &same).unwrap();
        assert_eq!(c.url, "http://127.0.0.1:8025");
        assert!(!c.tls.verify);
        assert_eq!(c.tls.ca_file, Some(PathBuf::from("ca.pem")));
        assert_eq!(
            c.auth,
            Auth::Password {
                user: "dev".into(),
                password: "pw".into()
            }
        );
        // The secret never shows in the config's Debug.
        assert!(!format!("{c:?}").contains("pw\""));
    }

    #[test]
    fn a_sign_in_in_the_address_or_a_bad_scheme_is_refused() {
        for url in ["http://dev:pw@127.0.0.1:8025", "127.0.0.1:8025", "ftp://x"] {
            let f = EmailFields {
                url: url.into(),
                ..Default::default()
            };
            assert!(
                matches!(
                    f.resolve("mailpit", &NoVault, &same),
                    Err(ProfileError::Invalid(_))
                ),
                "{url}"
            );
        }
    }

    #[test]
    fn an_api_key_without_its_header_is_refused_in_words() {
        let mut f = EmailFields {
            url: "http://127.0.0.1:8025".into(),
            credential: Credential {
                auth: "api-key".into(),
                secret: "k".into(),
                ..Default::default()
            },
            ..Default::default()
        };
        assert!(matches!(
            f.resolve("mailpit", &NoVault, &same),
            Err(ProfileError::Invalid(e)) if e.contains("Header")
        ));
        f.credential.header = "X-Api-Key".into();
        assert_eq!(
            f.resolve("mailpit", &NoVault, &same).unwrap().auth,
            Auth::ApiKey {
                header: "X-Api-Key".into(),
                key: "k".into()
            }
        );
    }

    #[test]
    fn an_undefined_variable_is_named() {
        let f = EmailFields {
            url: "{{MAIL_URL}}".into(),
            ..Default::default()
        };
        let lookup = |v: &str| {
            if v.contains("{{") {
                Err(vec!["MAIL_URL".to_string()])
            } else {
                Ok(v.to_string())
            }
        };
        assert_eq!(
            f.resolve("mailpit", &NoVault, &lookup).unwrap_err(),
            ProfileError::MissingVariables(vec!["MAIL_URL".into()])
        );
    }

    #[test]
    fn an_unknown_credential_kind_reads_as_none() {
        let mut t = toml::Table::new();
        let mut e = toml::Table::new();
        e.insert("auth".into(), toml::Value::String("ntlm".into()));
        t.insert("email".into(), toml::Value::Table(e));
        assert_eq!(
            EmailFields::from_table("mailpit", &t).credential.auth,
            "none"
        );
    }
}
