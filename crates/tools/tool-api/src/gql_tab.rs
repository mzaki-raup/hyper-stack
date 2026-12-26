//! The Body tab of a GraphQL request (docs/tools/api-client.md, the
//! GraphQL addendum): the schema explorer beside the query and its
//! variables, and the job that asks the server for its schema.

use std::collections::HashMap;
use std::sync::{Arc, LazyLock};

use hs_core::Services;
use hs_core::jobs::JobId;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tree::{TreeNode, TreeState};
use parking_lot::Mutex;

use crate::ApiTool;
use crate::graphql::{Field, Kind, Schema, errors};

/// The schemas fetched since the app started, by environment and URL as
/// written, so every tab of an endpoint shows the one that was fetched.
static SCHEMAS: LazyLock<Mutex<HashMap<String, Arc<Schema>>>> = LazyLock::new(Default::default);

type Fetched = Arc<Mutex<Option<Result<(), String>>>>;

pub(crate) struct GqlView {
    pub show_schema: bool,
    filter: String,
    tree: TreeState,
    nodes: Vec<TreeNode>,
    /// What `nodes` were made of.
    built: Option<(Arc<Schema>, String)>,
    fetching: Option<(JobId, Fetched)>,
    error: Option<String>,
}

impl Default for GqlView {
    fn default() -> Self {
        Self {
            show_schema: true,
            filter: String::new(),
            tree: TreeState::default(),
            nodes: Vec::new(),
            built: None,
            fetching: None,
            error: None,
        }
    }
}

fn key(t: &ApiTool, s: &Services) -> String {
    let env = s.environments.read().active.clone().unwrap_or_default();
    format!("{env}|{}", t.request.url.trim())
}

impl ApiTool {
    /// Ask the open request's endpoint for its schema, as a Job.
    pub(crate) fn fetch_schema(&mut self, s: &Services) {
        if self.gql.fetching.is_some() {
            return;
        }
        self.gql.error = None;
        self.gql.show_schema = true;
        let scopes = self.scopes(s);
        let request = self.plan_request();
        let p = match self.plan(&request).prepare_introspection(s, &scopes) {
            Ok(p) => p,
            Err(e) => {
                self.gql.error = Some(e);
                return;
            }
        };
        let slot = Fetched::default();
        let out = slot.clone();
        let key = key(self, s);
        let i18n = s.i18n.clone();
        let waker = s.runtime.waker();
        let id = s
            .jobs
            .spawn(s.t("api-gql-fetch"), "api", move |h| async move {
                let token = h.cancel_token();
                let r = tokio::select! {
                    _ = token.cancelled() => Err(i18n.t("api-gql-cancelled")),
                    r = ask(&p, &i18n) => r,
                };
                let r = r.map(|schema| {
                    SCHEMAS.lock().insert(key, Arc::new(schema));
                });
                *out.lock() = Some(r.clone());
                waker.request_repaint();
                r
            })
            .id();
        self.gql.fetching = Some((id, slot));
    }
}

async fn ask(p: &crate::send::Prepared, i18n: &hs_core::i18n::I18n) -> Result<Schema, String> {
    let ex = crate::send::send_prepared(p, i18n).await?;
    let status = format!("{} {}", ex.status, ex.status_text);
    // A large schema is some megabytes of JSON.
    let (schema, said) = tokio::task::spawn_blocking(move || {
        let answer = serde_json::from_slice(&ex.body).unwrap_or_default();
        (Schema::read(&answer), errors(&answer))
    })
    .await
    .map_err(|e| e.to_string())?;
    schema.ok_or_else(|| {
        if said.is_empty() {
            i18n.t_args("api-gql-no-schema", &[("status", &status)])
        } else {
            i18n.t_args(
                "api-gql-no-schema-said",
                &[("status", &status), ("errors", &said.join("; "))],
            )
        }
    })
}

/// The glyph and colour of a kind of type.
fn kind_mark(kind: Kind) -> (&'static str, egui::Color32) {
    let (glyph, place) = match kind {
        Kind::Object => (ph::CUBE, 0),
        Kind::Interface => (ph::PLUGS_CONNECTED, 1),
        Kind::Union => (ph::INTERSECT, 2),
        Kind::Enum => (ph::LIST_BULLETS, 3),
        Kind::Input => (ph::TEXTBOX, 4),
        Kind::Scalar => (ph::HASH, 5),
    };
    (glyph, hs_ui::palette8::by_index(place))
}

