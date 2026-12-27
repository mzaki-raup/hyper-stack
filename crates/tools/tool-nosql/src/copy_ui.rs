//! The Copy To dialog (docs/tools/nosql.md §10): the connection and the
//! collection the documents go to, and what becomes of their fields.

use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::environments::Environments;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::EditColumn;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use serde_json::Value;

use crate::copy::{Change, FieldChange};
use crate::index_ui::Answer;
use crate::profile::NoSqlFields;
use crate::store::{ContainerRef, StoreKind, WriteMode};

/// The stores a collection can be copied to, and from.
const KINDS: [StoreKind; 2] = [StoreKind::Mongo, StoreKind::Couch];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
enum What {
    #[default]
    Mask,
    Drop,
    Rename,
}

#[derive(Debug, Clone, Default)]
struct Row {
    path: String,
    what: What,
    to: String,
}

#[derive(Clone)]
pub(crate) struct CopyForm {
    pub container: ContainerRef,
    /// The connection copied from, and the one copied to.
    from: String,
    to: String,
    database: String,
    name: String,
    /// Databases of the connection copied from: the ones that can be picked
    /// while the copy stays on it.
    databases: Vec<String>,
    /// Fields of the documents on screen.
    known: Vec<String>,
    rows: Vec<Row>,
    upsert: bool,
    /// The protected environment's name, typed to write to it.
    typed: String,
    /// Where a copy that stopped is to go on from, and the place it went to.
    left: Option<(Value, (String, ContainerRef))>,
    go_on: bool,
}

impl CopyForm {
    pub fn new(
        container: ContainerRef,
        from: String,
        databases: Vec<String>,
        known: Vec<String>,
    ) -> Self {
        Self {
            to: from.clone(),
            from,
            database: container.database.clone(),
            name: format!("{}_copy", container.name),
            container,
            databases,
            known,
            rows: Vec::new(),
            upsert: false,
            typed: String::new(),
            left: None,
            go_on: false,
        }
    }

    pub fn is_from(&self, conn: &str, c: &ContainerRef) -> bool {
        conn == self.from && self.container == *c
    }

    pub fn to_same_connection(&self) -> bool {
        self.to == self.from
    }

    /// The same copy after it stopped: it goes on after `last`.
    pub fn stopped_at(mut self, last: Value, target: ContainerRef) -> Self {
        self.left = Some((last, (self.to.clone(), target)));
        self.go_on = true;
        // Asked for again: another run is another write.
        self.typed.clear();
        self
    }

    pub fn profile(&self, s: &Services) -> Option<ConnectionProfile> {
        s.connections.read().by_id(&self.to).cloned()
    }

    pub fn target(&self, kind: StoreKind) -> ContainerRef {
        let name = self.name.trim();
        match kind {
            StoreKind::Couch => ContainerRef::new(name, name),
            _ => ContainerRef::new(self.database.trim(), name),
        }
    }

    pub fn mode(&self) -> WriteMode {
        if self.upsert {
            WriteMode::Upsert { key: "_id".into() }
        } else {
            WriteMode::Insert
        }
    }

    pub fn changes(&self) -> Vec<FieldChange> {
        self.rows
            .iter()
            .map(|r| FieldChange {
                path: r.path.trim().into(),
                change: match r.what {
                    What::Mask => Change::Mask,
                    What::Drop => Change::Drop,
                    What::Rename => Change::Rename(r.to.trim().into()),
                },
            })
            .collect()
    }

    /// The `_id` to go on after, while the copy still goes to that place.
    pub fn after(&self, kind: StoreKind) -> Option<Value> {
        self.resumable(kind).filter(|_| self.go_on).cloned()
    }

    fn resumable(&self, kind: StoreKind) -> Option<&Value> {
        let (last, (to, target)) = self.left.as_ref()?;
        (*to == self.to && *target == self.target(kind)).then_some(last)
    }

