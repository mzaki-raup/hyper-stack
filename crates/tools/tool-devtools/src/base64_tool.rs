//! Base64: encode text or a file, decode anything with auto-detection of
//! the flavour, preview what came out (picture, text, document) and save
//! it; plus the Basic authentication header and data URI helpers.

use hs_core::Services;
use hs_core::sniff::{self, Kind};
use hs_ui::form;
use hs_ui::theme::Theme;
use serde::{Deserialize, Serialize};

use crate::crypto::{b64_decode, b64_encode, b64url_encode};
use crate::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Decode,
    Encode,
    BasicAuth,
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub mode: Mode,
    pub input: String,
    #[serde(skip)]
    pub file: Option<(std::path::PathBuf, Vec<u8>)>,
    pub url_safe: bool,
    pub no_padding: bool,
    pub user: String,
    pub pass: String,
    /// Decoded bytes of the last input, so the preview is not re-decoded
    /// every frame.
    #[serde(skip)]
    decoded: Option<(u64, Result<Vec<u8>, String>)>,
    /// The Encode page's two outputs and the key of the input they were
    /// made from. A picked file used to be copied and encoded twice on
    /// every frame it was shown (BUG-0082).
    #[serde(skip)]
    encoded: Option<(u64, std::sync::Arc<Encoded>)>,
    /// Counts the files picked. It stands for the file in that key, so
    /// the key costs nothing however large the file is.
    #[serde(skip)]
    file_no: u64,
    /// The picked file, being read off the UI thread (BUG-0161).
    #[serde(skip)]
    reading: Option<util::Reading>,
    /// The decoded bytes, being written off the UI thread (BUG-0161).
    #[serde(skip)]
    saving: Option<util::Writing>,
}

/// What the Encode page shows for an input.
#[derive(Debug, PartialEq, Eq)]
struct Encoded {
    base64: String,
    data_uri: String,
}

/// Base64 of `data` in the chosen flavour, and its data URI (always the
/// standard alphabet: that is what a data URI takes).
fn encode_outputs(data: &[u8], url_safe: bool, no_padding: bool) -> Encoded {
    let mut base64 = if url_safe {
        b64url_encode(data)
    } else {
        b64_encode(data)
    };
    if url_safe && !no_padding {
        while base64.len() % 4 != 0 {
            base64.push('=');
        }
    } else if no_padding {
        base64 = base64.trim_end_matches('=').to_string();
    }
    let data_uri = format!(
        "data:{};base64,{}",
        sniff::sniff(data).mime,
        b64_encode(data)
    );
    Encoded { base64, data_uri }
}

/// What the Encode page's outputs depend on: the file (by its number) or
/// the typed text, and the two options.
fn encode_key(st: &State) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    match &st.file {
        Some(_) => (true, st.file_no).hash(&mut h),
        None => (false, &st.input).hash(&mut h),
    }
    (st.url_safe, st.no_padding).hash(&mut h);
    h.finish()
}

impl State {
    /// What is saved with the tab: secrets only as `{{references}}`.
    pub fn for_save(&self) -> State {
        let mut c = self.clone();
        c.pass = crate::keep_reference(&c.pass);
        c
    }
}

fn hash_of(text: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    text.hash(&mut h);
    h.finish()
}

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    match util::landed(&mut st.reading) {
        Some(Ok((path, bytes))) => {
            st.file = Some((path, bytes));
            st.file_no += 1;
        }
        Some(Err(e)) => tracing::warn!("read file: {e}"),
        None => {}
    }
    if let Some(Err(e)) = util::landed(&mut st.saving) {
        tracing::warn!("save decoded: {e}");
    }
    crate::util::page_title(ui, s, theme, "dt-base64", Some("dt-base64-sub"));
    ui.horizontal_wrapped(|ui| {
        hs_ui::form::selectable_value(ui, &mut st.mode, Mode::Decode, s.t("dt-base64-decode"));
        hs_ui::form::selectable_value(ui, &mut st.mode, Mode::Encode, s.t("dt-base64-encode"));
        hs_ui::form::selectable_value(ui, &mut st.mode, Mode::BasicAuth, s.t("dt-base64-basic"));
    });
    ui.add_space(8.0);
    match st.mode {
        Mode::Decode => decode(st, ui, s, theme),
        Mode::Encode => encode(st, ui, s, theme),
        Mode::BasicAuth => basic(st, ui, s, theme),
    }
}

