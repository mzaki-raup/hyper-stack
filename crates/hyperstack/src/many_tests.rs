//! Run on Many Hosts through the pane itself (FEAT-0249): what is sent,
//! what asks first, what is refused, and a host that never answers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use egui_kittest::Harness;
use egui_kittest::kittest::{NodeT, Queryable};
use hs_core::audit::Outcome;
use hs_core::connections::ConnectionProfile;
use hs_core::environments::Environment;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_core::tool::{Tool, ToolContext, ToolFactory};
use hs_core::tunnels::{
    ExecOutput, ExecResult, ForwardResult, ForwardSpec, TunnelError, TunnelInfo, Tunnels,
};
use parking_lot::Mutex;
use secrecy::SecretString;
use tokio::sync::oneshot;

/// Hosts that answer at once, except `slow`, which never does.
#[derive(Default)]
struct Hosts {
    ran: Mutex<Vec<(String, String)>>,
    waiting: Mutex<Vec<oneshot::Sender<ExecResult>>>,
}

impl Tunnels for Hosts {
    fn ensure_local_forward(&self, _: &str, _: &str, _: u16) -> oneshot::Receiver<ForwardResult> {
        let (tx, rx) = oneshot::channel();
        let _ = tx.send(Err(TunnelError::Other("not here".into())));
        rx
    }
    fn open(&self, _: ForwardSpec) -> u64 {
        0
    }
    fn stop(&self, _: u64) {}
    fn list(&self) -> Vec<TunnelInfo> {
        Vec::new()
    }
    fn exec(&self, id: &str, line: &str, _: Option<SecretString>) -> oneshot::Receiver<ExecResult> {
        self.ran.lock().push((id.into(), line.into()));
        let (tx, rx) = oneshot::channel();
        if id == "slow" {
            self.waiting.lock().push(tx);
        } else {
            let _ = tx.send(Ok(ExecOutput {
                stdout: if id == "c" { "2.3.9" } else { "2.4.0" }.into(),
                stderr: String::new(),
                status: 0,
            }));
        }
        rx
    }
}

struct Pane {
    tool: Box<dyn Tool>,
    boot: crate::bootstrap::Boot,
    fonts_ready: bool,
}

struct Bench {
    _tmp: tempfile::TempDir,
    hosts: Arc<Hosts>,
    pane: Harness<'static, Pane>,
}

/// The pane, over `hosts`: a name, its environment and whether it is
/// read-only.
fn bench(hosts: &[(&str, &str, bool)]) -> Bench {
    let tmp = tempfile::tempdir().unwrap();
    let paths = DataDir::resolve(Some(tmp.path())).unwrap();
    let mut boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
    let fake = Arc::new(Hosts::default());
    boot.services.tunnels = fake.clone();
    let s = &boot.services;
    for (id, protected) in [("dev", false), ("prod", true)] {
        let e = Environment {
            id: id.into(),
            name: id.into(),
            protected,
            variables: [("app".to_string(), format!("shop-{id}"))].into(),
            ..Default::default()
        };
        s.environments.write().upsert(e).unwrap();
    }
    for (id, env, read_only) in hosts {
        let c = ConnectionProfile {
            id: id.to_string(),
            name: format!("host {id}"),
            kind: "ssh".into(),
            environment: Some(env.to_string()),
            read_only: *read_only,
            fields: "ssh = { host = '127.0.0.1' }".parse().unwrap(),
            ..Default::default()
        };
        s.connections.write().upsert(c).unwrap();
    }
    let mut tool = tool_ssh::SshFactory.create(s, None);
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: true,
    };
    assert!(tool.run_command("ssh.many", &mut cx));
    let pane = Harness::builder()
        .with_size(egui::vec2(1300.0, 800.0))
        .build_ui_state(
            |ui, st: &mut Pane| {
                if !st.fonts_ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    st.fonts_ready = true;
                    return;
                }
                let mut actions = Vec::new();
                let mut cx = ToolContext {
                    services: &st.boot.services,
                    tab_id: 1,
                    env_id: None,
                    actions: &mut actions,
                    is_home: true,
                };
                st.tool.ui(ui, &mut cx);
            },
            Pane {
                tool,
                boot,
                fonts_ready: false,
            },
        );
    Bench {
        _tmp: tmp,
        hosts: fake,
        pane,
    }
}

