//! The `[hop]` table of a Hop Server's connection profile
//! (`docs/tools/etl.md` §4.9.1), its credential through the shared
//! `hs_core::service_auth`, and its resolution into a [`ConnectConfig`].

use std::path::PathBuf;
use std::time::Duration;

use hs_core::secrets::SecretStore;
use hs_core::service_auth::{Auth, AuthError, Credential};
use hs_core::service_http::Tls;

/// The connection kind in `hs_core::connections`.
pub const KIND: &str = "hop-server";

/// Hop Server signs in with a user name and a password; a server whose
/// authentication was switched off takes none.
pub const AUTH_KINDS: &[&str] = &["password", "none"];

/// Where Hop Server listens out of the box.
pub const DEFAULT_URL: &str = "http://127.0.0.1:8182";

/// How long a status or a log request may take before it is reported.
pub const TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HopFields {
    /// The server's root; the client adds `/hop/...`.
    pub url: String,
    pub tls_verify: bool,
    /// A PEM file of extra roots (a company CA); empty for none.
    pub ca_file: String,
    pub credential: Credential,
    /// The Hop environment the server was started with, typed: the
    /// server has no call that lists them. Empty for none.
    pub hop_environment: String,
}

impl Default for HopFields {
    fn default() -> Self {
        HopFields {
            url: DEFAULT_URL.to_string(),
            tls_verify: true,
            ca_file: String::new(),
            credential: Credential {
                auth: "password".into(),
                ..Default::default()
            },
            hop_environment: String::new(),
        }
    }
}

/// A profile resolved: what a client is built from. `Auth`'s `Debug`
/// never prints the secret.
#[derive(Debug, Clone)]
pub struct ConnectConfig {
    pub url: String,
    pub auth: Auth,
    pub tls: Tls,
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

impl HopFields {
    pub fn from_table(fields: &toml::Table) -> Self {
        // A profile that was never saved is a new one: the defaults, with
        // the password sign-in a Hop Server asks for out of the box.
        let Some(t) = fields.get("hop").and_then(|v| v.as_table()) else {
            return HopFields::default();
        };
        let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
        let url = s("url");
        Self {
            url: if url.is_empty() {
                DEFAULT_URL.to_string()
            } else {
                url
            },
            tls_verify: t
                .get("tls_verify")
                .and_then(|v| v.as_bool())
                .unwrap_or(true),
            ca_file: s("ca_file"),
            credential: Credential::from_table(t).allowed(AUTH_KINDS),
            hop_environment: s("hop_environment"),
        }
    }

    pub fn write_into(&self, fields: &mut toml::Table) {
        let mut t = toml::Table::new();
        t.insert("url".into(), toml::Value::String(self.url.clone()));
        t.insert("tls_verify".into(), toml::Value::Boolean(self.tls_verify));
        t.insert("ca_file".into(), toml::Value::String(self.ca_file.clone()));
        self.credential.write_into(&mut t);
        t.insert(
            "hop_environment".into(),
            toml::Value::String(self.hop_environment.trim().to_string()),
        );
        fields.insert("hop".into(), toml::Value::Table(t));
    }

    /// "Hop Server · 127.0.0.1:8182", for a row's second line.
    pub fn label(&self) -> String {
        format!(
            "{} · {}",
            hs_core::connections::kind_label(KIND),
            short(&self.url)
        )
    }

    /// Whether the address carries a user name or a password, as the
    /// form holds it: such a profile is not saved.
    pub fn address_has_sign_in(&self) -> bool {
        hs_core::elastic::has_sign_in(&self.url)
    }

    /// Variables and the secret resolved, on the UI thread (the vault and
    /// the environments are there); the client itself is built later, on
    /// the runtime.
    pub fn resolve(
        &self,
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
        // A password in the address would be written to the profile in
        // plain text and travel in every URL the tab builds. Checked
        // first, so no later message repeats it.
        if hs_core::elastic::has_sign_in(&url) {
            return Err(ProfileError::Invalid(
                "the URL holds a sign-in; put it in the credential instead".into(),
            ));
        }
        if !url.starts_with("http://") && !url.starts_with("https://") {
            return Err(ProfileError::Invalid(format!(
                "“{url}” is not an http(s) URL"
            )));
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
            url,
            auth,
            tls: Tls {
                verify: self.tls_verify,
                ca_file: (!ca_file.is_empty()).then(|| PathBuf::from(ca_file)),
            },
        })
    }
}