fn decode(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    form::section(ui, theme, &s.t("dt-input"), |ui| {
        util::input(
            ui,
            s,
            theme,
            &mut st.input,
            &s.t("dt-base64-decode-hint"),
            6,
        );
        form::hint(ui, theme, &s.t("dt-base64-auto-hint"));
    });
    let key = hash_of(&st.input);
    if st.decoded.as_ref().map(|(k, _)| *k) != Some(key) {
        let text = st.input.trim();
        // A data URI pastes straight in.
        let body = text
            .strip_prefix("data:")
            .and_then(|r| r.split_once(","))
            .map(|(_, b)| b)
            .unwrap_or(text);
        st.decoded = Some((
            key,
            if body.is_empty() {
                Err(String::new())
            } else {
                b64_decode(body)
            },
        ));
    }
    let Some((_, decoded)) = &st.decoded else {
        return;
    };
    form::section(ui, theme, &s.t("dt-base64-decoded"), |ui| match decoded {
        Err(e) if e.is_empty() => {
            form::hint(ui, theme, &s.t("dt-base64-empty"));
        }
        Err(e) => util::error(ui, theme, e),
        Ok(bytes) => {
            let sn = sniff::sniff(bytes);
            util::button_row(ui, |ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {} · {}",
                        sn.label,
                        sn.mime,
                        s.i18n
                            .t_args("dt-bytes", &[("count", &bytes.len().to_string())])
                    ))
                    .color(theme.text_muted),
                );
                let save =
                    form::button(ui, theme, hs_ui::icons::ph::FLOPPY_DISK, &s.t("dt-save-as"))
                        .clicked();
                if let Some(path) = hs_core::file_dialog::one("dt-base64-save", save, || {
                    hs_core::file_dialog::Dialog::new()
                        .set_file_name(format!("decoded.{}", sn.ext))
                        .add_filter(sn.label, &[sn.ext])
                        .save_file()
                }) {
                    st.saving = Some(util::write_picked(s, path, bytes.clone()));
                }
            });
            ui.add_space(6.0);
            match sn.kind {
                Kind::Image | Kind::Svg => {
                    let uri = format!("bytes://b64-{}.{}", hash_of(&st.input), sn.ext);
                    ui.add(
                        egui::Image::from_bytes(uri, bytes.clone())
                            .max_size(egui::vec2(640.0, 420.0))
                            .corner_radius(4.0),
                    );
                    ui.add_space(6.0);
                }
                Kind::Text => {
                    let text = String::from_utf8_lossy(bytes).into_owned();
                    // A decoded payload is very often JSON or XML on one
                    // line: lay it out so it can be read.
                    let shown = hs_core::fmt::pretty_auto(&text).unwrap_or(text);
                    util::output(ui, s, theme, &s.t("dt-base64-text"), &shown, 10);
                }
                _ => {}
            }
            egui::CollapsingHeader::new(s.t("dt-base64-hex"))
                .default_open(sn.kind == Kind::Binary)
                .show(ui, |ui| {
                    util::output(
                        ui,
                        s,
                        theme,
                        &s.t("dt-base64-hex"),
                        &sniff::hex_dump(bytes, 512),
                        10,
                    );
                });
        }
    });
}

fn encode(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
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
                util::input(
                    ui,
                    s,
                    theme,
                    &mut st.input,
                    &s.t("dt-base64-encode-hint"),
                    6,
                );
                ui.add_space(form::ROW_GAP);
                if let Some(p) = hs_core::file_dialog::one(
                    "dt-base64-file",
                    form::button(
                        ui,
                        theme,
                        hs_ui::icons::ph::FOLDER_OPEN,
                        &s.t("dt-base64-file"),
                    )
                    .clicked(),
                    || hs_core::file_dialog::Dialog::new().pick_file(),
                ) {
                    st.reading = Some(util::read_picked(s, p));
                }
                if st.reading.is_some() {
                    ui.spinner();
                }
            }
        }
        ui.add_space(form::ROW_GAP);
        form::centred_row(ui, |ui| {
            ui.checkbox(&mut st.url_safe, s.t("dt-base64-url-safe"));
            ui.add_space(hs_ui::form::OPTION_GAP);
            ui.checkbox(&mut st.no_padding, s.t("dt-base64-no-padding"));
        });
    });
    let data: &[u8] = match &st.file {
        Some((_, b)) => b,
        None => st.input.as_bytes(),
    };
    if data.is_empty() {
        return;
    }
    // Encoded when the input or an option changes, not on every frame.
    let key = encode_key(st);
    let made = match &st.encoded {
        Some((k, made)) if *k == key => made.clone(),
        _ => {
            let made = std::sync::Arc::new(encode_outputs(data, st.url_safe, st.no_padding));
            st.encoded = Some((key, made.clone()));
            made
        }
    };
    form::section(ui, theme, &s.t("dt-base64-encoded"), |ui| {
        util::output(ui, s, theme, "Base64", &made.base64, 6);
        util::output(ui, s, theme, &s.t("dt-base64-data-uri"), &made.data_uri, 3);
    });
}

