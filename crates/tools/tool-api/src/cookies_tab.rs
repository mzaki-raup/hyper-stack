//! The Cookies tab (docs/tools/api-client.md, the cookie addendum): the
//! active environment's jar as a table, with Remove and Clear.

use hs_core::runtime::Offload;
use hs_core::tool::{ToastLevel, ToolContext};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;

use crate::ApiTool;
use crate::cookies::{CookieRow, JarError, JarId};

/// What covers a value until Show Values is pressed.
const COVERED: &str = "••••••••";

/// What the Cookies tab keeps between frames.
#[derive(Default)]
pub(crate) struct CookiesView {
    table: TableState,
    show_values: bool,
    /// The jar's rows and their cells, and what they were made from: the
    /// jar, its version, and whether values are shown.
    shown: Option<(JarId, u64, bool)>,
    rows: Vec<CookieRow>,
    cells: Vec<Vec<String>>,
    /// The stored jar being read off the UI thread, and whose it is.
    loading: Option<(JarId, Offload<Result<(), String>>)>,
    /// The cookie Remove was asked for, until the confirmation answers.
    confirm_remove: Option<CookieRow>,
    confirm_clear: bool,
}

/// When a cookie ends, in the local time zone.
fn expires_text(at: Option<i64>, session: &str) -> String {
    match at.and_then(|secs| chrono::DateTime::from_timestamp(secs, 0)) {
        Some(at) => at
            .with_timezone(&chrono::Local)
            .format("%Y-%m-%d %H:%M")
            .to_string(),
        None => session.to_string(),
    }
}

fn cells(rows: &[CookieRow], show_values: bool, session: &str) -> Vec<Vec<String>> {
    rows.iter()
        .map(|r| {
            let mut flags = Vec::new();
            if r.secure {
                flags.push("Secure");
            }
            if r.http_only {
                flags.push("HttpOnly");
            }
            vec![
                r.domain.clone(),
                r.name.clone(),
                if show_values {
                    r.value.clone()
                } else {
                    COVERED.to_string()
                },
                r.path.clone(),
                expires_text(r.expires, session),
                flags.join(", "),
            ]
        })
        .collect()
}

pub(crate) fn show(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    form::pane(ui, |ui| body(t, ui, cx, theme));
}

