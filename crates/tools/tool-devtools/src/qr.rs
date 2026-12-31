//! QR Code (docs/tools/devtools.md, addendum 2026-12-01): a code for a
//! text, a link, a Wi-Fi network, a contact, an email, an SMS, a phone
//! number or a place. The kind sets the form and builds the payload; the
//! `qrcode` crate encodes it; this file draws the modules itself - on
//! screen, as a PNG and as an SVG - dark on white whatever the theme,
//! because a scanner needs the contrast. Nothing leaves the machine.

use std::sync::Arc;

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::util;

/// The light border a scanner expects around a code, in modules.
const QUIET: usize = 4;
/// The largest side the preview is drawn at, in points.
const PREVIEW: f32 = 320.0;
/// The white card around the preview: its margin, in points.
const CARD: f32 = 12.0;
/// The largest side a saved PNG may have, in pixels: the largest code at
/// the largest module size would otherwise be a picture of 140 MB.
const MOST_PIXELS: u32 = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Kind {
    #[default]
    Text,
    Url,
    Wifi,
    Contact,
    Email,
    Sms,
    Phone,
    Location,
}

impl Kind {
    const ALL: [Kind; 8] = [
        Kind::Text,
        Kind::Url,
        Kind::Wifi,
        Kind::Contact,
        Kind::Email,
        Kind::Sms,
        Kind::Phone,
        Kind::Location,
    ];

    fn label_key(self) -> &'static str {
        match self {
            Kind::Text => "dt-qr-kind-text",
            Kind::Url => "dt-qr-kind-url",
            Kind::Wifi => "dt-qr-kind-wifi",
            Kind::Contact => "dt-qr-kind-contact",
            Kind::Email => "dt-qr-kind-email",
            Kind::Sms => "dt-qr-kind-sms",
            Kind::Phone => "dt-qr-kind-phone",
            Kind::Location => "dt-qr-kind-location",
        }
    }
}

/// A Wi-Fi network's security, as the code names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Security {
    #[default]
    Wpa,
    Wep,
    Open,
}

/// How much of the code may be damaged and still read.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Correction {
    Low,
    #[default]
    Medium,
    Quartile,
    High,
}

impl Correction {
    /// The most bytes a code holds at this level (version 40, byte mode).
    fn most_bytes(self) -> usize {
        match self {
            Correction::Low => 2953,
            Correction::Medium => 2331,
            Correction::Quartile => 1663,
            Correction::High => 1273,
        }
    }

    fn level(self) -> qrcode::EcLevel {
        match self {
            Correction::Low => qrcode::EcLevel::L,
            Correction::Medium => qrcode::EcLevel::M,
            Correction::Quartile => qrcode::EcLevel::Q,
            Correction::High => qrcode::EcLevel::H,
        }
    }
}

/// What each kind's form holds. One struct, so a kind's fields are kept
/// while another kind is on screen.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(default)]
pub struct Fields {
    pub text: String,
    pub url: String,
    pub ssid: String,
    /// A secret: saved only when it is a `{{reference}}`.
    pub password: String,
    pub security: Security,
    pub hidden: bool,
    pub name: String,
    pub organisation: String,
    pub phone: String,
    pub email: String,
    pub website: String,
    pub mail_to: String,
    pub subject: String,
    pub body: String,
    pub sms_number: String,
    pub sms_message: String,
    pub tel: String,
    pub latitude: String,
    pub longitude: String,
}

/// `text` with the characters a Wi-Fi code gives meaning to escaped.
fn wifi_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        if matches!(c, '\\' | ';' | ',' | ':' | '"') {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// `text` as a vCard value: its separators escaped, a line break written out.
fn vcard_escape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.trim().chars() {
        match c {
            '\\' | ';' | ',' => {
                out.push('\\');
                out.push(c);
            }
            '\n' => out.push_str("\\n"),
            '\r' => {}
            _ => out.push(c),
        }
    }
    out
}

