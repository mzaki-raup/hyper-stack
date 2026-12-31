//! Chains (docs/tools/devtools.md, FEAT-0258): the output of one tool into
//! the next, saved under a name with the workspace. What is run through a
//! chain is not saved, with the chain or with the tab.
//!
//! Between two steps go bytes, so Base64 of a gzip works; a step that needs
//! text says so when it gets something else.

use std::sync::Arc;

use hs_core::Services;
use hs_core::storage;
use hs_ui::dialog::DialogResult;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::{crypto, delimited, hash, jwt, url_tool, util, yaml};

pub const SCHEMA: u32 = 1;
/// The most a step may give: a small gzip can unpack to any size.
const MAX_BYTES: usize = 64 * 1024 * 1024;

/// What a step does. The names are written to the workspace's file.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Step {
    Base64Decode,
    Base64Encode,
    HexDecode,
    HexEncode,
    UrlDecode,
    UrlEncode,
    GzipDecompress,
    GzipCompress,
    JsonFormat,
    JsonMinify,
    XmlFormat,
    SqlFormat,
    YamlToJson,
    JsonToYaml,
    CsvToJson,
    JwtClaims,
    Sha256,
}

impl Step {
    pub const ALL: [Step; 17] = [
        Step::Base64Decode,
        Step::Base64Encode,
        Step::HexDecode,
        Step::HexEncode,
        Step::UrlDecode,
        Step::UrlEncode,
        Step::GzipDecompress,
        Step::GzipCompress,
        Step::JsonFormat,
        Step::JsonMinify,
        Step::XmlFormat,
        Step::SqlFormat,
        Step::YamlToJson,
        Step::JsonToYaml,
        Step::CsvToJson,
        Step::JwtClaims,
        Step::Sha256,
    ];

    /// Its Fluent key, and the tool it is a part of.
    fn look(self) -> (&'static str, crate::Utility) {
        use crate::Utility as U;
        match self {
            Step::Base64Decode => ("dt-chain-base64-decode", U::Base64),
            Step::Base64Encode => ("dt-chain-base64-encode", U::Base64),
            Step::HexDecode => ("dt-chain-hex-decode", U::Convert),
            Step::HexEncode => ("dt-chain-hex-encode", U::Convert),
            Step::UrlDecode => ("dt-chain-url-decode", U::Url),
            Step::UrlEncode => ("dt-chain-url-encode", U::Url),
            Step::GzipDecompress => ("dt-chain-gzip-decompress", U::Chain),
            Step::GzipCompress => ("dt-chain-gzip-compress", U::Chain),
            Step::JsonFormat => ("dt-chain-json-format", U::Format),
            Step::JsonMinify => ("dt-chain-json-minify", U::Format),
            Step::XmlFormat => ("dt-chain-xml-format", U::Xml),
            Step::SqlFormat => ("dt-chain-sql-format", U::Format),
            Step::YamlToJson => ("dt-chain-yaml-to-json", U::Yaml),
            Step::JsonToYaml => ("dt-chain-json-to-yaml", U::Yaml),
            Step::CsvToJson => ("dt-chain-csv-to-json", U::Delimited),
            Step::JwtClaims => ("dt-chain-jwt-claims", U::Jwt),
            Step::Sha256 => ("dt-chain-sha256", U::Hash),
        }
    }

    fn mark(self) -> form::Mark {
        let (picture, glyph, colour) = crate::tool_picture(self.look().1);
        match picture {
            Some(src) => form::Mark::image(egui::Image::new(src)),
            None => form::Mark::glyph(glyph, Some(colour)),
        }
    }

