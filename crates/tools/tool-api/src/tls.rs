//! The client certificate a host is shown (docs/tools/api-client.md, the
//! certificates addendum): the files Settings names, read into what the
//! HTTP client takes.
//!
//! Everything here reads files, so it runs where the client is built: on
//! the runtime, at the send.

use std::time::SystemTime;

use base64::Engine;

/// A host's certificate as Settings has it, resolved: `passphrase` is the
/// passphrase, not its `secret:` reference.
#[derive(Clone, PartialEq, Eq, Hash, Default)]
pub struct TlsSpec {
    /// A PEM certificate (and chain), or a PKCS#12 file.
    pub cert: String,
    /// The PEM key; empty when `cert` holds it.
    pub key: String,
    pub passphrase: String,
    /// More certificate authorities to trust, PEM; empty for none.
    pub ca: String,
}

/// Never the passphrase: a prepared request is printed by tests and logs.
impl std::fmt::Debug for TlsSpec {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TlsSpec")
            .field("cert", &self.cert)
            .field("key", &self.key)
            .field("ca", &self.ca)
            .finish_non_exhaustive()
    }
}

/// Why a certificate could not be used. Each names the file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TlsError {
    /// The file could not be read: its path, and why.
    Read(String, String),
    /// Neither PEM nor a PKCS#12 file that opens.
    NotACertificate(String),
    NoCertificate(String),
    NoKey(String),
    /// The passphrase does not open the file.
    Passphrase(String),
    /// The file is encrypted and no passphrase is stored.
    NeedsPassphrase(String),
    /// A PEM key encrypted the old way (`Proc-Type: 4,ENCRYPTED`).
    LegacyKey(String),
    /// The CA file holds no certificate.
    NoAuthority(String),
}

impl TlsError {
    /// The Fluent message, which takes `path` and `detail`.
    pub fn key(&self) -> &'static str {
        match self {
            TlsError::Read(..) => "api-cert-unreadable",
            TlsError::NotACertificate(_) => "api-cert-not-one",
            TlsError::NoCertificate(_) => "api-cert-none",
            TlsError::NoKey(_) => "api-cert-no-key",
            TlsError::Passphrase(_) => "api-cert-passphrase",
            TlsError::NeedsPassphrase(_) => "api-cert-needs-passphrase",
            TlsError::LegacyKey(_) => "api-cert-legacy-key",
            TlsError::NoAuthority(_) => "api-cert-no-authority",
        }
    }

    pub fn path(&self) -> &str {
        match self {
            TlsError::Read(p, _)
            | TlsError::NotACertificate(p)
            | TlsError::NoCertificate(p)
            | TlsError::NoKey(p)
            | TlsError::Passphrase(p)
            | TlsError::NeedsPassphrase(p)
            | TlsError::LegacyKey(p)
            | TlsError::NoAuthority(p) => p,
        }
    }

    pub fn detail(&self) -> &str {
        match self {
            TlsError::Read(_, d) => d,
            _ => "",
        }
    }
}

impl std::fmt::Display for TlsError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let p = self.path();
        match self {
            TlsError::Read(_, d) => write!(f, "{p} could not be read: {d}"),
            TlsError::NotACertificate(_) => write!(
                f,
                "{p} is neither a PEM certificate nor a PKCS#12 file that can be opened."
            ),
            TlsError::NoCertificate(_) => write!(f, "{p} holds no certificate."),
            TlsError::NoKey(_) => write!(
                f,
                "{p} holds no private key. Name the key's file in Settings → API Client."
            ),
            TlsError::Passphrase(_) => write!(f, "The passphrase does not open {p}."),
            TlsError::NeedsPassphrase(_) => write!(
                f,
                "{p} is encrypted and no passphrase is stored for it in Settings → API Client."
            ),
            TlsError::LegacyKey(_) => write!(
                f,
                "The key in {p} is encrypted in the old PEM way, which is not read. Convert it to PKCS#8 (openssl pkcs8 -topk8)."
            ),
            TlsError::NoAuthority(_) => write!(f, "{p} holds no certificate authority."),
        }
    }
}