    /// Why this copy cannot run, in words; asked again when it is about to.
    pub fn problem(&self, s: &Services) -> Option<String> {
        let Some(p) = self.profile(s) else {
            return Some(s.t("nosql-copy-pick"));
        };
        let Some(kind) = kind_of(&p) else {
            return Some(s.t("nosql-copy-pick"));
        };
        if p.read_only {
            return Some(s.t("nosql-refused-read-only"));
        }
        let target = self.target(kind);
        if !crate::store::container_name_ok(kind, &target.name)
            || (kind == StoreKind::Mongo && target.database.is_empty())
        {
            return Some(s.t("nosql-import-target-bad"));
        }
        // Over itself, a masked field would be masked where it came from.
        if target == self.container && self.same_server(s, &p) {
            return Some(s.t("nosql-copy-itself"));
        }
        if let Some(problem) = self.rows.iter().find_map(|r| row_problem(r, kind)) {
            return Some(s.t(problem));
        }
        lock(&s.environments.read(), &p, &self.typed)
            .map(|env| s.i18n.t_args("nosql-copy-locked", &[("env", &env)]))
    }

    /// Two saved connections can be one server.
    fn same_server(&self, s: &Services, to: &ConnectionProfile) -> bool {
        if self.to_same_connection() {
            return true;
        }
        let from = s.connections.read().by_id(&self.from).cloned();
        from.is_some_and(|from| {
            let at = |p: &ConnectionProfile| {
                let f = NoSqlFields::from_table(&p.kind, &p.fields);
                (f.kind, f.uri, f.host.to_lowercase(), f.port, f.tunnel_ssh)
            };
            at(&from) == at(to)
        })
    }

    pub fn show(&mut self, ctx: &egui::Context, s: &Services, theme: &Theme) -> Answer {
        let mut answer = Answer::Open;
        egui::Modal::new(egui::Id::new("nosql-copy")).show(ctx, |ui| {
            ui.set_width(680.0);
            ui.heading(s.t("nosql-copy-title"));
            form::hint(
                ui,
                theme,
                &s.i18n.t_args(
                    "nosql-copy-hint",
                    &[("container", &self.container.display())],
                ),
            );
            ui.add_space(form::ROW_GAP);
            let room = (ctx.content_rect().height() - 220.0).max(160.0);
            egui::ScrollArea::vertical()
                .max_height(room)
                .show(ui, |ui| self.fields(ui, s, theme));
            let problem = self.problem(s);
            ui.add_space(form::ROW_GAP);
            // Always there, so the buttons do not move as the form fills.
            form::hint(ui, theme, problem.as_deref().unwrap_or(" "));
            ui.add_space(form::ROW_GAP);
            hs_ui::dialog::button_row(ui, |ui| {
                let label = format!("{} {}", ph::COPY, s.t("nosql-copy-run"));
                if ui
                    .add_enabled(problem.is_none(), |ui: &mut egui::Ui| {
                        form::primary_button(ui, theme, &label)
                    })
                    .clicked()
                {
                    answer = Answer::Create;
                }
                if form::button(ui, theme, ph::X, &s.t("cancel")).clicked() {
                    answer = Answer::Cancel;
                }
            });
        });
        answer
    }

    fn fields(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let profile = self.profile(s);
        let kind = profile.as_ref().and_then(kind_of);
        form::field_grid(ui, "nosql-copy-form", |ui| {
            form::label(ui, &s.t("nosql-copy-connection"));
            let fits = |p: &ConnectionProfile| kind_of(p).is_some();
            connection_combo(ui, s, theme, "nosql-copy-to", &mut self.to, &fits);
            ui.end_row();
            if kind != Some(StoreKind::Couch) {
                form::label(ui, &s.t("nosql-copy-database"));
                let known: &[String] = if self.to_same_connection() {
                    &self.databases
                } else {
                    &[]
                };
                form::pick_field(ui, theme, &mut self.database, known, "shop");
                ui.end_row();
            }
            form::label(ui, &s.t("nosql-import-target"));
            form::text_field(ui, &mut self.name, &self.container.name);
            ui.end_row();
            form::row_hint(ui, theme, &s.t("nosql-import-target-hint"));
            form::label(ui, &s.t("nosql-import-mode"));
            ui.horizontal(|ui| {
                ui.radio_value(&mut self.upsert, false, s.t("nosql-import-insert"));
                ui.add_space(form::OPTION_GAP);
                ui.radio_value(&mut self.upsert, true, s.t("nosql-import-upsert"));
            });
            ui.end_row();
            let hint = if self.upsert {
                "nosql-import-upsert-couch-hint"
            } else {
                "nosql-copy-insert-hint"
            };
            form::row_hint(ui, theme, &s.t(hint));
            // The target's environment, not the one this tab is in.
            let env = profile
                .as_ref()
                .and_then(|p| lock(&s.environments.read(), p, ""));
            if let Some(env) = env {
                form::label(ui, &s.t("nosql-copy-protected"));
                form::text_field(ui, &mut self.typed, &env);
                ui.end_row();
                let hint = s.i18n.t_args("nosql-copy-protected-hint", &[("env", &env)]);
                form::row_hint(ui, theme, &hint);
            }
        });
        if let Some(last) = kind.and_then(|k| self.resumable(k)) {
            let last = crate::export::plain(last);
            let last = last.as_str().map_or_else(|| last.to_string(), Into::into);
            ui.add_space(form::ROW_GAP);
            form::checkbox_with_description(
                ui,
                &mut self.go_on,
                &s.t("nosql-copy-go-on"),
                &s.i18n.t_args("nosql-copy-go-on-hint", &[("id", &last)]),
            );
        }
        ui.add_space(form::ROW_GAP);
        form::subsection(ui, theme, &s.t("nosql-copy-fields"));
        ui.add_space(form::ROW_GAP);
        form::hint(ui, theme, &s.t("nosql-copy-fields-hint"));
        ui.add_space(form::ROW_GAP);
        self.field_table(ui, s, theme);
        ui.add_space(form::ROW_GAP);
        if form::button(ui, theme, ph::PLUS_SQUARE, &s.t("nosql-copy-add-field")).clicked() {
            self.rows.push(Row::default());
        }
    }