    pub fn run(self, input: &[u8]) -> Result<Vec<u8>, Fault> {
        let text = || std::str::from_utf8(input).map_err(|_| Fault::NotText);
        let wrong = Fault::Said;
        let out = match self {
            Step::Base64Decode => crypto::b64_decode(text()?).map_err(wrong)?,
            Step::Base64Encode => crypto::b64_encode(input).into_bytes(),
            Step::HexDecode => crypto::hex_decode(text()?).map_err(wrong)?,
            Step::HexEncode => crypto::hex_encode(input).into_bytes(),
            Step::UrlDecode => url_tool::decode(text()?, url_tool::Scope::Form).into_bytes(),
            Step::UrlEncode => {
                url_tool::encode(text()?, url_tool::Scope::Component, false).into_bytes()
            }
            Step::GzipDecompress => gunzip(input)?,
            Step::GzipCompress => gzip(input)?,
            Step::JsonFormat | Step::JsonMinify => {
                let text = text()?;
                serde_json::from_str::<serde::de::IgnoredAny>(text.trim())
                    .map_err(|e| Fault::Said(e.to_string()))?;
                match self {
                    Step::JsonMinify => hs_core::fmt::minify_json(text),
                    _ => hs_core::fmt::pretty_json_with(text, "  "),
                }
                .ok_or(Fault::NotThat)?
                .into_bytes()
            }
            Step::XmlFormat => hs_core::fmt::pretty_xml_with(text()?, "  ")
                .ok_or(Fault::NotThat)?
                .into_bytes(),
            Step::SqlFormat => hs_core::fmt::pretty_sql(text()?, "  ", None).into_bytes(),
            Step::YamlToJson => yaml::yaml_to_json(text()?, Some("  "))
                .map_err(wrong)?
                .into_bytes(),
            Step::JsonToYaml => yaml::json_to_yaml(text()?).map_err(wrong)?.into_bytes(),
            Step::CsvToJson => {
                let text = text()?;
                let rows = delimited::parse(text, delimited::detect(text), true).map_err(wrong)?;
                delimited::to_json(&rows, &|n| format!("column{n}")).into_bytes()
            }
            Step::JwtClaims => {
                let token = jwt::decode(text()?).map_err(wrong)?;
                serde_json::to_vec_pretty(&token.payload).map_err(|e| Fault::Said(e.to_string()))?
            }
            Step::Sha256 => {
                crypto::hex_encode(&hash::digest(hash::Algo::Sha256, input)).into_bytes()
            }
        };
        match out.len() > MAX_BYTES {
            true => Err(Fault::TooLong),
            false => Ok(out),
        }
    }
}

fn gunzip(input: &[u8]) -> Result<Vec<u8>, Fault> {
    use std::io::Read;
    let mut out = Vec::new();
    // One past the limit, to know that there was more.
    flate2::read::MultiGzDecoder::new(input)
        .take(MAX_BYTES as u64 + 1)
        .read_to_end(&mut out)
        .map_err(|e| Fault::Said(e.to_string()))?;
    Ok(out)
}

fn gzip(input: &[u8]) -> Result<Vec<u8>, Fault> {
    use std::io::Write;
    let mut z = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
    z.write_all(input)
        .and_then(|()| z.finish())
        .map_err(|e| Fault::Said(e.to_string()))
}

/// Why a step did not work.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fault {
    /// It needs text and got bytes that are none.
    NotText,
    /// It is not in the form the step reads.
    NotThat,
    TooLong,
    /// In the tool's own words.
    Said(String),
}

impl Fault {
    fn text(&self, s: &Services) -> String {
        match self {
            Fault::NotText => s.t("dt-chain-not-text"),
            Fault::NotThat => s.t("dt-chain-not-that"),
            Fault::TooLong => s.t("dt-chain-too-long"),
            Fault::Said(e) => hs_core::fmt::sentence(e),
        }
    }
}

/// What a chain gave: the size after each step that worked, and the last
/// output, or the step that failed (from 0) and why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Outcome {
    pub sizes: Vec<usize>,
    pub end: Result<Vec<u8>, (usize, Fault)>,
}

