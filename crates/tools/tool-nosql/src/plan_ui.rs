//! The plan of a query, drawn (docs/tools/nosql.md, *Explain*): how the
//! server finds the documents, the figures it counted, the steps as a tree,
//! and the server's own JSON beside them.

use hs_core::Services;
use hs_ui::dashboard::Stat;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;

use crate::plan::{Access, Node, Plan};
use crate::runner::Explained;

pub fn show(ui: &mut egui::Ui, theme: &Theme, s: &Services, e: &Explained) {
    let Some(plan) = &e.plan else {
        form::hint(ui, theme, &s.t("nosql-plan-unknown"));
        ui.add_space(form::ROW_GAP);
        json(ui, theme, s, &e.json);
        return;
    };
    // Across the pane: what matters most is never cut by the JSON beside it.
    access(ui, theme, s, plan);
    figures(ui, theme, s, plan);
    ui.add_space(form::PANE_GAP);
    egui::Panel::right(ui.id().with("nosql-plan-json"))
        .resizable(true)
        .default_size(420.0)
        .size_range(280.0..=900.0)
        .show(ui, |ui| json(ui, theme, s, &e.json));
    egui::ScrollArea::both()
        .id_salt("nosql-plan")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            form::subsection(ui, theme, &s.t("nosql-plan-steps"));
            node(ui, theme, s, &plan.root, egui::Id::new("nosql-plan-node"));
            if !plan.unused.is_empty() {
                form::subsection(ui, theme, &s.t("nosql-plan-unused"));
                for u in &plan.unused {
                    fact(ui, theme, &u.name, &u.reasons.join(", "));
                }
            }
        });
}

/// The line that matters most: an index, or every document.
fn access(ui: &mut egui::Ui, theme: &Theme, s: &Services, plan: &Plan) {
    let (icon, colour, text) = match &plan.access {
        Access::FullScan => (ph::WARNING, theme.warning, s.t("nosql-plan-scan")),
        Access::Index(names) => (
            ph::CHECK_CIRCLE,
            theme.success,
            s.i18n
                .t_args("nosql-plan-index", &[("name", &names.join(", "))]),
        ),
        Access::Unknown => (ph::INFO, theme.text_muted, s.t("nosql-plan-nothing")),
    };
    ui.label(egui::RichText::new(format!("{icon} {text}")).color(colour));
    ui.add_space(form::ROW_GAP);
}

fn figures(ui: &mut egui::Ui, theme: &Theme, s: &Services, plan: &Plan) {
    let shown: Vec<(&str, String, String)> = [
        (ph::ARROW_U_UP_LEFT, "nosql-plan-returned", plan.returned),
        (ph::FILE_MAGNIFYING_GLASS, "nosql-plan-docs", plan.docs),
        (ph::KEY, "nosql-plan-keys", plan.keys),
        (ph::TIMER, "nosql-plan-ms", plan.ms),
    ]
    .into_iter()
    .filter_map(|(icon, key, n)| Some((icon, n?.to_string(), s.t(key))))
    .collect();
    let stats: Vec<Stat> = shown
        .iter()
        .map(|(icon, value, label)| Stat {
            icon,
            value,
            label,
            picture: None,
        })
        .collect();
    hs_ui::dashboard::stats(ui, theme, &stats);
}

fn node(ui: &mut egui::Ui, theme: &Theme, s: &Services, n: &Node, id: egui::Id) {
    let mut title = match stage_words(&n.stage) {
        Some(key) => format!("{} ({})", s.t(key), n.stage),
        None => n.stage.clone(),
    };
    if !n.on.is_empty() {
        title = format!("{title} · {}", n.on);
    }
    for (key, count) in [
        ("nosql-plan-n-returned", n.returned),
        ("nosql-plan-n-docs", n.docs),
        ("nosql-plan-n-keys", n.keys),
        ("nosql-plan-n-ms", n.ms),
    ] {
        if let Some(count) = count {
            title = format!(
                "{title} · {}",
                s.i18n.t_args(key, &[("n", &count.to_string())])
            );
        }
    }
    let colour = if n.stage == "COLLSCAN" {
        theme.warning
    } else {
        theme.text
    };
    egui::CollapsingHeader::new(egui::RichText::new(title).color(colour))
        .id_salt(id)
        .default_open(true)
        .show(ui, |ui| {
            for (k, v) in &n.detail {
                fact(ui, theme, k, v);
            }
            for (i, c) in n.children.iter().enumerate() {
                node(ui, theme, s, c, id.with(i));
            }
        });
}

fn fact(ui: &mut egui::Ui, theme: &Theme, name: &str, value: &str) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(name).small().color(theme.text_muted));
        ui.label(egui::RichText::new(value).small().monospace());
    });
}

fn json(ui: &mut egui::Ui, theme: &Theme, s: &Services, text: &str) {
    form::centred_row(ui, |ui| {
        ui.label(egui::RichText::new(s.t("nosql-plan-json")).strong());
        if hs_ui::toolbar::btn(ui, theme, ph::COPY, &s.t("nosql-plan-copy")).clicked() {
            ui.ctx().copy_text(text.to_string());
        }
    });
    ui.add_space(form::PANE_GAP);
    form::scroll_well(ui, theme, "nosql-plan-json-text", None, |ui| {
        ui.add(egui::Label::new(egui::RichText::new(text).monospace()).extend());
    });
}

/// A step in plain words, for the ones a find's plan usually has.
fn stage_words(stage: &str) -> Option<&'static str> {
    Some(match stage {
        "COLLSCAN" | "_all_docs" => "nosql-stage-scan",
        "IXSCAN" | "EXPRESS_IXSCAN" | "index" => "nosql-stage-index",
        "IDHACK" | "CLUSTERED_IXSCAN" | "EXPRESS_CLUSTERED_IXSCAN" => "nosql-stage-id",
        "FETCH" => "nosql-stage-fetch",
        "SORT" | "SORT_KEY_GENERATOR" => "nosql-stage-sort",
        "SORT_MERGE" => "nosql-stage-merge",
        "LIMIT" => "nosql-stage-limit",
        "SKIP" => "nosql-stage-skip",
        "OR" | "SUBPLAN" => "nosql-stage-or",
        "PROJECTION_SIMPLE" | "PROJECTION_DEFAULT" | "PROJECTION_COVERED" => {
            "nosql-stage-projection"
        }
        "selector" => "nosql-stage-selector",
        "SHARD" => "nosql-stage-shard",
        "EOF" => "nosql-stage-nothing",
        _ => return None,
    })
}
