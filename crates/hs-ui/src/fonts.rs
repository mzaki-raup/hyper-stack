//! Font families: three bundled monospace Nerd Fonts (see `assets/fonts/`)
//! plus any font installed on the machine, chosen separately for the
//! interface, the terminal and the editor (docs/04 §9, Appearance).
//!
//! Font ids stored in settings: `""` (egui default), a bundled id
//! (`jetbrains-mono-nf`, `fira-code-nf`, `bitstrom-wera-nf`) or
//! `system:<family name>` for an installed font. Installed fonts are scanned
//! once on a background thread; until then only the bundled ones are offered.

use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};

use egui::{FontData, FontDefinitions, FontFamily};

pub const JETBRAINS_MONO: &str = "jetbrains-mono-nf";
pub const FIRA_CODE: &str = "fira-code-nf";
pub const BITSTROM_WERA: &str = "bitstrom-wera-nf";
/// Default for the terminal and the editor.
pub const DEFAULT_MONO: &str = JETBRAINS_MONO;
/// The interface's own default font, offered to the Scratchpad by name.
pub const UBUNTU: &str = "ubuntu";
/// Default for the Scratchpad's note (owner, 2026-11-30).
pub const DEFAULT_SCRATCHPAD: &str = FIRA_CODE;
/// What the Scratchpad's font setting offers, in the order it lists them:
/// the built-in fonts only.
pub const SCRATCHPAD_FONTS: &[&str] = &[FIRA_CODE, JETBRAINS_MONO, BITSTROM_WERA, UBUNTU];
/// egui's name for the Ubuntu font it ships.
const UBUNTU_DATA: &str = "Ubuntu-Light";
pub const SYSTEM_PREFIX: &str = "system:";

/// (id, label, bytes) for every bundled font.
pub const EMBEDDED: &[(&str, &str, &[u8])] = &[
    (
        JETBRAINS_MONO,
        "JetBrainsMono Nerd Font Mono",
        include_bytes!("../../../assets/fonts/JetBrainsMonoNerdFontMono-Regular.ttf"),
    ),
    (
        FIRA_CODE,
        "Fira Code Nerd Font Mono",
        include_bytes!("../../../assets/fonts/FiraCodeNerdFontMono-Regular.ttf"),
    ),
    (
        BITSTROM_WERA,
        "BitstromWera Nerd Font Mono",
        include_bytes!("../../../assets/fonts/BitstromWeraNerdFontMono-Regular.ttf"),
    ),
];

const TERMINAL_FAMILY: &str = "hs-terminal";
const EDITOR_FAMILY: &str = "hs-editor";
const SCRATCHPAD_FAMILY: &str = "hs-scratchpad";

/// A second registration of the bundled Nerd Font, used only as the
/// interface's last glyph fallback and scaled so the brand marks in it
/// match the Phosphor icons beside them.
const ICON_FALLBACK: &str = "hs-icon-fallback";

/// One of egui's own default fonts, and the last place a Private Use
/// Area codepoint should be looked for: it is a legacy icon set, not an
/// emoji one, and the 58 PUA glyphs it carries are not the ones anybody
/// asking for a brand mark means.
const EMOJI_ICON_FONT: &str = "emoji-icon-font";

/// How much bigger the Nerd Font has to be drawn to match Phosphor.
///
/// Phosphor's icons are drawn to fill the em - mean height 0.722 em over
/// the 200 glyphs measured - while a Nerd Font's brand marks are drawn to
/// fit one cell of a monospace grid and average 0.559 em. At one font
/// size the whale therefore came out visibly smaller than the plug next
/// to it (owner's report, 2026-10-26). 0.722 / 0.559 is this number; it
/// is measured rather than chosen, and the horizontal ratio
/// (0.761 / 0.600) agrees with it.
///
/// Scaling is about the baseline, and the two sets sit at nearly the same
/// place on it (mean centre 0.434 em against 0.360 x 1.29 = 0.464), so no
/// vertical offset goes with this - half a pixel at 16 px.
///
/// The cost is that the few *text* glyphs this fallback also answers for -
/// the arrows the default interface font lacks - are drawn 29% larger
/// too. That is the trade for one number fixing every list, tab, button
/// and card at once instead of a scale threaded through each draw site.
const ICON_SCALE: f32 = 1.29;

