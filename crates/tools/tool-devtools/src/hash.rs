//! Hash and HMAC of text or a file, every algorithm at once, with a
//! compare field.

use hmac::{Hmac, Mac};
use hs_core::Services;
use hs_ui::form;
use hs_ui::table::{EditColumn, edit_table};
use hs_ui::theme::Theme;
use md5::Digest;
use serde::{Deserialize, Serialize};

use crate::crypto::{b64_encode, hex_encode};
use crate::util;
use hs_ui::tip::TipExt;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Algo {
    Md5,
    Sha1,
    Sha256,
    Sha384,
    Sha512,
    Sha3_256,
    Sha3_512,
    Blake3,
    Crc32,
}

impl Algo {
    pub const ALL: [Algo; 9] = [
        Algo::Md5,
        Algo::Sha1,
        Algo::Sha256,
        Algo::Sha384,
        Algo::Sha512,
        Algo::Sha3_256,
        Algo::Sha3_512,
        Algo::Blake3,
        Algo::Crc32,
    ];
    pub fn name(self) -> &'static str {
        match self {
            Algo::Md5 => "MD5",
            Algo::Sha1 => "SHA-1",
            Algo::Sha256 => "SHA-256",
            Algo::Sha384 => "SHA-384",
            Algo::Sha512 => "SHA-512",
            Algo::Sha3_256 => "SHA3-256",
            Algo::Sha3_512 => "SHA3-512",
            Algo::Blake3 => "BLAKE3",
            Algo::Crc32 => "CRC32",
        }
    }
    /// HMAC is defined for the Merkle–Damgård and SHA-3 hashes, not CRC32;
    /// BLAKE3 has its own keyed mode.
    pub fn supports_hmac(self) -> bool {
        !matches!(self, Algo::Crc32)
    }
}

pub fn digest(algo: Algo, data: &[u8]) -> Vec<u8> {
    match algo {
        Algo::Md5 => md5::Md5::digest(data).to_vec(),
        Algo::Sha1 => sha1::Sha1::digest(data).to_vec(),
        Algo::Sha256 => sha2::Sha256::digest(data).to_vec(),
        Algo::Sha384 => sha2::Sha384::digest(data).to_vec(),
        Algo::Sha512 => sha2::Sha512::digest(data).to_vec(),
        Algo::Sha3_256 => sha3::Sha3_256::digest(data).to_vec(),
        Algo::Sha3_512 => sha3::Sha3_512::digest(data).to_vec(),
        Algo::Blake3 => blake3::hash(data).as_bytes().to_vec(),
        Algo::Crc32 => crc32fast::hash(data).to_be_bytes().to_vec(),
    }
}

