//! Debugging through a debug adapter (docs/tools/editor.md §12): launch
//! configurations from `.hyperstack/debug.json`, `.vscode/launch.json` or
//! generated for the project, breakpoints in the gutter, continue/step
//! controls, and a bottom panel with the console, variables, the call
//! stack and the breakpoint list. One `Debugger` per editor tab; at most
//! one session at a time. Nothing blocks: the adapter is started on a
//! thread and its replies and events are drained once per frame.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc;

use hs_core::Services;
use hs_core::tool::ToastLevel;
use hs_dap::adapters::{self, LaunchConfig, Origin, Override};
use hs_dap::client::{Client, Event, RequestError};
use hs_dap::types::{Evaluated, Scope, StackFrame, Thread, Variable, list};
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use serde_json::Value;

/// What the tool must do after a frame of debugger work.
#[derive(Debug, Clone, PartialEq)]
pub enum DebugAction {
    /// Show a file at a 1-based line (the stopped frame).
    GoTo {
        path: PathBuf,
        line: u32,
    },
    /// Open a file for editing (`debug.json`).
    Open(PathBuf),
    Toast(ToastLevel, String),
    /// Open Edit Debug Configurations (FEAT-0197).
    EditConfigs,
    /// A Java session waits for the language server: ask it for a debug
    /// session of `main_class` (or of the first main class under `dir`)
    /// and hand the answer to [`Debugger::java_session`] (FEAT-0193).
    JavaSession {
        main_class: Option<String>,
        dir: PathBuf,
    },
}