/// Percent-encode everything but RFC 3986's unreserved characters.
fn percent(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// A coordinate within `limit` degrees, as it is written into the code.
fn degrees(text: &str, limit: f64) -> Option<String> {
    let value: f64 = text.trim().parse().ok()?;
    (value.is_finite() && value.abs() <= limit).then(|| text.trim().to_string())
}

/// The text a code of `kind` carries. `Err` is the key of the message that
/// says what is missing or wrong.
pub fn payload(kind: Kind, f: &Fields) -> Result<String, &'static str> {
    let need = |value: &str| {
        let v = value.trim();
        (!v.is_empty()).then(|| v.to_string()).ok_or("dt-qr-need")
    };
    Ok(match kind {
        Kind::Text => {
            if f.text.is_empty() {
                return Err("dt-qr-need");
            }
            f.text.clone()
        }
        Kind::Url => need(&f.url)?,
        Kind::Wifi => {
            let ssid = need(&f.ssid)?;
            let mut out = format!("WIFI:S:{};", wifi_escape(&ssid));
            match f.security {
                Security::Open => out.push_str("T:nopass;"),
                secured => {
                    let kind = if secured == Security::Wep {
                        "WEP"
                    } else {
                        "WPA"
                    };
                    out.push_str(&format!("T:{kind};P:{};", wifi_escape(&f.password)));
                }
            }
            if f.hidden {
                out.push_str("H:true;");
            }
            out.push(';');
            out
        }
        Kind::Contact => {
            let name = need(&f.name)?;
            let mut out = String::from("BEGIN:VCARD\nVERSION:3.0\n");
            out.push_str(&format!("N:{};;;;\n", vcard_escape(&name)));
            out.push_str(&format!("FN:{}\n", vcard_escape(&name)));
            for (tag, value) in [
                ("ORG", &f.organisation),
                ("TEL", &f.phone),
                ("EMAIL", &f.email),
                ("URL", &f.website),
            ] {
                if !value.trim().is_empty() {
                    out.push_str(&format!("{tag}:{}\n", vcard_escape(value)));
                }
            }
            out.push_str("END:VCARD");
            out
        }
        Kind::Email => {
            let mut out = format!("mailto:{}", need(&f.mail_to)?);
            let mut sep = '?';
            for (key, value) in [("subject", &f.subject), ("body", &f.body)] {
                if !value.is_empty() {
                    out.push(sep);
                    out.push_str(&format!("{key}={}", percent(value)));
                    sep = '&';
                }
            }
            out
        }
        Kind::Sms => format!("SMSTO:{}:{}", need(&f.sms_number)?, f.sms_message),
        Kind::Phone => format!("tel:{}", need(&f.tel)?),
        Kind::Location => {
            let lat = degrees(&f.latitude, 90.0).ok_or("dt-qr-bad-place")?;
            let lon = degrees(&f.longitude, 180.0).ok_or("dt-qr-bad-place")?;
            format!("geo:{lat},{lon}")
        }
    })
}

/// A code's modules: its side, and each module row by row, `true` dark.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Matrix {
    pub side: usize,
    pub dark: Vec<bool>,
}

/// Encode `payload`. `None` when it is too long for a code at this
/// error correction.
pub fn encode(payload: &str, correction: Correction) -> Option<Matrix> {
    let code = qrcode::QrCode::with_error_correction_level(payload, correction.level()).ok()?;
    Some(Matrix {
        side: code.width(),
        dark: code
            .to_colors()
            .into_iter()
            .map(|c| c == qrcode::Color::Dark)
            .collect(),
    })
}

impl Matrix {
    /// The side with its quiet zone, in modules.
    fn full(&self, quiet: bool) -> usize {
        self.side + if quiet { QUIET * 2 } else { 0 }
    }

    /// Whether the module at (`x`, `y`) of the picture, quiet zone
    /// included, is dark.
    fn at(&self, x: usize, y: usize, quiet: bool) -> bool {
        let margin = if quiet { QUIET } else { 0 };
        x >= margin
            && y >= margin
            && x - margin < self.side
            && y - margin < self.side
            && self.dark[(y - margin) * self.side + (x - margin)]
    }

