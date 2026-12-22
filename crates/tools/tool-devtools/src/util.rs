//! Small widgets the utility pages share.

use hs_core::Services;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;

/// A labelled read-only monospace box with a Copy button.
/// The tool's title and description, led by the tool's own coloured
/// picture - the one its tab and dashboard card wear (owner,
/// 2026-11-07). `title_key` is the tool's title key in
/// [`crate::Utility::ALL`].
pub fn page_title(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    title_key: &str,
    sub_key: Option<&str>,
) {
    let mark = crate::Utility::ALL
        .iter()
        .find(|(_, _, key, _)| *key == title_key)
        .map(|(u, _, _, _)| {
            let (picture, glyph, colour) = crate::tool_picture(*u);
            match picture {
                Some(src) => hs_ui::form::Mark::image(egui::Image::new(src)),
                None => hs_ui::form::Mark::glyph(glyph, Some(colour)),
            }
            .sized(26.0)
        });
    let sub = sub_key.map(|k| s.t(k));
    match mark {
        Some(mark) => {
            hs_ui::form::page_title_marked(ui, theme, mark, &s.t(title_key), sub.as_deref())
        }
        None => hs_ui::form::page_title(ui, theme, &s.t(title_key), sub.as_deref()),
    }
}

pub fn output(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    label: &str,
    text: &str,
    rows: usize,
) {
    // The result lines up with the cards above and below it rather than
    // running to the window edge (owner's report, 2026-10-27).
    ui.scope(|ui| {
        ui.set_width(ui.available_width().min(hs_ui::form::CARD_MAX_WIDTH));
        hs_ui::form::centred_row(ui, |ui| {
            ui.label(egui::RichText::new(label).strong().color(theme.text_muted));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = hs_ui::form::BUTTON_GAP;
                if hs_ui::form::button(ui, theme, hs_ui::icons::COPY, &s.t("dt-copy")).clicked() {
                    ui.ctx().copy_text(text.to_string());
                }
                if hs_ui::form::button(
                    ui,
                    theme,
                    hs_ui::icons::ph::DOWNLOAD_SIMPLE,
                    &s.t("download"),
                )
                .tip(s.t("dt-download-tip"))
                .clicked()
                {
                    let ext = match label.to_ascii_lowercase().as_str() {
                        "json" => "json",
                        "xml" => "xml",
                        _ => "txt",
                    };
                    let name = format!("{}.{ext}", hs_core::download::safe_name(label));
                    hs_core::download::save_bytes(
                        ("dt-download", label),
                        &name,
                        text.as_bytes().to_vec(),
                    );
                }
                let msg = match hs_core::download::saved(("dt-download", label)) {
                    Some(Ok(p)) => Some(
                        s.i18n
                            .t_args("download-saved", &[("path", &p.display().to_string())]),
                    ),
                    Some(Err(e)) => Some(e),
                    None => None,
                };
                if let Some(m) = msg {
                    let id = ui.id().with("dt-download-flash");
                    let now = ui.input(|i| i.time);
                    ui.data_mut(|d| d.insert_temp(id, (m, now)));
                }
            });
        });
        {
            let id = ui.id().with("dt-download-flash");
            let flash = ui.data(|d| d.get_temp::<(String, f64)>(id));
            if let Some((m, at)) = flash {
                if ui.input(|i| i.time) - at < 6.0 {
                    ui.label(egui::RichText::new(m).small().color(theme.text_muted));
                } else {
                    ui.data_mut(|d| d.remove::<(String, f64)>(id));
                }
            }
        }
        text_box(ui, theme, text, rows, &s.t("dt-output-cut"));
        ui.add_space(hs_ui::form::ROW_GAP);
    });
}

/// The most characters an output box shows; Copy and Download take all
/// of them (BUG-0167).
const OUTPUT_CHARS: usize = 20_000;