/// The adapter id of a Java session. There is no adapter process: the
/// Java language server runs the debug server and names its port.
pub const JAVA_ADAPTER: &str = "java-debug";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Building,
    Starting,
    Launching,
    Running,
    Stopped,
    Ended,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PanelTab {
    Console,
    Variables,
    Stack,
    Breakpoints,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Line {
    Out(String),
    Err(String),
    Info(String),
    Input(String),
}

enum BuildMsg {
    Line(String),
    Done(Result<(), String>),
}

enum Reply {
    Initialized(Result<Value, RequestError>),
    Launched(Result<Value, RequestError>),
    Threads(Result<Value, RequestError>),
    Stack(Result<Value, RequestError>),
    Scopes(Result<Value, RequestError>),
    Variables(i64, Result<Value, RequestError>),
    Evaluate(String, Result<Value, RequestError>),
    Breakpoints(PathBuf, Result<Value, RequestError>),
    Control(&'static str, Result<Value, RequestError>),
}

struct Session {
    config: LaunchConfig,
    adapter_id: String,
    state: State,
    client: Option<Client>,
    pending_client: Option<mpsc::Receiver<Result<Client, String>>>,
    events: mpsc::Receiver<Event>,
    events_tx: mpsc::Sender<Event>,
    build: Option<mpsc::Receiver<BuildMsg>>,
    resolved: adapters::Resolved,
}

pub struct Debugger {
    /// 1-based lines per file.
    pub breakpoints: BTreeMap<PathBuf, BTreeSet<u32>>,
    verified: HashMap<(PathBuf, u32), bool>,
    overrides: Vec<Override>,
    session: Option<Session>,
    restart: Option<LaunchConfig>,
    last_config: Option<LaunchConfig>,
    configs: Vec<LaunchConfig>,
    pub picker_open: bool,
    pub panel_open: bool,
    tab: PanelTab,
    /// Each line with where it names its level, read once when it is
    /// pushed.
    console: Vec<(Line, Option<hs_ui::loglevel::Span>)>,
    console_input: String,
    threads: Vec<Thread>,
    current_thread: Option<i64>,
    frames: Vec<StackFrame>,
    selected_frame: Option<usize>,
    scopes: Vec<Scope>,
    vars: HashMap<i64, Vec<Variable>>,
    expanded: HashSet<i64>,
    stopped_at: Option<(PathBuf, u32)>,
    actions: Vec<DebugAction>,
    /// Stop was pressed on a live session; the end event that follows
    /// says the user stopped it, then clears this.
    stop_requested: bool,
    replies: mpsc::Receiver<Reply>,
    reply_tx: mpsc::Sender<Reply>,
    wake: Arc<dyn Fn() + Send + Sync>,
    id: egui::Id,
}

const CONSOLE_CAP: usize = 5000;

impl Debugger {
    pub fn new(s: &Services, id: egui::Id) -> Self {
        let waker = s.runtime.waker();
        let mut me = Self::blank(Arc::new(move || waker.request_repaint()), id);
        me.read_settings(s);
        me
    }

    /// A debugger with no session and no settings read: what `new` starts
    /// from, and what a test builds without the app's services.
    fn blank(wake: Arc<dyn Fn() + Send + Sync>, id: egui::Id) -> Self {
        let (reply_tx, replies) = mpsc::channel();
        Self {
            breakpoints: BTreeMap::new(),
            verified: HashMap::new(),
            overrides: Vec::new(),
            session: None,
            restart: None,
            last_config: None,
            configs: Vec::new(),
            picker_open: false,
            panel_open: false,
            tab: PanelTab::Console,
            console: Vec::new(),
            console_input: String::new(),
            threads: Vec::new(),
            current_thread: None,
            frames: Vec::new(),
            selected_frame: None,
            scopes: Vec::new(),
            vars: HashMap::new(),
            expanded: HashSet::new(),
            stopped_at: None,
            actions: Vec::new(),
            stop_requested: false,
            replies,
            reply_tx,
            wake,
            id: id.with("debug"),
        }
    }

    pub fn read_settings(&mut self, s: &Services) {
        let st = s.settings.read();
        self.overrides = st
            .editor
            .debug_adapters
            .iter()
            .map(|a| Override {
                id: a.id.clone(),
                command: a.command.clone(),
                args: a.args.split_whitespace().map(str::to_string).collect(),
                enabled: a.enabled,
            })
            .collect();
    }

    // ---- breakpoints ----------------------------------------------------

    /// Breakpoints as saved with the layout.
    pub fn saved_breakpoints(&self) -> Vec<(PathBuf, Vec<u32>)> {
        self.breakpoints
            .iter()
            .filter(|(_, l)| !l.is_empty())
            .map(|(p, l)| (p.clone(), l.iter().copied().collect()))
            .collect()
    }

    pub fn restore_breakpoints(&mut self, saved: &[(PathBuf, Vec<u32>)]) {
        for (p, lines) in saved {
            self.breakpoints
                .insert(p.clone(), lines.iter().copied().collect());
        }
    }

    /// Toggle the breakpoint on a 1-based line; the adapter is told at once.
    pub fn toggle_breakpoint(&mut self, path: &Path, line: u32) {
        let set = self.breakpoints.entry(path.to_path_buf()).or_default();
        if !set.remove(&line) {
            set.insert(line);
        }
        self.verified.retain(|(p, _), _| p != path);
        self.send_breakpoints(path);
    }

    fn send_breakpoints(&mut self, path: &Path) {
        let Some(client) = self.client() else { return };
        let lines: Vec<u32> = self
            .breakpoints
            .get(path)
            .map(|s| s.iter().copied().collect())
            .unwrap_or_default();
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let p = path.to_path_buf();
        client.set_breakpoints(
            path,
            &lines,
            Box::new(move |r| {
                let _ = tx.send(Reply::Breakpoints(p, r));
                wake();
            }),
        );
    }

    fn send_all_breakpoints(&mut self) {
        let paths: Vec<PathBuf> = self.breakpoints.keys().cloned().collect();
        for p in paths {
            self.send_breakpoints(&p);
        }
    }

    /// Gutter marks for a file: (0-based line, verified) and the stopped
    /// line.
    pub fn marks(&self, path: &Path) -> (Vec<(usize, bool)>, Option<usize>) {
        let bps = self
            .breakpoints
            .get(path)
            .map(|set| {
                set.iter()
                    .map(|l| {
                        let v = self
                            .verified
                            .get(&(path.to_path_buf(), *l))
                            .copied()
                            .unwrap_or(self.session.is_none());
                        ((*l as usize).saturating_sub(1), v)
                    })
                    .collect()
            })
            .unwrap_or_default();
        let exec = self
            .stopped_at
            .as_ref()
            .filter(|(p, _)| crate::same_path(p, path))
            .map(|(_, l)| (*l as usize).saturating_sub(1));
        (bps, exec)
    }

    // ---- sessions ----------------------------------------------------------

    pub fn state(&self) -> Option<State> {
        self.session.as_ref().map(|s| s.state)
    }

    pub fn active(&self) -> bool {
        self.session
            .as_ref()
            .is_some_and(|s| s.state != State::Ended)
    }

    fn client(&self) -> Option<Client> {
        self.session
            .as_ref()
            .and_then(|s| s.client.clone())
            .filter(|c| !c.is_closed())
    }

    /// Reload the picker's configurations for a project root and file.
    /// The picker's list: the user's own (`debug.json`, then
    /// `launch.json`), then `generated` - the ones made from the build
    /// files, in the user's order (FEAT-0197).
    pub fn refresh_configs(
        &mut self,
        root: Option<&Path>,
        file: Option<&Path>,
        generated: &[LaunchConfig],
    ) {
        let root = root
            .map(Path::to_path_buf)
            .or_else(|| file.and_then(|f| f.parent().map(Path::to_path_buf)));
        self.configs = match root {
            Some(r) => {
                let mut all = adapters::read_project_file(&r, file);
                all.extend(adapters::read_vscode_file(&r, file));
                all
            }
            None => Vec::new(),
        };
        self.configs.extend(generated.iter().cloned());
    }

    /// Start a session for a configuration (after a build step when it
    /// has one).
    pub fn start(&mut self, s: &Services, config: LaunchConfig) {
        if self.active() {
            self.actions.push(DebugAction::Toast(
                ToastLevel::Info,
                s.t("debug-already-running"),
            ));
            return;
        }
        let Some(resolved) = adapters::resolve(&config.adapter, &self.overrides) else {
            self.actions.push(DebugAction::Toast(
                ToastLevel::Error,
                s.i18n
                    .t_args("debug-no-adapter", &[("adapter", &config.adapter)]),
            ));
            return;
        };
        let java = resolved.spec.id == JAVA_ADAPTER;
        if resolved.path.is_none() && !java {
            self.actions.push(DebugAction::Toast(
                ToastLevel::Warning,
                s.i18n.t_args(
                    "debug-adapter-missing",
                    &[
                        ("adapter", resolved.spec.id),
                        ("command", &resolved.command),
                        ("install", resolved.spec.install),
                    ],
                ),
            ));
            return;
        }
        self.console.clear();
        self.threads.clear();
        self.frames.clear();
        self.scopes.clear();
        self.vars.clear();
        self.expanded.clear();
        self.stopped_at = None;
        self.selected_frame = None;
        self.verified.clear();
        self.stop_requested = false;
        self.panel_open = true;
        self.tab = PanelTab::Console;
        self.last_config = Some(config.clone());
        let (events_tx, events) = mpsc::channel();
        let adapter_id = resolved.spec.id.to_string();
        let mut session = Session {
            config,
            adapter_id,
            state: State::Starting,
            client: None,
            pending_client: None,
            events,
            events_tx,
            build: None,
            resolved,
        };
        self.push(Line::Info(s.i18n.t_args(
            "debug-session-start",
            &[
                ("label", &session.config.label),
                ("adapter", &session.adapter_id),
            ],
        )));
        if let Some(step) = session.config.build.clone() {
            session.state = State::Building;
            self.push(Line::Info(format!(
                "$ {} {}",
                step.command,
                step.args.join(" ")
            )));
            session.build = Some(run_build(step, self.wake.clone()));
        } else if java {
            session.state = State::Starting;
            self.actions.push(DebugAction::JavaSession {
                main_class: session
                    .config
                    .arguments
                    .get("mainClass")
                    .and_then(Value::as_str)
                    .map(str::to_string),
                dir: session.config.cwd.clone(),
            });
        } else {
            self.start_adapter(&mut session);
        }
        self.session = Some(session);
    }

    /// The Java language server's answer for the session that waits for
    /// it: the port its debug server listens on and the launch arguments
    /// only it knows (the class's project, the class path), or why not.
    pub fn java_session(
        &mut self,
        s: &Services,
        result: Result<(u16, serde_json::Map<String, Value>), String>,
    ) {
        let waiting = self.session.as_ref().is_some_and(|x| {
            x.adapter_id == JAVA_ADAPTER && x.client.is_none() && x.pending_client.is_none()
        });
        if !waiting {
            return;
        }
        match result {
            Ok((port, arguments)) => {
                let wake = self.wake.clone();
                if let Some(session) = self.session.as_mut() {
                    session.config.arguments.extend(arguments);
                    session.pending_client = Some(Client::connect(
                        &session.adapter_id,
                        port,
                        session.events_tx.clone(),
                        wake,
                    ));
                }
            }
            Err(e) => self.fail(s, e),
        }
    }

    fn start_adapter(&mut self, session: &mut Session) {
        let exe = session
            .resolved
            .path
            .clone()
            .unwrap_or_else(|| PathBuf::from(&session.resolved.command));
        session.state = State::Starting;
        session.pending_client = Some(Client::start(
            &session.adapter_id,
            session.resolved.spec.transport,
            &exe,
            &session.resolved.args,
            &session.config.cwd,
            session.events_tx.clone(),
            self.wake.clone(),
        ));
    }

    /// Start the configuration used last (true), or nothing when there
    /// was none.
    pub fn start_last(&mut self, s: &Services) -> bool {
        match self.last_config.clone() {
            Some(cfg) => {
                self.start(s, cfg);
                true
            }
            None => false,
        }
    }

    pub fn stop(&mut self) {
        if self.active() {
            self.stop_requested = true;
        }
        if let Some(c) = self.client() {
            c.disconnect(true);
        }
        if let Some(sess) = self.session.as_mut() {
            sess.state = State::Ended;
        }
        self.clear_paused();
    }

    /// The line an end event (Exited, Terminated, Closed) adds after the
    /// adapter's own: "Stopped by the user." once when Stop ended the
    /// session, nothing when the program ended by itself.
    fn take_stop_line(&mut self) -> Option<&'static str> {
        std::mem::take(&mut self.stop_requested).then_some("debug-stopped-by-user")
    }

    /// The console evaluates only in a paused program's selected frame.
    fn can_evaluate(&self) -> bool {
        self.state() == Some(State::Stopped)
    }

    /// Forget the last pause - threads, frames, scopes, variables, the
    /// stopped line - so the Call Stack and Variables tabs show their empty
    /// state once a session has ended. The console keeps the run's output
    /// (BUG-0052).
    fn clear_paused(&mut self) {
        self.threads.clear();
        self.current_thread = None;
        self.frames.clear();
        self.selected_frame = None;
        self.scopes.clear();
        self.vars.clear();
        self.expanded.clear();
        self.stopped_at = None;
    }

    pub fn restart(&mut self) {
        if let Some(cfg) = self.last_config.clone() {
            self.restart = Some(cfg);
            self.stop();
        }
    }

    fn control(&mut self, what: &'static str) {
        let Some(client) = self.client() else { return };
        let Some(thread) = self
            .current_thread
            .or_else(|| self.threads.first().map(|t| t.id))
        else {
            return;
        };
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let cb: hs_dap::Callback = Box::new(move |r| {
            let _ = tx.send(Reply::Control(what, r));
            wake();
        });
        match what {
            "continue" => client.continue_(thread, cb),
            "next" => client.next(thread, cb),
            "stepIn" => client.step_in(thread, cb),
            "stepOut" => client.step_out(thread, cb),
            "pause" => client.pause(thread, cb),
            _ => {}
        }
        if what != "pause"
            && let Some(sess) = self.session.as_mut()
        {
            sess.state = State::Running;
            self.stopped_at = None;
        }
    }

    pub fn continue_(&mut self) {
        self.control("continue");
    }
    pub fn step_over(&mut self) {
        self.control("next");
    }
    pub fn step_into(&mut self) {
        self.control("stepIn");
    }
    pub fn step_out(&mut self) {
        self.control("stepOut");
    }
    pub fn pause(&mut self) {
        self.control("pause");
    }

    fn push(&mut self, line: Line) {
        let level = match &line {
            Line::Out(t) | Line::Info(t) => hs_core::loglevel::level_span(t),
            Line::Err(_) | Line::Input(_) => None,
        };
        self.console.push((line, level));
        if self.console.len() > CONSOLE_CAP {
            let extra = self.console.len() - CONSOLE_CAP;
            self.console.drain(0..extra);
        }
    }

    // ---- per frame ----------------------------------------------------------

    pub fn poll(&mut self, s: &Services) {
        // A restart waits for the previous session to end.
        if let Some(cfg) = self.restart.clone()
            && !self.active()
        {
            self.restart = None;
            self.session = None;
            self.start(s, cfg);
        }
        let Some(mut session) = self.session.take() else {
            return;
        };
        // Build output and completion.
        if let Some(rx) = &session.build {
            let mut done = None;
            while let Ok(m) = rx.try_recv() {
                match m {
                    BuildMsg::Line(l) => self.push(Line::Out(l)),
                    BuildMsg::Done(r) => done = Some(r),
                }
            }
            if let Some(r) = done {
                session.build = None;
                match r {
                    Ok(()) => self.start_adapter(&mut session),
                    Err(e) => {
                        self.push(Line::Err(e.clone()));
                        self.actions.push(DebugAction::Toast(ToastLevel::Error, e));
                        session.state = State::Ended;
                    }
                }
            }
        }
        // The adapter connected (or not).
        if let Some(rx) = &session.pending_client {
            match rx.try_recv() {
                Ok(Ok(client)) => {
                    session.pending_client = None;
                    session.state = State::Launching;
                    let tx = self.reply_tx.clone();
                    let wake = self.wake.clone();
                    client.initialize(
                        &session.adapter_id,
                        Box::new(move |r| {
                            let _ = tx.send(Reply::Initialized(r));
                            wake();
                        }),
                    );
                    session.client = Some(client);
                }
                Ok(Err(e)) => {
                    session.pending_client = None;
                    self.push(Line::Err(e.clone()));
                    self.actions.push(DebugAction::Toast(ToastLevel::Error, e));
                    session.state = State::Ended;
                }
                Err(mpsc::TryRecvError::Empty) => {}
                Err(mpsc::TryRecvError::Disconnected) => {
                    session.pending_client = None;
                    session.state = State::Ended;
                }
            }
        }
        // Adapter events.
        let mut events = Vec::new();
        while let Ok(ev) = session.events.try_recv() {
            events.push(ev);
        }
        self.session = Some(session);
        for ev in events {
            self.handle_event(s, ev);
        }
        while let Ok(r) = self.replies.try_recv() {
            self.handle_reply(s, r);
        }
    }

    fn handle_event(&mut self, s: &Services, ev: Event) {
        match ev {
            Event::Initialized => {
                self.send_all_breakpoints();
                if let Some(client) = self.client() {
                    let filters: Vec<String> = client
                        .capabilities()
                        .exception_breakpoint_filters
                        .iter()
                        .filter(|f| f.default)
                        .map(|f| f.filter.clone())
                        .collect();
                    client.set_exception_breakpoints(&filters, Box::new(|_| {}));
                    if client.capabilities().supports_configuration_done_request {
                        client.configuration_done(Box::new(|_| {}));
                    }
                }
                if let Some(sess) = self.session.as_mut()
                    && sess.state == State::Launching
                {
                    sess.state = State::Running;
                }
            }
            Event::Stopped(st) => {
                if let Some(sess) = self.session.as_mut() {
                    sess.state = State::Stopped;
                }
                self.current_thread = st.thread_id.or(self.current_thread);
                let mut why = st.reason.clone();
                if let Some(d) = &st.description {
                    why = d.clone();
                }
                if let Some(t) = &st.text {
                    why.push_str(": ");
                    why.push_str(t);
                }
                self.push(Line::Info(
                    s.i18n.t_args("debug-stopped", &[("reason", &why)]),
                ));
                if st.reason == "exception" {
                    self.actions
                        .push(DebugAction::Toast(ToastLevel::Warning, why));
                }
                self.vars.clear();
                self.scopes.clear();
                self.request_threads();
                if let Some(t) = self.current_thread {
                    self.request_stack(t);
                }
            }
            Event::Continued { .. } => {
                if let Some(sess) = self.session.as_mut() {
                    sess.state = State::Running;
                }
                self.stopped_at = None;
            }
            Event::Thread { reason, thread_id } => {
                if reason == "exited" {
                    self.threads.retain(|t| t.id != thread_id);
                }
            }
            Event::Output(o) => {
                let text = o.output.trim_end_matches(['\r', '\n']).to_string();
                if text.is_empty() {
                    return;
                }
                let line = match o.category.as_deref() {
                    Some("stderr") | Some("important") => Line::Err(text),
                    Some("console") => Line::Info(text),
                    _ => Line::Out(text),
                };
                self.push(line);
            }
            Event::Breakpoint { .. } => {}
            Event::Exited { code } => {
                self.push(Line::Info(s.i18n.t_args(
                    "debug-exited",
                    &[("code", &code.map(|c| c.to_string()).unwrap_or_default())],
                )));
                self.push_stop_line(s);
            }
            Event::Terminated => {
                self.push(Line::Info(s.t("debug-terminated")));
                self.push_stop_line(s);
                if let Some(sess) = self.session.as_mut() {
                    sess.state = State::Ended;
                }
                self.clear_paused();
                if let Some(c) = self.client() {
                    c.disconnect(false);
                }
            }
            Event::Unsupported(msg) => {
                self.actions
                    .push(DebugAction::Toast(ToastLevel::Warning, msg));
            }
            Event::Closed { error } => {
                let was_live = self.active();
                if let Some(sess) = self.session.as_mut() {
                    sess.state = State::Ended;
                }
                self.clear_paused();
                if let Some(e) = error.filter(|_| was_live) {
                    self.push(Line::Err(e.clone()));
                    self.actions
                        .push(DebugAction::Toast(ToastLevel::Warning, e));
                }
                self.push_stop_line(s);
            }
        }
    }

    fn push_stop_line(&mut self, s: &Services) {
        if let Some(key) = self.take_stop_line() {
            self.push(Line::Info(s.t(key)));
        }
    }

    fn handle_reply(&mut self, s: &Services, r: Reply) {
        match r {
            Reply::Initialized(result) => match result {
                Ok(_) => {
                    let Some(sess) = self.session.as_ref() else {
                        return;
                    };
                    let Some(client) = self.client() else { return };
                    let args = adapters::launch_arguments(&sess.config);
                    let tx = self.reply_tx.clone();
                    let wake = self.wake.clone();
                    let cb: hs_dap::Callback = Box::new(move |r| {
                        let _ = tx.send(Reply::Launched(r));
                        wake();
                    });
                    if sess.config.request == "attach" {
                        client.attach(args, cb);
                    } else {
                        client.launch(args, cb);
                    }
                }
                Err(e) => self.fail(s, e.to_string()),
            },
            Reply::Launched(result) => {
                if let Err(e) = result {
                    self.fail(s, e.to_string());
                }
            }
            Reply::Threads(result) => {
                if let Ok(v) = result {
                    self.threads = list(&v, "threads");
                    if self.current_thread.is_none() {
                        self.current_thread = self.threads.first().map(|t| t.id);
                    }
                }
            }
            Reply::Stack(result) => {
                if let Ok(v) = result {
                    self.frames = list(&v, "stackFrames");
                    self.select_frame(0);
                }
            }
            Reply::Scopes(result) => {
                if let Ok(v) = result {
                    self.scopes = list(&v, "scopes");
                    let refs: Vec<i64> = self
                        .scopes
                        .iter()
                        .filter(|sc| !sc.expensive)
                        .map(|sc| sc.variables_reference)
                        .collect();
                    for r in refs {
                        self.expanded.insert(r);
                        self.request_variables(r);
                    }
                }
            }
            Reply::Variables(reference, result) => {
                if let Ok(v) = result {
                    self.vars.insert(reference, list(&v, "variables"));
                }
            }
            Reply::Evaluate(expr, result) => match result {
                Ok(v) => {
                    let e: Evaluated = serde_json::from_value(v).unwrap_or_default();
                    let _ = expr;
                    self.push(Line::Out(e.result));
                }
                Err(e) => self.push(Line::Err(e.message)),
            },
            Reply::Breakpoints(path, result) => {
                if let Ok(v) = result {
                    let bps: Vec<hs_dap::types::Breakpoint> = list(&v, "breakpoints");
                    let lines: Vec<u32> = self
                        .breakpoints
                        .get(&path)
                        .map(|s| s.iter().copied().collect())
                        .unwrap_or_default();
                    for (i, bp) in bps.iter().enumerate() {
                        let line = bp.line.or_else(|| lines.get(i).copied());
                        if let Some(l) = line {
                            self.verified.insert((path.clone(), l), bp.verified);
                        }
                    }
                }
            }
            Reply::Control(what, result) => {
                if let Err(e) = result {
                    self.push(Line::Err(format!("{what}: {}", e.message)));
                }
            }
        }
    }

    fn fail(&mut self, s: &Services, error: String) {
        self.push(Line::Err(error.clone()));
        self.actions.push(DebugAction::Toast(
            ToastLevel::Error,
            s.i18n.t_args("debug-failed", &[("error", &error)]),
        ));
        self.stop();
    }

    fn request_threads(&mut self) {
        let Some(client) = self.client() else { return };
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.threads(Box::new(move |r| {
            let _ = tx.send(Reply::Threads(r));
            wake();
        }));
    }

    fn request_stack(&mut self, thread: i64) {
        let Some(client) = self.client() else { return };
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.stack_trace(
            thread,
            Box::new(move |r| {
                let _ = tx.send(Reply::Stack(r));
                wake();
            }),
        );
    }

    fn request_variables(&mut self, reference: i64) {
        let Some(client) = self.client() else { return };
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.variables(
            reference,
            Box::new(move |r| {
                let _ = tx.send(Reply::Variables(reference, r));
                wake();
            }),
        );
    }

    /// Show a frame: its scopes and variables, and its source line.
    fn select_frame(&mut self, index: usize) {
        let Some(frame) = self.frames.get(index).cloned() else {
            return;
        };
        self.selected_frame = Some(index);
        self.scopes.clear();
        self.vars.clear();
        if let Some(path) = frame_file(&frame) {
            let path = crate::normalize_path(path);
            self.stopped_at = Some((path.clone(), frame.line));
            self.actions.push(DebugAction::GoTo {
                path,
                line: frame.line,
            });
        }
        let Some(client) = self.client() else { return };
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        client.scopes(
            frame.id,
            Box::new(move |r| {
                let _ = tx.send(Reply::Scopes(r));
                wake();
            }),
        );
    }

    fn evaluate(&mut self, expr: String) {
        let Some(client) = self.client() else {
            self.push(Line::Err("no session".into()));
            return;
        };
        let frame = self
            .selected_frame
            .and_then(|i| self.frames.get(i))
            .map(|f| f.id);
        self.push(Line::Input(expr.clone()));
        let tx = self.reply_tx.clone();
        let wake = self.wake.clone();
        let e = expr.clone();
        client.evaluate(
            &expr,
            frame,
            "repl",
            Box::new(move |r| {
                let _ = tx.send(Reply::Evaluate(e, r));
                wake();
            }),
        );
    }

    pub fn take_actions(&mut self) -> Vec<DebugAction> {
        std::mem::take(&mut self.actions)
    }

    // ---- UI -------------------------------------------------------------------

    /// The Debug button or, during a session, the controls. Draw it in the
    /// editor toolbar.
    pub fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        root: Option<&Path>,
        file: Option<&Path>,
        generated: &[LaunchConfig],
    ) {
        let state = self.state().filter(|st| *st != State::Ended);
        match state {
            None => {
                let r = ui
                    .button(format!("{} {}", ph::BUG, s.t("debug-button")))
                    .tip(s.t("debug-button-tip"));
                if r.clicked() {
                    self.refresh_configs(root, file, generated);
                    self.picker_open = !self.picker_open;
                }
                if self.picker_open {
                    self.picker(ui, s, theme, r.rect, root, file);
                }
            }
            Some(st) => {
                let stopped = st == State::Stopped;
                let running = st == State::Running;
                let label = match st {
                    State::Building => s.t("debug-state-building"),
                    State::Starting => s.t("debug-state-starting"),
                    State::Launching => s.t("debug-state-launching"),
                    State::Running => s.t("debug-state-running"),
                    State::Stopped => s.t("debug-state-stopped"),
                    State::Ended => String::new(),
                };
                hs_ui::toolbar::label(
                    ui,
                    egui::RichText::new(format!("{} {label}", ph::BUG)).color(if stopped {
                        theme.warning
                    } else {
                        theme.text_muted
                    }),
                );
                if ui
                    .add_enabled(
                        stopped,
                        egui::Button::new(format!("{} {}", ph::PLAY, s.t("debug-continue"))),
                    )
                    .tip(s.t("debug-continue-tip"))
                    .clicked()
                {
                    self.continue_();
                }
                if ui
                    .add_enabled(
                        running,
                        egui::Button::new(format!("{} {}", ph::PAUSE, s.t("debug-pause"))),
                    )
                    .tip(s.t("debug-pause-tip"))
                    .clicked()
                {
                    self.pause();
                }
                if ui
                    .add_enabled(
                        stopped,
                        egui::Button::new(format!(
                            "{} {}",
                            ph::ARROW_BEND_DOWN_RIGHT,
                            s.t("debug-step-over")
                        )),
                    )
                    .tip(s.t("debug-step-over-tip"))
                    .clicked()
                {
                    self.step_over();
                }
                if ui
                    .add_enabled(
                        stopped,
                        egui::Button::new(format!(
                            "{} {}",
                            ph::ARROW_LINE_DOWN,
                            s.t("debug-step-into")
                        )),
                    )
                    .tip(s.t("debug-step-into-tip"))
                    .clicked()
                {
                    self.step_into();
                }
                if ui
                    .add_enabled(
                        stopped,
                        egui::Button::new(format!(
                            "{} {}",
                            ph::ARROW_LINE_UP,
                            s.t("debug-step-out")
                        )),
                    )
                    .tip(s.t("debug-step-out-tip"))
                    .clicked()
                {
                    self.step_out();
                }
                if ui
                    .button(format!(
                        "{} {}",
                        ph::ARROW_COUNTER_CLOCKWISE,
                        s.t("debug-restart")
                    ))
                    .tip(s.t("debug-restart-tip"))
                    .clicked()
                {
                    self.restart();
                }
                if ui
                    .button(
                        egui::RichText::new(format!("{} {}", ph::STOP, s.t("debug-stop")))
                            .color(theme.error),
                    )
                    .tip(s.t("debug-stop-tip"))
                    .clicked()
                {
                    self.stop();
                }
                if !running && !stopped {
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(300));
                }
            }
        }
        if ui
            .add(
                egui::Button::new(format!("{} {}", ph::TERMINAL_WINDOW, s.t("debug-panel")))
                    .selected(self.panel_open),
            )
            .tip(s.t("debug-panel-tip"))
            .clicked()
        {
            self.panel_open = !self.panel_open;
        }
    }

    fn picker(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        anchor: egui::Rect,
        root: Option<&Path>,
        file: Option<&Path>,
    ) {
        let id = self.id.with("picker");
        let mut start: Option<LaunchConfig> = None;
        let mut close = false;
        let mut edit = false;
        let mut configure = false;
        let area = egui::Area::new(id)
            .order(egui::Order::Foreground)
            .fixed_pos(egui::pos2(anchor.left(), anchor.bottom() + 4.0))
            .constrain(true)
            .show(ui.ctx(), |ui| {
                egui::Frame::popup(ui.style())
                    .fill(theme.surface)
                    .stroke(egui::Stroke::new(1.0, theme.border))
                    .show(ui, |ui| {
                        ui.set_min_width(360.0);
                        ui.set_max_width(520.0);
                        ui.spacing_mut().item_spacing.y = hs_ui::form::MENU_ROW_GAP;
                        ui.label(
                            egui::RichText::new(s.t("debug-picker-title"))
                                .strong()
                                .color(theme.text_muted),
                        );
                        if self.configs.is_empty() {
                            ui.label(s.t("debug-picker-none"));
                        }
                        let mut generated_rule = false;
                        for cfg in &self.configs {
                            // A rule between the user's own and the ones
                            // made from the build files.
                            if cfg.origin == Origin::Generated && !generated_rule {
                                generated_rule = true;
                                if self
                                    .configs
                                    .first()
                                    .is_some_and(|c| c.origin != Origin::Generated)
                                {
                                    ui.separator();
                                }
                            }
                            let origin = match cfg.origin {
                                Origin::Project => "debug.json",
                                Origin::VsCode => "launch.json",
                                Origin::Generated => "",
                            };
                            let text = if origin.is_empty() {
                                format!("{}  ·  {}", cfg.label, cfg.adapter)
                            } else {
                                format!("{}  ·  {}  ·  {origin}", cfg.label, cfg.adapter)
                            };
                            let found = adapters::resolve(&cfg.adapter, &self.overrides)
                                .is_some_and(|r| r.path.is_some());
                            let rich = if found {
                                egui::RichText::new(text)
                            } else {
                                egui::RichText::new(format!(
                                    "{text}  ({})",
                                    s.t("debug-adapter-not-installed")
                                ))
                                .color(theme.text_muted)
                            };
                            if hs_ui::form::mark_selectable(
                                ui,
                                false,
                                hs_ui::form::Mark::glyph(ph::BUG, Some(theme.error)),
                                rich,
                            )
                            .clicked()
                            {
                                start = Some(cfg.clone());
                            }
                        }
                        ui.separator();
                        if hs_ui::form::mark_selectable(
                            ui,
                            false,
                            hs_ui::form::Mark::glyph(ph::SLIDERS, Some(theme.secondary)),
                            s.t("debug-configs-edit"),
                        )
                        .tip(s.t("debug-configs-edit-tip"))
                        .clicked()
                        {
                            configure = true;
                        }
                        if hs_ui::form::mark_selectable(
                            ui,
                            false,
                            hs_ui::form::Mark::glyph(ph::PENCIL_SIMPLE, Some(theme.text_muted)),
                            s.t("debug-edit-config"),
                        )
                        .tip(s.t("debug-edit-config-tip"))
                        .clicked()
                        {
                            edit = true;
                        }
                    });
            });
        let clicked_outside = ui.input(|i| i.pointer.any_click())
            && !ui
                .input(|i| i.pointer.interact_pos())
                .is_some_and(|p| area.response.rect.contains(p) || anchor.contains(p));
        if clicked_outside || ui.input(|i| i.key_pressed(egui::Key::Escape)) {
            close = true;
        }
        if let Some(cfg) = start {
            self.picker_open = false;
            self.start(s, cfg);
        } else if configure {
            self.picker_open = false;
            self.actions.push(DebugAction::EditConfigs);
        } else if edit {
            self.picker_open = false;
            if let Some(r) = root
                .map(Path::to_path_buf)
                .or_else(|| file.and_then(|f| f.parent().map(Path::to_path_buf)))
            {
                let path = r.join(".hyperstack").join("debug.json");
                if !path.exists() {
                    let _ = std::fs::create_dir_all(r.join(".hyperstack"));
                    let _ = std::fs::write(&path, adapters::template(&r, file));
                }
                self.actions.push(DebugAction::Open(path));
            }
        } else if close {
            self.picker_open = false;
        }
    }

    /// The bottom panel: console, variables, call stack, breakpoints.
    pub fn panel_ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        root: Option<&Path>,
    ) {
        // Claim the whole height the panel was given. `egui::Panel` stores
        // the rect its *content* produced as the panel's remembered size
        // (`inner_response.response.rect`, panel.rs), so content that lays
        // out shorter than the panel ratchets it smaller every frame: this
        // panel lost about 3 px per repaint and settled at its own minimum
        // of ~121 px, which read as the panel resizing itself whenever the
        // mouse moved (BUG-0037). Filling the height keeps the two rects
        // equal, so a dragged size survives.
        //
        // To a whole pixel, and no more: the remembered size came back
        // 1/32 px taller every frame (egui's layout grid rounds up), so the
        // panel crept over the editor while it was open (BUG-0051). Flooring
        // absorbs that step and the size holds.
        let height = ui.available_height().floor();
        ui.set_min_height(height);
        ui.set_max_height(height);
        let mut close = false;
        // Air above the tab row, and an icon and a label on each tab, as
        // every other sub-toolbar has (owner's CR-0040).
        ui.add_space(hs_ui::form::PANE_GAP);
        hs_ui::form::centred_row(ui, |ui| {
            for (tab, icon, key) in [
                (PanelTab::Console, ph::TERMINAL_WINDOW, "debug-tab-console"),
                (
                    PanelTab::Variables,
                    ph::BRACKETS_CURLY,
                    "debug-tab-variables",
                ),
                (PanelTab::Stack, ph::STACK, "debug-tab-stack"),
                (PanelTab::Breakpoints, ph::RECORD, "debug-tab-breakpoints"),
            ] {
                if hs_ui::toolbar::tab(ui, theme, self.tab == tab, icon, &s.t(key)).clicked() {
                    self.tab = tab;
                }
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if ui.small_button(ph::X).tip(s.t("close")).clicked() {
                    close = true;
                }
                if let Some(sess) = &self.session {
                    ui.label(
                        egui::RichText::new(format!(
                            "{}  ·  {}",
                            sess.config.label, sess.adapter_id
                        ))
                        .small()
                        .color(theme.text_muted),
                    );
                }
            });
        });
        ui.separator();
        match self.tab {
            PanelTab::Console => self.console_ui(ui, s, theme),
            PanelTab::Variables => self.variables_ui(ui, s, theme),
            PanelTab::Stack => self.stack_ui(ui, s, theme, root),
            PanelTab::Breakpoints => self.breakpoints_ui(ui, s, theme, root),
        }
        if close {
            self.panel_open = false;
        }
    }

    fn console_ui(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        // Bottom-up: the input row takes its own height at the bottom first,
        // then the output fills exactly what is left above it. Reserving a
        // guessed height for the row made the content taller than the panel,
        // and `egui::Panel` (which keeps the size its content produced) grew
        // it frame after frame to its ceiling, over the editor (BUG-0051).
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            let can_evaluate = self.can_evaluate();
            hs_ui::form::centred_row(ui, |ui| {
                ui.label(egui::RichText::new(">").color(theme.accent));
                // Drawn disabled, with a hint that says why, while there is no
                // paused frame to evaluate in.
                let hint = if can_evaluate {
                    s.t("debug-console-hint")
                } else {
                    s.t("debug-console-hint-disabled")
                };
                let r = ui.add_enabled(
                    can_evaluate,
                    hs_ui::form::line_edit(&mut self.console_input)
                        .hint_text(hint)
                        .desired_width(f32::INFINITY),
                );
                if r.lost_focus()
                    && ui.input(|i| i.key_pressed(egui::Key::Enter))
                    && !self.console_input.trim().is_empty()
                {
                    let expr = std::mem::take(&mut self.console_input);
                    self.evaluate(expr.trim().to_string());
                    r.request_focus();
                }
            });
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                egui::ScrollArea::vertical()
                    .id_salt(self.id.with("console"))
                    .auto_shrink([false, false])
                    .stick_to_bottom(true)
                    // A scroll area never shrinks below 64 px by default; in
                    // a short panel it spilled over the input row, its last
                    // line drawn under the field (BUG-0055).
                    .min_scrolled_height(0.0)
                    .show(ui, |ui| {
                        let font = egui::FontId::new(
                            s.settings.read().editor.font_size,
                            hs_ui::fonts::editor_family(),
                        );
                        for (line, span) in &self.console {
                            // A line that names a level wears the Logs activity's
                            // colour for it on the level word only (CR-0077); the
                            // span was read on push. Only Out and Info lines carry
                            // one; the stream colours stay whole-line without it.
                            let (text, colour) = match line {
                                Line::Out(t) => (t.as_str(), theme.text),
                                Line::Err(t) => (t.as_str(), theme.error),
                                Line::Info(t) if span.is_some() => (t.as_str(), theme.text),
                                Line::Info(t) => (t.as_str(), theme.text_muted),
                                Line::Input(t) => (t.as_str(), theme.accent),
                            };
                            let prefix = if matches!(line, Line::Input(_)) {
                                "> "
                            } else {
                                ""
                            };
                            let job = hs_ui::loglevel::line_job(
                                theme,
                                &format!("{prefix}{text}"),
                                span.as_ref(),
                                font.clone(),
                                colour,
                            );
                            ui.add(egui::Label::new(job).wrap());
                        }
                    });
            });
        });
    }

    fn variables_ui(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme) {
        if self.scopes.is_empty() {
            ui.label(egui::RichText::new(s.t("debug-variables-none")).color(theme.text_muted));
            return;
        }
        let mut to_load: Vec<i64> = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("vars"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let scopes = self.scopes.clone();
                for scope in scopes {
                    let open = self.expanded.contains(&scope.variables_reference);
                    let header = ui.add(
                        egui::Button::new(format!(
                            "{} {}",
                            if open {
                                ph::CARET_DOWN
                            } else {
                                ph::CARET_RIGHT
                            },
                            scope.name
                        ))
                        .frame(false),
                    );
                    if header.clicked() {
                        if open {
                            self.expanded.remove(&scope.variables_reference);
                        } else {
                            self.expanded.insert(scope.variables_reference);
                            if !self.vars.contains_key(&scope.variables_reference) {
                                to_load.push(scope.variables_reference);
                            }
                        }
                    }
                    if open {
                        self.variable_rows(ui, theme, scope.variables_reference, 1, &mut to_load);
                    }
                }
            });
        for r in to_load {
            self.request_variables(r);
        }
    }

    fn variable_rows(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        reference: i64,
        depth: usize,
        to_load: &mut Vec<i64>,
    ) {
        let Some(vars) = self.vars.get(&reference).cloned() else {
            ui.add_space(2.0);
            ui.label(egui::RichText::new("…").color(theme.text_muted));
            return;
        };
        for v in vars {
            let has_children = v.variables_reference > 0;
            let open = has_children && self.expanded.contains(&v.variables_reference);
            ui.horizontal(|ui| {
                ui.add_space(depth as f32 * 16.0);
                // The caret is a Phosphor glyph, which the monospace font
                // does not have (it drew as an empty box): the caret goes in
                // the body font and only the name is monospace. A leaf takes
                // a transparent caret so every name starts at the same x.
                let caret = if open {
                    ph::CARET_DOWN
                } else {
                    ph::CARET_RIGHT
                };
                let colour = ui.visuals().text_color();
                let mut job = egui::text::LayoutJob::default();
                job.append(
                    &format!("{caret} "),
                    0.0,
                    egui::TextFormat::simple(
                        egui::TextStyle::Body.resolve(ui.style()),
                        if has_children {
                            colour
                        } else {
                            egui::Color32::TRANSPARENT
                        },
                    ),
                );
                job.append(
                    &v.name,
                    0.0,
                    egui::TextFormat::simple(
                        egui::TextStyle::Monospace.resolve(ui.style()),
                        colour,
                    ),
                );
                let r = ui.add(egui::Button::new(job).frame(false));
                if r.clicked() && has_children {
                    if open {
                        self.expanded.remove(&v.variables_reference);
                    } else {
                        self.expanded.insert(v.variables_reference);
                        if !self.vars.contains_key(&v.variables_reference) {
                            to_load.push(v.variables_reference);
                        }
                    }
                }
                ui.add(
                    egui::Label::new(egui::RichText::new(&v.value).monospace().color(theme.text))
                        .truncate()
                        .selectable(true),
                );
                if let Some(t) = &v.r#type {
                    ui.label(egui::RichText::new(t).small().color(theme.text_muted));
                }
            });
            if open {
                self.variable_rows(ui, theme, v.variables_reference, depth + 1, to_load);
            }
        }
    }

    fn stack_ui(&mut self, ui: &mut egui::Ui, s: &Services, theme: &Theme, root: Option<&Path>) {
        if self.frames.is_empty() {
            ui.label(egui::RichText::new(s.t("debug-stack-none")).color(theme.text_muted));
            return;
        }
        let mut pick: Option<usize> = None;
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("stack"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                if self.threads.len() > 1
                    && let Some(t) = self
                        .current_thread
                        .and_then(|id| self.threads.iter().find(|t| t.id == id))
                {
                    ui.label(egui::RichText::new(&t.name).small().color(theme.text_muted));
                }
                for (i, f) in self.frames.iter().enumerate() {
                    // A class without a file is named by its address:
                    // shown as the class, the address in the tooltip.
                    let address = f.path().filter(|p| p.contains("://"));
                    let loc = f
                        .path()
                        .map(|p| {
                            if address.is_some() {
                                return format!("{}:{}", address_class(p), f.line);
                            }
                            let p = Path::new(p);
                            let shown = root
                                .and_then(|r| p.strip_prefix(r).ok())
                                .unwrap_or(p)
                                .to_string_lossy()
                                .to_string();
                            format!("{shown}:{}", f.line)
                        })
                        .unwrap_or_default();
                    let subtle = f.presentation_hint.as_deref() == Some("subtle");
                    let text = format!("{}    {loc}", f.name);
                    let rich = if subtle {
                        egui::RichText::new(text).color(theme.text_muted)
                    } else {
                        egui::RichText::new(text)
                    };
                    let mut row = hs_ui::form::add_selectable(
                        ui,
                        egui::Button::selectable(self.selected_frame == Some(i), rich),
                    );
                    if let Some(a) = address {
                        row = row.tip(a.to_string());
                    }
                    if row.clicked() {
                        pick = Some(i);
                    }
                }
            });
        if let Some(i) = pick {
            self.select_frame(i);
        }
    }

    fn breakpoints_ui(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        root: Option<&Path>,
    ) {
        let all: Vec<(PathBuf, u32)> = self
            .breakpoints
            .iter()
            .flat_map(|(p, lines)| lines.iter().map(move |l| (p.clone(), *l)))
            .collect();
        if all.is_empty() {
            ui.label(egui::RichText::new(s.t("debug-breakpoints-none")).color(theme.text_muted));
            return;
        }
        let mut remove: Option<(PathBuf, u32)> = None;
        let mut go: Option<(PathBuf, u32)> = None;
        egui::ScrollArea::vertical()
            .id_salt(self.id.with("bps"))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (p, l) in &all {
                    ui.horizontal(|ui| {
                        if ui
                            .small_button(ph::TRASH)
                            .tip(s.t("debug-breakpoint-remove"))
                            .clicked()
                        {
                            remove = Some((p.clone(), *l));
                        }
                        let verified = self
                            .verified
                            .get(&(p.clone(), *l))
                            .copied()
                            .unwrap_or(self.session.is_none());
                        ui.colored_label(
                            if verified {
                                theme.error
                            } else {
                                theme.text_muted
                            },
                            ph::CIRCLE,
                        );
                        let shown = root
                            .and_then(|r| p.strip_prefix(r).ok())
                            .unwrap_or(p)
                            .to_string_lossy()
                            .to_string();
                        if ui
                            .add(egui::Button::new(format!("{shown}:{l}")).frame(false))
                            .clicked()
                        {
                            go = Some((p.clone(), *l));
                        }
                    });
                }
            });
        if let Some((p, l)) = remove {
            self.toggle_breakpoint(&p, l);
        }
        if let Some((path, line)) = go {
            self.actions.push(DebugAction::GoTo { path, line });
        }
    }
}

