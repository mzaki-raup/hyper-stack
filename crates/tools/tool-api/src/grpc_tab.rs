//! The Message tab of a gRPC request (docs/tools/api-client.md §12): the
//! services beside the message, the job that reads them, and Call.

use std::sync::Arc;

use hs_core::Services;
use hs_core::file_dialog::{self, Dialog};
use hs_core::jobs::JobId;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tree::{TreeNode, TreeState};
use parking_lot::Mutex;
use prost_reflect::MethodDescriptor;

use crate::ApiTool;
use crate::grpc::{self, Api, Call};
use crate::model::BodyKind;
use crate::script::Scopes;

type Loaded = Arc<Mutex<Option<Result<(), String>>>>;

pub(crate) struct GrpcView {
    pub show_services: bool,
    filter: String,
    tree: TreeState,
    nodes: Vec<TreeNode>,
    /// What `nodes` were made of.
    built: Option<(Arc<Api>, String)>,
    loading: Option<(JobId, Loaded)>,
    error: Option<String>,
    /// The example message put in last: one that was not touched gives way
    /// to the next method's.
    filled: String,
}

impl Default for GrpcView {
    fn default() -> Self {
        Self {
            show_services: true,
            filter: String::new(),
            tree: TreeState::default(),
            nodes: Vec::new(),
            built: None,
            loading: None,
            error: None,
            filled: String::new(),
        }
    }
}

fn key(t: &ApiTool, s: &Services) -> String {
    let env = s.environments.read().active.clone().unwrap_or_default();
    grpc::key(&env, &t.request.url, &t.request.grpc)
}

impl ApiTool {
    /// Read the services the open request can call, as a Job.
    pub(crate) fn load_services(&mut self, s: &Services) {
        if self.grpc.loading.is_some() {
            return;
        }
        self.grpc.error = None;
        self.grpc.show_services = true;
        let g = self.request.grpc.clone();
        let mut p = None;
        if g.protos.is_empty() {
            let mut request = self.plan_request();
            // A variable the message lacks is no matter here.
            request.body.text.clear();
            match self.plan(&request).prepare_grpc(s, &self.scopes(s)) {
                Ok((prepared, _)) => p = Some(prepared),
                Err(e) => {
                    self.grpc.error = Some(e);
                    return;
                }
            }
        }
        let slot = Loaded::default();
        let out = slot.clone();
        let key = key(self, s);
        let i18n = s.i18n.clone();
        let waker = s.runtime.waker();
        let id = s
            .jobs
            .spawn(s.t("api-grpc-load"), "api", move |h| async move {
                let token = h.cancel_token();
                let r = tokio::select! {
                    _ = token.cancelled() => Err(i18n.t("api-grpc-load-cancelled")),
                    r = grpc::load(key, g, p.as_ref(), &i18n) => r.map(|_| ()),
                };
                *out.lock() = Some(r.clone());
                waker.request_repaint();
                r
            })
            .id();
        self.grpc.loading = Some((id, slot));
    }

    /// Make the open request's call.
    pub(crate) fn grpc_call(&mut self, s: &Services, scopes: &Scopes) {
        if self.ws.is_calling() {
            return;
        }
        self.request.method = crate::model::GRPC.into();
        let request = self.plan_request();
        match self.plan(&request).prepare_grpc(s, scopes) {
            Ok((prepared, message)) => {
                let call = Call {
                    prepared,
                    key: key(self, s),
                    grpc: request.grpc,
                    message,
                };
                self.ws.call(s, call);
            }
            Err(e) => self.ws.fail_call(e),
        }
    }

    /// The picked method, once its services are read.
    fn grpc_method(&self, s: &Services) -> Option<MethodDescriptor> {
        let g = &self.request.grpc;
        grpc::known(&key(self, s))?.method(&g.service, &g.method)
    }

    /// Put an example of the method's message in the editor.
    pub(crate) fn grpc_fill(&mut self, s: &Services) {
        if let Some(m) = self.grpc_method(s) {
            let text = grpc::skeleton(&m.input());
            self.body_view.set_text(&text, BodyKind::Json);
            self.grpc.filled = self.body_view.text();
            self.request.body.text = self.body_view.text();
        }
    }

    fn grpc_pick(&mut self, s: &Services, service: &str, method: &str) {
        self.request.grpc.service = service.to_string();
        self.request.grpc.method = method.to_string();
        let text = self.body_view.text();
        if text.trim().is_empty() || text == self.grpc.filled {
            self.grpc_fill(s);
        }
    }
}

/// The glyph and colour of a method, by what it answers with.
fn method_mark(m: &MethodDescriptor) -> (&'static str, egui::Color32) {
    if m.is_server_streaming() {
        (ph::WAVES, hs_ui::palette8::by_index(4))
    } else {
        (ph::ARROWS_LEFT_RIGHT, hs_ui::palette8::by_index(1))
    }
}