/// The read-only box of [`output`]; `cut_note` is said under it when the
/// text is too long to show whole.
fn text_box(ui: &mut egui::Ui, theme: &Theme, text: &str, rows: usize, cut_note: &str) {
    // Only the first part of a long text is copied and laid out: egui lays
    // a text out whole, and a 5 MB file's Base64 held the window for
    // seconds each time it changed (BUG-0167).
    let cut = text.char_indices().nth(OUTPUT_CHARS).map(|(at, _)| at);
    let mut shown = text[..cut.unwrap_or(text.len())].to_string();
    ui.add(
        egui::TextEdit::multiline(&mut shown)
            .font(egui::TextStyle::Monospace)
            .desired_width(f32::INFINITY)
            .desired_rows(rows),
    );
    if cut.is_some() {
        ui.add_space(hs_ui::form::ROW_GAP);
        hs_ui::form::hint(ui, theme, cut_note);
    }
}

/// A multi-line input with a hint; `{{variables}}` in it get a peek button.
pub fn input(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    value: &mut String,
    hint: &str,
    rows: usize,
) -> egui::Response {
    let out = egui::TextEdit::multiline(value)
        .hint_text(hint)
        .font(egui::TextStyle::Monospace)
        .desired_width(f32::INFINITY)
        .desired_rows(rows)
        .show(ui);
    // Hovering a `{{variable}}` shows its value.
    hs_ui::varpeek::hover_tip(s, &out, value);
    let r = out.response.response;
    if hs_ui::varpeek::references(value).is_empty() {
        return r;
    }
    ui.horizontal(|ui| {
        hs_ui::varpeek::var_peek(ui, theme, s, r.id, value);
        ui.label(
            egui::RichText::new(s.t("dt-var-hint"))
                .small()
                .color(theme.text_muted),
        );
    });
    r
}

/// A multi-line input for a key or other secret: peek for `{{variables}}`
/// and **Save to Environment…** to move a typed value into the vault.
pub fn secret_input(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    value: &mut String,
    hint: &str,
    rows: usize,
) -> egui::Response {
    let out = egui::TextEdit::multiline(value)
        .hint_text(hint)
        .font(egui::TextStyle::Monospace)
        .desired_width(f32::INFINITY)
        .desired_rows(rows)
        .show(ui);
    hs_ui::varpeek::hover_tip(s, &out, value);
    let r = out.response.response;
    hs_ui::form::centred_row(ui, |ui| secret_tools(ui, s, theme, r.id, value));
    r
}

/// How wide a single-line value field is: wide enough for a key name, a
/// UUID or a long hint without clipping it (CR-0062).
const LINE_WIDTH: f32 = 420.0;

/// A single-line text field with the peek button.
pub fn line(ui: &mut egui::Ui, s: &Services, theme: &Theme, value: &mut String, hint: &str) {
    hs_ui::form::centred_row(ui, |ui| {
        let r = hs_ui::form::text_field_width(ui, value, hint, LINE_WIDTH);
        hs_ui::varpeek::var_peek(ui, theme, s, r.id, value);
    });
}

/// A single-line password field with peek and Save to Environment…, all
/// on one middle line with a button's gap between the field and the
/// buttons (CR-0062).
pub fn secret_line(ui: &mut egui::Ui, s: &Services, theme: &Theme, value: &mut String, hint: &str) {
    hs_ui::form::centred_row(ui, |ui| {
        ui.spacing_mut().item_spacing.x = hs_ui::form::BUTTON_GAP;
        let password = hs_ui::varpeek::references(value).is_empty();
        let r = ui.add(
            hs_ui::form::line_edit(value)
                .hint_text(hint)
                .password(password)
                .desired_width(LINE_WIDTH),
        );
        secret_tools(ui, s, theme, r.id, value);
    });
}

/// A row of buttons: one middle line, [`hs_ui::form::BUTTON_GAP`] between
/// neighbours, wrapping to the next line when the pane is narrow (CR-0062).
pub fn button_row<R>(ui: &mut egui::Ui, add: impl FnOnce(&mut egui::Ui) -> R) -> R {
    hs_ui::form::centred_row_wrapped(ui, |ui| {
        ui.spacing_mut().item_spacing.x = hs_ui::form::BUTTON_GAP;
        add(ui)
    })
    .inner
}