/// When the files were last changed and how long they are: a client is
/// built again when this differs, so a renewed certificate is used
/// without a restart.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Stamp(Vec<Option<(SystemTime, u64)>>);

impl TlsSpec {
    pub fn stamp(&self) -> Stamp {
        Stamp(
            [&self.cert, &self.key, &self.ca]
                .into_iter()
                .map(|p| {
                    let p = p.trim();
                    if p.is_empty() {
                        return None;
                    }
                    let meta = std::fs::metadata(p).ok()?;
                    Some((meta.modified().ok()?, meta.len()))
                })
                .collect(),
        )
    }

    /// The certificate, its chain and the key, unencrypted, as one PEM
    /// text: what `reqwest::Identity::from_pem` takes.
    pub fn identity_pem(&self) -> Result<Vec<u8>, TlsError> {
        let cert_path = self.cert.trim();
        let bytes = read(cert_path)?;
        let Some(text) = pem_text(&bytes) else {
            return self.pkcs12(cert_path, &bytes);
        };
        let blocks = pem_blocks(text);
        let certs: Vec<&Block> = blocks.iter().filter(|b| b.label == "CERTIFICATE").collect();
        if certs.is_empty() {
            return Err(TlsError::NoCertificate(cert_path.to_string()));
        }
        let mut out = String::new();
        for c in certs {
            out.push_str(&pem(&c.label, &c.der));
        }
        let key_path = self.key.trim();
        let key = if key_path.is_empty() {
            self.key_of(cert_path, &blocks)?
        } else {
            let bytes = read(key_path)?;
            let text = pem_text(&bytes).ok_or_else(|| TlsError::NoKey(key_path.to_string()))?;
            self.key_of(key_path, &pem_blocks(text))?
        };
        out.push_str(&key);
        Ok(out.into_bytes())
    }

    /// The first private key among `blocks`, as an unencrypted PEM block.
    fn key_of(&self, path: &str, blocks: &[Block]) -> Result<String, TlsError> {
        let Some(key) = blocks.iter().find(|b| b.label.ends_with("PRIVATE KEY")) else {
            return Err(TlsError::NoKey(path.to_string()));
        };
        if key.encrypted_header {
            return Err(TlsError::LegacyKey(path.to_string()));
        }
        if key.label != "ENCRYPTED PRIVATE KEY" {
            return Ok(pem(&key.label, &key.der));
        }
        if self.passphrase.is_empty() {
            return Err(TlsError::NeedsPassphrase(path.to_string()));
        }
        let info = pkcs8::EncryptedPrivateKeyInfoRef::try_from(key.der.as_slice())
            .map_err(|_| TlsError::NoKey(path.to_string()))?;
        let plain = info
            .decrypt(self.passphrase.as_bytes())
            .map_err(|_| TlsError::Passphrase(path.to_string()))?;
        Ok(pem("PRIVATE KEY", plain.as_bytes()))
    }

    fn pkcs12(&self, path: &str, bytes: &[u8]) -> Result<Vec<u8>, TlsError> {
        // A PKCS#12 file is a DER SEQUENCE; anything else is not one,
        // whatever the passphrase.
        if bytes.first() != Some(&0x30) {
            return Err(TlsError::NotACertificate(path.to_string()));
        }
        let store = p12_keystore::KeyStore::from_pkcs12(
            bytes,
            &self.passphrase,
            p12_keystore::Pkcs12ImportPolicy::Relaxed,
        )
        .map_err(|_| {
            if self.passphrase.is_empty() {
                TlsError::NeedsPassphrase(path.to_string())
            } else {
                TlsError::Passphrase(path.to_string())
            }
        })?;
        let Some((_, chain)) = store.private_key_chain() else {
            return Err(TlsError::NoKey(path.to_string()));
        };
        if chain.certs().is_empty() {
            return Err(TlsError::NoCertificate(path.to_string()));
        }
        let mut out = String::new();
        for c in chain.certs() {
            out.push_str(&pem("CERTIFICATE", c.as_der()));
        }
        out.push_str(&pem("PRIVATE KEY", chain.key().as_der()));
        Ok(out.into_bytes())
    }