pub fn hmac(algo: Algo, key: &[u8], data: &[u8]) -> Option<Vec<u8>> {
    macro_rules! mac {
        ($h:ty) => {{
            let mut m = Hmac::<$h>::new_from_slice(key).ok()?;
            m.update(data);
            Some(m.finalize().into_bytes().to_vec())
        }};
    }
    match algo {
        Algo::Md5 => mac!(md5::Md5),
        Algo::Sha1 => mac!(sha1::Sha1),
        Algo::Sha256 => mac!(sha2::Sha256),
        Algo::Sha384 => mac!(sha2::Sha384),
        Algo::Sha512 => mac!(sha2::Sha512),
        Algo::Sha3_256 => mac!(sha3::Sha3_256),
        Algo::Sha3_512 => mac!(sha3::Sha3_512),
        Algo::Blake3 => {
            let mut k = [0u8; 32];
            // BLAKE3's keyed mode takes exactly 32 bytes: hash a longer key down.
            if key.len() == 32 {
                k.copy_from_slice(key);
            } else {
                k.copy_from_slice(blake3::hash(key).as_bytes());
            }
            Some(blake3::keyed_hash(&k, data).as_bytes().to_vec())
        }
        Algo::Crc32 => None,
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Output {
    #[default]
    Hex,
    Base64,
}

/// One row per algorithm: the digest, or `None` when HMAC does not apply.
pub type DigestRows = Vec<(Algo, Option<Vec<u8>>)>;

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub input: String,
    /// A file chosen instead of the text, with its name.
    #[serde(skip)]
    pub file: Option<(std::path::PathBuf, std::sync::Arc<Vec<u8>>)>,
    /// The picked file, being read off the UI thread (BUG-0161).
    #[serde(skip)]
    reading: Option<util::Reading>,
    /// A file's digests, being worked out off the UI thread, with the
    /// fingerprint they are for (BUG-0161).
    #[serde(skip)]
    hashing: Option<(u64, hs_core::runtime::Offload<DigestRows>)>,
    pub hmac_key: String,
    pub use_hmac: bool,
    pub minify_json: bool,
    pub output: Output,
    pub expected: String,
    /// Digests of the current input, keyed by a fingerprint of what they
    /// were computed from, so a frame that changes nothing hashes nothing.
    #[serde(skip)]
    pub cache: Option<(u64, DigestRows)>,
}

impl State {
    /// Cheap identity of the input: the text (or the file's path and size),
    /// the options and the HMAC key as expanded.
    fn fingerprint(&self, hmac_key: &str) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        match &self.file {
            Some((path, bytes)) => {
                1u8.hash(&mut h);
                path.hash(&mut h);
                bytes.len().hash(&mut h);
            }
            None => {
                0u8.hash(&mut h);
                self.input.hash(&mut h);
            }
        }
        self.minify_json.hash(&mut h);
        self.use_hmac.hash(&mut h);
        hmac_key.hash(&mut h);
        h.finish()
    }

    pub fn for_save(&self) -> State {
        let mut c = self.clone();
        c.hmac_key = crate::keep_reference(&c.hmac_key);
        c
    }

    /// The typed text as it is hashed (a file is hashed off the UI thread,
    /// from its own bytes).
    fn data(&self) -> Vec<u8> {
        if self.minify_json
            && let Ok(v) = serde_json::from_str::<serde_json::Value>(&self.input)
            && let Ok(min) = serde_json::to_string(&v)
        {
            return min.into_bytes();
        }
        self.input.as_bytes().to_vec()
    }
}