/// [`hs_ui::form::button`] that is drawn disabled when `enabled` is false.
pub fn button_if(
    ui: &mut egui::Ui,
    theme: &Theme,
    enabled: bool,
    icon: &str,
    label: &str,
) -> egui::Response {
    ui.add_enabled(enabled, |ui: &mut egui::Ui| {
        hs_ui::form::button(ui, theme, icon, label)
    })
}

/// The peek and Save to Environment… buttons, laid out in the caller's row.
fn secret_tools(ui: &mut egui::Ui, s: &Services, theme: &Theme, id: egui::Id, value: &mut String) {
    ui.spacing_mut().item_spacing.x = hs_ui::form::BUTTON_GAP;
    hs_ui::varpeek::var_peek(ui, theme, s, id, value);
    if let Some(msg) = hs_ui::varpeek::save_to_env_button(ui, theme, s, id, value) {
        // Read the clock first: `input` and `data_mut` both lock the
        // context, and nesting them deadlocks.
        let now = ui.input(|i| i.time);
        ui.data_mut(|d| d.insert_temp(id.with("flash"), (msg, now)));
    }
    let flash = ui.data(|d| d.get_temp::<(String, f64)>(id.with("flash")));
    if let Some((msg, at)) = flash {
        if ui.input(|i| i.time) - at < 6.0 {
            ui.colored_label(theme.success, msg);
        } else {
            ui.data_mut(|d| d.remove::<(String, f64)>(id.with("flash")));
        }
    }
}

/// `{{variables}}` and `secret:` references resolved, or the reason not.
pub fn expand(s: &Services, text: &str) -> Result<String, String> {
    s.expand(text)
}

/// The most text a page converts on the frame it changes. A page works on
/// the UI thread behind a cache, which is right for a document and wrong
/// for an export of a database: past this it says so and converts nothing.
pub const MOST_INPUT: usize = 4 * 1024 * 1024;

/// Say that `text` is too large to convert here, when it is.
pub fn too_large(ui: &mut egui::Ui, s: &Services, theme: &Theme, text: &str) -> bool {
    if text.len() <= MOST_INPUT {
        return false;
    }
    hs_ui::form::hint(
        ui,
        theme,
        &s.i18n.t_args(
            "dt-too-large",
            &[("mb", &(MOST_INPUT / 1024 / 1024).to_string())],
        ),
    );
    true
}

pub fn error(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.colored_label(theme.error, format!("{} {text}", hs_ui::icons::ERROR));
}

pub fn ok(ui: &mut egui::Ui, theme: &Theme, text: &str) {
    ui.colored_label(theme.success, format!("{} {text}", hs_ui::icons::CHECK));
}

/// Either an error or an output box.
pub fn result(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    label: &str,
    r: &Option<Result<String, String>>,
    rows: usize,
) {
    match r {
        Some(Ok(text)) => output(ui, s, theme, label, text, rows),
        Some(Err(e)) => error(ui, theme, e),
        None => {}
    }
}

/// A picked file being read on the blocking pool: its path and bytes, or
/// why not.
pub type Reading = hs_core::runtime::Offload<Result<(std::path::PathBuf, Vec<u8>), String>>;

/// A file being written on the blocking pool: the path written, or why
/// not.
pub type Writing = hs_core::runtime::Offload<Result<std::path::PathBuf, String>>;

/// Read a picked file off the UI thread. The frame that takes a file
/// dialog's answer is still a frame, and a large file held the window
/// for as long as the disk took (BUG-0161).
pub fn read_picked(s: &Services, path: std::path::PathBuf) -> Reading {
    s.runtime.offload(move || {
        std::fs::read(&path)
            .map(|bytes| (path, bytes))
            .map_err(|e| e.to_string())
    })
}