/// `name: Type`, or the name alone where there is no type.
fn signature(f: &Field) -> String {
    let mut out = if f.ty.is_empty() {
        f.name.clone()
    } else {
        format!("{}: {}", f.name, f.ty)
    };
    if let Some(d) = &f.default {
        out.push_str(" = ");
        out.push_str(d);
    }
    out
}

fn nodes(schema: &Schema, filter: &str, muted: egui::Color32) -> Vec<TreeNode> {
    let leaf = |id: String, f: &Field| {
        let mut n = TreeNode::leaf(id, signature(f), ph::DOT_OUTLINE);
        n.tint = f.deprecated.is_some().then_some(muted);
        n
    };
    schema
        .matching(filter)
        .into_iter()
        .filter_map(|name| {
            let t = schema.types.get(name)?;
            let fields = t
                .fields
                .iter()
                .map(|f| {
                    let id = format!("{name}/{}", f.name);
                    if f.args.is_empty() {
                        return leaf(id, f);
                    }
                    let args = f
                        .args
                        .iter()
                        .map(|a| leaf(format!("{id}/{}", a.name), a))
                        .collect();
                    let mut n = TreeNode::branch(id, signature(f), ph::DOT_OUTLINE, args);
                    n.tint = f.deprecated.is_some().then_some(muted);
                    n
                })
                .collect();
            let (glyph, colour) = kind_mark(t.kind);
            // A scalar has nothing under it.
            let mut n = if t.fields.is_empty() {
                TreeNode::leaf(name, name, glyph)
            } else {
                TreeNode::branch(name, name, glyph, fields)
            };
            n.icon_tint = Some(colour);
            Some(n)
        })
        .collect()
}

/// The field or argument a tree id names; `None` for a type's.
fn field_at<'a>(schema: &'a Schema, id: &str) -> Option<&'a Field> {
    let mut parts = id.split('/');
    let t = schema.types.get(parts.next()?)?;
    let name = parts.next()?;
    let field = t.fields.iter().find(|f| f.name == name)?;
    match parts.next() {
        Some(arg) => field.args.iter().find(|a| a.name == arg),
        None => Some(field),
    }
}

/// The GraphQL body: its toolbar, the explorer, the query, the variables.
pub(crate) fn body(t: &mut ApiTool, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
    let done = t.gql.fetching.as_ref().and_then(|(_, f)| f.lock().take());
    if let Some(r) = done {
        t.gql.fetching = None;
        t.gql.error = r.err();
    }
    let schema = SCHEMAS.lock().get(&key(t, s)).cloned();
    let (mut fetch, mut cancel) = (false, None);
    form::centred_row_wrapped(ui, |ui| {
        hs_ui::toolbar::toggle(
            ui,
            theme,
            &mut t.gql.show_schema,
            ph::TREE_STRUCTURE,
            &s.t("api-gql-schema"),
        );
        if let Some((id, _)) = &t.gql.fetching {
            ui.spinner();
            if form::button(ui, theme, ph::X, &s.t("api-cancel")).clicked() {
                cancel = Some(*id);
            }
        } else {
            let label = if schema.is_some() {
                "api-gql-refresh"
            } else {
                "api-gql-fetch"
            };
            fetch = form::button(ui, theme, ph::ARROWS_CLOCKWISE, &s.t(label)).clicked();
        }
    });
    if fetch {
        t.fetch_schema(s);
    }
    if let Some(id) = cancel {
        s.jobs.cancel(id);
    }
    ui.add_space(form::PANE_GAP);
    // The height there is, with no floor: a panel sets its own clip area,
    // so one lower than this pane would be drawn over the response.
    let size = ui.available_size();
    ui.allocate_ui(size, |ui| {
        ui.set_min_size(size);
        if t.gql.show_schema {
            egui::Panel::left(ui.id().with("api-gql-schema"))
                .resizable(true)
                .default_size(340.0)
                .size_range(240.0..=(size.x - 320.0).max(240.0))
                .show(ui, |ui| {
                    explorer(&mut t.gql, ui, s, theme, schema.as_ref());
                });
        }
        egui::Panel::bottom(ui.id().with("api-gql-variables"))
            .resizable(true)
            .default_size(96.0)
            .size_range(70.0..=(size.y - 100.0).max(70.0))
            .show(ui, |ui| {
                ui.add_space(form::PANE_GAP);
                ui.label(s.t("api-gql-variables"));
                egui::ScrollArea::vertical()
                    .id_salt("api-gql-variables")
                    .auto_shrink([false, false])
                    // Less than egui's 64 px in a low pane, or the panel
                    // grows over what is above it.
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| {
                        let width = ui.available_width();
                        form::code_field_width(ui, &mut t.request.body.variables, 3, width);
                    });
            });
        t.body_view.show(ui, theme);
    });
    t.request.body.text = t.body_view.text();
}