/// `GetOrderRequest → Order`, a stream named as one.
fn signature(m: &MethodDescriptor) -> String {
    let stream = |on: bool| if on { "stream " } else { "" };
    format!(
        "{}{} → {}{}",
        stream(m.is_client_streaming()),
        m.input().name(),
        stream(m.is_server_streaming()),
        m.output().name()
    )
}

fn nodes(api: &Api, filter: &str, muted: egui::Color32) -> Vec<TreeNode> {
    let filter = filter.trim().to_lowercase();
    api.services
        .iter()
        .filter_map(|service| {
            let name = service.full_name();
            let all = name.to_lowercase().contains(&filter);
            let methods: Vec<TreeNode> = service
                .methods()
                .filter(|m| all || m.name().to_lowercase().contains(&filter))
                .map(|m| {
                    let (glyph, colour) = method_mark(&m);
                    let id = format!("{name}/{}", m.name());
                    let mut n = TreeNode::leaf(id, m.name(), glyph);
                    // Beside the name where it fits, else on hover.
                    n.badge = Some(signature(&m));
                    n.icon_tint = Some(colour);
                    // One that cannot be called from here.
                    n.tint = m.is_client_streaming().then_some(muted);
                    n
                })
                .collect();
            if methods.is_empty() && !all {
                return None;
            }
            let mut n = TreeNode::branch(name, name, ph::CUBE, methods);
            n.icon_tint = Some(hs_ui::palette8::by_index(0));
            Some(n)
        })
        .collect()
}

/// The Message tab: what to call, the services, the message.
pub(crate) fn body(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let done = t.grpc.loading.as_ref().and_then(|(_, f)| f.lock().take());
    if let Some(r) = done {
        t.grpc.loading = None;
        t.grpc.error = r.err();
    }
    // The message is JSON, whatever the body was before.
    if t.request.body.kind != BodyKind::Json {
        t.request.body.kind = BodyKind::Json;
        let text = t.body_view.text();
        t.body_view.set_text(&text, BodyKind::Json);
    }
    let api = grpc::known(&key(t, s));
    toolbar(t, ui, s, theme, api.as_deref());
    ui.add_space(form::PANE_GAP);
    // As the GraphQL body does: the height there is, with no floor.
    let size = ui.available_size();
    ui.allocate_ui(size, |ui| {
        ui.set_min_size(size);
        if t.grpc.show_services {
            egui::Panel::left(ui.id().with("api-grpc-services"))
                .resizable(true)
                .default_size(400.0)
                .size_range(260.0..=(size.x - 320.0).max(260.0))
                .show(ui, |ui| explorer(t, ui, s, theme, api.as_ref()));
        }
        t.body_view.show(ui, theme);
    });
    t.request.body.text = t.body_view.text();
}

fn toolbar(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme, api: Option<&Api>) {
    let (mut load, mut cancel, mut fill) = (false, None, false);
    let mut picked = None;
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        hs_ui::toolbar::toggle(
            ui,
            theme,
            &mut t.grpc.show_services,
            ph::TREE_STRUCTURE,
            &s.t("api-grpc-services"),
        );
        let services: Vec<String> = api.map_or_else(Vec::new, |a| {
            let it = a.services.iter();
            it.map(|x| x.full_name().to_string()).collect()
        });
        let service = api.and_then(|a| a.service(&t.request.grpc.service));
        let methods: Vec<String> = service.map_or_else(Vec::new, |x| {
            x.methods().map(|m| m.name().to_string()).collect()
        });
        let g = &mut t.request.grpc;
        hs_ui::toolbar::label(ui, s.t("api-grpc-service"));
        let hint = "package.Service";
        if form::pick_field_width(ui, theme, &mut g.service, &services, hint, 240.0).changed()
            && let Some(first) = api
                .and_then(|a| a.service(&g.service))
                .and_then(|x| x.methods().next())
        {
            picked = Some((g.service.clone(), first.name().to_string()));
        }
        ui.add_space(form::BUTTON_GAP);
        hs_ui::toolbar::label(ui, s.t("api-grpc-method"));
        if form::pick_field_width(ui, theme, &mut g.method, &methods, "Method", 200.0).changed()
            && methods.contains(&g.method)
        {
            picked = Some((g.service.clone(), g.method.clone()));
        }
        ui.add_space(form::BUTTON_GAP);
        if let Some((id, _)) = &t.grpc.loading {
            ui.spinner();
            if form::button(ui, theme, ph::X, &s.t("api-cancel")).clicked() {
                cancel = Some(*id);
            }
        } else {
            let label = if api.is_some() {
                "api-grpc-reload"
            } else {
                "api-grpc-load"
            };
            load = form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t(label)).clicked();
        }
        ui.add_space(form::BUTTON_GAP);
        let known = methods.contains(&t.request.grpc.method);
        fill = ui
            .add_enabled(known, |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::BRACKETS_CURLY, &s.t("api-grpc-fill"))
            })
            .on_hover_text(s.t("api-grpc-fill-tip"))
            .clicked();
    });
    if let Some((service, method)) = picked {
        t.grpc_pick(s, &service, &method);
    }
    if load {
        t.load_services(s);
    }
    if let Some(id) = cancel {
        s.jobs.cancel(id);
    }
    if fill {
        t.grpc_fill(s);
    }
}