impl Drop for Debugger {
    fn drop(&mut self) {
        if let Some(c) = self.client() {
            c.disconnect(true);
        }
    }
}

/// Run a build step on a thread, streaming its output.
fn run_build(
    step: adapters::BuildStep,
    wake: Arc<dyn Fn() + Send + Sync>,
) -> mpsc::Receiver<BuildMsg> {
    let (tx, rx) = mpsc::channel();
    std::thread::Builder::new()
        .name("debug-build".into())
        .spawn(move || {
            let mut cmd = std::process::Command::new(&step.command);
            cmd.args(&step.args)
                .current_dir(&step.cwd)
                .stdin(std::process::Stdio::null())
                .stdout(std::process::Stdio::piped())
                .stderr(std::process::Stdio::piped());
            #[cfg(windows)]
            {
                use std::os::windows::process::CommandExt;
                cmd.creation_flags(0x0800_0000);
            }
            let mut child = match cmd.spawn() {
                Ok(c) => c,
                Err(e) => {
                    let _ = tx.send(BuildMsg::Done(Err(format!("{}: {e}", step.command))));
                    wake();
                    return;
                }
            };
            let out = child.stdout.take();
            let err = child.stderr.take();
            let tx2 = tx.clone();
            let w2 = wake.clone();
            let t = std::thread::spawn(move || {
                if let Some(o) = out {
                    for line in BufReader::new(o).lines().map_while(Result::ok) {
                        let _ = tx2.send(BuildMsg::Line(line));
                        w2();
                    }
                }
            });
            if let Some(e) = err {
                for line in BufReader::new(e).lines().map_while(Result::ok) {
                    let _ = tx.send(BuildMsg::Line(line));
                    wake();
                }
            }
            let _ = t.join();
            let result = match child.wait() {
                Ok(st) if st.success() => Ok(()),
                Ok(st) => Err(format!("{} failed ({st})", step.command)),
                Err(e) => Err(e.to_string()),
            };
            let _ = tx.send(BuildMsg::Done(result));
            wake();
        })
        .expect("spawn build thread");
    rx
}