fn explorer(
    v: &mut GqlView,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    schema: Option<&Arc<Schema>>,
) {
    if let Some(e) = &v.error {
        ui.add(egui::Label::new(egui::RichText::new(e).color(theme.error)).wrap());
        ui.add_space(form::ROW_GAP);
    }
    let Some(schema) = schema else {
        ui.set_min_height(ui.available_height());
        if v.error.is_none() {
            form::hint(ui, theme, &s.t("api-gql-empty"));
        }
        return;
    };
    ui.add(
        form::line_edit(&mut v.filter)
            .hint_text(s.t("api-gql-filter"))
            .desired_width(f32::INFINITY),
    );
    ui.add_space(form::ROW_GAP);
    let fresh = v
        .built
        .as_ref()
        .is_some_and(|(of, filter)| Arc::ptr_eq(of, schema) && *filter == v.filter);
    if !fresh {
        v.nodes = nodes(schema, &v.filter, theme.text_muted);
        v.built = Some((schema.clone(), v.filter.clone()));
    }
    if let Some(id) = v.tree.selected.clone() {
        let most = (ui.available_height() - 60.0).clamp(50.0, 240.0);
        egui::Panel::bottom(ui.id().with("api-gql-detail"))
            .resizable(true)
            .default_size(90.0)
            .size_range(50.0..=most)
            .show(ui, |ui| detail(v, ui, s, theme, schema, &id));
    }
    if v.nodes.is_empty() {
        form::hint(ui, theme, &s.t("api-gql-no-match"));
    }
    egui::ScrollArea::both()
        .id_salt("api-gql-tree")
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .show(ui, |ui| {
            let r = hs_ui::tree::show(ui, theme, &mut v.tree, &v.nodes);
            if let Some(id) = r.clicked {
                v.tree.selected = Some(id);
            }
        });
}

/// What the picked row is: its signature, why not to use it, its words,
/// and the way to its type.
fn detail(
    v: &mut GqlView,
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    schema: &Schema,
    id: &str,
) {
    ui.add_space(form::PANE_GAP);
    egui::ScrollArea::vertical()
        .id_salt("api-gql-detail")
        .auto_shrink([false, false])
        .min_scrolled_height(0.0)
        .show(ui, |ui| {
            let field = field_at(schema, id);
            let (title, words) = match (field, schema.types.get(id)) {
                (Some(f), _) => (signature(f), &f.description),
                (None, Some(t)) => (id.to_string(), &t.description),
                // Gone with a refresh.
                (None, None) => return,
            };
            ui.add(egui::Label::new(egui::RichText::new(title).strong()).wrap());
            if let Some(why) = field.and_then(|f| f.deprecated.as_ref()) {
                let text = s.i18n.t_args("api-gql-deprecated", &[("why", why)]);
                ui.colored_label(theme.warning, text.trim_end());
            }
            if !words.is_empty() {
                form::hint(ui, theme, words);
            }
            if let Some(f) = field.filter(|f| schema.types.contains_key(&f.named)) {
                ui.add_space(form::ROW_GAP);
                let label = s.i18n.t_args("api-gql-open-type", &[("name", &f.named)]);
                if form::button(ui, theme, ph::ARROW_RIGHT, &label).clicked() {
                    v.filter = f.named.clone();
                    v.tree.expanded.insert(f.named.clone());
                    v.tree.selected = Some(f.named.clone());
                }
            }
        });
}