/// The family the terminal draws with (`FontId::new(size, terminal_family())`).
pub fn terminal_family() -> FontFamily {
    FontFamily::Name(TERMINAL_FAMILY.into())
}

/// The family the editor draws with.
pub fn editor_family() -> FontFamily {
    FontFamily::Name(EDITOR_FAMILY.into())
}

/// The family the Scratchpad's note is typed in.
pub fn scratchpad_family() -> FontFamily {
    FontFamily::Name(SCRATCHPAD_FAMILY.into())
}

/// Which font each surface uses (settings values).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FontChoice {
    pub ui: String,
    pub terminal: String,
    pub editor: String,
    /// One of [`SCRATCHPAD_FONTS`]; anything else reads as the default.
    pub scratchpad: String,
}

#[derive(Debug, Clone)]
pub struct SystemFont {
    pub family: String,
    pub path: PathBuf,
    pub index: u32,
    pub monospace: bool,
}

static SYSTEM: OnceLock<Vec<SystemFont>> = OnceLock::new();
static SCAN_STARTED: OnceLock<()> = OnceLock::new();

/// The installed CJK face every family falls back to last (BUG-0105), or
/// `None` when the machine has none. Read once, on the scan thread, and
/// kept for the life of the process: `definitions` runs again on every
/// font change, and must not read 20 MB each time.
static CJK: OnceLock<Fallbacks> = OnceLock::new();
/// The family name the CJK fallback is registered under.
const CJK_FALLBACK: &str = "hs-cjk-fallback";
/// The family name the Hangul fallback is registered under (BUG-0107).
const HANGUL_FALLBACK: &str = "hs-hangul-fallback";

/// The installed faces every family falls back to last: the CJK one, and
/// one for Hangul where the CJK face has none (Windows' `msyh.ttc` has
/// Chinese and the Japanese kana and kanji, and no Korean).
#[derive(Debug, Clone, Copy, Default)]
pub struct Fallbacks {
    pub cjk: Option<&'static [u8]>,
    pub hangul: Option<&'static [u8]>,
}

impl Fallbacks {
    pub fn is_some(&self) -> bool {
        self.cjk.is_some() || self.hangul.is_some()
    }
}
/// Who to tell when the fallback has been read ([`wake_when_fallback_read`]).
static FALLBACK_WAKE: std::sync::Mutex<Option<Box<dyn Fn() + Send>>> = std::sync::Mutex::new(None);

/// The system fonts that cover Chinese, Japanese and Korean, by file name
/// in the OS font folders, the first found winning: text in any script -
/// a mail subject, a file name, a database value - draws as glyphs, not
/// boxes, where the machine has a font for it. Nothing is bundled.
pub const CJK_CANDIDATES: &[&str] = &[
    // Windows.
    "msyh.ttc",
    "YuGothR.ttc",
    "YuGothM.ttc",
    "meiryo.ttc",
    "msgothic.ttc",
    // macOS.
    "PingFang.ttc",
    "Hiragino Sans GB.ttc",
    "ヒラギノ角ゴシック W3.ttc",
    // Linux (Noto CJK, as the distributions package it).
    "NotoSansCJK-Regular.ttc",
    "NotoSansCJKsc-Regular.otf",
    "NotoSansCJKjp-Regular.otf",
];

/// The system fonts that hold Hangul, for a machine whose CJK face does
/// not (BUG-0107): looked for only then, the first found winning.
pub const HANGUL_CANDIDATES: &[&str] = &[
    // Windows.
    "malgun.ttf",
    // macOS.
    "AppleSDGothicNeo.ttc",
    // Linux.
    "NotoSansCJKkr-Regular.otf",
    "NanumGothic.ttf",
];

/// Whether a font file's first face has a glyph for Hangul.
pub fn has_hangul(bytes: &[u8]) -> bool {
    ttf_parser::Face::parse(bytes, 0).is_ok_and(|f| f.glyph_index('\u{D55C}').is_some())
}

/// Read one font file whole and keep it for the life of the process.
fn read_face(path: &Path) -> Option<&'static [u8]> {
    let bytes = std::fs::read(path).ok()?;
    // Parsed once to be sure it is a font egui can use.
    ttf_parser::Face::parse(&bytes, 0).ok()?;
    Some(&*Box::leak(bytes.into_boxed_slice()))
}