/// The file a stack frame is in, when it is one that can be shown: a
/// frame of a class without a source file here is named by an address
/// (`jdt://contents/java.base/java.lang/Thread.class?…` from the Java
/// debugger), and opening that made an empty tab (BUG-0180).
fn frame_file(frame: &StackFrame) -> Option<PathBuf> {
    let path = frame
        .path()
        .filter(|p| !p.is_empty() && !p.contains("://"))?;
    (frame.line > 0).then(|| PathBuf::from(path))
}

/// The class an address names, for Call Stack: the Java debugger's
/// `jdt://contents/java.base/java.lang/Thread.class?=…` is
/// `java.lang.Thread` - what follows the module or jar, without the
/// query. Another address is its last part.
fn address_class(address: &str) -> String {
    let path = address.split(['?', '#']).next().unwrap_or(address);
    let path = path.split_once("://").map_or(path, |(_, rest)| rest);
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty()).collect();
    // The host (`contents`), the module or jar, then the package and class.
    let name = match parts.as_slice() {
        [_, _, class @ ..] if !class.is_empty() => class.join("."),
        [.., last] => (*last).to_string(),
        [] => return address.to_string(),
    };
    name.strip_suffix(".class").unwrap_or(&name).to_string()
}

#[cfg(test)]
mod bug52_tests {
    use super::*;

