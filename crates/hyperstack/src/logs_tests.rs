//! The Logs activity's Add Source dialog driven through egui_kittest.

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Action, Tool, ToolContext, ToolFactory};

fn boot(dir: &std::path::Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

struct Home<'s> {
    tool: Box<dyn Tool>,
    services: &'s Services,
    fonts_ready: bool,
    command: Option<&'static str>,
}

/// BUG-0136: switching the kind drew the new kind's form, in the same
/// frame, inside the old kind's modal, which remembered that size. Cancel
/// and Add Source again opened the first kind's few rows in the tall box
/// of the other kind, its buttons floating halfway down.
#[test]
fn add_source_opens_at_its_own_size_after_a_kind_switch() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let services = &boot.services;
    let tool = tool_logs::LogsFactory.create(services, None);
    let mut h = Harness::builder()
        .with_size(egui::vec2(1400.0, 1000.0))
        .build_ui_state(
            |ui, st: &mut Home| {
                if !st.fonts_ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    st.fonts_ready = true;
                    return;
                }
                let mut actions: Vec<Action> = Vec::new();
                let mut cx = ToolContext {
                    services: st.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut actions,
                    is_home: true,
                };
                if let Some(id) = st.command.take() {
                    st.tool.run_command(id, &mut cx);
                }
                st.tool.ui(ui, &mut cx);
            },
            Home {
                tool,
                services,
                fonts_ready: false,
                command: None,
            },
        );
    let cancel = services.t("cancel");
    // The dialog is centred in the window, so its heading's height says
    // how tall it is: the taller the box, the higher its top.
    let title = services.t("logs-add-source-title");
    let top = |h: &Harness<'_, Home>| h.get_by_label(&title).rect().min.y;
    let open = |h: &mut Harness<'_, Home>| {
        h.state_mut().command = Some("logs.add_source");
        h.run();
    };
    h.run();
    open(&mut h);
    let first = top(&h);
    // To Elasticsearch, whose form is much taller, and back out.
    // The Source dropdown is the dialog's top one.
    h.get_all_by_role(egui::accesskit::Role::ComboBox)
        .min_by(|a, b| a.rect().min.y.total_cmp(&b.rect().min.y))
        .unwrap()
        .click();
    h.run();
    h.get_by_label(&services.t("logs-kind-elastic")).click();
    h.run();
    assert!(
        top(&h) < first - 100.0,
        "the Elasticsearch form is the taller one"
    );
    h.get_by_label_contains(&cancel).click();
    h.run();
    open(&mut h);
    let again = top(&h);
    assert!(
        (again - first).abs() < 2.0,
        "the dialog's top was at {first}, now at {again}: it kept the other kind's size"
    );
}
