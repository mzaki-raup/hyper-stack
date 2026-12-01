//! Format (docs/tools/devtools.md, addendum 2026-12-01): prettify or
//! minify JSON, XML and SQL. The formatters are `hs_core::fmt`'s, shared
//! with the Database activity and the response viewers; this is the page.

use std::sync::Arc;

use hs_core::Services;
use hs_ui::form;
use hs_ui::theme::Theme;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::util;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Language {
    /// Tell from the text.
    #[default]
    Detect,
    Json,
    Xml,
    Sql,
}

impl Language {
    /// The name on the output and the download. Detect is resolved to one
    /// of the three before anything is named.
    fn name(self) -> &'static str {
        match self {
            Language::Detect | Language::Json => "JSON",
            Language::Xml => "XML",
            Language::Sql => "SQL",
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Verb {
    #[default]
    Prettify,
    Minify,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Indent {
    #[default]
    Two,
    Four,
    Tab,
}

impl Indent {
    fn step(self) -> &'static str {
        match self {
            Indent::Two => "  ",
            Indent::Four => "    ",
            Indent::Tab => "\t",
        }
    }
}

/// The case of SQL's keywords.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Hash, Serialize, Deserialize)]
pub enum Case {
    #[default]
    AsWritten,
    Upper,
    Lower,
}

/// Why a text could not be formatted.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Problem {
    /// Not JSON: the parser's own words, with the line and the column.
    Json(String),
    /// Not markup, or its tags do not nest.
    Xml,
}

/// The language a text looks like: markup when it starts with a tag, JSON
/// when it parses as JSON or starts like it, SQL otherwise.
pub fn detect(text: &str) -> Language {
    let t = text.trim_start_matches('\u{feff}').trim_start();
    if t.starts_with('<') {
        Language::Xml
    } else if t.starts_with('{')
        || t.starts_with('[')
        || serde_json::from_str::<serde::de::IgnoredAny>(t.trim_end()).is_ok()
    {
        // What starts like JSON and does not parse is broken JSON: saying
        // where is more use than laying it out as SQL.
        Language::Json
    } else {
        Language::Sql
    }
}

/// `text` prettified or minified as `language` (never Detect: resolve it
/// first). Only white space changes, except SQL's keyword case when asked.
pub fn format(
    text: &str,
    language: Language,
    verb: Verb,
    indent: Indent,
    case: Case,
) -> Result<String, Problem> {
    match language {
        Language::Json | Language::Detect => {
            if let Err(e) = serde_json::from_str::<serde::de::IgnoredAny>(text.trim()) {
                return Err(Problem::Json(e.to_string()));
            }
            let out = match verb {
                Verb::Prettify => hs_core::fmt::pretty_json_with(text, indent.step()),
                Verb::Minify => hs_core::fmt::minify_json(text),
            };
            out.ok_or_else(|| Problem::Json("not JSON".into()))
        }
        Language::Xml => match verb {
            Verb::Prettify => hs_core::fmt::pretty_xml_with(text, indent.step()),
            Verb::Minify => hs_core::fmt::minify_xml(text),
        }
        .ok_or(Problem::Xml),
        Language::Sql => Ok(match verb {
            Verb::Prettify => hs_core::fmt::pretty_sql(
                text,
                indent.step(),
                match case {
                    Case::AsWritten => None,
                    Case::Upper => Some(true),
                    Case::Lower => Some(false),
                },
            ),
            Verb::Minify => hs_core::fmt::minify_sql(text),
        }),
    }
}

/// What one input and its options give, worked out when they change and
/// not per frame: the language the text looks like (a parse), and the
/// formatted text.
#[derive(Default)]
struct Cache {
    /// The input the detection is of.
    input: u64,
    detected: Language,
    /// The input and the options the result is of.
    key: u64,
    result: Option<Result<String, Problem>>,
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
pub struct State {
    pub input: String,
    pub language: Language,
    pub verb: Verb,
    pub indent: Indent,
    pub case: Case,
    #[serde(skip)]
    cache: Arc<Mutex<Cache>>,
}

fn hash_of(value: impl std::hash::Hash) -> u64 {
    use std::hash::Hasher;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    value.hash(&mut hasher);
    hasher.finish()
}

pub fn ui(st: &mut State, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    util::page_title(ui, s, theme, "dt-format", Some("dt-format-sub"));
    form::section(ui, theme, &s.t("dt-input"), |ui| {
        util::input(
            ui,
            s,
            theme,
            &mut st.input,
            &s.t("dt-format-input-hint"),
            10,
        );
    });
    ui.add_space(8.0);
    let input = s.expand(&st.input).unwrap_or_else(|_| st.input.clone());
    let large = input.len() > util::MOST_INPUT;
    let cache = st.cache.clone();
    let mut cache = cache.lock();
    // What Detect resolves to decides which options apply; it is a parse,
    // so it is done when the text changes and not per frame.
    let input_hash = hash_of(&input);
    if cache.input != input_hash {
        cache.input = input_hash;
        cache.detected = if large {
            Language::Json
        } else {
            detect(&input)
        };
        cache.result = None;
    }
    let language = match st.language {
        Language::Detect => cache.detected,
        chosen => chosen,
    };
    form::section(ui, theme, &s.t("dt-gen-options"), |ui| {
        form::field_grid(ui, "dt-format-grid", |ui| {
            form::label(ui, &s.t("dt-format-language"));
            form::centred_row_wrapped(ui, |ui| {
                form::selectable_value(
                    ui,
                    &mut st.language,
                    Language::Detect,
                    s.t("dt-format-detect"),
                );
                for l in [Language::Json, Language::Xml, Language::Sql] {
                    form::selectable_value(ui, &mut st.language, l, l.name());
                }
            });
            ui.end_row();
            form::label(ui, &s.t("dt-format-action"));
            form::centred_row_wrapped(ui, |ui| {
                form::selectable_value(ui, &mut st.verb, Verb::Prettify, s.t("dt-format-prettify"));
                form::selectable_value(ui, &mut st.verb, Verb::Minify, s.t("dt-format-minify"));
            });
            ui.end_row();
            if st.verb == Verb::Prettify {
                form::label(ui, &s.t("dt-format-indent"));
                form::centred_row_wrapped(ui, |ui| {
                    for (indent, key) in [
                        (Indent::Two, "dt-indent-2"),
                        (Indent::Four, "dt-indent-4"),
                        (Indent::Tab, "dt-indent-tab"),
                    ] {
                        form::selectable_value(ui, &mut st.indent, indent, s.t(key));
                    }
                });
                ui.end_row();
                if language == Language::Sql {
                    form::label(ui, &s.t("dt-format-keywords"));
                    form::centred_row_wrapped(ui, |ui| {
                        for (case, key) in [
                            (Case::AsWritten, "dt-format-case-as-written"),
                            (Case::Upper, "dt-format-case-upper"),
                            (Case::Lower, "dt-format-case-lower"),
                        ] {
                            form::selectable_value(ui, &mut st.case, case, s.t(key));
                        }
                    });
                    ui.end_row();
                }
            }
        });
    });
    ui.add_space(8.0);
    form::section(ui, theme, &s.t("dt-output"), |ui| {
        if input.trim().is_empty() {
            form::hint(ui, theme, &s.t("dt-format-empty"));
            return;
        }
        if util::too_large(ui, s, theme, &input) {
            return;
        }
        let key = hash_of((input_hash, language, st.verb, st.indent, st.case));
        if cache.key != key || cache.result.is_none() {
            cache.key = key;
            cache.result = Some(format(&input, language, st.verb, st.indent, st.case));
        }
        if st.language == Language::Detect {
            form::hint(
                ui,
                theme,
                &s.i18n
                    .t_args("dt-format-detected", &[("language", language.name())]),
            );
            ui.add_space(form::ROW_GAP);
        }
        match &cache.result {
            Some(Ok(text)) => util::output(ui, s, theme, language.name(), text, 14),
            Some(Err(Problem::Json(e))) => util::error(
                ui,
                theme,
                &s.i18n.t_args("dt-format-not-json", &[("error", e)]),
            ),
            Some(Err(Problem::Xml)) => util::error(ui, theme, &s.t("dt-format-not-xml")),
            None => {}
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, language: Language, verb: Verb) -> Result<String, Problem> {
        format(text, language, verb, Indent::Two, Case::AsWritten)
    }

    #[test]
    fn the_language_is_told_from_the_text() {
        assert_eq!(detect("  {\"a\": 1}"), Language::Json);
        assert_eq!(detect("[1, 2]"), Language::Json);
        assert_eq!(detect("\"just a string\""), Language::Json);
        assert_eq!(detect("42"), Language::Json);
        assert_eq!(detect("<a><b/></a>"), Language::Xml);
        assert_eq!(detect("\u{feff}<?xml version=\"1.0\"?><a/>"), Language::Xml);
        assert_eq!(detect("select 1"), Language::Sql);
        assert_eq!(detect("-- a comment\nSELECT 1"), Language::Sql);
        // Broken JSON is still JSON, so that its error is the one shown.
        assert_eq!(detect("{\"a\": }"), Language::Json);
    }

    #[test]
    fn json_keeps_its_order_and_its_numbers_both_ways() {
        let text = "{ \"zeta\": 1.50, \"alpha\": [1e3, true] }";
        assert_eq!(
            run(text, Language::Json, Verb::Minify).unwrap(),
            r#"{"zeta":1.50,"alpha":[1e3,true]}"#
        );
        assert_eq!(
            run(text, Language::Json, Verb::Prettify).unwrap(),
            "{\n  \"zeta\": 1.50,\n  \"alpha\": [\n    1e3,\n    true\n  ]\n}"
        );
        let tabbed = format(
            text,
            Language::Json,
            Verb::Prettify,
            Indent::Tab,
            Case::AsWritten,
        );
        assert!(tabbed.unwrap().contains("\n\t\"zeta\""));
        let Err(Problem::Json(e)) = run("{\"a\": }", Language::Json, Verb::Prettify) else {
            panic!("broken JSON is an error");
        };
        assert!(e.contains("line 1 column"), "{e}");
    }

    #[test]
    fn xml_is_laid_out_and_packed_and_broken_xml_is_said() {
        let xml = "<a><b x=\"1\">two  words</b><c/></a>";
        assert_eq!(
            run(xml, Language::Xml, Verb::Prettify).unwrap(),
            "<a>\n  <b x=\"1\">two  words</b>\n  <c/>\n</a>"
        );
        let pretty = run(xml, Language::Xml, Verb::Prettify).unwrap();
        assert_eq!(run(&pretty, Language::Xml, Verb::Minify).unwrap(), xml);
        assert_eq!(
            run("<a><b></a>", Language::Xml, Verb::Prettify),
            Err(Problem::Xml)
        );
        assert_eq!(
            run("not markup", Language::Xml, Verb::Minify),
            Err(Problem::Xml)
        );
    }

    #[test]
    fn sql_takes_the_keyword_case_and_minifies_to_one_line() {
        let sql = "select id, 'a  b' from t -- note\nwhere id = 1";
        let upper = format(sql, Language::Sql, Verb::Prettify, Indent::Two, Case::Upper).unwrap();
        assert!(upper.starts_with("SELECT\n  id,"), "{upper}");
        assert!(
            upper.contains("'a  b'"),
            "a string is never touched: {upper}"
        );
        let lower = format(
            "SELECT 1",
            Language::Sql,
            Verb::Prettify,
            Indent::Two,
            Case::Lower,
        );
        assert!(lower.unwrap().starts_with("select"));
        assert_eq!(
            run(sql, Language::Sql, Verb::Minify).unwrap(),
            "select id, 'a  b' from t /* note */ where id = 1"
        );
    }
}