/// Write `bytes` to a picked path off the UI thread (BUG-0161).
pub fn write_picked(s: &Services, path: std::path::PathBuf, bytes: Vec<u8>) -> Writing {
    s.runtime.offload(move || {
        std::fs::write(&path, bytes)
            .map(|()| path)
            .map_err(|e| e.to_string())
    })
}

/// The answer of `pending`, once it is there; the slot is emptied then.
pub fn landed<T>(pending: &mut Option<hs_core::runtime::Offload<T>>) -> Option<T> {
    let done = pending.as_ref()?.take()?;
    *pending = None;
    Some(done)
}

/// Pretty JSON when the text parses, else the text unchanged. The keys
/// keep the order the server sent them in (`hs_core::fmt` re-indents the
/// text instead of round-tripping it through a sorted map).
pub fn pretty_json(text: &str) -> String {
    hs_core::fmt::pretty_json(text).unwrap_or_else(|| text.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0126: a button that may be disabled moves to the next row of a
    /// wrapping row when it does not fit, in either state; it never runs
    /// past the row's right edge.
    #[test]
    fn a_button_that_may_be_disabled_moves_to_the_next_row() {
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        for enabled in [true, false] {
            let (mut edge, mut right) = (0.0, 0.0);
            for _ in 0..3 {
                let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
                    ui.allocate_ui(egui::vec2(260.0, 200.0), |ui| {
                        ui.set_max_width(260.0);
                        edge = ui.max_rect().right();
                        let row = hs_ui::form::centred_row_wrapped(ui, |ui| {
                            ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                            for label in
                                ["Generate Key Pair", "Copy Public Key", "Save Private Key"]
                            {
                                button_if(ui, &theme, enabled, "", label);
                            }
                        });
                        right = row.response.rect.right();
                    });
                });
            }
            assert!(right <= edge + 0.5, "the row runs to {right}, past {edge}");
        }
    }

    /// BUG-0167: an output of millions of characters (a 5 MB file's
    /// Base64) was copied and laid out whole, holding the window for
    /// seconds each time it changed. The box hands the painter its first
    /// part only, says so, and draws in a quick frame.
    #[test]
    fn a_long_output_is_drawn_by_its_first_part() {
        fn texts(shape: &egui::Shape, out: &mut Vec<String>) {
            match shape {
                egui::Shape::Text(t) => out.push(t.galley.text().to_owned()),
                egui::Shape::Vec(v) => v.iter().for_each(|s| texts(s, out)),
                _ => {}
            }
        }
        let theme = Theme::dark();
        let ctx = egui::Context::default();
        let long = "QUJD".repeat(1_750_000);
        let note = "Showing the first part";
        let mut slowest = std::time::Duration::ZERO;
        let mut painted = Vec::new();
        for _ in 0..3 {
            let started = std::time::Instant::now();
            let out = ctx.run_ui(egui::RawInput::default(), |ui| {
                text_box(ui, &theme, &long, 6, note);
            });
            slowest = slowest.max(started.elapsed());
            painted.clear();
            for s in &out.shapes {
                texts(&s.shape, &mut painted);
            }
        }
        let most = painted.iter().map(|t| t.chars().count()).max().unwrap_or(0);
        assert!(
            most <= OUTPUT_CHARS,
            "{most} characters handed to the painter"
        );
        assert!(
            painted.iter().any(|t| t.contains(note)),
            "the box says it shows the first part"
        );
        assert!(
            slowest < std::time::Duration::from_millis(100),
            "a frame of the box took {slowest:?}"
        );
        // A short text is shown whole, with no note.
        let out = ctx.run_ui(egui::RawInput::default(), |ui| {
            text_box(ui, &theme, "aGk/Pg==", 6, note);
        });
        painted.clear();
        for s in &out.shapes {
            texts(&s.shape, &mut painted);
        }
        assert!(painted.iter().any(|t| t == "aGk/Pg=="));
        assert!(!painted.iter().any(|t| t.contains(note)));
    }
}
