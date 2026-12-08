//! The secret rules (docs/tools/etl.md §6). Hop stores a password in a
//! reversible encoded form, `Encrypted <hex>`: it is never decoded, never
//! shown and never kept - a value holding it is dropped while its file is
//! parsed - and the pattern is taken out of every error and log line this
//! activity writes. A field or a variable whose key names a secret by its
//! whole words is masked.

use std::sync::LazyLock;

use regex::Regex;

/// Hop's encoded password, the pattern its own `CredentialRedactor` uses.
static ENCODED: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Encrypted\s+[0-9a-fA-F]{8,}").expect("a valid pattern"));

/// A value that is nothing but the encoded form, however short its hex.
static ENCODED_WHOLE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\s*Encrypted\s+[0-9a-fA-F]+\s*$").expect("a valid pattern"));

/// What stands where an encoded password was, in an error or a log line.
pub const REDACTED: &str = "Encrypted ***";

/// Whether `text` holds Hop's encoded password anywhere in it.
pub fn holds_encoded(text: &str) -> bool {
    ENCODED.is_match(text) || ENCODED_WHOLE.is_match(text)
}

/// `text` with every encoded password taken out, for an error message or
/// a log line.
pub fn redact(text: &str) -> String {
    ENCODED.replace_all(text, REDACTED).into_owned()
}

/// The name a field's key ends in: `password` of `rdbms.POSTGRESQL.password`
/// and of `fields.field[2].password`.
fn leaf(key: &str) -> &str {
    let last = key.rsplit('.').next().unwrap_or(key);
    last.split('[').next().unwrap_or(last)
}

/// Whether a field's or a variable's key names a secret, by the shared
/// whole-word rule (`SMTP_PASS` and `dbPassword` do, `AUTH_LOCKOUT_THRESHOLD`
/// does not). A dotted key is judged by the name it ends in.
pub fn is_secret_key(key: &str) -> bool {
    hs_core::secrets::looks_secret(leaf(key))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hops_encoded_password_is_found_and_taken_out() {
        let value = "Encrypted 2be98afc86aa7f2e4cb79ce10df81abdc";
        assert!(holds_encoded(value));
        assert!(holds_encoded(
            "  Encrypted   2BE98AFC86AA7F2E4CB79CE10DF81ABDC "
        ));
        assert!(holds_encoded(&format!(
            "jdbc:x://h/db?password={value}&ssl=1"
        )));
        // A value that is only the encoded form, with a short hex.
        assert!(holds_encoded("Encrypted 2be9"));
        assert!(!holds_encoded("Encrypted connections are required"));
        assert!(!holds_encoded("${DB_PASSWORD}"));
        let line = format!("could not read warehouse.json: unexpected `{value}` at line 9");
        let out = redact(&line);
        assert!(!out.contains("2be98afc"), "{out}");
        assert!(out.contains(REDACTED));
        assert_eq!(redact("nothing here"), "nothing here");
    }

    #[test]
    fn a_secret_is_told_by_the_keys_whole_words() {
        for key in [
            "SMTP_PASS",
            "dbPassword",
            "rdbms.POSTGRESQL.password",
            "fields.field[2].auth_token",
        ] {
            assert!(is_secret_key(key), "{key}");
        }
        for key in [
            "AUTH_LOCKOUT_THRESHOLD",
            "BYPASS_CACHE",
            "password.length",
            "hostname",
        ] {
            assert!(!is_secret_key(key), "{key}");
        }
    }
}
