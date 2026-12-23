//! Diagram Generator: prompt -> semantic IR -> `DiagramDoc` -> preview.
//!
//! The AI is asked for the strict Archify-adapted IR (no pixels); the preview
//! is laid out by `hs-diagram` like the editor canvas. With no provider the
//! offline template is a real result, not an error.

use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::ai::{self, Message, Role};
use hs_core::tool::{Action, OpenRequest, ToastLevel, ToolContext};
use hs_diagram::export::{PngOptions, pdf, png};
use hs_diagram::model::{
    Arrow, DiagramDoc, DiagramKind, Edge, EdgeRoute, Node, NodeKind, Point, Style,
};
use hs_diagram::schema::{Ir, is_valid, validate};
use hs_diagram::{Rect, Scene, layout_approx};
use hs_ui::theme::Theme;
use parking_lot::Mutex;

use crate::diagram::sanitise;
use hs_ui::tip::TipExt;

const SYSTEM: &str = r#"You design HyperStack diagrams. Return ONLY one JSON object, no Markdown fences, no prose.
The object must use schema_version 1 and one of these shapes.

Workflow / flowchart:
{"schema_version":1,"diagram_type":"workflow","meta":{"title":"...","subtitle":""},
 "lanes":[{"id":"client","label":"Client"}],
 "nodes":[{"id":"browser","lane":"client","col":0,"type":"frontend","label":"Browser"}],
 "edges":[{"from":"browser","to":"api","label":"HTTPS","variant":"default","role":"main","route":"auto"}],
 "groups":[]}

Architecture:
{"schema_version":1,"diagram_type":"architecture","meta":{"title":"..."},
 "layout":{"mode":"grid","cols":4},
 "components":[{"id":"api","type":"backend","label":"API","row":0,"col":1}],
 "boundaries":[{"kind":"security-group","label":"VPC","wraps":["api"]}],
 "connections":[{"from":"web","to":"api","label":"HTTPS","route":"orthogonal-h"}]}

Rules: ids match ^[a-zA-Z][a-zA-Z0-9_-]*$ and are unique; every edge endpoint /
connection endpoint / boundary wrap exists; no empty labels; workflow lanes and
nodes are required, architecture components are required; 200 nodes/components
and 500 edges/connections maximum; never emit x/y, size, viewBox, HTML, brand,
views or any field outside the shapes above. Use "decision" for a decision,
"start"/"end" for terminators, "database" for a store, "queue" for a broker."#;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum GeneratorView {
    #[default]
    Preview,
    Source,
    Split,
}

pub struct GeneratorState {
    pub kind: DiagramKind,
    pub prompt: String,
    pub doc: Option<DiagramDoc>,
    pub status: Option<String>,
    pub error: Option<String>,
    running: Option<Running>,
    repair_sent: bool,
    provider_id: String,
    model: String,
    view: GeneratorView,
    zoom: f32,
    saved: Option<PathBuf>,
    /// The prompt pane is showing: a toolbar toggle hides it, as the
    /// Editor's project column (CR-0069).
    pub(crate) show_prompt: bool,
    /// An export being drawn and written off the UI thread (BUG-0099).
    exporting: Option<crate::Saving>,
    /// Export's file dialog, answered on a later frame (BUG-0098).
    export_ask: hs_core::file_dialog::FileAsk<ExportKind>,
}

struct Running {
    text: Arc<Mutex<String>>,
    done: Arc<Mutex<Option<Result<String, String>>>>,
    abort: tokio::task::AbortHandle,
}

impl Drop for GeneratorState {
    /// Closing the tab mid-request must stop the streaming task; otherwise
    /// it runs to completion, filling an orphaned buffer and requesting a
    /// repaint on every chunk for a tab that no longer exists.
    fn drop(&mut self) {
        if let Some(run) = self.running.take() {
            run.abort.abort();
        }
    }
}

impl Default for GeneratorState {
    fn default() -> Self {
        Self::new()
    }
}

impl GeneratorState {
    pub fn new() -> Self {
        Self {
            kind: DiagramKind::Flow,
            prompt: String::new(),
            doc: None,
            status: None,
            error: None,
            running: None,
            repair_sent: false,
            provider_id: String::new(),
            model: String::new(),
            view: GeneratorView::Preview,
            zoom: 0.0,
            saved: None,
            show_prompt: true,
            exporting: None,
            export_ask: Default::default(),
        }
    }