/// A URL without its scheme, for a row's second line.
pub fn short(url: &str) -> String {
    // A profile written by hand can hold a sign-in the form refuses.
    let url = hs_core::elastic::without_sign_in(url);
    url.split_once("://")
        .map(|(_, r)| r)
        .unwrap_or(&url)
        .trim_end_matches('/')
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Vault(bool);
    impl SecretStore for Vault {
        fn is_locked(&self) -> bool {
            self.0
        }
        fn exists(&self) -> bool {
            true
        }
        fn unlock(&self, _: &secrecy::SecretString) -> hs_core::secrets::Result<()> {
            Ok(())
        }
        fn lock(&self) {}
        fn get(
            &self,
            _: &hs_core::secrets::SecretRef,
        ) -> hs_core::secrets::Result<secrecy::SecretString> {
            Ok(secrecy::SecretString::from("s3cret".to_string()))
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

    fn plain(v: &str) -> Result<String, Vec<String>> {
        Ok(v.to_string())
    }

    /// A sign-in typed into the address is refused before anything
    /// repeats the address, with or without a scheme, and a profile
    /// written by hand shows its host without it.
    #[test]
    fn a_sign_in_in_the_address_is_refused_and_never_repeated() {
        for url in [
            "cluster:pw-91c3@hop.example:8182",
            "http://cluster:pw-91c3@hop.example:8182/",
        ] {
            let f = HopFields {
                url: url.into(),
                ..Default::default()
            };
            assert!(f.address_has_sign_in(), "{url}");
            let said = match f.resolve(&Vault(false), &plain) {
                Err(ProfileError::Invalid(why)) => why,
                _ => panic!("{url} should be refused"),
            };
            assert!(
                said.contains("sign-in") && !said.contains("pw-91c3"),
                "{said}"
            );
            assert_eq!(short(url), "hop.example:8182");
        }
        assert!(!HopFields::default().address_has_sign_in());
    }

    #[test]
    fn a_profile_round_trips_and_keeps_only_a_secret_reference() {
        let f = HopFields {
            url: "https://hop.example:8443".into(),
            tls_verify: false,
            ca_file: "ca.pem".into(),
            credential: Credential {
                auth: "password".into(),
                user: "cluster".into(),
                secret: "secret:01HOP".into(),
                ..Default::default()
            },
            hop_environment: " prod-eu ".into(),
        };
        let mut table = toml::Table::new();
        f.write_into(&mut table);
        let text = toml::to_string(&table).expect("toml");
        assert!(text.contains("secret:01HOP") && !text.contains("s3cret"));
        let back = HopFields::from_table(&table);
        assert_eq!(back.hop_environment, "prod-eu");
        assert_eq!(
            back,
            HopFields {
                hop_environment: "prod-eu".into(),
                ..f
            }
        );
        assert_eq!(back.label(), "Hop Server · hop.example:8443");
        // A table that was never written is the defaults.
        assert_eq!(
            HopFields::from_table(&toml::Table::new()),
            HopFields::default()
        );
    }

    #[test]
    fn a_profile_resolves_or_says_why_not() {
        let mut f = HopFields::default();
        f.credential.user = "cluster".into();
        f.credential.secret = "secret:01HOP".into();
        let cfg = f.resolve(&Vault(false), &plain).expect("resolves");
        assert_eq!(cfg.url, "http://127.0.0.1:8182");
        assert!(
            !format!("{cfg:?}").contains("s3cret"),
            "the secret is never printed"
        );
        assert_eq!(
            f.resolve(&Vault(true), &plain).err(),
            Some(ProfileError::Auth(AuthError::VaultLocked))
        );
        f.url = "hop.example:8182".into();
        assert!(matches!(
            f.resolve(&Vault(false), &plain),
            Err(ProfileError::Invalid(_))
        ));
        f.url = "http://cluster:pw@hop.example:8182".into();
        assert!(matches!(
            f.resolve(&Vault(false), &plain),
            Err(ProfileError::Invalid(_))
        ));
        f.url = "{{hop_url}}".into();
        let missing = |v: &str| -> Result<String, Vec<String>> {
            if v.contains("{{") {
                Err(vec!["hop_url".into()])
            } else {
                Ok(v.to_string())
            }
        };
        assert_eq!(
            f.resolve(&Vault(false), &missing).err(),
            Some(ProfileError::MissingVariables(vec!["hop_url".into()]))
        );
    }
}