impl Bench {
    fn press(&mut self, button: &str) {
        self.pane
            .get_all_by_role(egui::accesskit::Role::Button)
            .rfind(|n| {
                let label = n.accesskit_node().label().unwrap_or_default();
                label.trim_start_matches(|c: char| !c.is_ascii()).trim() == button
            })
            .unwrap_or_else(|| panic!("no {button}"))
            .click();
        self.pane.run_steps(3);
    }

    fn ask(&mut self, command: &str) {
        self.pane.run_steps(3);
        let field = self.pane.get_by_role(egui::accesskit::Role::TextInput);
        field.focus();
        self.pane.run_steps(1);
        self.pane
            .get_by_role(egui::accesskit::Role::TextInput)
            .type_text(command);
        self.pane.run_steps(2);
        self.press("All");
        self.press("Run");
    }

    fn wait_for(&mut self, text: &str) {
        let start = Instant::now();
        while self.pane.query_all_by_label_contains(text).next().is_none() {
            assert!(start.elapsed() < Duration::from_secs(20), "no {text}");
            std::thread::sleep(Duration::from_millis(10));
            self.pane.run_steps(1);
        }
    }

    fn ran(&self) -> Vec<(String, String)> {
        let mut ran = self.hosts.ran.lock().clone();
        ran.sort();
        ran
    }

    fn log(&self) -> Vec<(String, Outcome)> {
        let audit = &self.pane.state().boot.services.audit;
        assert!(audit.flush(Duration::from_secs(10)));
        let records = audit.read().unwrap().0;
        records.into_iter().map(|r| (r.target, r.outcome)).collect()
    }
}

#[test]
fn the_host_that_answers_differently_is_marked() {
    let mut b = bench(&[
        ("a", "dev", false),
        ("b", "dev", false),
        ("c", "dev", false),
    ]);
    b.ask("cat /etc/{{app}} --key=zq7");
    b.wait_for("3 of 3 hosts done");
    let line = "cat /etc/shop-dev --key=zq7".to_string();
    assert_eq!(
        b.ran(),
        ["a", "b", "c"].map(|h| (h.to_string(), line.clone()))
    );
    assert_eq!(b.pane.query_all_by_label("Like Most").count(), 2);
    assert_eq!(b.pane.query_all_by_label("Differs").count(), 1);
    // The record has the program, not what it was given.
    let log = b.log();
    assert_eq!(log.len(), 3);
    assert!(log.iter().all(|l| *l == ("cat".into(), Outcome::Ok)));
}

#[test]
fn a_protected_host_is_asked_about_and_a_read_only_one_never_sent_to() {
    let mut b = bench(&[
        ("a", "dev", false),
        ("p", "prod", false),
        ("r", "dev", true),
    ]);
    b.ask("uptime");
    assert!(b.ran().is_empty(), "nothing goes before the answer");
    b.wait_for("protected environment prod");
    b.press("Cancel");
    assert!(b.ran().is_empty());
    b.press("Run");
    b.press("Run");
    b.wait_for("2 of 2 hosts done");
    assert_eq!(
        b.ran(),
        ["a", "p"].map(|h| (h.to_string(), "uptime".to_string()))
    );
}

#[test]
fn a_host_that_never_answers_can_be_stopped() {
    let mut b = bench(&[("a", "dev", false), ("slow", "dev", false)]);
    b.ask("uptime");
    b.wait_for("1 of 2 hosts done");
    b.press("Stop");
    b.wait_for("Stopped");
    b.wait_for("2 of 2 hosts done");
    assert!(
        b.hosts.waiting.lock().iter().all(|tx| tx.is_closed()),
        "the host's channel is let go"
    );
    let log = b.log();
    assert!(
        log.iter().any(|(_, o)| *o != Outcome::Ok),
        "what was sent and stopped is on record: {log:?}"
    );
}
