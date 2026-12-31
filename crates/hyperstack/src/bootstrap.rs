//! Build the `Services` handle from a data folder.

use std::sync::Arc;

use hs_core::Services;
use hs_core::connections::Connections;
use hs_core::environments::Environments;
use hs_core::events::EventBus;
use hs_core::i18n::I18n;
use hs_core::jobs::Jobs;
use hs_core::paths::DataDir;
use hs_core::runtime::{AppRuntime, UiWaker};
use hs_core::secrets::{KdfParams, VaultStore};
use hs_core::settings::Settings;
use hs_core::shortcuts::Keymap;
use hs_core::updater::Updater;
use hs_core::version::VersionInfo;
use hs_core::workspace::{Registry, Workspace};
use parking_lot::RwLock;

pub struct Boot {
    pub services: Services,
    pub registry: Registry,
    pub settings_error: Option<String>,
}

pub fn services(paths: DataDir, waker: Arc<dyn UiWaker>, kdf: KdfParams) -> Result<Boot, String> {
    let (settings, settings_error) = match Settings::load(&paths.settings_file()) {
        Ok(s) => (s, None),
        Err(e) => (Settings::default(), Some(e.to_string())),
    };
    // Read PATH from the system before anything looks a tool up. A
    // process inherits the environment of whatever launched it, and on
    // Windows that is usually an Explorer started at login: a language
    // server or debug adapter installed since then is invisible to it, so
    // Java reported "Not found" on every start until Settings -> Editor's
    // Refresh Status was pressed. Owner's report, 2026-10-18.
    hs_core::env_path::refresh();
    // The repositories whose own filter commands were trusted (BUG-0221).
    hs_git::trust::load(&settings);
    let i18n = Arc::new(I18n::load(&settings.general.language));
    let keymap = Keymap::load(&paths.shortcuts_file());
    let runtime = AppRuntime::new(waker).map_err(|e| e.to_string())?;
    let jobs = Jobs::new(runtime.clone());
    let mut registry = Registry::load(&paths);
    let name = if settings.general.startup_workspace.is_empty()
        || !registry.exists(&settings.general.startup_workspace)
    {
        registry.startup_name()
    } else {
        settings.general.startup_workspace.clone()
    };
    let workspace: Workspace = registry.open(&paths, &name).map_err(|e| e.to_string())?;
    let connections = Connections::load(&workspace.connections_dir());
    let projects = hs_core::projects::Projects::load(&workspace.projects_file());
    let git_repos = hs_core::git_repos::GitRepos::load(&workspace.git_repos_file());
    let git_credentials = hs_core::git_hosts::GitCredentials::load(&paths.git_credentials_file());
    let mut environments = Environments::load(&workspace.environments_dir());
    environments.active = workspace.meta.default_environment.clone();
    // The application-wide variable set resolves `{{name}}` after the
    // environment chain, in every workspace. The first start after it
    // moved out of the workspace takes the old per-workspace file as the
    // seed (hs_core::globals).
    hs_core::globals::Globals::migrate_from(
        &paths.globals_file(),
        &workspace.root().join("api").join("globals.json"),
    );
    hs_core::globals::Globals::load(&paths.globals_file()).apply_to(&mut environments);
    let secrets = Arc::new(VaultStore::new(&paths.vault_file(), kdf));
    let audit = hs_core::audit::Audit::new(paths.audit_dir(), secrets.redactor().clone());
    let paths = Arc::new(paths);
    let version = VersionInfo::current();
    let updater = Updater::new(runtime.clone(), paths.clone(), version.clone());
    let connections = Arc::new(RwLock::new(connections));
    let tunnels = Arc::new(hs_ssh::tunnels::TunnelManager::new(
        runtime.clone(),
        connections.clone(),
        secrets.clone(),
        paths.known_hosts_file(),
    ));
    install_container_ssh(tunnels.clone(), secrets.clone());

    let services = Services {
        open_tabs: hs_core::open_tabs::OpenTabs::new(),
        problems: hs_core::problems::Problems::new(),
        search: hs_core::search::SearchRegistry::new(),
        compare: Default::default(),
        runbook: Default::default(),
        timeline: Default::default(),
        branches: Default::default(),
        paths,
        settings: Arc::new(RwLock::new(settings)),
        runtime,
        jobs,
        events: EventBus::new(),
        projects: Arc::new(RwLock::new(projects)),
        git_repos: Arc::new(RwLock::new(git_repos)),
        git_credentials: Arc::new(RwLock::new(git_credentials)),
        connections,
        environments: Arc::new(RwLock::new(environments)),
        secrets,
        shortcuts: Arc::new(RwLock::new(keymap)),
        i18n,
        workspace: Arc::new(RwLock::new(workspace)),
        version,
        updater,
        tunnels,
        audit,
    };
    // Who can answer "have you seen this token?" (docs/tools/logs.md
    // §15.3). Registered here rather than inside the tools, because a
    // tool must not depend on another tool crate (ADR-004) and only the
    // binary knows them all. Each searcher resolves its own paths at
    // search time, so switching workspace needs no re-registration.
    services
        .search
        .register(Arc::new(tool_db::searcher::HistorySearcher::new(
            services.paths.clone(),
            services.workspace.clone(),
        )));
    services
        .search
        .register(Arc::new(tool_api::searcher::HistorySearcher::new(
            services.workspace.clone(),
        )));
    services
        .search
        .register(Arc::new(tool_logs::searcher::TabSearcher));
    // What Compare Environments reads from servers (FEAT-0233).
    services
        .compare
        .register(Arc::new(tool_containers::compare::Images));
    services
        .compare
        .register(Arc::new(tool_redis::compare::Keys));
    services
        .compare
        .register(Arc::new(tool_queue::compare::Destinations));
    // What the incident timeline asks, in the order of its lanes
    // (FEAT-0235).
    let timeline = &services.timeline;
    timeline.register(Arc::new(tool_logs::timeline::Errors));
    timeline.register(Arc::new(tool_automation::timeline::Builds));
    timeline.register(Arc::new(tool_git::timeline::Commits));
    timeline.register(Arc::new(tool_containers::timeline::Events));
    timeline.register(Arc::new(hs_core::timeline::AuditLog));
    services.branches.register(Arc::new(tool_git::start::Local));
    services.runbook.register(Arc::new(tool_db::runbook::Sql));
    services
        .runbook
        .register(Arc::new(tool_ssh::runbook::Shell));
    services.runbook.register(Arc::new(tool_api::runbook::Http));
    services
        .runbook
        .register(Arc::new(tool_containers::runbook::Restart));
    Ok(Boot {
        services,
        registry,
        settings_error,
    })
}