/// The first of `names` found in `dirs` (searched a few levels deep, as
/// Linux keeps its fonts in sub-folders), in the order of `names`.
pub fn find_cjk(dirs: &[PathBuf], names: &[&str]) -> Option<PathBuf> {
    let mut files = Vec::new();
    for d in dirs {
        walk(d, &mut files, 0);
    }
    names.iter().find_map(|n| {
        files
            .iter()
            .find(|f| f.file_name().is_some_and(|x| x == *n))
            .cloned()
    })
}

/// Read the fallbacks once (idempotent). About 45 ms for Windows'
/// 19.7 MB `msyh.ttc`, and as long again for the 13 MB `malgun.ttf` it
/// needs beside it; the scan thread does it, never the UI thread.
fn read_cjk() {
    let _ = CJK.get_or_init(|| {
        let dirs = font_dirs();
        let cjk = find_cjk(&dirs, CJK_CANDIDATES).and_then(|p| read_face(&p));
        // A CJK face that holds Hangul (Noto CJK) needs no second file.
        let hangul = if cjk.is_some_and(has_hangul) {
            None
        } else {
            find_cjk(&dirs, HANGUL_CANDIDATES)
                .and_then(|p| read_face(&p))
                .filter(|b| has_hangul(b))
        };
        Fallbacks { cjk, hangul }
    });
    if let Some(wake) = FALLBACK_WAKE
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
    {
        wake();
    }
}

/// The CJK fallback's bytes, once read.
pub fn cjk_font() -> Option<&'static [u8]> {
    fallbacks().cjk
}

/// The fallback faces, once read; none before that.
pub fn fallbacks() -> Fallbacks {
    CJK.get().copied().unwrap_or_default()
}

/// Whether the scan thread has looked for the CJK fallback (found or
/// not): the app installs its fonts again once, then.
pub fn fallback_read() -> bool {
    CJK.get().is_some()
}

/// Have `wake` called when the fallback has been looked for, so the app
/// draws a frame that installs it rather than waiting for input.
pub fn wake_when_fallback_read(wake: impl Fn() + Send + 'static) {
    *FALLBACK_WAKE.lock().unwrap_or_else(|e| e.into_inner()) = Some(Box::new(wake));
    // Already read: the scan thread had nobody to tell.
    if fallback_read()
        && let Some(w) = FALLBACK_WAKE
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .as_ref()
    {
        w();
    }
}

/// Start scanning installed fonts on a background thread (idempotent).
/// The CJK fallback is read first: it is one file, the scan is all of them.
pub fn prefetch_system_fonts() {
    if SCAN_STARTED.set(()).is_ok() {
        std::thread::Builder::new()
            .name("hs-font-scan".into())
            .spawn(|| {
                read_cjk();
                let found = scan_system_fonts();
                let _ = SYSTEM.set(found);
            })
            .ok();
    }
}

/// Installed fonts, or `None` while the scan is still running.
pub fn system_fonts() -> Option<&'static [SystemFont]> {
    SYSTEM.get().map(|v| v.as_slice())
}

/// Human label for a font id.
pub fn label(id: &str, default_label: &str) -> String {
    if id.is_empty() {
        return default_label.to_string();
    }
    if id == UBUNTU {
        return "Ubuntu".to_string();
    }
    if let Some(name) = id.strip_prefix(SYSTEM_PREFIX) {
        return name.to_string();
    }
    EMBEDDED
        .iter()
        .find(|(i, _, _)| *i == id)
        .map(|(_, l, _)| (*l).to_string())
        .unwrap_or_else(|| id.to_string())
}

/// Build and install the egui font definitions for `choice`: egui defaults,
/// Phosphor icons, the bundled fonts and whichever installed fonts are
/// selected. Unknown or unreadable choices fall back silently.
pub fn install(ctx: &egui::Context, choice: &FontChoice) {
    ctx.set_fonts(definitions(choice));
}

/// The font definitions `install` applies, built without a context so the
/// families and their fallback order can be asserted directly: a context
/// has no fonts at all until its first frame has run.
pub fn definitions(choice: &FontChoice) -> FontDefinitions {
    definitions_with(choice, fallbacks())
}

