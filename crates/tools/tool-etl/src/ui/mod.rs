//! The ETL activity's screens (docs/tools/etl.md §3): the dashboard on the
//! home tab, the saved Hop projects in the sidebar, and one tab per project
//! with its header band, toolbar, browse column and item page.

mod dashboard;
mod sidebar;
mod tab;

use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::jobs::JobId;
use hs_core::tool::{
    CommandDescriptor, OpenRequest, Tool, ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::icons::ph;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::project::{self, Walk};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "etl",
    title_key: "tool-etl",
    icon: ph::SHUFFLE,
    category: ToolCategory::Data,
    accepts: &[],
};

/// The mark every Hop project wears: its sidebar row, its tab and its
/// header band (owner, 2026-11-06).
pub(crate) fn mark() -> hs_ui::icons::ConnIcon {
    hs_ui::icons::conn_icon("hop", "")
}

/// What a request to open the project `id` carries, and what its tab
/// answers to, so the shell focuses the tab a project already has.
pub fn project_uri(id: &str) -> String {
    format!("etl://project/{id}")
}

pub struct EtlFactory;

impl ToolFactory for EtlFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        let mut tool = EtlTool {
            state,
            ..Default::default()
        };
        if tool.state.project_id.is_some() {
            tool.load(services);
        }
        Box::new(tool)
    }
}

/// What the workspace restores: which project, and whether its browse
/// column is shown. No credential exists to keep out of it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub project_id: Option<String>,
    pub browse: bool,
}

impl Default for State {
    fn default() -> Self {
        State {
            project_id: None,
            browse: true,
        }
    }
}

/// Where the project's walk stands.
#[derive(Default)]
pub(crate) enum Loaded {
    #[default]
    Idle,
    Walking(JobId),
    Ready(Box<Walk>),
    Failed(String),
}

/// A walk's answer, with the number of the walk it answers.
type Inbox = Arc<Mutex<Option<(u64, Result<Walk, String>)>>>;

#[derive(Default)]
pub struct EtlTool {
    state: State,
    name: String,
    root: PathBuf,
    env_id: Option<String>,
    /// The project is no longer in the list (deleted while its tab was open).
    missing: bool,
    loaded: Loaded,
    /// Bumped by every walk and cancel; an older walk's answer is dropped.
    walk_no: u64,
    inbox: Inbox,
    /// The sidebar's Delete, waiting for its confirmation: the project's id.
    confirm_delete: Option<String>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
}

impl EtlTool {
    /// Read the project's entry and walk its folder, as a Job that can be
    /// cancelled (§7). Refresh calls this again.
    fn load(&mut self, s: &Services) {
        self.cancel(s);
        let Some(id) = self.state.project_id.clone() else {
            return;
        };
        let entry = project::list(s).read().by_id(&id).cloned();
        let Some(entry) = entry else {
            self.missing = true;
            self.loaded = Loaded::Failed(s.t("etl-no-project"));
            return;
        };
        self.missing = false;
        self.name = entry.label();
        self.root = entry.root.clone();
        self.env_id = entry.environment.clone();
        self.walk_no += 1;
        let (no, root, inbox) = (self.walk_no, entry.root, self.inbox.clone());
        let handle = s.jobs.spawn(
            format!("Reading {}", self.name),
            "etl",
            move |h| async move {
                let token = h.cancel_token();
                let walked = tokio::task::spawn_blocking(move || {
                    project::walk(&root, &|| token.is_cancelled())
                })
                .await
                .unwrap_or_else(|e| Err(format!("The walk stopped unexpectedly: {e}")));
                let outcome = walked.as_ref().map(|_| ()).map_err(Clone::clone);
                *inbox.lock() = Some((no, walked));
                outcome
            },
        );
        self.loaded = Loaded::Walking(handle.id());
    }

    /// Stop a running walk: the Job is cancelled and its answer dropped.
    fn cancel(&mut self, s: &Services) {
        if let Loaded::Walking(id) = self.loaded {
            s.jobs.cancel(id);
            self.walk_no += 1;
            self.loaded = Loaded::Idle;
        }
    }

    /// Take what the walk delivered since the last frame.
    fn drain(&mut self) {
        let Some((no, result)) = self.inbox.lock().take() else {
            return;
        };
        if no != self.walk_no {
            return;
        }
        self.loaded = match result {
            Ok(walk) => {
                if let Some(id) = &self.state.project_id {
                    dashboard::FIGURES
                        .lock()
                        .insert(id.clone(), (walk.pipelines.len(), walk.workflows.len()));
                }
                Loaded::Ready(Box::new(walk))
            }
            Err(e) => Loaded::Failed(e),
        };
    }
}

impl Tool for EtlTool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    fn title(&self) -> std::borrow::Cow<'_, str> {
        if self.name.is_empty() {
            std::borrow::Cow::Borrowed("ETL")
        } else {
            std::borrow::Cow::Borrowed(&self.name)
        }
    }

    fn subtitle(&self) -> Option<String> {
        (!self.root.as_os_str().is_empty()).then(|| self.root.display().to_string())
    }

    fn current_uri(&self) -> Option<String> {
        self.state.project_id.as_deref().map(project_uri)
    }

    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.name.is_empty() {
            return None;
        }
        let mut h = mark()
            .header(self.name.clone())
            .plain("Apache Hop".to_string())
            .fact("Folder", self.root.display().to_string());
        if let Loaded::Ready(w) = &self.loaded {
            h = h
                .fact("Pipelines", w.pipelines.len().to_string())
                .fact("Workflows", w.workflows.len().to_string());
        }
        Some(h)
    }

    fn tab_icon(&self) -> Option<&'static str> {
        self.state
            .project_id
            .is_some()
            .then(|| hs_ui::icons::connection_icon("hop", ""))
    }

    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        mark().uri()
    }

    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        mark().brand()
    }

    fn draws_toolbar(&self) -> bool {
        true
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if !cx.is_home && self.state.project_id.is_some() {
            tab::toolbar(self, ui, cx);
        }
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        hs_ui::toolbar::hard_right(ui, |ui| {
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .on_hover_text(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("ETL");
            }
        });
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        self.assistant
            .last_answer()
            .map(|a| vec![hs_core::tool::Speakable::new("Assistant's last answer", a)])
            .unwrap_or_default()
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        tab::commands()
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        tab::run_command(self, id, cx)
    }

    fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
        // The list changed (Settings → ETL saved or deleted an entry): an
        // open tab follows its project's name, folder and environment.
        if let hs_core::events::Event::Custom { topic, .. } = ev
            && topic == project::CHANGED
            && let Some(id) = self.state.project_id.clone()
        {
            let entry = project::list(cx.services).read().by_id(&id).cloned();
            match entry {
                Some(e) if e.root != self.root => self.load(cx.services),
                Some(e) => {
                    self.name = e.label();
                    self.env_id = e.environment;
                }
                None => self.load(cx.services),
            }
        }
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or(serde_json::Value::Null)
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        let OpenRequest::File { uri, .. } = item else {
            return false;
        };
        let Some(id) = uri.strip_prefix("etl://project/") else {
            return false;
        };
        if self.state.project_id.as_deref() == Some(id) {
            return true;
        }
        self.state = State {
            project_id: Some(id.to_string()),
            ..Default::default()
        };
        self.load(cx.services);
        true
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        sidebar::show(self, ui, cx)
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if cx.is_home {
            dashboard::show(self, ui, cx);
            return;
        }
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        tab::body(self, &mut content, cx);
        tab::assistant_column(self, ui, assistant_rect, cx);
    }
}