/// Run `input` through `steps`, in order, up to the first that fails.
pub fn run(steps: &[Step], input: &[u8]) -> Outcome {
    let mut sizes = Vec::with_capacity(steps.len());
    let mut now = input.to_vec();
    for (i, step) in steps.iter().enumerate() {
        match step.run(&now) {
            Ok(out) => now = out,
            Err(why) => {
                return Outcome {
                    sizes,
                    end: Err((i, why)),
                };
            }
        }
        sizes.push(now.len());
    }
    Outcome {
        sizes,
        end: Ok(now),
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Chain {
    pub name: String,
    pub steps: Vec<Step>,
}

#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
struct File {
    schema: u32,
    chain: Vec<Chain>,
}

fn file_for(workspace: &std::path::Path) -> std::path::PathBuf {
    workspace.join("chains.toml")
}

/// The saved chains. No file is none; one that cannot be read is an error,
/// so that a save does not write over it.
pub fn load(workspace: &std::path::Path) -> Result<Vec<Chain>, String> {
    let path = file_for(workspace);
    if !path.exists() {
        return Ok(Vec::new());
    }
    let f = storage::read_toml::<File>(&path).map_err(|e| e.to_string())?;
    match f.schema <= SCHEMA {
        true => Ok(f.chain),
        false => Err(format!("chains.toml: schema {} is newer", f.schema)),
    }
}

fn save(workspace: &std::path::Path, chains: &[Chain]) -> Result<(), String> {
    let file = File {
        schema: SCHEMA,
        chain: chains.to_vec(),
    };
    storage::write_toml(&file_for(workspace), &file).map_err(|e| e.to_string())
}

type Slot = Arc<Mutex<Option<(u64, Shown)>>>;

/// An outcome as the page draws it.
struct Shown {
    sizes: Vec<usize>,
    /// The output, whether it is text (else hexadecimal), or the fault.
    end: Result<(String, bool), (usize, Fault)>,
}

/// What comes back with the tab: the steps, never what was run.
#[derive(Default, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub steps: Vec<Step>,
    pub name: String,
    #[serde(skip)]
    pub input: String,
    #[serde(skip)]
    saved: Vec<Chain>,
    #[serde(skip)]
    loaded: bool,
    #[serde(skip)]
    error: Option<String>,
    #[serde(skip)]
    confirm_delete: bool,
    /// A saved chain to take up once the file is read.
    #[serde(skip)]
    reveal: Option<String>,
    /// What `shown` was made from, and the run on its way.
    #[serde(skip)]
    key: u64,
    #[serde(skip)]
    shown: Option<Shown>,
    #[serde(skip)]
    running: Option<Slot>,
}

impl State {
    /// Take up the saved chain `name`, from the file read again.
    pub fn show(&mut self, name: &str) {
        self.reveal = Some(name.to_string());
        self.loaded = false;
    }

    /// Keep the result up with the steps and the input. The work is done on
    /// a worker, one at a time; what changed meanwhile is run after it.
    fn follow(&mut self, ctx: &egui::Context, s: &Services) {
        use std::hash::{Hash, Hasher};
        if let Some(slot) = &self.running {
            let Some((key, shown)) = slot.lock().take() else {
                return;
            };
            self.running = None;
            self.key = key;
            self.shown = Some(shown);
        }
        let mut h = std::collections::hash_map::DefaultHasher::new();
        (&self.steps, &self.input).hash(&mut h);
        let key = h.finish();
        if self.steps.is_empty() || self.input.is_empty() {
            self.shown = None;
            self.key = 0;
            return;
        }
        if self.shown.is_some() && self.key == key {
            return;
        }
        let slot = Slot::default();
        self.running = Some(slot.clone());
        let (steps, input, ctx) = (self.steps.clone(), self.input.clone(), ctx.clone());
        s.runtime.spawn_blocking(move || {
            let out = run(&steps, input.as_bytes());
            let end = out.end.map(|bytes| match String::from_utf8(bytes) {
                Ok(text) => (text, true),
                Err(e) => (crypto::hex_encode(e.as_bytes()), false),
            });
            let sizes = out.sizes;
            *slot.lock() = Some((key, Shown { sizes, end }));
            ctx.request_repaint();
        });
    }
}

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let dir = s.workspace.read().root().to_path_buf();
    if !st.loaded {
        st.loaded = true;
        match load(&dir) {
            Ok(list) => st.saved = list,
            Err(e) => st.error = Some(e),
        }
        if let Some(name) = st.reveal.take()
            && let Some(c) = st.saved.iter().find(|c| c.name == name)
        {
            (st.name, st.steps) = (c.name.clone(), c.steps.clone());
        }
    }
    util::page_title(ui, s, theme, "dt-chain", Some("dt-chain-sub"));
    form::section(ui, theme, &s.t("dt-chain-saved"), |ui| {
        saved_row(st, ui, s, theme, &dir);
    });
    form::section(ui, theme, &s.t("dt-chain-steps"), |ui| {
        steps(st, ui, s, theme);
    });
    ui.strong(s.t("dt-chain-input"));
    ui.add_space(form::ROW_GAP);
    util::input(ui, s, theme, &mut st.input, &s.t("dt-chain-input-hint"), 3);
    ui.add_space(form::ROW_GAP);
    st.follow(ui.ctx(), s);
    match &st.shown {
        None if st.running.is_some() => {
            ui.spinner();
        }
        None => form::hint(ui, theme, &s.t("dt-chain-empty")),
        Some(Shown { end: Ok(end), .. }) => {
            let label = s.t(match end.1 {
                true => "dt-chain-output",
                false => "dt-chain-output-hex",
            });
            util::output(ui, s, theme, &label, &end.0, 10);
        }
        Some(Shown {
            end: Err((at, why)),
            ..
        }) => {
            let name = st.steps.get(*at).map(|p| s.t(p.look().0));
            let text = s.i18n.t_args(
                "dt-chain-failed",
                &[
                    ("n", &(at + 1).to_string()),
                    ("step", &name.unwrap_or_default()),
                    ("why", &why.text(s)),
                ],
            );
            form::note(ui, theme, ph::WARNING, &text);
        }
    }
    delete_dialog(st, ui, s, theme, &dir);
}

