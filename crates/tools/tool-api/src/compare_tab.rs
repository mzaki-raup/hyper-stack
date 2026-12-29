//! The response panel's Compare tab (docs/tools/api-client.md §5,
//! FEAT-0238): the response beside the one before it, or beside a saved
//! example of the request.

use std::sync::Arc;

use hs_core::Services;
use hs_core::fielddiff::{MAX_BYTES, Side};
use hs_ui::diffview::DiffView;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;

use crate::model::{Example, Request};
use crate::send::Exchange;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum Against {
    #[default]
    Before,
    Example(usize),
}

/// The two last answers of the open request, in memory only.
#[derive(Default)]
pub(crate) struct Answers {
    before: Option<Arc<Side>>,
    now: Option<Arc<Side>>,
    /// The last answer as an example would hold it, its secrets masked the
    /// same way, so a masked value is not a difference.
    as_example: Option<Example>,
    /// Goes up with each answer.
    version: u64,
    against: Against,
    /// What the view shows: the answer, what it is beside, and that
    /// example as it was.
    of: Option<(u64, Against, Option<Example>)>,
    view: DiffView,
}

impl Answers {
    pub(crate) fn add(&mut self, s: &Services, ex: &Exchange) {
        self.before = self.now.take();
        self.now = Some(Arc::new(side(s, ex)));
        self.as_example = Example::of("", ex.status, &ex.headers, &ex.body);
        self.version += 1;
    }
}

fn side(s: &Services, ex: &Exchange) -> Side {
    let mut facts = vec![(
        s.t("api-compare-status"),
        format!("{} {}", ex.status, ex.status_text),
    )];
    facts.extend(ex.headers.iter().cloned());
    Side {
        facts,
        text: (ex.body.len() <= MAX_BYTES).then(|| match std::str::from_utf8(&ex.body) {
            Ok(t) => t.to_string(),
            Err(_) => {
                use std::hash::{Hash, Hasher};
                let mut h = std::hash::DefaultHasher::new();
                ex.body.hash(&mut h);
                format!("<{} B, {:016x}>", ex.body.len(), h.finish())
            }
        }),
    }
}

fn example_side(s: &Services, e: &Example, only: &Example) -> Side {
    let mut facts = vec![(s.t("api-compare-status"), e.status.to_string())];
    // An example keeps the headers that matter; the rest of the answer's
    // are no difference.
    facts.extend(
        e.headers
            .iter()
            .filter(|h| h.enabled)
            .filter(|h| {
                only.headers
                    .iter()
                    .any(|o| o.enabled && o.key.eq_ignore_ascii_case(&h.key))
            })
            .map(|h| (h.key.clone(), h.value.clone())),
    );
    Side {
        facts,
        text: Some(e.body.clone()),
    }
}

pub(crate) fn show(
    a: &mut Answers,
    request: &Request,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
) {
    if let Against::Example(i) = a.against
        && i >= request.examples.len()
    {
        a.against = Against::Before;
    }
    let name = |of: Against| match of {
        Against::Example(i) => request.examples[i].name.clone(),
        Against::Before => s.t("api-compare-before"),
    };
    let mark = |of: Against| match of {
        Against::Before => form::Mark::glyph(ph::CLOCK_COUNTER_CLOCKWISE, Some(theme.accent)),
        Against::Example(i) => {
            form::Mark::glyph(ph::BOOKMARK_SIMPLE, Some(hs_ui::palette8::by_index(i)))
        }
    };
    ui.add_space(form::PANE_GAP);
    form::centred_row_wrapped(ui, |ui| {
        hs_ui::toolbar::label(ui, s.t("api-compare-with"));
        let combo = form::growing_combo(ui, egui::Id::new("api-compare-with")).width(260.0);
        form::mark_combo(ui, combo, mark(a.against), name(a.against), |ui| {
            ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
            let examples = (0..request.examples.len()).map(Against::Example);
            for of in std::iter::once(Against::Before).chain(examples) {
                form::mark_selectable_value(ui, &mut a.against, of, mark(of), name(of));
            }
        });
    });
    ui.add_space(form::PANE_GAP);
    let example = match a.against {
        Against::Before => None,
        Against::Example(i) => Some(&request.examples[i]),
    };
    let stale =
        a.of.as_ref()
            .is_none_or(|(v, of, e)| *v != a.version || *of != a.against || e.as_ref() != example);
    if stale {
        a.of = Some((a.version, a.against, example.cloned()));
        a.view.clear();
        let names = (name(a.against), s.t("api-compare-now"));
        match (example, &a.as_example, &a.before, &a.now) {
            (Some(e), Some(now), ..) => {
                let (before, after) = (example_side(s, e, e), example_side(s, now, e));
                a.view.start(s, names, Arc::new(before), Arc::new(after));
            }
            (None, _, Some(before), Some(now)) => {
                a.view.start(s, names, before.clone(), now.clone());
            }
            _ => {}
        }
    }
    if a.view.is_empty() {
        let why = if example.is_some() {
            "api-compare-not-text"
        } else {
            "api-compare-none"
        };
        form::hint(ui, theme, &s.t(why));
        return;
    }
    a.view.show(ui, s, theme);
}