    /// The code as a PNG, each module `scale` pixels square.
    pub fn png(&self, scale: u32, quiet: bool) -> Result<Vec<u8>, String> {
        let full = self.full(quiet) as u32;
        let scale = scale.clamp(1, 64).min((MOST_PIXELS / full).max(1));
        let side = full * scale;
        let image = image::GrayImage::from_fn(side, side, |x, y| {
            let dark = self.at((x / scale) as usize, (y / scale) as usize, quiet);
            image::Luma([if dark { 0 } else { 255 }])
        });
        let mut bytes = Vec::new();
        image
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .map_err(|e| e.to_string())?;
        Ok(bytes)
    }

    /// The code as an SVG: a white square and one path of the dark modules.
    pub fn svg(&self, scale: u32, quiet: bool) -> String {
        let full = self.full(quiet);
        let px = full as u32 * scale.clamp(1, 64);
        let mut path = String::new();
        for y in 0..full {
            for x in 0..full {
                if self.at(x, y, quiet) {
                    path.push_str(&format!("M{x},{y}h1v1h-1z"));
                }
            }
        }
        format!(
            "<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"{px}\" height=\"{px}\" \
             viewBox=\"0 0 {full} {full}\" shape-rendering=\"crispEdges\">\n\
             <rect width=\"{full}\" height=\"{full}\" fill=\"#ffffff\"/>\n\
             <path d=\"{path}\" fill=\"#000000\"/>\n</svg>\n"
        )
    }

    /// The code as pixels for the screen, one pixel a module: the texture
    /// is scaled with nearest-neighbour filtering, so it stays sharp.
    fn image(&self, quiet: bool) -> egui::ColorImage {
        let full = self.full(quiet);
        let mut pixels = Vec::with_capacity(full * full);
        for y in 0..full {
            for x in 0..full {
                pixels.push(if self.at(x, y, quiet) {
                    egui::Color32::BLACK
                } else {
                    egui::Color32::WHITE
                });
            }
        }
        egui::ColorImage::new([full, full], pixels)
    }
}

/// The code on screen, made when the payload or an option changes. The
/// payload itself is not kept: a Wi-Fi code's holds the password.
#[derive(Default)]
struct Preview {
    key: u64,
    made: Option<Made>,
}

struct Made {
    /// How long the payload is, for the status line.
    chars: usize,
    /// `None`: the payload is too long for a code.
    matrix: Option<Matrix>,
    texture: Option<egui::TextureHandle>,
}

#[derive(Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub kind: Kind,
    pub fields: Fields,
    pub correction: Correction,
    /// A module's side in the saved picture, in pixels.
    pub scale: u32,
    pub quiet: bool,
    #[serde(skip)]
    preview: Arc<Mutex<Preview>>,
}

impl Default for State {
    fn default() -> Self {
        State {
            kind: Kind::default(),
            fields: Fields::default(),
            correction: Correction::default(),
            scale: 8,
            quiet: true,
            preview: Arc::default(),
        }
    }
}

impl State {
    /// What is saved with the tab: everything but a typed Wi-Fi password,
    /// which survives only as a `{{reference}}`.
    pub fn for_save(&self) -> State {
        let mut saved = self.clone();
        saved.fields.password = crate::keep_reference(&self.fields.password);
        saved
    }

    /// Text sent from another tool is a text code's text.
    pub fn set_text(&mut self, text: String) {
        self.kind = Kind::Text;
        self.fields.text = text;
    }
}

/// The fields with their `{{variables}}` resolved, so a Wi-Fi password
/// kept in the vault is the one encoded. A reference that cannot be
/// resolved (the vault is locked, the variable is not set) is an error:
/// a code that carried the literal `{{name}}` would scan as a wrong value.
fn resolved(f: &Fields, s: &Services) -> Result<Fields, String> {
    let mut out = f.clone();
    for value in [
        &mut out.text,
        &mut out.url,
        &mut out.ssid,
        &mut out.password,
        &mut out.name,
        &mut out.organisation,
        &mut out.phone,
        &mut out.email,
        &mut out.website,
        &mut out.mail_to,
        &mut out.subject,
        &mut out.body,
        &mut out.sms_number,
        &mut out.sms_message,
        &mut out.tel,
        &mut out.latitude,
        &mut out.longitude,
    ] {
        if value.contains("{{") {
            *value = s.expand(value)?;
        }
    }
    Ok(out)
}