/// A container engine reached over SSH runs its commands through the SSH
/// service (BUG-0070). Its runner is called on a worker thread, never the
/// UI thread, so waiting for the answer there is allowed.
fn install_container_ssh(
    tunnels: Arc<hs_ssh::tunnels::TunnelManager>,
    secrets: Arc<dyn hs_core::secrets::SecretStore>,
) {
    use hs_core::tunnels::{TunnelError, Tunnels};
    hs_container::run::set_remote(Arc::new(
        move |ssh_id: &str, line: &str, input: Option<&str>| {
            // A sudo password (FEAT-0177): read from the vault here, on the
            // worker, and handed to SSH as the command's input - never put
            // into the line.
            let input = match input {
                None => None,
                Some(reference) => {
                    let r = hs_core::secrets::SecretRef::parse(reference).ok_or_else(|| {
                        "the sudo password is not stored in the vault".to_string()
                    })?;
                    Some(
                        secrets
                            .get(&r)
                            .map_err(|e| format!("could not read the sudo password: {e}"))?,
                    )
                }
            };
            match tunnels.exec(ssh_id, line, input).blocking_recv() {
                Ok(Ok(out)) => Ok((out.stdout, out.stderr, out.status)),
                Ok(Err(TunnelError::UnknownHostKey)) => Err(
                    "the host key is not trusted yet: open the host once in the SSH activity"
                        .into(),
                ),
                Ok(Err(e)) => Err(e.to_string()),
                Err(_) => Err("the SSH service stopped".into()),
            }
        },
    ));
}

/// Switch the live services to another workspace (reloads connections and environments).
pub fn switch_workspace(
    services: &Services,
    registry: &mut Registry,
    name: &str,
) -> Result<(), String> {
    let ws = registry
        .open(&services.paths, name)
        .map_err(|e| e.to_string())?;
    // Tunnels are left running. They were stopped here once because a
    // forward goes through the old workspace's SSH profile - but a
    // workspace switch keeps every open tab of the old workspace alive
    // now (parked in the shell, resumed on the way back), and a shell
    // whose tunnel was cut under it is exactly the "switching logs me
    // out" the owner reported (2026-10-29). A tunnel carries its own
    // configuration; it does not need the profile list it came from.
    *services.connections.write() = Connections::load(&ws.connections_dir());
    *services.projects.write() = hs_core::projects::Projects::load(&ws.projects_file());
    *services.git_repos.write() = hs_core::git_repos::GitRepos::load(&ws.git_repos_file());
    let mut envs = Environments::load(&ws.environments_dir());
    envs.active = ws.meta.default_environment.clone();
    // Globals are not the workspace's: the same set, every time.
    hs_core::globals::Globals::load(&services.paths.globals_file()).apply_to(&mut envs);
    *services.environments.write() = envs;
    *services.workspace.write() = ws;
    services
        .events
        .publish(hs_core::events::Event::WorkspaceSwitched {
            name: name.to_string(),
        });
    Ok(())
}