    /// The CA file's text, `None` when no file is named.
    pub fn authorities_pem(&self) -> Result<Option<Vec<u8>>, TlsError> {
        let path = self.ca.trim();
        if path.is_empty() {
            return Ok(None);
        }
        let bytes = read(path)?;
        let has_one = pem_text(&bytes)
            .is_some_and(|t| pem_blocks(t).iter().any(|b| b.label == "CERTIFICATE"));
        if !has_one {
            return Err(TlsError::NoAuthority(path.to_string()));
        }
        Ok(Some(bytes))
    }
}

fn read(path: &str) -> Result<Vec<u8>, TlsError> {
    std::fs::read(path).map_err(|e| TlsError::Read(path.to_string(), e.to_string()))
}

/// The file as text when it holds a PEM block.
fn pem_text(bytes: &[u8]) -> Option<&str> {
    std::str::from_utf8(bytes)
        .ok()
        .filter(|t| t.contains("-----BEGIN "))
}

struct Block {
    label: String,
    der: Vec<u8>,
    /// The block has RFC 1421 headers saying its body is encrypted.
    encrypted_header: bool,
}

/// The PEM blocks of `text` whose bodies are base64, in order.
fn pem_blocks(text: &str) -> Vec<Block> {
    let mut out = Vec::new();
    let mut open: Option<(String, String, bool)> = None;
    for line in text.lines().map(str::trim) {
        if let Some(label) = line
            .strip_prefix("-----BEGIN ")
            .and_then(|l| l.strip_suffix("-----"))
        {
            open = Some((label.to_string(), String::new(), false));
        } else if line.starts_with("-----END ") {
            if let Some((label, body, encrypted_header)) = open.take()
                && let Ok(der) = base64::engine::general_purpose::STANDARD.decode(&body)
            {
                out.push(Block {
                    label,
                    der,
                    encrypted_header,
                });
            }
        } else if let Some((_, body, encrypted)) = &mut open {
            if line.contains(':') {
                // A header line (`Proc-Type: 4,ENCRYPTED`, `DEK-Info: …`).
                *encrypted |= line.to_ascii_uppercase().contains("ENCRYPTED");
            } else {
                body.push_str(line);
            }
        }
    }
    out
}