/// [`definitions`] with the CJK fallback given, so a test can say what the
/// machine has.
pub fn definitions_with(choice: &FontChoice, fallbacks: Fallbacks) -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Regular);
    egui_phosphor::add_to_fonts(&mut fonts, egui_phosphor::Variant::Fill);
    for (id, _, bytes) in EMBEDDED {
        fonts
            .font_data
            .insert((*id).to_string(), Arc::new(FontData::from_static(bytes)));
    }
    // The same bytes again, scaled, for the interface fallback only: the
    // terminal and the editor must keep this font at its true size.
    if let Some((_, _, bytes)) = EMBEDDED.iter().find(|(i, _, _)| *i == DEFAULT_MONO) {
        let mut data = FontData::from_static(bytes);
        data.tweak.scale = ICON_SCALE;
        fonts
            .font_data
            .insert(ICON_FALLBACK.to_string(), Arc::new(data));
    }
    let mut resolve = |id: &str, mono_default: bool| -> Option<String> {
        if id.is_empty() {
            return None;
        }
        if EMBEDDED.iter().any(|(i, _, _)| *i == id) {
            return Some(id.to_string());
        }
        if let Some(family) = id.strip_prefix(SYSTEM_PREFIX) {
            if fonts.font_data.contains_key(id) {
                return Some(id.to_string());
            }
            if let Some(font) =
                system_fonts().and_then(|list| list.iter().find(|f| f.family == family))
                && let Ok(bytes) = std::fs::read(&font.path)
            {
                let mut data = FontData::from_owned(bytes);
                data.index = font.index;
                fonts.font_data.insert(id.to_string(), Arc::new(data));
                return Some(id.to_string());
            }
        }
        mono_default.then(|| DEFAULT_MONO.to_string())
    };
    let ui_font = resolve(&choice.ui, false);
    let terminal_font = resolve(&choice.terminal, true).unwrap_or_else(|| DEFAULT_MONO.to_string());
    let editor_font = resolve(&choice.editor, true).unwrap_or_else(|| DEFAULT_MONO.to_string());

    if let Some(f) = ui_font
        && let Some(list) = fonts.families.get_mut(&FontFamily::Proportional)
    {
        list.insert(0, f);
    }
    // egui's default UI font has no arrows (→ ↑ ↓) or box drawing, and
    // neither it nor Phosphor has the brand marks every connection,
    // container engine, shell and host OS wears; the bundled Nerd Font has
    // all of them, so its scaled copy is the glyph fallback.
    //
    // It goes **before `emoji-icon-font`**, not at the very end. That font
    // is one of egui's own defaults, it is a legacy icon font rather than
    // an emoji one, and it claims 58 codepoints in the Private Use Area -
    // among them Go, C++ and Elixir, which is why the Go gopher came out
    // as the SoundCloud logo (owner's report, 2026-10-26). Real emoji
    // still resolve ahead of it from `NotoEmoji-Regular`; only the PUA
    // changes hands, and there the Nerd Font is the better answer.
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional)
        && !list.iter().any(|f| f == ICON_FALLBACK)
    {
        match list.iter().position(|f| f == EMOJI_ICON_FONT) {
            Some(i) => list.insert(i, ICON_FALLBACK.to_string()),
            None => list.push(ICON_FALLBACK.to_string()),
        }
    }
    // The CJK face last, after every bundled font and the emoji ones
    // (BUG-0105): it only answers for what nothing before it has, and the
    // terminal, editor and Scratchpad families inherit it through the
    // monospace fallbacks below.
    // The Hangul face after it (BUG-0107), for a CJK face without Korean.
    for (name, bytes) in [
        (CJK_FALLBACK, fallbacks.cjk),
        (HANGUL_FALLBACK, fallbacks.hangul),
    ] {
        let Some(bytes) = bytes else { continue };
        fonts
            .font_data
            .insert(name.to_string(), Arc::new(FontData::from_static(bytes)));
        for family in [FontFamily::Proportional, FontFamily::Monospace] {
            if let Some(list) = fonts.families.get_mut(&family) {
                list.push(name.to_string());
            }
        }
    }
    let mono_fallback = fonts
        .families
        .get(&FontFamily::Monospace)
        .cloned()
        .unwrap_or_default();
    // Monospace (markdown code, status rows) follows the editor font.
    if let Some(list) = fonts.families.get_mut(&FontFamily::Monospace) {
        list.insert(0, editor_font.clone());
    }
    let mut term_list = vec![terminal_font];
    term_list.extend(mono_fallback.iter().cloned());
    fonts.families.insert(terminal_family(), term_list);
    // The Scratchpad's note: one of the built-in fonts, then the same
    // fallbacks (the emoji and icon fonts among them), so a glyph the
    // chosen font lacks is still drawn.
    let scratch_font = match choice.scratchpad.as_str() {
        UBUNTU => UBUNTU_DATA.to_string(),
        id if SCRATCHPAD_FONTS.contains(&id) => id.to_string(),
        _ => DEFAULT_SCRATCHPAD.to_string(),
    };
    let has_icons = scratch_font != UBUNTU_DATA;
    let mut scratch_list = vec![scratch_font];
    scratch_list.extend(mono_fallback.iter().cloned());
    // Ubuntu is not a Nerd Font: without the icon fallback its icons are
    // empty boxes. Ahead of `emoji-icon-font`, as in the interface family.
    if !has_icons {
        match scratch_list.iter().position(|f| f == EMOJI_ICON_FONT) {
            Some(i) => scratch_list.insert(i, ICON_FALLBACK.to_string()),
            None => scratch_list.push(ICON_FALLBACK.to_string()),
        }
    }
    fonts.families.insert(scratchpad_family(), scratch_list);
    let mut editor_list = vec![editor_font];
    editor_list.extend(mono_fallback);
    fonts.families.insert(editor_family(), editor_list);
    fonts
}