/// The saved chains, and this one's name with Save and Delete.
fn saved_row(
    st: &mut State,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    dir: &std::path::Path,
) {
    let at = st.saved.iter().position(|c| c.name == st.name.trim());
    util::button_row(ui, |ui| {
        let mark = |i: usize| form::Mark::glyph(ph::LINK, Some(hs_ui::palette8::by_index(i)));
        let shown = at.map_or_else(|| s.t("dt-chain-pick"), |i| st.saved[i].name.clone());
        let combo =
            form::growing_combo(ui, egui::Id::new("dt-chain-saved")).width(form::FIELD_MIN_WIDTH);
        let mut pick = None;
        form::mark_combo(ui, combo, mark(at.unwrap_or(0)), shown, |ui| {
            if st.saved.is_empty() {
                form::hint(ui, theme, &s.t("dt-chain-none"));
            }
            for (i, c) in st.saved.iter().enumerate() {
                let mut now = at;
                if form::mark_selectable_value(ui, &mut now, Some(i), mark(i), &c.name).clicked() {
                    pick = Some(i);
                }
            }
        });
        if let Some(c) = pick.and_then(|i| st.saved.get(i)) {
            (st.name, st.steps) = (c.name.clone(), c.steps.clone());
        }
        form::text_field_width(ui, &mut st.name, &s.t("dt-chain-name"), 220.0);
        let name = st.name.trim().to_string();
        let can = !name.is_empty() && !st.steps.is_empty();
        if util::button_if(ui, theme, can, ph::FLOPPY_DISK, &s.t("save"))
            .tip(s.t("dt-chain-save-tip"))
            .clicked()
        {
            keep(st, dir, |list| {
                let chain = Chain {
                    name,
                    steps: Vec::new(),
                };
                match list.iter().position(|c| c.name == chain.name) {
                    Some(i) => i,
                    None => {
                        list.push(chain);
                        list.len() - 1
                    }
                }
            });
        }
        let delete = util::button_if(ui, theme, at.is_some(), hs_ui::icons::TRASH, &s.t("delete"));
        if delete.clicked() {
            st.confirm_delete = true;
        }
    });
    if let Some(e) = &st.error {
        ui.add_space(form::ROW_GAP);
        form::note(ui, theme, ph::WARNING, e);
    }
}