    pub fn take_saved(&mut self) -> Option<PathBuf> {
        self.saved.take()
    }

    pub fn busy(&self) -> bool {
        self.running.is_some()
    }

    /// The output of an `Open in Editor` request, for the parent tab.
    pub fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        // A show/hide toggle is the toolbar's first item (CR-0073).
        let theme = Theme::from_settings(&s.settings.read().appearance);
        hs_ui::toolbar::toggle(
            ui,
            &theme,
            &mut self.show_prompt,
            hs_ui::icons::ph::SIDEBAR_SIMPLE,
            &s.t("gfx-gen-prompt-pane"),
        )
        .tip(s.t("gfx-gen-prompt-pane-tip"));
        ui.separator();
        if ui
            .add_enabled(
                self.doc.is_some(),
                egui::Button::new(format!(
                    "{} {}",
                    hs_ui::icons::ph::PENCIL_SIMPLE,
                    s.t("gfx-gen-open-editor")
                )),
            )
            .clicked()
        {
            self.open_in_editor(cx);
        }
        ui.add_enabled(self.doc.is_some(), |ui: &mut egui::Ui| {
            ui.menu_button(
                format!("{} {}", hs_ui::icons::ph::EXPORT, s.t("gfx-gen-export")),
                |ui| {
                    if ui
                        .button(format!("{} PNG", hs_ui::icons::ph::FILE_PNG))
                        .clicked()
                    {
                        self.export(ExportKind::Png);
                        ui.close();
                    }
                    if ui
                        .button(format!("{} PDF", hs_ui::icons::ph::FILE_PDF))
                        .clicked()
                    {
                        self.export(ExportKind::Pdf);
                        ui.close();
                    }
                },
            )
            .response
        });
        if self.doc.is_some() {
            ui.separator();
            for (view, icon, key) in [
                (
                    GeneratorView::Preview,
                    hs_ui::icons::ph::EYE,
                    "gfx-view-preview",
                ),
                (
                    GeneratorView::Source,
                    hs_ui::icons::ph::CODE,
                    "gfx-view-source",
                ),
                (
                    GeneratorView::Split,
                    hs_ui::icons::ph::COLUMNS,
                    "gfx-view-split",
                ),
            ] {
                if hs_ui::form::selectable_label(
                    ui,
                    self.view == view,
                    format!("{} {}", icon, s.t(key)),
                )
                .clicked()
                {
                    self.view = view;
                }
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services.clone();
        self.poll(&s);
        if let Some((kind, path)) = self.export_ask.take_one() {
            self.export_to(cx, kind, path);
        }
        if let Some(done) = self.exporting.as_ref().and_then(|work| work.take()) {
            self.exporting = None;
            crate::say_saved(cx, done);
        }
        let prompt = egui::Panel::left("gfx-generator-prompt")
            .default_size(370.0)
            .size_range(300.0..=520.0)
            .resizable(true);
        // Hidden from the toolbar, as the Editor's column (CR-0069).
        let show_prompt = self.show_prompt;
        if show_prompt {
            prompt.show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("gfx-generator-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add_space(6.0);
                        ui.label(
                            egui::RichText::new(s.t("gfx-gen-title"))
                                .strong()
                                .size(15.0)
                                .color(theme.text),
                        );
                        ui.add_space(6.0);
                        hs_ui::form::centred_row(ui, |ui| {
                            ui.label(s.t("gfx-gen-type"));
                            egui::ComboBox::from_id_salt("gfx-gen-kind")
                                .selected_text(match self.kind {
                                    DiagramKind::Flow => s.t("gfx-diagram-flow-template"),
                                    DiagramKind::Architecture => {
                                        s.t("gfx-diagram-arch-template")
                                    }
                                    DiagramKind::Erd => s.t("gfx-diagram-erd-template"),
                                    DiagramKind::Sequence => {
                                        s.t("gfx-diagram-sequence-template")
                                    }
                                })
                                .show_ui(ui, |ui| {
                                    hs_ui::form::selectable_value(ui,
                                        &mut self.kind,
                                        DiagramKind::Flow,
                                        s.t("gfx-diagram-flow-template"),
                                    );
                                    hs_ui::form::selectable_value(ui,
                                        &mut self.kind,
                                        DiagramKind::Architecture,
                                        s.t("gfx-diagram-arch-template"),
                                    );
                                    hs_ui::form::selectable_value(ui,
                                        &mut self.kind,
                                        DiagramKind::Erd,
                                        s.t("gfx-diagram-erd-template"),
                                    );
                                    hs_ui::form::selectable_value(ui,
                                        &mut self.kind,
                                        DiagramKind::Sequence,
                                        s.t("gfx-diagram-sequence-template"),
                                    );
                                });
                        });
                        ui.add_space(4.0);
                        let providers = s.settings.read().ai.chat_providers();
                        hs_ui::form::centred_row(ui, |ui| {
                            ui.label(s.t("gfx-gen-provider"));
                            let current = providers.iter().find(|p| p.id == self.provider_id);
                            let selected_name = current
                                .map(|p| p.name.clone())
                                .unwrap_or_else(|| s.t("gfx-gen-provider-default"));
                            // The provider's mark leads the closed box and every
                            // row (CR-0081).
                            let mark = |p: &hs_core::settings::AiProvider| {
                                hs_ui::form::Mark::conn(
                                    hs_ui::icons::ai_provider_icon(p.kind, &p.base_url),
                                    theme,
                                )
                            };
                            let current_mark = current.map_or_else(
                                || hs_ui::form::Mark::glyph(hs_ui::icons::ph::SPARKLE, None),
                                mark,
                            );
                            let grown = hs_ui::form::growing_combo(ui, egui::Id::new("gfx-gen-provider"));
                            hs_ui::form::mark_combo(
                                ui,
                                grown,
                                current_mark,
                                selected_name,
                                |ui| {
                                    for p in &providers {
                                        if hs_ui::form::mark_selectable(
                                            ui,
                                            self.provider_id == p.id,
                                            mark(p),
                                            &p.name,
                                        )
                                        .clicked()
                                        {
                                            self.provider_id = p.id.clone();
                                            self.model = p.model.clone();
                                        }
                                    }
                                },
                            );
                            if providers.is_empty()
                                && ui
                                    .button(format!(
                                        "{} {}",
                                        hs_ui::icons::ph::GEAR,
                                        s.t("gfx-gen-set-provider")
                                    ))
                                    .clicked()
                            {
                                cx.actions.push(Action::RunCommand {
                                    id: "settings:ai".into(),
                                });
                            }
                        });
                        if !providers.is_empty() {
                            hs_ui::form::centred_row(ui, |ui| {
                                ui.label(s.t("gfx-gen-model"));
                                ui.add(
                                    hs_ui::form::line_edit(&mut self.model)
                                        .hint_text(s.t("gfx-gen-model-hint"))
                                        .desired_width(f32::INFINITY),
                                );
                            });
                        }
                        ui.add_space(4.0);
                        ui.add(
                            egui::TextEdit::multiline(&mut self.prompt)
                                .hint_text(s.t("gfx-gen-prompt-hint"))
                                .desired_rows(7)
                                .desired_width(f32::INFINITY),
                        );
                        ui.add_space(4.0);
                        ui.label(
                            egui::RichText::new(s.t("gfx-gen-examples"))
                                .small()
                                .color(theme.text_muted),
                        );
                        let examples = match self.kind {
                            DiagramKind::Flow => [
                                "Checkout flow: receive order, validate stock, charge card, reserve stock, send confirmation; on payment failure release the stock.",
                                "CI pipeline: checkout, build, test, scan, deploy to staging, approve, deploy to production.",
                                "Support triage: ticket arrives, classify, known issue? then reply with a runbook or escalate.",
                            ],
                            DiagramKind::Architecture => [
                                "A web app with browser, API, worker, Redis and PostgreSQL; group the API, worker and databases behind a private network.",
                                "Mobile client, CDN, API gateway, two services, a queue and a database, with the services inside a VPC.",
                                "Event-driven orders: web, order service, payment service, event bus and two databases.",
                            ],
                            DiagramKind::Erd => [
                                "Customers and orders: a customer has many orders; show the primary and foreign keys.",
                                "A blog: users, posts, comments and tags with their relationships.",
                                "Inventory: products, warehouses and stock levels.",
                            ],
                            DiagramKind::Sequence => [
                                "Client calls the API, the API reads the database and returns the order.",
                                "Login: client, auth service, user store and token store.",
                                "Payment: client, order service, payment provider and webhook.",
                            ],
                        };
                        for example in examples {
                            if ui
                                .add(egui::Button::new(
                                    egui::RichText::new(example).small(),
                                ))
                                .clicked()
                            {
                                self.prompt = example.to_string();
                            }
                        }
                        ui.add_space(6.0);
                        ui.horizontal_wrapped(|ui| {
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::ph::TREE_STRUCTURE,
                                    s.t("gfx-gen-offline")
                                ))
                                .tip(s.t("gfx-gen-offline-tip"))
                                .clicked()
                            {
                                self.offline(&s);
                            }
                            if ui
                                .button(format!(
                                    "{} {}",
                                    hs_ui::icons::ph::FILE_PLUS,
                                    s.t("gfx-gen-template")
                                ))
                                .clicked()
                            {
                                self.template(&s);
                            }
                            ui.menu_button(
                                format!("{} {}", hs_ui::icons::ph::SQUARES_FOUR, s.t("gfx-gen-templates")),
                                |ui| {
                                for (key, doc) in [
                                    ("gfx-tpl-ci", hs_diagram::template::ci_pipeline()),
                                    ("gfx-tpl-triage", hs_diagram::template::support_triage()),
                                    (
                                        "gfx-tpl-events",
                                        hs_diagram::template::event_architecture(),
                                    ),
                                    ("gfx-tpl-checkout", hs_diagram::template::flow()),
                                    (
                                        "gfx-tpl-services",
                                        hs_diagram::template::architecture(),
                                    ),
                                    ("gfx-tpl-orders", hs_diagram::template::erd()),
                                    ("gfx-tpl-sequence", hs_diagram::template::sequence()),
                                ] {
                                    let label = s.t(key);
                                    if ui
                                        .button(format!("{} {label}", hs_ui::icons::ph::FLOW_ARROW))
                                        .clicked()
                                    {
                                        self.doc = Some(doc);
                                        self.error = None;
                                        self.view = GeneratorView::Preview;
                                        self.status = Some(
                                            s.i18n.t_args("gfx-gen-loaded", &[("name", &label)]),
                                        );
                                        ui.close();
                                    }
                                }
                            });
                            if self.running.is_some() {
                                if ui
                                    .button(format!("{} {}", hs_ui::icons::ph::STOP, s.t("gfx-gen-stop")))
                                    .clicked()
                                {
                                    self.stop(&s);
                                }
                            } else if ui
                                .button(format!("{} {}", hs_ui::icons::ph::SPARKLE, s.t("gfx-gen-generate")))
                                .clicked()
                            {
                                self.start(&s);
                            }
                        });
                        ui.add_space(6.0);
                        if let Some(error) = &self.error {
                            ui.colored_label(theme.error, error);
                        }
                        if let Some(status) = &self.status {
                            ui.label(
                                egui::RichText::new(status)
                                    .small()
                                    .color(theme.text_muted),
                            );
                        }
                        if let Some(doc) = &self.doc {
                            ui.add_space(6.0);
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} · {} nodes · {} edges",
                                    doc.title,
                                    doc.nodes.len(),
                                    doc.edges.len()
                                ))
                                .small()
                                .color(theme.text_muted),
                            );
                        }
                        if self.doc.is_none() {
                            ui.add_space(8.0);
                            ui.label(
                                egui::RichText::new(s.t("gfx-gen-empty-hint"))
                                    .small()
                                    .color(theme.text_muted),
                            );
                        }
                    });
            });
        }

        if self.view == GeneratorView::Split {
            egui::Panel::right("gfx-generator-source")
                .default_size(420.0)
                .size_range(260.0..=760.0)
                .resizable(true)
                .show(ui, |ui| self.source_view(ui, &s, theme));
        }
        if self.view == GeneratorView::Source {
            self.source_view(ui, &s, theme);
            return;
        }
        let rect = ui.available_rect_before_wrap();
        let mut child = ui.new_child(egui::UiBuilder::new().max_rect(rect));
        child.set_clip_rect(rect);
        self.preview(&mut child, theme, &s);
    }

    fn source_view(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(s.t("gfx-source-json")).strong());
            if let Some(doc) = &self.doc
                && ui
                    .button(format!(
                        "{} {}",
                        hs_ui::icons::ph::COPY,
                        s.t("gfx-source-copy")
                    ))
                    .clicked()
            {
                ui.ctx().copy_text(hs_diagram::io::to_json(doc));
            }
        });
        ui.separator();
        let Some(doc) = &self.doc else {
            ui.label(
                egui::RichText::new(s.t("gfx-gen-source-empty"))
                    .small()
                    .color(theme.text_muted),
            );
            return;
        };
        let mut text = hs_diagram::io::to_json(doc);
        egui::ScrollArea::both()
            .id_salt("gfx-generator-source-scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut text)
                        .code_editor()
                        .desired_width(f32::INFINITY)
                        .interactive(false),
                );
            });
    }

    fn preview(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let Some(doc) = &self.doc else {
            ui.centered_and_justified(|ui| {
                ui.label(egui::RichText::new(s.t("gfx-gen-empty")).color(theme.text_muted));
            });
            return;
        };
        let scene: Scene = layout_approx(doc);
        let rect = ui.max_rect();
        let z = if self.zoom == 0.0 {
            ((rect.width() - 48.0) / scene.size.w.max(1.0))
                .min((rect.height() - 48.0) / scene.size.h.max(1.0))
                .clamp(0.1, 4.0)
        } else {
            self.zoom
        };
        let origin = rect.center() - egui::vec2(scene.size.w, scene.size.h) * (z / 2.0);
        let to_screen =
            |p: Point| -> egui::Pos2 { egui::pos2(origin.x + p.x * z, origin.y + p.y * z) };
        let srect = |r: Rect| -> egui::Rect {
            egui::Rect::from_min_max(
                to_screen(Point { x: r.x, y: r.y }),
                to_screen(Point {
                    x: r.right(),
                    y: r.bottom(),
                }),
            )
        };
        let painter = ui.painter_at(rect);
        painter.rect_filled(rect, 0.0, theme.panel_bg);
        crate::diagram::DiagramState::paint_scene(&painter, &scene, &to_screen, &srect, z, theme);
        painter.text(
            rect.left_bottom() + egui::vec2(12.0, -12.0),
            egui::Align2::LEFT_BOTTOM,
            format!("{:.0}%", z * 100.0),
            egui::FontId::proportional(11.0),
            theme.text_muted,
        );
    }

    fn poll(&mut self, s: &Services) {
        let Some(run) = &self.running else {
            return;
        };
        let done = run.done.lock().clone();
        let text = run.text.lock().clone();
        if let Some(result) = done {
            self.running = None;
            match result {
                Ok(text) => {
                    if let Some(reason) = self.apply(&text) {
                        self.repair(s, &text, &reason);
                    }
                }
                Err(e) => {
                    self.error = Some(e);
                    self.status = None;
                }
            }
        } else {
            self.status = Some(format!("Generating… {} characters", text.chars().count()));
        }
    }

    /// Parse and validate a reply. `Some(reason)` means it was rejected and
    /// the caller should try one repair round; the last good document stays.
    fn apply(&mut self, text: &str) -> Option<String> {
        let Some(json) = json_object(text) else {
            let reason = "the response contained no JSON object".to_string();
            self.error = Some(format!("The generated IR is invalid: {reason}"));
            return Some(reason);
        };
        match Ir::parse(json) {
            Ok(ir) => {
                let issues = validate(&ir);
                if !is_valid(&issues) {
                    let errors = issues
                        .iter()
                        .filter(|i| i.severity == hs_diagram::Severity::Error)
                        .take(6)
                        .map(|i| format!("{}: {} ({})", i.code, i.message, i.path))
                        .collect::<Vec<_>>()
                        .join("; ");
                    let reason = format!("validation failed: {errors}");
                    self.error = Some(format!("The generated IR is invalid: {reason}"));
                    return Some(reason);
                }
                self.doc = Some(hs_diagram::convert::convert(&ir));
                self.error = None;
                self.repair_sent = false;
                self.status =
                    Some("Generated; opening it in the editor keeps the geometry editable.".into());
                None
            }
            Err(e) => {
                self.error = Some(format!("The generated IR is invalid: {e}"));
                Some(e)
            }
        }
    }

    /// One repair round: hand the rejected output and the reason back to the
    /// model and ask for the corrected JSON only. A second failure is shown.
    fn repair(&mut self, s: &Services, rejected: &str, reason: &str) {
        if self.repair_sent {
            self.error = Some(format!(
                "The generated IR is still invalid after one repair: {reason}"
            ));
            self.status = None;
            return;
        }
        let Some((provider, cfg, key)) = self.provider(s) else {
            self.error = Some(s.t("gfx-gen-no-provider"));
            return;
        };
        self.repair_sent = true;
        let kind = match self.kind {
            DiagramKind::Flow | DiagramKind::Erd | DiagramKind::Sequence => "workflow",
            DiagramKind::Architecture => "architecture",
        };
        let msgs = vec![
            Message::new(Role::System, SYSTEM),
            Message::new(
                Role::User,
                format!("Diagram type: {kind}\n\n{}", self.prompt.trim()),
            ),
            Message::new(Role::Assistant, rejected.to_string()),
            Message::new(
                Role::User,
                format!(
                    "That output was rejected because {reason}. Reply with only the corrected JSON object, no fences and no prose."
                ),
            ),
        ];
        self.spawn_chat(s, cfg, key, msgs, provider.name);
        self.status = Some("Repairing the generated JSON…".into());
    }

    fn provider(
        &self,
        s: &Services,
    ) -> Option<(
        hs_core::settings::AiProvider,
        hs_core::ai::AiConfig,
        hs_core::ai::Credentials,
    )> {
        let provider = {
            let settings = s.settings.read();
            settings
                .ai
                .providers
                .iter()
                .find(|p| p.id == settings.ai.default_provider)
                .or_else(|| settings.ai.chosen())
                .cloned()
        }?;
        let key = s.ai_credentials(&provider).ok()?;
        let cfg = provider.config("");
        Some((provider, cfg, key))
    }

    fn spawn_chat(
        &mut self,
        s: &Services,
        cfg: hs_core::ai::AiConfig,
        key: hs_core::ai::Credentials,
        msgs: Vec<Message>,
        provider_name: String,
    ) {
        let text = Arc::new(Mutex::new(String::new()));
        let done = Arc::new(Mutex::new(None));
        let out_text = text.clone();
        let out_done = done.clone();
        let waker = s.runtime.waker();
        let repaint = waker.clone();
        let handle = s.runtime.spawn(async move {
            let http = ai::http_client();
            let sink = out_text.clone();
            let r = ai::chat(&http, &cfg, &key, &msgs, &mut move |t: &str| {
                sink.lock().push_str(t);
                repaint.request_repaint();
            })
            .await;
            *out_done.lock() = Some(r.map_err(|e| e.to_string()));
            waker.request_repaint();
        });
        self.running = Some(Running {
            text,
            done,
            abort: handle.abort_handle(),
        });
        self.status = Some(format!("Asking {provider_name}…"));
    }

    fn start(&mut self, s: &Services) {
        self.error = None;
        self.repair_sent = false;
        // A new prompt is a new request: never leave the previous diagram on
        // screen looking like the result. The old one comes back only if this
        // response is accepted.
        self.doc = None;
        self.view = GeneratorView::Preview;
        let prompt = self.prompt.trim().to_string();
        if prompt.is_empty() {
            self.error = Some(s.t("gfx-gen-need-prompt"));
            return;
        }
        let Some((provider, cfg, key)) = self.provider(s) else {
            let hint = s.t("gfx-gen-no-provider");
            self.template_with(s, &hint);
            return;
        };
        let msgs = vec![
            Message::new(Role::System, SYSTEM),
            Message::new(
                Role::User,
                format!(
                    "Diagram type: {}\n\n{}",
                    match self.kind {
                        DiagramKind::Flow | DiagramKind::Erd | DiagramKind::Sequence => "workflow",
                        DiagramKind::Architecture => "architecture",
                    },
                    prompt
                ),
            ),
        ];
        let text = Arc::new(Mutex::new(String::new()));
        let done = Arc::new(Mutex::new(None));
        let out_text = text.clone();
        let out_done = done.clone();
        let waker = s.runtime.waker();
        let repaint = waker.clone();
        let handle = s.runtime.spawn(async move {
            let http = ai::http_client();
            let sink = out_text.clone();
            let r = ai::chat(&http, &cfg, &key, &msgs, &mut move |t: &str| {
                sink.lock().push_str(t);
                repaint.request_repaint();
            })
            .await;
            *out_done.lock() = Some(r.map_err(|e| e.to_string()));
            waker.request_repaint();
        });
        self.running = Some(Running {
            text,
            done,
            abort: handle.abort_handle(),
        });
        self.status = Some(format!("Asking {}…", provider.name));
    }

    fn stop(&mut self, s: &Services) {
        if let Some(run) = &self.running {
            run.abort.abort();
        }
        self.running = None;
        self.status = Some(s.t("gfx-gen-stopped"));
    }

    /// The prompt is a list of steps, so an offline draft needs no provider:
    /// split it, make one node per step and chain them. Anything too short
    /// falls back to the selected template.
    fn offline(&mut self, s: &Services) {
        let doc = offline_doc(self.kind, &self.prompt);
        self.doc = Some(doc);
        self.error = None;
        self.view = GeneratorView::Preview;
        self.status = Some(s.t("gfx-gen-offline-used"));
    }

    fn template(&mut self, s: &Services) {
        let doc = match self.kind {
            DiagramKind::Flow => hs_diagram::template::flow(),
            DiagramKind::Architecture => hs_diagram::template::architecture(),
            DiagramKind::Erd => hs_diagram::template::erd(),
            DiagramKind::Sequence => hs_diagram::template::sequence(),
        };
        self.doc = Some(doc);
        self.error = None;
        self.status = Some(s.t("gfx-gen-template-used"));
    }

    fn template_with(&mut self, s: &Services, status: &str) {
        self.template(s);
        self.status = Some(status.into());
    }

    fn open_in_editor(&mut self, cx: &mut ToolContext) {
        let Some(doc) = &self.doc else {
            return;
        };
        let s = cx.services;
        let dir = s.paths.root().join("graphics").join("generated");
        if let Err(e) = std::fs::create_dir_all(&dir) {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        let base = sanitise(&doc.title);
        let mut path = dir.join(format!("{base}.hdiag"));
        let mut n = 2;
        while path.exists() {
            path = dir.join(format!("{base}-{n}.hdiag"));
            n += 1;
        }
        if let Err(e) = hs_diagram::io::save(&path, doc) {
            cx.toast(ToastLevel::Error, e);
            return;
        }
        self.saved = Some(path.clone());
        cx.open_new_tab(
            "graphics",
            Some(OpenRequest::File {
                uri: path.to_string_lossy().to_string(),
                line: None,
            }),
        );
    }

    fn export(&mut self, kind: ExportKind) {
        if self.exporting.is_some() {
            // One file on its way to disk at a time.
            return;
        }
        let Some(doc) = &self.doc else {
            return;
        };
        let stem = sanitise(&doc.title);
        let (filter, ext) = match kind {
            ExportKind::Png => ("PNG image", "png"),
            ExportKind::Pdf => ("PDF document", "pdf"),
        };
        self.export_ask.ask(kind, || {
            hs_core::file_dialog::Dialog::new()
                .add_filter(filter, &[ext])
                .set_file_name(format!("{stem}.{ext}"))
                .save_file()
        });
    }

    /// The export, once its place is picked (BUG-0098).
    fn export_to(&mut self, cx: &mut ToolContext, kind: ExportKind, path: PathBuf) {
        let Some(doc) = self.doc.clone() else {
            return;
        };
        // Laid out, drawn and written on the blocking pool (BUG-0099).
        crate::say_saving(cx, &path);
        self.exporting = Some(crate::write_off_thread(
            &cx.services.runtime,
            path,
            move || {
                let scene = layout_approx(&doc);
                match kind {
                    ExportKind::Png => png(
                        &scene,
                        &PngOptions {
                            scale: 2.0,
                            background: Some("#ffffff".into()),
                        },
                    ),
                    ExportKind::Pdf => pdf(&scene, Some("#ffffff")),
                }
            },
        ));
    }
}