fn font_dirs() -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    #[cfg(windows)]
    {
        if let Ok(w) = std::env::var("WINDIR") {
            dirs.push(PathBuf::from(w).join("Fonts"));
        }
        if let Ok(l) = std::env::var("LOCALAPPDATA") {
            dirs.push(
                PathBuf::from(l)
                    .join("Microsoft")
                    .join("Windows")
                    .join("Fonts"),
            );
        }
    }
    #[cfg(target_os = "macos")]
    {
        dirs.push(PathBuf::from("/System/Library/Fonts"));
        dirs.push(PathBuf::from("/Library/Fonts"));
        if let Ok(h) = std::env::var("HOME") {
            dirs.push(PathBuf::from(h).join("Library").join("Fonts"));
        }
    }
    #[cfg(all(unix, not(target_os = "macos")))]
    {
        dirs.push(PathBuf::from("/usr/share/fonts"));
        dirs.push(PathBuf::from("/usr/local/share/fonts"));
        if let Ok(h) = std::env::var("HOME") {
            dirs.push(PathBuf::from(&h).join(".fonts"));
            dirs.push(PathBuf::from(&h).join(".local").join("share").join("fonts"));
        }
    }
    dirs
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            if depth < 4 {
                walk(&p, out, depth + 1);
            }
        } else if p
            .extension()
            .and_then(|x| x.to_str())
            .is_some_and(|x| matches!(x.to_ascii_lowercase().as_str(), "ttf" | "otf" | "ttc"))
        {
            out.push(p);
        }
    }
}