/// Write this tab's steps to the chain `place` names in the list as the file
/// has it now: another tab may have added one.
fn keep(st: &mut State, dir: &std::path::Path, place: impl FnOnce(&mut Vec<Chain>) -> usize) {
    let done = load(dir).and_then(|mut list| {
        let i = place(&mut list);
        list[i].steps = st.steps.clone();
        save(dir, &list).map(|()| list)
    });
    match done {
        Ok(list) => (st.saved, st.error) = (list, None),
        Err(e) => st.error = Some(e),
    }
}

fn delete_dialog(
    st: &mut State,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    dir: &std::path::Path,
) {
    if !st.confirm_delete {
        return;
    }
    let name = st.name.trim().to_string();
    match hs_ui::dialog::confirm(
        ui.ctx(),
        theme,
        "dt-chain-delete",
        &s.t("dt-chain-delete"),
        &s.i18n
            .t_args("dt-chain-delete-body", &[("name", name.as_str())]),
        &format!("{} {}", hs_ui::icons::TRASH, s.t("delete")),
        &s.t("cancel"),
        true,
    ) {
        DialogResult::Ok => {
            st.confirm_delete = false;
            let done = load(dir).and_then(|mut list| {
                list.retain(|c| c.name != name);
                save(dir, &list).map(|()| list)
            });
            match done {
                Ok(list) => (st.saved, st.error) = (list, None),
                Err(e) => st.error = Some(e),
            }
        }
        DialogResult::Cancel => st.confirm_delete = false,
        DialogResult::Open => {}
    }
}