/// Every algorithm's digest of `data`, or its HMAC under `key`.
fn digest_rows(data: &[u8], use_hmac: bool, key: &[u8]) -> DigestRows {
    Algo::ALL
        .into_iter()
        .map(|algo| {
            let bytes = if use_hmac {
                hmac(algo, key, data)
            } else {
                Some(digest(algo, data))
            };
            (algo, bytes)
        })
        .collect()
}

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    match util::landed(&mut st.reading) {
        Some(Ok((path, bytes))) => st.file = Some((path, std::sync::Arc::new(bytes))),
        Some(Err(e)) => tracing::warn!("hash file: {e}"),
        None => {}
    }
    if let Some((key, rows)) = st
        .hashing
        .as_ref()
        .and_then(|(k, w)| w.take().map(|r| (*k, r)))
    {
        st.hashing = None;
        st.cache = Some((key, rows));
    }
    crate::util::page_title(ui, s, theme, "dt-hash", Some("dt-hash-sub"));
    form::section(ui, theme, &s.t("dt-input"), |ui| {
        let file_info = st
            .file
            .as_ref()
            .map(|(p, b)| (p.display().to_string(), b.len()));
        match file_info {
            Some((path, len)) => {
                util::button_row(ui, |ui| {
                    let size = s.i18n.t_args("dt-bytes", &[("count", &len.to_string())]);
                    ui.label(format!("{} {path} ({size})", hs_ui::icons::ph::FILE));
                    if form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::TEXT_T,
                        &s.t("dt-use-text-instead"),
                    )
                    .clicked()
                    {
                        st.file = None;
                    }
                });
            }
            None => {
                util::input(ui, s, theme, &mut st.input, &s.t("dt-hash-input-hint"), 5);
                ui.add_space(form::ROW_GAP);
                util::button_row(ui, |ui| {
                    if let Some(p) = hs_core::file_dialog::one(
                        "dt-hash-file",
                        form::button(
                            ui,
                            theme,
                            hs_ui::icons::ph::FOLDER_OPEN,
                            &s.t("dt-hash-file"),
                        )
                        .clicked(),
                        || hs_core::file_dialog::Dialog::new().pick_file(),
                    ) {
                        st.reading = Some(util::read_picked(s, p));
                    }
                    if st.reading.is_some() {
                        ui.spinner();
                    }
                    ui.add_space(form::OPTION_GAP);
                    ui.checkbox(&mut st.minify_json, s.t("dt-hash-minify"));
                });
            }
        }
        ui.add_space(form::ROW_GAP);
        form::field_grid(ui, "dt-hash-options", |ui| {
            form::label(ui, &s.t("dt-hash-format"));
            form::centred_row(ui, |ui| {
                form::selectable_value(ui, &mut st.output, Output::Hex, s.t("dt-hash-hex"));
                form::selectable_value(ui, &mut st.output, Output::Base64, "Base64");
            });
            ui.end_row();
            form::label(ui, &s.t("dt-hash-hmac"));
            ui.checkbox(&mut st.use_hmac, s.t("dt-hash-use-hmac"));
            ui.end_row();
            if st.use_hmac {
                form::sub_label(ui, &s.t("dt-hash-hmac-key"));
                util::secret_line(ui, s, theme, &mut st.hmac_key, "");
                ui.end_row();
            }
        });
    });
    form::section(ui, theme, &s.t("dt-hash-results"), |ui| {
        form::field_grid(ui, "dt-hash-compare", |ui| {
            form::label(ui, &s.t("dt-hash-compare"));
            form::text_field(ui, &mut st.expected, &s.t("dt-hash-compare-hint"));
            ui.end_row();
        });
        ui.add_space(form::ROW_GAP);
        let expected = st.expected.trim().to_ascii_lowercase();
        let hmac_key = if st.use_hmac {
            util::expand(s, &st.hmac_key).unwrap_or_default()
        } else {
            String::new()
        };
        let fp = st.fingerprint(&hmac_key);
        if st.cache.as_ref().map(|(k, _)| *k) != Some(fp) {
            match &st.file {
                // A file can be any size: its digests are worked out on
                // the blocking pool, once per fingerprint (BUG-0161).
                Some((_, bytes)) => {
                    if st.hashing.as_ref().map(|(k, _)| *k) != Some(fp) {
                        let (bytes, use_hmac) = (bytes.clone(), st.use_hmac);
                        let key = hmac_key.clone().into_bytes();
                        st.hashing = Some((
                            fp,
                            s.runtime
                                .offload(move || digest_rows(&bytes, use_hmac, &key)),
                        ));
                    }
                }
                None => {
                    let rows = digest_rows(&st.data(), st.use_hmac, hmac_key.as_bytes());
                    st.cache = Some((fp, rows));
                }
            }
        }
        if st.hashing.is_some() {
            ui.spinner();
        }
        // Each row as it is drawn: the digest in the chosen output, whether
        // it matches the compare field, and its length in bits.
        type Row = (Algo, Option<(String, bool, usize)>);
        // Only digests of what is there now: none while a file's are on
        // their way.
        let rows: Vec<Row> = st
            .cache
            .as_ref()
            .filter(|(k, _)| *k == fp)
            .map(|(_, r)| r.as_slice())
            .unwrap_or_default()
            .iter()
            .map(|(algo, bytes)| {
                let shown = bytes.as_ref().map(|b| {
                    let text = match st.output {
                        Output::Hex => hex_encode(b),
                        Output::Base64 => b64_encode(b),
                    };
                    let matches = !expected.is_empty()
                        && (expected == text.to_ascii_lowercase()
                            || expected == hex_encode(b)
                            || st.expected.trim() == b64_encode(b));
                    (text, matches, b.len() * 8)
                });
                (*algo, shown)
            })
            .collect();
        let (algorithm, digest_col, bits, actions) = (
            s.t("dt-hash-col-algorithm"),
            s.t("dt-hash-col-digest"),
            s.t("dt-hash-col-bits"),
            s.t("dt-col-actions"),
        );
        let columns = [
            EditColumn::new(&algorithm, 120.0),
            EditColumn::new(&digest_col, 520.0),
            EditColumn::new(&bits, 60.0),
            EditColumn::new(&actions, 0.0),
        ];
        edit_table(
            ui,
            theme,
            "dt-hash-table",
            &columns,
            rows.len(),
            None,
            |ui, r, c| {
                let (algo, shown) = &rows[r];
                match (c, shown) {
                    (0, _) => {
                        ui.label(egui::RichText::new(algo.name()).strong());
                    }
                    (1, Some((text, matches, _))) => {
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(text).monospace().color(if *matches {
                                    theme.success
                                } else {
                                    theme.text
                                }),
                            )
                            .truncate()
                            .selectable(true),
                        )
                        .tip(text);
                    }
                    (1, None) => {
                        ui.colored_label(theme.text_muted, s.t("dt-hash-no-hmac"));
                    }
                    (2, Some((_, _, n))) => {
                        ui.colored_label(theme.text_muted, n.to_string());
                    }
                    (3, shown) => {
                        // Drawn disabled on a row with no digest, so the
                        // column stays aligned (CR-0061).
                        let copy = ui
                            .add_enabled_ui(shown.is_some(), |ui| {
                                form::icon_button(ui, theme, hs_ui::icons::COPY, 14.0, false)
                            })
                            .inner
                            .tip(s.t("dt-copy"));
                        if copy.clicked()
                            && let Some((text, _, _)) = shown
                        {
                            ui.ctx().copy_text(text.clone());
                        }
                        if let Some((_, true, _)) = shown {
                            ui.colored_label(theme.success, hs_ui::icons::CHECK);
                        }
                    }
                    _ => {}
                }
            },
        );
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_answers() {
        assert_eq!(
            hex_encode(&digest(Algo::Md5, b"")),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            hex_encode(&digest(Algo::Sha256, b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(hex_encode(&digest(Algo::Crc32, b"123456789")), "cbf43926");
        assert_eq!(
            hex_encode(
                &hmac(
                    Algo::Sha256,
                    b"key",
                    b"The quick brown fox jumps over the lazy dog"
                )
                .unwrap()
            ),
            "f7bc83f430538424b13298e6aa6fb143ef4d59a14946175997479dbc2d1a3cd8"
        );
        assert!(hmac(Algo::Crc32, b"k", b"d").is_none());
    }

    /// BUG-0161: the page neither reads the picked file nor works out its
    /// digests in the frame - both go to the blocking pool.
    #[test]
    fn the_page_reads_and_hashes_no_file_in_the_frame() {
        let src = include_str!("hash.rs");
        let start = src.find("pub fn ui(").expect("the page");
        let end = src.find("#[cfg(test)]").expect("the tests");
        let page = &src[start..end];
        for call in ["std::fs::read", "fs::read(", "File::open"] {
            assert!(!page.contains(call), "the page calls {call} in the frame");
        }
        assert!(
            page.contains("util::read_picked("),
            "the file is read off the thread"
        );
        assert!(
            page.contains("digest_rows(&bytes"),
            "a file's digests are worked out off the thread"
        );
    }

    /// The rows worked out on the pool are the rows the page showed
    /// before: every algorithm, HMAC where it applies.
    #[test]
    fn digest_rows_are_every_algorithm() {
        let rows = digest_rows(b"abc", false, b"");
        assert_eq!(rows.len(), Algo::ALL.len());
        assert_eq!(rows[2], (Algo::Sha256, Some(digest(Algo::Sha256, b"abc"))));
        let keyed = digest_rows(b"abc", true, b"key");
        assert_eq!(
            keyed.iter().filter(|(_, d)| d.is_none()).count(),
            1,
            "CRC32"
        );
    }
}