/// Scan the OS font folders; one entry per family, preferring the regular
/// upright face. Collections contribute their first face only.
pub fn scan_system_fonts() -> Vec<SystemFont> {
    let mut files = Vec::new();
    for d in font_dirs() {
        walk(&d, &mut files, 0);
    }
    files.sort();
    files.dedup();
    let mut by_family: std::collections::BTreeMap<String, (SystemFont, u8)> =
        std::collections::BTreeMap::new();
    for path in files {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(face) = ttf_parser::Face::parse(&bytes, 0) else {
            continue;
        };
        let names = face.names();
        let pick = |id: u16| -> Option<String> {
            names
                .into_iter()
                .filter(|n| n.name_id == id && n.is_unicode())
                .find_map(|n| n.to_string())
        };
        let Some(family) = pick(ttf_parser::name_id::TYPOGRAPHIC_FAMILY)
            .or_else(|| pick(ttf_parser::name_id::FAMILY))
            .filter(|f| !f.is_empty())
        else {
            continue;
        };
        // Rank: regular upright first, then other uprights, then italics.
        let regular = face.weight() == ttf_parser::Weight::Normal
            && !face.is_italic()
            && face.width() == ttf_parser::Width::Normal;
        let rank: u8 = if regular {
            0
        } else if !face.is_italic() {
            1
        } else {
            2
        };
        let font = SystemFont {
            family: family.clone(),
            path: path.clone(),
            index: 0,
            monospace: face.is_monospaced(),
        };
        match by_family.get(&family) {
            Some((_, r)) if *r <= rank => {}
            _ => {
                by_family.insert(family, (font, rank));
            }
        }
    }
    by_family.into_values().map(|(f, _)| f).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bundled_fonts_parse_and_are_monospace() {
        for (id, label, bytes) in EMBEDDED {
            let face = ttf_parser::Face::parse(bytes, 0).unwrap_or_else(|_| panic!("{id} parses"));
            assert!(face.is_monospaced(), "{label} is monospace");
        }
        assert_eq!(label(JETBRAINS_MONO, "x"), "JetBrainsMono Nerd Font Mono");
        assert_eq!(label("system:Anthropic Sans", "x"), "Anthropic Sans");
        assert_eq!(label("", "Default"), "Default");
    }

    #[test]
    fn the_scratchpad_draws_with_its_own_choice_of_the_built_in_fonts() {
        let first = |choice: &str| {
            let defs = definitions(&FontChoice {
                scratchpad: choice.into(),
                ..Default::default()
            });
            let list = defs.families[&scratchpad_family()].clone();
            // Every name in the family is a registered font.
            for f in &list {
                assert!(defs.font_data.contains_key(f), "{f} is not registered");
            }
            // The emoji font stays among the fallbacks.
            assert!(list.iter().any(|f| f == "NotoEmoji-Regular"), "{list:?}");
            list[0].clone()
        };
        assert_eq!(first(""), FIRA_CODE, "unset is the default, Fira Code");
        assert_eq!(first(FIRA_CODE), FIRA_CODE);
        assert_eq!(first(JETBRAINS_MONO), JETBRAINS_MONO);
        assert_eq!(first(BITSTROM_WERA), BITSTROM_WERA);
        assert_eq!(first(UBUNTU), "Ubuntu-Light");
        assert_eq!(first("system:Anything"), FIRA_CODE, "only built-in fonts");
        assert_eq!(label(UBUNTU, "x"), "Ubuntu");
        // The other surfaces are untouched by the Scratchpad's choice.
        let defs = definitions(&FontChoice {
            scratchpad: UBUNTU.into(),
            ..Default::default()
        });
        assert_eq!(defs.families[&editor_family()][0], DEFAULT_MONO);
        // Ubuntu has no Nerd Font icons of its own: the icon fallback
        // draws them, ahead of the legacy icon font that claims the same
        // private-use codepoints.
        let list = &defs.families[&scratchpad_family()];
        let icon = list.iter().position(|f| f == ICON_FALLBACK);
        let legacy = list.iter().position(|f| f == EMOJI_ICON_FONT);
        assert!(icon.is_some() && icon < legacy, "{list:?}");
    }

    #[test]
    fn the_interface_falls_back_to_a_scaled_copy_of_the_nerd_font() {
        // The brand marks are drawn from this copy, so that it is scaled
        // and the terminal's and editor's own copy is not is what keeps a
        // connection's logo the same size as the Phosphor icons beside it.
        let defs = definitions(&FontChoice::default());
        let icon = defs
            .font_data
            .get(ICON_FALLBACK)
            .expect("the icon fallback is registered");
        assert!((icon.tweak.scale - ICON_SCALE).abs() < f32::EPSILON);
        let plain = defs
            .font_data
            .get(DEFAULT_MONO)
            .expect("the bundled mono is registered under its own id");
        assert!((plain.tweak.scale - 1.0).abs() < f32::EPSILON);
        let prop = &defs.families[&FontFamily::Proportional];
        let icon_at = prop.iter().position(|f| f == ICON_FALLBACK).unwrap();
        // Never ahead of a real text font...
        assert!(
            prop.iter().position(|f| f == "Ubuntu-Light").unwrap() < icon_at,
            "the scaled copy must not draw the letters: {prop:?}"
        );
        // ...and never behind egui's legacy PUA icon font, which claims
        // Go, C++ and Elixir and would draw the wrong picture for them.
        assert!(
            prop.iter()
                .position(|f| f == EMOJI_ICON_FONT)
                .is_none_or(|i| icon_at < i),
            "the Nerd Font must answer the Private Use Area first: {prop:?}"
        );
        // The terminal and the editor draw from the unscaled copy.
        for family in [terminal_family(), editor_family()] {
            assert!(
                !defs.families[&family].iter().any(|f| f == ICON_FALLBACK),
                "{family:?} must not inherit the interface's icon scale"
            );
        }
    }

    fn bundled_dir() -> PathBuf {
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/fonts")
    }

    /// BUG-0105: the first candidate found wins, in the candidates' order;
    /// none found is `None`.
    #[test]
    fn the_cjk_fallback_is_the_first_candidate_found() {
        let dirs = [bundled_dir()];
        let found = find_cjk(
            &dirs,
            &[
                "no-such-font.ttc",
                "FiraCodeNerdFontMono-Regular.ttf",
                "JetBrainsMonoNerdFontMono-Regular.ttf",
            ],
        );
        assert_eq!(
            found.and_then(|p| p.file_name().map(|n| n.to_string_lossy().to_string())),
            Some("FiraCodeNerdFontMono-Regular.ttf".to_string())
        );
        assert_eq!(find_cjk(&dirs, &["no-such-font.ttc"]), None);
        assert_eq!(find_cjk(&[], CJK_CANDIDATES), None);
    }

    /// BUG-0107: a Hangul face is the very last of every family, after
    /// the CJK one, and it is there without a CJK face too; a bundled
    /// font, which has no Korean, is not taken for one.
    #[test]
    fn every_family_falls_back_to_the_hangul_face_after_the_cjk_one() {
        let choice = FontChoice::default();
        let stand_in: &'static [u8] = EMBEDDED[1].2;
        assert!(!has_hangul(stand_in), "the bundled fonts have no Hangul");
        let both = definitions_with(
            &choice,
            Fallbacks {
                cjk: Some(stand_in),
                hangul: Some(EMBEDDED[0].2),
            },
        );
        let only = definitions_with(
            &choice,
            Fallbacks {
                cjk: None,
                hangul: Some(stand_in),
            },
        );
        assert!(!only.font_data.contains_key(CJK_FALLBACK));
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            terminal_family(),
            editor_family(),
            scratchpad_family(),
        ] {
            let list = &both.families[&family];
            let n = list.len();
            assert_eq!(
                [list[n - 2].as_str(), list[n - 1].as_str()],
                [CJK_FALLBACK, HANGUL_FALLBACK],
                "{family:?}"
            );
            assert_eq!(
                only.families[&family].last().map(String::as_str),
                Some(HANGUL_FALLBACK),
                "{family:?}"
            );
        }
    }

    /// BUG-0105: with a CJK face, every family ends with it, after the
    /// bundled and emoji fonts; without one, nothing changes.
    #[test]
    fn every_family_falls_back_to_the_cjk_face_last() {
        let choice = FontChoice::default();
        let without = definitions_with(&choice, Fallbacks::default());
        assert!(!without.font_data.contains_key(CJK_FALLBACK));
        // A bundled font stands in for the installed one: the lists are
        // what is asserted, not the glyphs.
        let stand_in: &'static [u8] = EMBEDDED[1].2;
        let with = definitions_with(
            &choice,
            Fallbacks {
                cjk: Some(stand_in),
                hangul: None,
            },
        );
        assert!(with.font_data.contains_key(CJK_FALLBACK));
        for family in [
            FontFamily::Proportional,
            FontFamily::Monospace,
            terminal_family(),
            editor_family(),
            scratchpad_family(),
        ] {
            let list = &with.families[&family];
            assert_eq!(
                list.last().map(String::as_str),
                Some(CJK_FALLBACK),
                "{family:?}"
            );
            let mut before = list.clone();
            before.pop();
            assert_eq!(
                before, without.families[&family],
                "{family:?} is otherwise unchanged"
            );
        }
    }

    #[test]
    fn install_builds_named_families_with_fallbacks() {
        let ctx = egui::Context::default();
        let choice = FontChoice {
            ui: "system:Definitely Not Installed".into(),
            terminal: FIRA_CODE.into(),
            editor: "nonsense".into(),
            ..Default::default()
        };
        install(&ctx, &choice);
        let _ = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.fonts_mut(|f| {
                assert!(f.row_height(&egui::FontId::new(13.0, terminal_family())) > 0.0);
                assert!(f.row_height(&egui::FontId::new(13.0, editor_family())) > 0.0);
            });
        });
    }
}