    fn frame(line: u32) -> StackFrame {
        serde_json::from_value(serde_json::json!({
            "id": 1, "name": "main", "line": line, "column": 1,
            "source": { "path": "app.py" }
        }))
        .expect("a stack frame")
    }

    /// BUG-0180: a frame of a class that has no file here (the JDK's
    /// `Thread.class`, which the Java debugger names by a `jdt://`
    /// address) is not a file to open; a frame of a source file is.
    #[test]
    fn a_frame_without_a_file_is_not_opened() {
        let named = |path: &str| -> StackFrame {
            serde_json::from_value(serde_json::json!({
                "id": 1, "name": "run", "line": 1575, "column": 1,
                "source": { "path": path }
            }))
            .expect("a stack frame")
        };
        assert_eq!(frame_file(&frame(3)), Some(PathBuf::from("app.py")));
        assert_eq!(
            frame_file(&named(
                "jdt://contents/java.base/java.lang/Thread.class?=shop-batch/%3Cjava.lang(Thread.class"
            )),
            None
        );
        assert_eq!(frame_file(&named("")), None);
        assert_eq!(frame_file(&frame(0)), None, "a frame without a line");
        let mut bare = frame(3);
        bare.source = None;
        assert_eq!(frame_file(&bare), None);
    }

    /// CR-0123: Call Stack names a class without a file by the class,
    /// not by the whole address the debugger gave.
    #[test]
    fn an_address_is_shown_as_its_class() {
        assert_eq!(
            address_class(
                "jdt://contents/java.base/java.lang/Thread.class?=jdt.ls-java-project/C:%5C/Java%5C/jdk-17.0.16%5C/lib%5C/jrt-fs.jar%60java.base=/javadoc_location=/https:%5C/%5C/docs.oracle.com%5C/en%5C/java%5C/javase%5C/17%5C/docs%5C/api%5C/=/%3Cjava.lang(Thread.class"
            ),
            "java.lang.Thread"
        );
        assert_eq!(
            address_class("jdt://contents/guava-33.jar/com.google.common.collect/Lists.class?=x"),
            "com.google.common.collect.Lists"
        );
        assert_eq!(address_class("jdt://contents/Thread.class"), "Thread");
        assert_eq!(address_class("memory://"), "memory://");
    }