/// The steps in order, each with what it gave, and one to add.
fn steps(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    if st.steps.is_empty() {
        form::hint(ui, theme, &s.t("dt-chain-no-steps"));
        ui.add_space(form::ROW_GAP);
    }
    let mut order = hs_ui::reorder::Reorder::new("dt-chain-steps");
    let mut remove = None;
    let (sizes, failed): (&[usize], _) = match &st.shown {
        Some(r) => (&r.sizes, r.end.as_ref().err().map(|(at, _)| *at)),
        None => (&[], None),
    };
    for (i, step) in st.steps.iter_mut().enumerate() {
        order.row(ui, i, |ui| {
            form::centred_row(ui, |ui| {
                ui.label(format!("{}.", i + 1));
                let shown = s.t(step.look().0);
                let combo = form::growing_combo(ui, egui::Id::new(("dt-chain-step", i)))
                    .width(form::FIELD_MIN_WIDTH);
                form::mark_combo(ui, combo, step.mark(), shown, |ui| {
                    for p in Step::ALL {
                        form::mark_selectable_value(ui, step, p, p.mark(), s.t(p.look().0));
                    }
                });
                if form::icon_button(ui, theme, hs_ui::icons::TRASH, 14.0, false)
                    .tip(s.t("dt-chain-remove"))
                    .clicked()
                {
                    remove = Some(i);
                }
                if failed == Some(i) {
                    ui.colored_label(theme.error, ph::WARNING);
                } else if let Some(n) = sizes.get(i) {
                    let size = s.i18n.t_args("dt-chain-bytes", &[("n", &n.to_string())]);
                    ui.label(egui::RichText::new(size).color(theme.text_muted));
                }
            });
        });
        ui.add_space(form::ROW_GAP);
    }
    if let Some((from, to)) = order.finish(ui, theme.accent) {
        hs_ui::reorder::move_item(&mut st.steps, from, to);
    }
    if let Some(i) = remove {
        st.steps.remove(i);
    }
    if form::button(ui, theme, ph::PLUS, &s.t("dt-chain-add")).clicked() {
        st.steps.push(Step::Base64Decode);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(o: &Outcome) -> &str {
        std::str::from_utf8(o.end.as_ref().unwrap()).unwrap()
    }

    #[test]
    fn base64_to_gzip_to_json() {
        let there = [Step::JsonMinify, Step::GzipCompress, Step::Base64Encode];
        let packed = run(&there, b"{ \"name\": \"Ada\", \"n\": 1.50 }");
        let back = [Step::Base64Decode, Step::GzipDecompress, Step::JsonFormat];
        let o = run(&back, packed.end.as_ref().unwrap());
        // The number is as it was written.
        assert_eq!(text(&o), "{\n  \"name\": \"Ada\",\n  \"n\": 1.50\n}");
        assert_eq!(o.sizes.len(), 3);
    }

    #[test]
    fn a_step_that_fails_names_itself_and_nothing_runs_after_it() {
        let steps = [Step::Base64Decode, Step::JsonFormat, Step::Sha256];
        let o = run(&steps, b"bm90IGpzb24=");
        let (at, why) = o.end.unwrap_err();
        assert_eq!((at, o.sizes.len()), (1, 1));
        assert!(matches!(why, Fault::Said(_)));
        // Bytes that are no text.
        let o = run(&[Step::HexDecode, Step::UrlDecode], b"ff00");
        assert_eq!(o.end, Err((1, Fault::NotText)));
        let o = run(&[Step::GzipDecompress], b"plain");
        assert_eq!(o.end.unwrap_err().0, 0);
    }

    #[test]
    fn a_small_gzip_cannot_fill_the_memory() {
        let bomb = gzip(&vec![0u8; MAX_BYTES + 10]).unwrap();
        assert!(bomb.len() < 100_000);
        let o = run(&[Step::GzipDecompress], &bomb);
        assert_eq!(o.end, Err((0, Fault::TooLong)));
    }

    #[test]
    fn every_step_takes_what_its_tool_takes() {
        for (step, input, output) in [
            (Step::Base64Encode, "hi", "aGk="),
            (Step::HexEncode, "hi", "6869"),
            (Step::HexDecode, "68 69", "hi"),
            (Step::UrlEncode, "a b&c", "a%20b%26c"),
            (Step::UrlDecode, "a+b%26c", "a b&c"),
            (Step::XmlFormat, "<a><b/></a>", "<a>\n  <b/>\n</a>"),
            (Step::JsonToYaml, "{\"a\": 1}", "a: 1"),
            (Step::JsonMinify, "[1, 2]", "[1,2]"),
        ] {
            let o = run(&[step], input.as_bytes());
            assert_eq!(text(&o).trim_end(), output, "{step:?}");
        }
        for (step, input, holds) in [
            (Step::YamlToJson, "a: 1", "\"a\": 1"),
            (Step::CsvToJson, "n,city\n1,Oslo", "\"city\": \"Oslo\""),
            (
                Step::JwtClaims,
                "eyJhbGciOiJub25lIn0.eyJzdWIiOiJhZGEifQ.",
                "\"sub\": \"ada\"",
            ),
            (Step::Sha256, "", "e3b0c44298fc1c14"),
            (Step::SqlFormat, "select a from b", "\n"),
        ] {
            let o = run(&[step], input.as_bytes());
            assert!(text(&o).contains(holds), "{step:?}: {}", text(&o));
        }
    }

    #[test]
    fn a_saved_chain_is_read_back_and_its_input_is_nowhere() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(load(dir.path()), Ok(Vec::new()));
        let mut st = State {
            steps: vec![Step::Base64Decode, Step::JwtClaims],
            name: "Token".into(),
            input: "secret-input".into(),
            ..Default::default()
        };
        keep(&mut st, dir.path(), |list| {
            list.push(Chain {
                name: "Token".into(),
                steps: Vec::new(),
            });
            0
        });
        assert_eq!(st.error, None);
        let back = load(dir.path()).unwrap();
        assert_eq!(back[0].steps, [Step::Base64Decode, Step::JwtClaims]);
        let file = std::fs::read_to_string(file_for(dir.path())).unwrap();
        assert!(file.contains("jwt-claims") && !file.contains("secret-input"));
        assert!(!serde_json::to_string(&st).unwrap().contains("secret-input"));
        // A file that cannot be read is not written over.
        std::fs::write(file_for(dir.path()), "chain = 3").unwrap();
        keep(&mut st, dir.path(), |_| 0);
        assert!(st.error.is_some());
        let file = std::fs::read_to_string(file_for(dir.path())).unwrap();
        assert_eq!(file, "chain = 3");
    }
}