fn pem(label: &str, der: &[u8]) -> String {
    let body = base64::engine::general_purpose::STANDARD.encode(der);
    let mut out = format!("-----BEGIN {label}-----\n");
    for chunk in body.as_bytes().chunks(64) {
        out.push_str(std::str::from_utf8(chunk).unwrap_or_default());
        out.push('\n');
    }
    out.push_str(&format!("-----END {label}-----\n"));
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The fixtures of `tests/fixtures/mtls` (its README says how they
    /// were made); the passphrase is the fixtures' own.
    fn fixture(name: &str) -> String {
        format!(
            "{}/tests/fixtures/mtls/{name}",
            env!("CARGO_MANIFEST_DIR").replace('\\', "/")
        )
    }

    const PASSPHRASE: &str = "fixture-passphrase";

    fn spec(cert: &str, key: &str, passphrase: &str) -> TlsSpec {
        TlsSpec {
            cert: fixture(cert),
            key: if key.is_empty() {
                String::new()
            } else {
                fixture(key)
            },
            passphrase: passphrase.into(),
            ca: String::new(),
        }
    }

    fn labels(pem: &[u8]) -> Vec<String> {
        pem_blocks(std::str::from_utf8(pem).expect("PEM is text"))
            .into_iter()
            .map(|b| b.label)
            .collect()
    }

    #[test]
    fn a_pem_certificate_and_its_key_become_one_identity() {
        let pem = spec("client.pem", "client.key", "")
            .identity_pem()
            .expect("a plain pair");
        assert_eq!(labels(&pem), ["CERTIFICATE", "PRIVATE KEY"]);
        assert!(reqwest::Identity::from_pem(&pem).is_ok());
        // One file with both, and no key file named.
        let pem = spec("client-both.pem", "", "")
            .identity_pem()
            .expect("certificate and key in one file");
        assert_eq!(labels(&pem), ["CERTIFICATE", "PRIVATE KEY"]);
    }

    #[test]
    fn an_encrypted_key_is_opened_by_its_passphrase_only() {
        let plain = spec("client.pem", "client.key", "")
            .identity_pem()
            .expect("a plain pair");
        let opened = spec("client.pem", "client-enc.key", PASSPHRASE)
            .identity_pem()
            .expect("the right passphrase");
        assert_eq!(opened, plain, "the same key, decrypted");
        let path = fixture("client-enc.key");
        assert_eq!(
            spec("client.pem", "client-enc.key", "not-it").identity_pem(),
            Err(TlsError::Passphrase(path.clone()))
        );
        assert_eq!(
            spec("client.pem", "client-enc.key", "").identity_pem(),
            Err(TlsError::NeedsPassphrase(path))
        );
        assert_eq!(
            spec("client.pem", "client-legacy.key", PASSPHRASE).identity_pem(),
            Err(TlsError::LegacyKey(fixture("client-legacy.key")))
        );
    }

    #[test]
    fn a_pkcs12_file_gives_certificate_and_key() {
        let plain = spec("client.pem", "client.key", "")
            .identity_pem()
            .expect("a plain pair");
        for file in ["client.pfx", "client-legacy.pfx"] {
            let pem = spec(file, "", PASSPHRASE)
                .identity_pem()
                .unwrap_or_else(|e| panic!("{file}: {e}"));
            assert_eq!(pem, plain, "{file} holds the same pair");
            assert_eq!(
                spec(file, "", "not-it").identity_pem(),
                Err(TlsError::Passphrase(fixture(file)))
            );
            assert_eq!(
                spec(file, "", "").identity_pem(),
                Err(TlsError::NeedsPassphrase(fixture(file)))
            );
        }
    }

    #[test]
    fn a_file_that_is_not_what_its_field_says_is_named() {
        let missing = spec("nothing-here.pem", "", "").identity_pem();
        assert!(
            matches!(&missing, Err(TlsError::Read(p, _)) if p.ends_with("nothing-here.pem")),
            "{missing:?}"
        );
        assert_eq!(
            spec("README.md", "", "").identity_pem(),
            Err(TlsError::NotACertificate(fixture("README.md")))
        );
        // A key where the certificate belongs, and the other way round.
        assert_eq!(
            spec("client.key", "", "").identity_pem(),
            Err(TlsError::NoCertificate(fixture("client.key")))
        );
        assert_eq!(
            spec("client.pem", "", "").identity_pem(),
            Err(TlsError::NoKey(fixture("client.pem")))
        );
        assert_eq!(
            spec("client.pem", "client.pem", "").identity_pem(),
            Err(TlsError::NoKey(fixture("client.pem")))
        );
        let mut with_ca = spec("client.pem", "client.key", "");
        with_ca.ca = fixture("client.key");
        assert_eq!(
            with_ca.authorities_pem(),
            Err(TlsError::NoAuthority(fixture("client.key")))
        );
        with_ca.ca = fixture("ca.pem");
        assert!(with_ca.authorities_pem().expect("a CA file").is_some());
    }

    #[test]
    fn the_passphrase_is_not_printed_and_a_changed_file_changes_the_stamp() {
        let s = spec("client.pem", "client-enc.key", PASSPHRASE);
        assert!(!format!("{s:?}").contains(PASSPHRASE));
        let dir = tempfile::tempdir().expect("a scratch folder");
        let cert = dir.path().join("c.pem");
        std::fs::write(&cert, "one").expect("write");
        let s = TlsSpec {
            cert: cert.to_string_lossy().to_string(),
            ..TlsSpec::default()
        };
        let before = s.stamp();
        assert_eq!(before, s.stamp());
        std::fs::write(&cert, "renewed").expect("write");
        assert_ne!(before, s.stamp());
    }
}