fn field(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    label: &str,
    value: &mut String,
    hint: &str,
) {
    form::label(ui, &s.t(label));
    util::line(ui, s, theme, value, &s.t(hint));
    ui.end_row();
}

fn fields(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let f = &mut st.fields;
    match st.kind {
        // The text and an email's body are several lines: drawn outside the grid.
        Kind::Text => {}
        Kind::Url => field(ui, s, theme, "dt-qr-url", &mut f.url, "dt-qr-url-hint"),
        Kind::Wifi => {
            field(ui, s, theme, "dt-qr-ssid", &mut f.ssid, "dt-qr-ssid-hint");
            form::label(ui, &s.t("dt-qr-security"));
            form::centred_row_wrapped(ui, |ui| {
                // The standards' own names.
                form::selectable_value(ui, &mut f.security, Security::Wpa, "WPA / WPA2 / WPA3");
                form::selectable_value(ui, &mut f.security, Security::Wep, "WEP");
                form::selectable_value(ui, &mut f.security, Security::Open, s.t("dt-qr-open"));
            });
            ui.end_row();
            if f.security != Security::Open {
                form::label(ui, &s.t("dt-qr-password"));
                util::secret_line(ui, s, theme, &mut f.password, &s.t("dt-qr-password-hint"));
                ui.end_row();
            }
            form::label(ui, &s.t("dt-qr-network"));
            ui.checkbox(&mut f.hidden, s.t("dt-qr-hidden"));
            ui.end_row();
        }
        Kind::Contact => {
            field(ui, s, theme, "dt-qr-name", &mut f.name, "dt-qr-name-hint");
            field(
                ui,
                s,
                theme,
                "dt-qr-org",
                &mut f.organisation,
                "dt-qr-org-hint",
            );
            field(
                ui,
                s,
                theme,
                "dt-qr-phone",
                &mut f.phone,
                "dt-qr-phone-hint",
            );
            field(
                ui,
                s,
                theme,
                "dt-qr-email",
                &mut f.email,
                "dt-qr-email-hint",
            );
            field(
                ui,
                s,
                theme,
                "dt-qr-website",
                &mut f.website,
                "dt-qr-url-hint",
            );
        }
        Kind::Email => {
            field(
                ui,
                s,
                theme,
                "dt-qr-email",
                &mut f.mail_to,
                "dt-qr-email-hint",
            );
            field(
                ui,
                s,
                theme,
                "dt-qr-subject",
                &mut f.subject,
                "dt-qr-subject-hint",
            );
        }
        Kind::Sms => {
            field(
                ui,
                s,
                theme,
                "dt-qr-phone",
                &mut f.sms_number,
                "dt-qr-phone-hint",
            );
            field(
                ui,
                s,
                theme,
                "dt-qr-message",
                &mut f.sms_message,
                "dt-qr-message-hint",
            );
        }
        Kind::Phone => field(ui, s, theme, "dt-qr-phone", &mut f.tel, "dt-qr-phone-hint"),
        Kind::Location => {
            field(
                ui,
                s,
                theme,
                "dt-qr-latitude",
                &mut f.latitude,
                "dt-qr-latitude-hint",
            );
            field(
                ui,
                s,
                theme,
                "dt-qr-longitude",
                &mut f.longitude,
                "dt-qr-longitude-hint",
            );
        }
    }
}

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    util::page_title(ui, s, theme, "dt-qr", Some("dt-qr-sub"));
    ui.horizontal_wrapped(|ui| {
        for kind in Kind::ALL {
            form::selectable_value(ui, &mut st.kind, kind, s.t(kind.label_key()));
        }
    });
    ui.add_space(8.0);
    form::section(ui, theme, &s.t(st.kind.label_key()), |ui| match st.kind {
        Kind::Text => {
            util::input(
                ui,
                s,
                theme,
                &mut st.fields.text,
                &s.t("dt-qr-text-hint"),
                5,
            );
        }
        _ => {
            form::field_grid(ui, "dt-qr-fields", |ui| fields(st, ui, s, theme));
            if st.kind == Kind::Email {
                ui.add_space(form::ROW_GAP);
                util::input(
                    ui,
                    s,
                    theme,
                    &mut st.fields.body,
                    &s.t("dt-qr-body-hint"),
                    4,
                );
            }
        }
    });
    ui.add_space(8.0);
    form::section(ui, theme, &s.t("dt-gen-options"), |ui| {
        form::field_grid(ui, "dt-qr-options", |ui| {
            form::label(ui, &s.t("dt-qr-correction"));
            form::centred_row_wrapped(ui, |ui| {
                for (level, key) in [
                    (Correction::Low, "dt-qr-ec-low"),
                    (Correction::Medium, "dt-qr-ec-medium"),
                    (Correction::Quartile, "dt-qr-ec-quartile"),
                    (Correction::High, "dt-qr-ec-high"),
                ] {
                    form::selectable_value(ui, &mut st.correction, level, s.t(key));
                }
            });
            ui.end_row();
            form::row_hint(ui, theme, &s.t("dt-qr-correction-hint"));
            form::label(ui, &s.t("dt-qr-scale"));
            form::centred_row(ui, |ui| {
                ui.add(hs_ui::scroll::Wheel(
                    egui::DragValue::new(&mut st.scale).range(1..=64),
                ));
                ui.label(s.t("dt-qr-scale-unit"));
            });
            ui.end_row();
            form::label(ui, &s.t("dt-qr-border"));
            ui.checkbox(&mut st.quiet, s.t("dt-qr-quiet"));
            ui.end_row();
        });
    });
    ui.add_space(8.0);

    let payload = resolved(&st.fields, s).map(|f| payload(st.kind, &f));
    form::section(ui, theme, &s.t("dt-qr-code"), |ui| {
        let preview = st.preview.clone();
        let mut preview = preview.lock();
        let text = match payload {
            Ok(Ok(text)) => text,
            other => {
                // Nothing is drawn, and nothing of an earlier code is kept.
                preview.made = None;
                match other {
                    // Nothing typed yet is a hint; a wrong value is an error.
                    Ok(Err("dt-qr-need")) => form::hint(ui, theme, &s.t("dt-qr-need")),
                    Ok(Err(key)) => util::error(ui, theme, &s.t(key)),
                    Err(e) => util::error(ui, theme, &hs_core::fmt::sentence(&e)),
                    Ok(Ok(_)) => {}
                }
                return;
            }
        };
        let key = {
            use std::hash::{Hash, Hasher};
            let mut hasher = std::collections::hash_map::DefaultHasher::new();
            (&text, st.correction, st.quiet).hash(&mut hasher);
            hasher.finish()
        };
        if preview.key != key || preview.made.is_none() {
            let matrix = encode(&text, st.correction);
            let texture = matrix.as_ref().map(|m| {
                ui.ctx()
                    .load_texture("dt-qr", m.image(st.quiet), egui::TextureOptions::NEAREST)
            });
            preview.key = key;
            preview.made = Some(Made {
                chars: text.chars().count(),
                matrix,
                texture,
            });
        }
        let Some(made) = &preview.made else { return };
        let (Some(matrix), Some(texture)) = (&made.matrix, &made.texture) else {
            util::error(
                ui,
                theme,
                &s.i18n.t_args(
                    "dt-qr-too-long",
                    &[
                        ("bytes", &text.len().to_string()),
                        ("limit", &st.correction.most_bytes().to_string()),
                    ],
                ),
            );
            return;
        };
        // A whole number of points for each module, so no row is drawn
        // wider than its neighbour; and never wider than the pane.
        let full = matrix.full(st.quiet) as f32;
        let room = (ui.available_width() - CARD * 2.0 - 2.0).min(PREVIEW);
        let side = (room / full).floor().max(1.0) * full;
        // The code is dark on white whatever the theme - a scanner needs
        // the contrast - so the white is a card of its own with a border.
        egui::Frame::new()
            .fill(egui::Color32::WHITE)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .corner_radius(6)
            .inner_margin(CARD)
            .show(ui, |ui| {
                ui.add(egui::Image::from_texture(egui::load::SizedTexture::new(
                    texture.id(),
                    egui::vec2(side, side),
                )));
            });
        ui.add_space(form::ROW_GAP);
        form::hint(
            ui,
            theme,
            &s.i18n.t_args(
                "dt-qr-status",
                &[
                    ("side", &matrix.side.to_string()),
                    ("chars", &made.chars.to_string()),
                ],
            ),
        );
        ui.add_space(form::ROW_GAP);
        let note_id = ui.id().with("dt-qr-note");
        util::button_row(ui, |ui| {
            let mut saved: Option<Result<std::path::PathBuf, String>> =
                hs_core::download::saved("dt-qr-save");
            if form::button(ui, theme, ph::IMAGE, &s.t("dt-qr-save-png"))
                .tip(s.t("dt-qr-save-png-tip"))
                .clicked()
            {
                match matrix.png(st.scale, st.quiet) {
                    Ok(bytes) => {
                        hs_core::download::save_bytes("dt-qr-save", "qr-code.png", bytes);
                    }
                    Err(e) => saved = Some(Err(e)),
                }
            }
            if form::button(ui, theme, ph::FILE_SVG, &s.t("dt-qr-save-svg"))
                .tip(s.t("dt-qr-save-svg-tip"))
                .clicked()
            {
                hs_core::download::save_bytes(
                    "dt-qr-save",
                    "qr-code.svg",
                    matrix.svg(st.scale, st.quiet).into_bytes(),
                );
            }
            // The payload of a Wi-Fi code holds the password: copying it is
            // the user's own act, as copying the field would be.
            if form::button(ui, theme, hs_ui::icons::COPY, &s.t("dt-qr-copy"))
                .tip(s.t("dt-qr-copy-tip"))
                .clicked()
            {
                ui.ctx().copy_text(text.clone());
            }
            // Where it was saved, or why not, said for a few seconds.
            let note = match saved {
                Some(Ok(path)) => Some(
                    s.i18n
                        .t_args("download-saved", &[("path", &path.display().to_string())]),
                ),
                Some(Err(e)) => Some(e),
                _ => None,
            };
            if let Some(note) = note {
                let now = ui.input(|i| i.time);
                ui.ctx().data_mut(|d| d.insert_temp(note_id, (note, now)));
                ui.ctx()
                    .request_repaint_after(std::time::Duration::from_secs(6));
            }
        });
        let note = ui.ctx().data(|d| d.get_temp::<(String, f64)>(note_id));
        if let Some((note, at)) = note
            && ui.input(|i| i.time) - at < 6.0
        {
            ui.add_space(form::ROW_GAP);
            form::hint(ui, theme, &note);
        }
        // A Wi-Fi code's payload carries the password, so it is not shown.
        if st.kind != Kind::Wifi {
            ui.add_space(form::ROW_GAP);
            util::output(ui, s, theme, &s.t("dt-qr-payload"), &text, 3);
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fields() -> Fields {
        Fields {
            text: "Hello, world".into(),
            url: " https://example.test/a?b=1 ".into(),
            ssid: "Cafe; \"Guest\"".into(),
            password: "p:a,s\\s".into(),
            name: "Ana; Lima".into(),
            organisation: "Shop, Ltd".into(),
            phone: "+1 555 0100".into(),
            email: "ana@example.test".into(),
            website: "https://example.test".into(),
            mail_to: "team@example.test".into(),
            subject: "Hello there".into(),
            body: "Line 1\nLine 2 & more".into(),
            sms_number: "+15550100".into(),
            sms_message: "On my way".into(),
            tel: "+15550100".into(),
            latitude: "3.1390".into(),
            longitude: "101.6869".into(),
            ..Default::default()
        }
    }

    #[test]
    fn each_kind_builds_its_payload() {
        let f = fields();
        assert_eq!(payload(Kind::Text, &f), Ok("Hello, world".into()));
        assert_eq!(
            payload(Kind::Url, &f),
            Ok("https://example.test/a?b=1".into())
        );
        assert_eq!(
            payload(Kind::Wifi, &f),
            Ok("WIFI:S:Cafe\\; \\\"Guest\\\";T:WPA;P:p\\:a\\,s\\\\s;;".into())
        );
        assert_eq!(
            payload(Kind::Contact, &f),
            Ok(
                "BEGIN:VCARD\nVERSION:3.0\nN:Ana\\; Lima;;;;\nFN:Ana\\; Lima\nORG:Shop\\, Ltd\n\
                TEL:+1 555 0100\nEMAIL:ana@example.test\nURL:https://example.test\nEND:VCARD"
                    .into()
            )
        );
        assert_eq!(
            payload(Kind::Email, &f),
            Ok("mailto:team@example.test?subject=Hello%20there&body=Line%201%0ALine%202%20%26%20more".into())
        );
        assert_eq!(
            payload(Kind::Sms, &f),
            Ok("SMSTO:+15550100:On my way".into())
        );
        assert_eq!(payload(Kind::Phone, &f), Ok("tel:+15550100".into()));
        assert_eq!(
            payload(Kind::Location, &f),
            Ok("geo:3.1390,101.6869".into())
        );
    }

    #[test]
    fn a_wifi_code_follows_its_security_and_says_when_hidden() {
        let mut f = fields();
        f.ssid = "Home".into();
        f.password = "secret".into();
        f.security = Security::Wep;
        f.hidden = true;
        assert_eq!(
            payload(Kind::Wifi, &f),
            Ok("WIFI:S:Home;T:WEP;P:secret;H:true;;".into())
        );
        // An open network carries no password at all, typed or not.
        f.security = Security::Open;
        f.hidden = false;
        assert_eq!(payload(Kind::Wifi, &f), Ok("WIFI:S:Home;T:nopass;;".into()));
    }

    #[test]
    fn what_is_missing_or_wrong_is_said_not_encoded() {
        let empty = Fields::default();
        for kind in Kind::ALL {
            assert!(
                payload(kind, &empty).is_err(),
                "{kind:?} with nothing typed"
            );
        }
        let mut f = fields();
        f.latitude = "91".into();
        assert_eq!(payload(Kind::Location, &f), Err("dt-qr-bad-place"));
        f.latitude = "north".into();
        assert_eq!(payload(Kind::Location, &f), Err("dt-qr-bad-place"));
        // An email with no subject and no body is the address alone.
        f.subject.clear();
        f.body.clear();
        assert_eq!(
            payload(Kind::Email, &f),
            Ok("mailto:team@example.test".into())
        );
        // A contact with only a name is still a contact.
        let only = Fields {
            name: "Ana".into(),
            ..Default::default()
        };
        assert_eq!(
            payload(Kind::Contact, &only),
            Ok("BEGIN:VCARD\nVERSION:3.0\nN:Ana;;;;\nFN:Ana\nEND:VCARD".into())
        );
    }

    /// The three corner squares every QR code has: a dark ring, a light
    /// ring, a dark 3 x 3 centre.
    fn has_finder(m: &Matrix, x0: usize, y0: usize) -> bool {
        (0..7).all(|dy| {
            (0..7).all(|dx| {
                let ring = dx.min(dy).min(6 - dx).min(6 - dy);
                m.dark[(y0 + dy) * m.side + x0 + dx] == (ring != 1)
            })
        })
    }

    #[test]
    fn a_short_text_is_a_version_one_code_with_its_three_corners() {
        let m = encode("HELLO", Correction::Medium).expect("encodes");
        assert_eq!(m.side, 21, "version 1 is 21 modules a side");
        assert_eq!(m.dark.len(), 21 * 21);
        assert!(has_finder(&m, 0, 0) && has_finder(&m, 14, 0) && has_finder(&m, 0, 14));
        // More to say, or more correction, is a larger code.
        let long = encode(&"a".repeat(200), Correction::Medium).expect("encodes");
        assert!(long.side > m.side);
        let high = encode(&"a".repeat(40), Correction::High).expect("encodes");
        let low = encode(&"a".repeat(40), Correction::Low).expect("encodes");
        assert!(high.side > low.side);
    }

    #[test]
    fn a_payload_too_long_for_a_code_is_not_encoded() {
        assert_eq!(encode(&"x".repeat(8000), Correction::High), None);
        assert!(encode(&"x".repeat(2000), Correction::Low).is_some());
    }

    #[test]
    fn the_png_and_the_svg_are_the_code_with_its_quiet_zone() {
        let m = encode("HELLO", Correction::Medium).expect("encodes");
        let png = m.png(4, true).expect("a png");
        assert_eq!(&png[..8], b"\x89PNG\r\n\x1a\n");
        let decoded = image::load_from_memory(&png).expect("decodes").to_luma8();
        // 21 modules and a quiet zone of 4 each side, 4 pixels a module.
        assert_eq!(decoded.dimensions(), (29 * 4, 29 * 4));
        // The quiet zone is light and the finder's corner is dark.
        assert_eq!(decoded.get_pixel(0, 0).0, [255]);
        assert_eq!(decoded.get_pixel(4 * 4, 4 * 4).0, [0]);
        // Without the quiet zone the code starts at the corner.
        let bare = image::load_from_memory(&m.png(2, false).expect("a png"))
            .expect("decodes")
            .to_luma8();
        assert_eq!(bare.dimensions(), (42, 42));
        assert_eq!(bare.get_pixel(0, 0).0, [0]);

        let svg = m.svg(4, true);
        assert!(svg.contains("viewBox=\"0 0 29 29\"") && svg.contains("width=\"116\""));
        let dark = m.dark.iter().filter(|d| **d).count();
        assert_eq!(svg.matches("h1v1h-1z").count(), dark);
        // The first dark module is the finder's corner, inside the quiet zone.
        assert!(svg.contains("M4,4h1v1h-1z"));
    }

    /// Scanning is the point of a code: every kind's code, saved as a PNG,
    /// is read back by a decoder that shares nothing with the encoder.
    #[test]
    fn every_kinds_code_scans_back_to_its_payload() {
        let f = fields();
        for (kind, correction, quiet, scale) in [
            (Kind::Text, Correction::Low, true, 4),
            (Kind::Url, Correction::Medium, true, 3),
            (Kind::Wifi, Correction::Quartile, true, 4),
            (Kind::Contact, Correction::High, true, 3),
            (Kind::Email, Correction::Medium, true, 2),
            (Kind::Sms, Correction::Medium, true, 5),
            (Kind::Phone, Correction::High, true, 6),
            (Kind::Location, Correction::Low, true, 8),
        ] {
            let text = payload(kind, &f).expect("a payload");
            let m = encode(&text, correction).expect("encodes");
            let png = m.png(scale, quiet).expect("a png");
            let luma = image::load_from_memory(&png).expect("decodes").to_luma8();
            let mut seen = rqrr::PreparedImage::prepare_from_greyscale(
                luma.width() as usize,
                luma.height() as usize,
                |x, y| luma.get_pixel(x as u32, y as u32).0[0],
            );
            let grids = seen.detect_grids();
            assert_eq!(grids.len(), 1, "{kind:?}: one code is found");
            let (_, content) = grids[0].decode().expect("the code reads");
            assert_eq!(content, text, "{kind:?}");
        }
    }

    #[test]
    fn a_saved_png_is_never_larger_than_its_cap() {
        let m = encode(&"a".repeat(2000), Correction::Low).expect("encodes");
        let png = m.png(64, true).expect("a png");
        let side = image::load_from_memory(&png).expect("decodes").width();
        assert!(side <= MOST_PIXELS, "{side}");
        // Still a whole number of pixels for each module.
        assert_eq!(side % m.full(true) as u32, 0);
    }

    #[test]
    fn each_level_holds_what_the_encoder_holds() {
        for level in [
            Correction::Low,
            Correction::Medium,
            Correction::Quartile,
            Correction::High,
        ] {
            let most = level.most_bytes();
            assert!(
                encode(&"x".repeat(most), level).is_some(),
                "{level:?} at its limit"
            );
            assert!(
                encode(&"x".repeat(most + 1), level).is_none(),
                "{level:?} past it"
            );
        }
    }

    #[test]
    fn a_typed_wifi_password_is_not_saved_and_a_reference_is() {
        let mut st = State::default();
        st.fields.ssid = "Home".into();
        st.fields.password = "hunter2-typed".into();
        let saved = serde_json::to_string(&st.for_save()).expect("serialises");
        assert!(!saved.contains("hunter2-typed"), "{saved}");
        assert!(saved.contains("Home"));
        st.fields.password = "{{wifi_password}}".into();
        let saved = serde_json::to_string(&st.for_save()).expect("serialises");
        assert!(saved.contains("{{wifi_password}}"));
    }
}