    /// Once a session ends, nothing of its last pause is shown: the Call
    /// Stack and Variables tabs fall back to their empty state; the
    /// console keeps the run's output (BUG-0052).
    #[test]
    fn stopping_a_session_clears_its_last_pause() {
        let mut d = Debugger::blank(Arc::new(|| {}), egui::Id::new("t"));
        d.threads = vec![
            serde_json::from_value(serde_json::json!({ "id": 1, "name": "MainThread" }))
                .expect("a thread"),
        ];
        d.current_thread = Some(1);
        d.frames = vec![frame(16), frame(20)];
        d.selected_frame = Some(0);
        d.scopes = vec![
            serde_json::from_value(serde_json::json!({
                "name": "Locals", "variablesReference": 7, "expensive": false
            }))
            .expect("a scope"),
        ];
        d.vars.insert(7, Vec::new());
        d.expanded.insert(7);
        d.stopped_at = Some((PathBuf::from("app.py"), 16));
        d.console.push((Line::Out("hello".into()), None));

        d.stop();

        assert!(d.threads.is_empty(), "threads");
        assert!(d.current_thread.is_none(), "current thread");
        assert!(d.frames.is_empty(), "frames");
        assert!(d.selected_frame.is_none(), "selected frame");
        assert!(d.scopes.is_empty(), "scopes");
        assert!(d.vars.is_empty(), "variables");
        assert!(d.expanded.is_empty(), "expanded rows");
        assert!(d.stopped_at.is_none(), "stopped line");
        assert_eq!(d.console.len(), 1, "the console keeps the run's output");
    }