    fn field_table(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        let names = [
            s.t("nosql-schema-field"),
            s.t("nosql-import-becomes"),
            s.t("nosql-copy-new-name"),
        ];
        let columns = [
            EditColumn::new(&names[0], 200.0),
            EditColumn::new(&names[1], 150.0),
            EditColumn::new(&names[2], 150.0),
            EditColumn::new("", 0.0),
        ];
        let (n, id, none) = (
            self.rows.len(),
            "nosql-copy-rows",
            s.t("nosql-copy-no-fields"),
        );
        let mut remove = None;
        hs_ui::table::edit_table(ui, theme, id, &columns, n, Some(&none), |ui, i, col| {
            let r = &mut self.rows[i];
            let w = ui.available_width() - 6.0;
            match col {
                0 => {
                    form::pick_field_width(ui, theme, &mut r.path, &self.known, "email", w);
                }
                1 => {
                    let combo = egui::ComboBox::from_id_salt((id, i)).width(w);
                    form::mark_combo(ui, combo, mark_of(r.what), s.t(word(r.what)), |ui| {
                        for k in [What::Mask, What::Drop, What::Rename] {
                            let text = s.t(word(k));
                            form::mark_selectable_value(ui, &mut r.what, k, mark_of(k), text);
                        }
                    });
                }
                2 if r.what == What::Rename => {
                    form::text_field_width(ui, &mut r.to, "", w);
                }
                2 => {}
                _ => {
                    if ui
                        .button(ph::TRASH)
                        .tip(s.t("nosql-copy-remove-field"))
                        .clicked()
                    {
                        remove = Some(i);
                    }
                }
            }
        });
        if let Some(i) = remove {
            self.rows.remove(i);
        }
    }
}

/// The protected environment of the connection copied to, until its name
/// is `typed`.
pub(crate) fn lock(envs: &Environments, p: &ConnectionProfile, typed: &str) -> Option<String> {
    envs.write_lock(p.environment.as_deref(), Some(typed.trim()))
        .map(str::to_string)
}

/// A saved connection to choose, of those that fit.
pub(crate) fn connection_combo(
    ui: &mut egui::Ui,
    s: &Services,
    theme: &Theme,
    id: &str,
    picked: &mut String,
    fits: &dyn Fn(&ConnectionProfile) -> bool,
) {
    let mark =
        |p: &ConnectionProfile| form::Mark::conn(hs_ui::icons::conn_icon(&p.kind, ""), theme);
    let combo = form::growing_combo(ui, egui::Id::new(id)).width(form::FIELD_MIN_WIDTH);
    let mut all: Vec<ConnectionProfile> = s
        .connections
        .read()
        .all()
        .iter()
        .filter(|p| fits(p))
        .cloned()
        .collect();
    all.sort_by(|a, b| (a.order, &a.name).cmp(&(b.order, &b.name)));
    let (shown, name) = match all.iter().find(|p| p.id == *picked) {
        Some(p) => (mark(p), p.name.clone()),
        None => (
            form::Mark::glyph(ph::PLUGS, None),
            s.t("nosql-copy-pick-one"),
        ),
    };
    form::mark_combo(ui, combo, shown, name, |ui| {
        for p in &all {
            form::mark_selectable_value(ui, picked, p.id.clone(), mark(p), &p.name);
        }
    });
}