fn basic(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    form::section(ui, theme, &s.t("dt-base64-basic"), |ui| {
        form::field_grid(ui, "basic-auth", |ui| {
            form::label(ui, &s.t("dt-base64-user"));
            util::line(ui, s, theme, &mut st.user, "");
            ui.end_row();
            form::label(ui, &s.t("dt-base64-pass"));
            util::secret_line(ui, s, theme, &mut st.pass, "");
            ui.end_row();
        });
        if !st.user.is_empty() {
            let user = util::expand(s, &st.user).unwrap_or_default();
            let pass = util::expand(s, &st.pass).unwrap_or_default();
            let token = b64_encode(format!("{user}:{pass}").as_bytes());
            ui.add_space(6.0);
            util::output(ui, s, theme, "Authorization", &format!("Basic {token}"), 1);
            util::output(
                ui,
                s,
                theme,
                "curl",
                &format!("-H \"Authorization: Basic {token}\""),
                1,
            );
        }
        form::hint(ui, theme, &s.t("dt-base64-basic-hint"));
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0161: Load File reads and Save Decoded writes on the blocking
    /// pool, never in the frame.
    #[test]
    fn the_page_reads_and_writes_no_file_in_the_frame() {
        let src = include_str!("base64_tool.rs");
        let start = src.find("pub fn ui(").expect("the page");
        let end = src.find("#[cfg(test)]").expect("the tests");
        let page = &src[start..end];
        for call in ["std::fs::", "File::open", "File::create"] {
            assert!(!page.contains(call), "the page calls {call} in the frame");
        }
        assert!(page.contains("util::read_picked("));
        assert!(page.contains("util::write_picked("));
    }

    #[test]
    fn the_encode_outputs_follow_the_flavour() {
        let made = encode_outputs(b"hi?>", false, false);
        assert_eq!(made.base64, "aGk/Pg==");
        assert!(
            made.data_uri.ends_with(";base64,aGk/Pg=="),
            "{}",
            made.data_uri
        );
        assert!(made.data_uri.starts_with("data:"));
        assert_eq!(encode_outputs(b"hi?>", false, true).base64, "aGk/Pg");
        assert_eq!(encode_outputs(b"hi?>", true, false).base64, "aGk_Pg==");
        assert_eq!(encode_outputs(b"hi?>", true, true).base64, "aGk_Pg");
    }

    /// BUG-0082: the outputs are made again only when what they depend on
    /// changes - another file, other text, another option.
    #[test]
    fn the_encode_key_changes_with_the_input_and_the_options_only() {
        let mut st = State {
            input: "text".into(),
            ..Default::default()
        };
        let typed = encode_key(&st);
        assert_eq!(encode_key(&st), typed);
        st.input.push('!');
        assert_ne!(encode_key(&st), typed);
        st.url_safe = true;
        let safe = encode_key(&st);
        st.no_padding = true;
        assert_ne!(encode_key(&st), safe);

        st.file = Some(("a.bin".into(), vec![1, 2, 3]));
        st.file_no = 1;
        let first = encode_key(&st);
        // The typed text does not matter while a file is picked.
        st.input.clear();
        assert_eq!(encode_key(&st), first);
        // Another file of the same name and size is another input.
        st.file = Some(("a.bin".into(), vec![3, 2, 1]));
        st.file_no = 2;
        assert_ne!(encode_key(&st), first);
    }
}