#[derive(Clone, Copy)]
enum ExportKind {
    Png,
    Pdf,
}

fn json_object(text: &str) -> Option<&str> {
    let start = text.find('{')?;
    let end = text.rfind('}')?;
    (end > start).then_some(&text[start..=end])
}

fn offline_doc(kind: DiagramKind, prompt: &str) -> DiagramDoc {
    let cleaned = prompt
        .replace(" then ", ",")
        .replace("->", ",")
        .replace('→', ",");
    let parts: Vec<String> = cleaned
        .split([',', ';', '\n'])
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(|p| p.chars().take(48).collect::<String>())
        .collect();
    if parts.len() < 2 {
        return match kind {
            DiagramKind::Flow => hs_diagram::template::flow(),
            DiagramKind::Architecture => hs_diagram::template::architecture(),
            DiagramKind::Erd => hs_diagram::template::erd(),
            DiagramKind::Sequence => hs_diagram::template::sequence(),
        };
    }
    let mut doc = DiagramDoc::new(kind, "Offline draft");
    doc.subtitle = "Built locally from the prompt; no AI provider was used.".into();
    doc.auto_layout = true;
    for (i, part) in parts.iter().enumerate() {
        let (kind, label) = match kind {
            DiagramKind::Erd => (
                NodeKind::Container,
                format!("entity_{i}\nid UUID PK\n{part} TEXT"),
            ),
            DiagramKind::Sequence => (NodeKind::Backend, part.clone()),
            DiagramKind::Architecture => (NodeKind::Backend, part.clone()),
            DiagramKind::Flow if part.ends_with('?') => (NodeKind::Decision, part.clone()),
            DiagramKind::Flow if i == 0 => (NodeKind::StartEnd, part.clone()),
            DiagramKind::Flow if i + 1 == parts.len() => (NodeKind::StartEnd, part.clone()),
            DiagramKind::Flow => (NodeKind::Process, part.clone()),
        };
        doc.nodes.push(Node {
            id: format!("n{i}"),
            label,
            kind,
            x: 0.0,
            y: 0.0,
            w: 0.0,
            h: 0.0,
            style: Style::default(),
            erd: None,
        });
    }
    for i in 1..parts.len() {
        doc.edges.push(Edge {
            id: format!("e{i}"),
            from: format!("n{}", i - 1),
            to: format!("n{i}"),
            label: match kind {
                DiagramKind::Erd => "1 .. *".into(),
                DiagramKind::Sequence => "call".into(),
                _ => String::new(),
            },
            route: EdgeRoute::Orthogonal,
            arrow: Arrow::End,
            dashed: false,
            dotted: false,
            via: Vec::new(),
            style: Style::default(),
            label_at: None,
            cardinality: None,
        });
    }
    doc
}
#[cfg(test)]
mod tests {
    use super::*;