/// The store of a saved connection that can be copied to.
pub(crate) fn kind_of(p: &ConnectionProfile) -> Option<StoreKind> {
    KINDS.into_iter().find(|k| k.connection_kind() == p.kind)
}

/// The `_id` is what a copy goes on from, and it stays as it is.
fn row_problem(r: &Row, to: StoreKind) -> Option<&'static str> {
    let (path, name) = (r.path.trim(), r.to.trim());
    if path.is_empty() {
        return Some("nosql-copy-field-empty");
    }
    if path == "_id" || path.starts_with("_id.") {
        return Some("nosql-copy-field-id");
    }
    let bad = name.is_empty()
        || name == "_id"
        || name.contains('.')
        || name.starts_with('$')
        || (to == StoreKind::Couch && !path.contains('.') && name.starts_with('_'));
    (r.what == What::Rename && bad).then_some("nosql-copy-field-name")
}

fn mark_of(w: What) -> form::Mark {
    let (glyph, place) = match w {
        What::Mask => (ph::MASK_HAPPY, 0),
        What::Drop => (ph::PROHIBIT, 6),
        What::Rename => (ph::TEXTBOX, 1),
    };
    form::Mark::glyph(glyph, Some(hs_ui::palette8::by_index(place)))
}

fn word(w: What) -> &'static str {
    match w {
        What::Mask => "nosql-copy-mask",
        What::Drop => "nosql-copy-drop",
        What::Rename => "nosql-copy-rename",
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn form() -> CopyForm {
        let c = ContainerRef::new("shop", "orders");
        CopyForm::new(c, "a".into(), Vec::new(), Vec::new())
    }

    #[test]
    fn a_copy_goes_on_only_where_it_was_going() {
        let f = form();
        let target = f.target(StoreKind::Mongo);
        let mut f = f.stopped_at(serde_json::json!("d9"), target);
        assert_eq!(f.after(StoreKind::Mongo), Some(serde_json::json!("d9")));
        f.name = "elsewhere".into();
        assert_eq!(f.after(StoreKind::Mongo), None);
        f.name = "orders_copy".into();
        f.to = "b".into();
        assert_eq!(f.after(StoreKind::Mongo), None);
    }

    #[test]
    fn a_protected_target_is_written_to_once_its_name_is_typed() {
        let dir = tempfile::tempdir().unwrap();
        let mut envs = Environments::load(dir.path());
        let prod = hs_core::environments::Environment {
            name: "Bench Prod".into(),
            protected: true,
            ..Default::default()
        };
        let mut p = ConnectionProfile {
            environment: Some(prod.id.clone()),
            ..Default::default()
        };
        envs.upsert(prod).unwrap();
        assert_eq!(lock(&envs, &p, "").as_deref(), Some("Bench Prod"));
        assert!(lock(&envs, &p, "bench prod").is_some());
        assert_eq!(lock(&envs, &p, " Bench Prod "), None);
        // The target's own environment, and no other.
        p.environment = None;
        assert_eq!(lock(&envs, &p, ""), None);
    }

    #[test]
    fn a_field_change_that_cannot_be_is_said() {
        let row = |path: &str, what, to: &str| Row {
            path: path.into(),
            what,
            to: to.into(),
        };
        let bad = |r: Row, k| row_problem(&r, k).is_some();
        assert!(bad(row("", What::Drop, ""), StoreKind::Mongo));
        assert!(bad(row("_id", What::Mask, ""), StoreKind::Mongo));
        assert!(bad(row("a", What::Rename, ""), StoreKind::Mongo));
        assert!(bad(row("a", What::Rename, "b.c"), StoreKind::Mongo));
        assert!(bad(row("a", What::Rename, "_b"), StoreKind::Couch));
        assert!(!bad(row("a", What::Rename, "_b"), StoreKind::Mongo));
        assert!(!bad(row("a.b", What::Mask, ""), StoreKind::Couch));
    }
}