    /// A debugger with a session in `state` and no adapter process.
    fn with_session(state: State) -> Debugger {
        let mut d = Debugger::blank(Arc::new(|| {}), egui::Id::new("t"));
        let (events_tx, events) = mpsc::channel();
        d.session = Some(Session {
            config: LaunchConfig {
                label: "app".into(),
                adapter: "debugpy".into(),
                request: "launch".into(),
                arguments: Default::default(),
                build: None,
                cwd: PathBuf::from("."),
                origin: adapters::Origin::Generated,
            },
            adapter_id: "debugpy".into(),
            state,
            client: None,
            pending_client: None,
            events,
            events_tx,
            build: None,
            resolved: adapters::resolve("debugpy", &[]).expect("debugpy is known"),
        });
        d
    }

    /// BUG-0220: the console keeps its newest lines and no more than its
    /// limit, however much a program prints.
    #[test]
    fn the_console_keeps_no_more_than_its_limit() {
        let mut d = with_session(State::Running);
        for n in 0..CONSOLE_CAP + 1000 {
            d.push(Line::Out(format!("line {n}")));
        }
        assert_eq!(d.console.len(), CONSOLE_CAP);
        let text = |i: usize| match &d.console[i].0 {
            Line::Out(t) => t.clone(),
            _ => String::new(),
        };
        assert_eq!(text(0), "line 1000", "the oldest lines went");
        assert_eq!(text(CONSOLE_CAP - 1), format!("line {}", CONSOLE_CAP + 999));
    }

    /// The console's evaluate field works only while the program is
    /// paused: not before a session, not while running, not once ended.
    #[test]
    fn evaluate_needs_a_paused_program() {
        let d = Debugger::blank(Arc::new(|| {}), egui::Id::new("t"));
        assert!(!d.can_evaluate(), "no session");
        assert!(!with_session(State::Running).can_evaluate(), "running");
        let mut d = with_session(State::Stopped);
        assert!(d.can_evaluate(), "paused");
        d.stop();
        assert!(!d.can_evaluate(), "after Stop");
    }

    /// After Stop, the first end event adds "Stopped by the user." once;
    /// a program that ends by itself keeps only the adapter's own line.
    #[test]
    fn stop_says_the_user_stopped_the_run() {
        let mut d = with_session(State::Running);
        d.stop();
        assert_eq!(d.take_stop_line(), Some("debug-stopped-by-user"));
        assert_eq!(d.take_stop_line(), None, "said once");

        let mut d = with_session(State::Running);
        assert_eq!(d.take_stop_line(), None, "ended by itself");

        // Stop on a session that has already ended stops nothing.
        let mut d = with_session(State::Ended);
        d.stop();
        assert_eq!(d.take_stop_line(), None, "nothing was running");
    }
}