    const WORKFLOW: &str = r#"{
      "schema_version": 1,
      "diagram_type": "workflow",
      "meta": { "title": "Checkout" },
      "lanes": [{ "id": "client", "label": "Client" }],
      "nodes": [
        { "id": "browser", "lane": "client", "col": 0, "type": "frontend", "label": "Browser" },
        { "id": "api", "lane": "client", "col": 1, "type": "backend", "label": "API" }
      ],
      "edges": [{ "from": "browser", "to": "api", "label": "HTTPS" }],
      "groups": []
    }"#;

    #[test]
    fn json_object_strips_fences_and_prose() {
        assert_eq!(
            json_object("Here:\n```json\n{\"a\":1}\n```\nDone").unwrap(),
            "{\"a\":1}"
        );
        assert!(json_object("no object").is_none());
    }

    #[test]
    fn offline_draft_splits_the_prompt_into_steps() {
        let doc = offline_doc(
            DiagramKind::Flow,
            "checkout, build, test, scan, deploy to staging, approve, deploy to production",
        );
        assert_eq!(doc.nodes.len(), 7);
        assert_eq!(doc.edges.len(), 6);
        assert_eq!(doc.nodes[0].kind, NodeKind::StartEnd);
        assert_eq!(doc.nodes[6].kind, NodeKind::StartEnd);
    }

    #[test]
    fn apply_accepts_a_valid_workflow() {
        let mut state = GeneratorState::new();
        let _ = state.apply(WORKFLOW);
        let doc = state.doc.take().expect("a document");
        assert_eq!(doc.title, "Checkout");
        assert_eq!(doc.nodes.len(), 2);
        assert!(state.error.is_none());
    }

    #[test]
    fn apply_keeps_the_last_good_document_on_bad_output() {
        let mut state = GeneratorState::new();
        let _ = state.apply(WORKFLOW);
        let before = state.doc.clone();
        let _ = state.apply("not json");
        assert_eq!(state.doc, before);
        assert!(state.error.is_some());
    }
}