fn explorer(
    t: &mut ApiTool,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    api: Option<&Arc<Api>>,
) {
    if files(t, ui, s, theme) {
        t.load_services(s);
    }
    let v = &mut t.grpc;
    if let Some(e) = &v.error {
        ui.add(egui::Label::new(egui::RichText::new(e).color(theme.error)).wrap());
        ui.add_space(form::ROW_GAP);
    }
    let Some(api) = api else {
        ui.set_min_height(ui.available_height());
        if v.error.is_none() {
            form::hint(ui, theme, &s.t("api-grpc-no-services"));
        }
        return;
    };
    ui.add(
        form::line_edit(&mut v.filter)
            .hint_text(s.t("api-grpc-filter"))
            .desired_width(f32::INFINITY),
    );
    ui.add_space(form::ROW_GAP);
    let fresh = v
        .built
        .as_ref()
        .is_some_and(|(of, filter)| Arc::ptr_eq(of, api) && *filter == v.filter);
    if !fresh {
        v.nodes = nodes(api, &v.filter, theme.text_muted);
        // A few services are shown open, and so is what a filter found.
        if api.services.len() <= 3 || !v.filter.trim().is_empty() {
            let ids = v.nodes.iter().map(|n| n.id.clone());
            v.tree.expanded.extend(ids);
        }
        v.built = Some((api.clone(), v.filter.clone()));
    }
    if v.nodes.is_empty() {
        let empty = if api.services.is_empty() {
            "api-grpc-none"
        } else {
            "api-grpc-no-match"
        };
        form::hint(ui, theme, &s.t(empty));
    }
    let g = &t.request.grpc;
    v.tree.selected = Some(format!("{}/{}", g.service, g.method));
    let clicked = egui::ScrollArea::both()
        .id_salt("api-grpc-tree")
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .show(ui, |ui| hs_ui::tree::show(ui, theme, &mut v.tree, &v.nodes))
        .inner
        .clicked;
    if let Some((service, method)) = clicked.as_deref().and_then(|id| id.split_once('/')) {
        t.grpc_pick(s, service, method);
    }
}

/// The `.proto` files and import folders; says whether they changed.
fn files(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) -> bool {
    let g = &mut t.request.grpc;
    let before = (g.protos.len(), g.imports.len());
    let (mut file, mut folder) = (false, false);
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        file = form::button(ui, theme, ph::FILE_PLUS, &s.t("api-grpc-add-proto")).clicked();
        ui.add_space(form::BUTTON_GAP);
        folder = ui
            .add_enabled(!g.protos.is_empty(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::FOLDER_PLUS, &s.t("api-grpc-add-import"))
            })
            .on_hover_text(s.t("api-grpc-add-import-tip"))
            .clicked();
    });
    if let Some(p) = file_dialog::one("api-grpc-proto", file, || {
        Dialog::new()
            .add_filter("Protocol Buffers", &["proto"])
            .pick_file()
    }) {
        let p = p.display().to_string();
        if !g.protos.contains(&p) {
            g.protos.push(p);
        }
    }
    if let Some(p) = file_dialog::one("api-grpc-import", folder, || Dialog::new().pick_folder()) {
        let p = p.display().to_string();
        if !g.imports.contains(&p) {
            g.imports.push(p);
        }
    }
    ui.add_space(form::ROW_GAP);
    if g.protos.is_empty() {
        form::hint(ui, theme, &s.t("api-grpc-reflection-hint"));
        ui.add_space(form::ROW_GAP);
    }
    let remove = s.t("remove");
    for (list, glyph) in [(&mut g.protos, ph::FILE_CODE), (&mut g.imports, ph::FOLDER)] {
        let mut gone = None;
        for (i, path) in list.iter().enumerate() {
            form::centred_row(ui, |ui| {
                if form::icon_button(ui, theme, ph::TRASH, 14.0, false)
                    .on_hover_text(&remove)
                    .clicked()
                {
                    gone = Some(i);
                }
                ui.colored_label(crate::ACTIVITY_COLOUR, glyph);
                let name = std::path::Path::new(path)
                    .file_name()
                    .map_or_else(|| path.clone(), |n| n.to_string_lossy().into_owned());
                ui.add(egui::Label::new(name).truncate())
                    .on_hover_text(path);
            });
        }
        if let Some(i) = gone {
            list.remove(i);
        }
    }
    if !g.protos.is_empty() {
        ui.add_space(form::ROW_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
    }
    // Without files the server is asked, which waits for Load Services.
    before != (g.protos.len(), g.imports.len()) && !g.protos.is_empty()
}