fn body(t: &mut ApiTool, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
    let s = cx.services;
    let jar = crate::cookies::active(s).0;
    let v = &mut t.cookies;
    form::page_title_marked(
        ui,
        theme,
        form::Mark::glyph(ph::COOKIE, Some(crate::ACTIVITY_COLOUR)).sized(26.0),
        &s.t("api-cookies"),
        Some(&s.t("api-cookies-hint")),
    );

    // What is stored of the jar, read once and off the UI thread; what
    // the session set while the vault was locked is stored with it.
    let locked = s.secrets.is_locked();
    if let Some((id, reading)) = &v.loading {
        if let Some(read) = reading.take() {
            if let Err(e) = read {
                cx.toast(ToastLevel::Error, e);
            }
            v.loading = None;
        } else if id != jar.id() {
            v.loading = None;
        }
    }
    if v.loading.is_none() && !jar.is_loaded() && !locked {
        let reader = jar.clone();
        v.loading = Some((
            jar.id().clone(),
            s.runtime
                .offload(move || reader.load().and_then(|()| reader.flush())),
        ));
    }

    let key = (jar.id().clone(), jar.version(), v.show_values);
    if v.shown.as_ref() != Some(&key) {
        v.rows = jar.rows();
        v.cells = cells(&v.rows, v.show_values, &s.t("api-cookies-session"));
        if v.shown.as_ref().map(|k| &k.0) != Some(&key.0) {
            v.table = TableState::default();
        }
        v.table.selected = v.table.selected.filter(|i| *i < v.rows.len());
        v.shown = Some(key);
    }

    let environment = s
        .environments
        .read()
        .active_env()
        .map(|e| e.name.clone())
        .unwrap_or_else(|| s.t("api-cookies-no-environment"));
    let picked = v.table.selected.and_then(|i| v.rows.get(i).cloned());
    form::centred_row_wrapped(ui, |ui| {
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
        if ui
            .add_enabled(picked.is_some(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::TRASH, &s.t("remove"))
            })
            .clicked()
        {
            v.confirm_remove = picked.clone();
        }
        ui.add_space(form::BUTTON_GAP);
        if ui
            .add_enabled(!v.rows.is_empty(), |ui: &mut egui::Ui| {
                form::button(ui, theme, ph::BROOM, &s.t("api-cookies-clear"))
            })
            .clicked()
        {
            v.confirm_clear = true;
        }
        ui.add_space(form::OPTION_GAP);
        ui.checkbox(&mut v.show_values, s.t("api-cookies-show-values"));
    });
    ui.add_space(form::ROW_GAP);
    form::hint(
        ui,
        theme,
        &s.i18n.t_args(
            "api-cookies-count",
            &[
                ("count", &v.rows.len().to_string()),
                ("environment", &environment),
            ],
        ),
    );
    if locked && !jar.is_loaded() {
        ui.add_space(form::ROW_GAP);
        ui.add(
            egui::Label::new(
                egui::RichText::new(format!(
                    "{} {}",
                    hs_ui::icons::LOCK,
                    s.t("api-cookies-locked")
                ))
                .color(theme.warning),
            )
            .wrap(),
        );
    }
    ui.add_space(form::PANE_GAP);

    let columns = [
        ColumnSpec::new(s.t("api-cookies-col-domain"), 220.0),
        ColumnSpec::new(s.t("api-cookies-col-name"), 180.0),
        ColumnSpec::new(s.t("api-cookies-col-value"), 240.0),
        ColumnSpec::new(s.t("api-cookies-col-path"), 110.0),
        ColumnSpec::new(s.t("api-cookies-col-expires"), 150.0),
        ColumnSpec::new(s.t("api-cookies-col-flags"), 140.0),
    ];
    let empty = s.t("api-cookies-empty");
    let remove_label = format!("{} {}", ph::TRASH, s.t("remove"));
    let clear_label = format!("{} {}", ph::BROOM, s.t("api-cookies-clear"));
    let mut menu_remove = None;
    let mut menu_clear = false;
    let resp = DataTable {
        theme,
        columns: &columns,
        rows: &v.cells,
        row_height: hs_ui::table::row_height(),
        show_filter: false,
        copy_row_label: "",
        // The row's menu is Remove and Clear, not Copy Row: a copied row
        // would put a covered value's cookie on the clipboard.
        built_in_menu: false,
        row_icons: None,
        empty_hint: Some(&empty),
    }
    .show_with_menu(ui, &mut v.table, &|_, _| None, &mut |ui, row| {
        if ui.button(&remove_label).clicked() {
            menu_remove = Some(row);
            ui.close();
        }
        if ui.button(&clear_label).clicked() {
            menu_clear = true;
            ui.close();
        }
    });
    // A right-click picks the row its menu is of.
    if let Some(row) = resp.secondary {
        v.table.selected = Some(row);
    }
    if let Some(row) = menu_remove {
        v.confirm_remove = v.rows.get(row).cloned();
    }
    if menu_clear {
        v.confirm_clear = true;
    }

    let ctx = ui.ctx().clone();
    let failed = |cx: &mut ToolContext, e: JarError| match e {
        JarError::VaultLocked => cx.toast(ToastLevel::Warning, cx.services.t("api-cookies-unlock")),
        JarError::Failed(e) => cx.toast(ToastLevel::Error, e),
    };
    if let Some(row) = v.confirm_remove.clone() {
        match hs_ui::dialog::confirm(
            &ctx,
            theme,
            "api-cookie-remove",
            &s.t("api-cookies-remove-title"),
            &s.i18n.t_args(
                "api-cookies-remove-body",
                &[("name", &row.name), ("domain", &row.domain)],
            ),
            &s.t("remove"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                v.confirm_remove = None;
                if let Err(e) = jar.remove(&row) {
                    failed(cx, e);
                }
            }
            hs_ui::dialog::DialogResult::Cancel => v.confirm_remove = None,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
    if v.confirm_clear {
        match hs_ui::dialog::confirm(
            &ctx,
            theme,
            "api-cookies-clear",
            &s.t("api-cookies-clear"),
            &s.i18n
                .t_args("api-cookies-clear-body", &[("environment", &environment)]),
            &s.t("api-cookies-clear"),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => {
                v.confirm_clear = false;
                if let Err(e) = jar.clear() {
                    failed(cx, e);
                }
            }
            hs_ui::dialog::DialogResult::Cancel => v.confirm_clear = false,
            hs_ui::dialog::DialogResult::Open => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_value_is_covered_until_it_is_asked_for() {
        let rows = [CookieRow {
            domain: "shop.example".into(),
            path: "/".into(),
            name: "sid".into(),
            value: "s3cret".into(),
            expires: None,
            secure: true,
            http_only: true,
        }];
        let covered = cells(&rows, false, "Session");
        assert_eq!(covered[0][2], COVERED);
        assert!(!covered[0].iter().any(|c| c.contains("s3cret")));
        assert_eq!(covered[0][4], "Session");
        assert_eq!(covered[0][5], "Secure, HttpOnly");
        assert_eq!(cells(&rows, true, "Session")[0][2], "s3cret");
    }
}
