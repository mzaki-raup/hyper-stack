//! One language server process: JSON-RPC 2.0 over stdio with
//! `Content-Length` framing. A reader thread parses responses and server
//! messages, and a writer thread sends ours, so that a server that does
//! not read never holds the caller (BUG-0214). The client is `Send + Sync` and cheap to share.

use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Condvar, Mutex, mpsc};
use std::time::Duration;

use serde_json::{Value, json};

use crate::text::Encoding;
use crate::types::{Diagnostic, Position, TextEdit};

/// Runs on the reader thread when the server answers (or the request
/// cannot be answered any more).
pub type Callback = Box<dyn FnOnce(Result<Value, RpcError>) + Send + 'static>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RpcError {
    pub code: i64,
    pub message: String,
}

impl std::fmt::Display for RpcError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{} ({})", self.message, self.code)
    }
}

/// What the server tells the editor without being asked.
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    /// `initialize` answered: documents can be opened.
    Ready { name: String, version: String },
    Diagnostics {
        uri: String,
        version: Option<i64>,
        diagnostics: Vec<Diagnostic>,
    },
    /// `$/progress` (indexing, loading); `done` ends the token.
    Progress {
        token: String,
        title: String,
        message: Option<String>,
        percentage: Option<u32>,
        done: bool,
    },
    /// `window/logMessage`.
    Log { text: String },
    /// `window/showMessage`: 1 error, 2 warning, 3 info, 4 log.
    ShowMessage { kind: u8, text: String },
    /// `workspace/applyEdit`: edits per document URI, already accepted.
    ApplyEdit {
        label: Option<String>,
        edits: Vec<(String, Vec<TextEdit>)>,
    },
    /// The process is gone: it crashed, or shutdown finished.
    Exited { error: Option<String> },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    Starting,
    Ready,
    Stopping,
    Dead,
}

/// What the server said it can do, reduced to what the editor asks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Capabilities {
    pub position_encoding: Encoding,
    pub completion: bool,
    pub completion_triggers: Vec<String>,
    pub hover: bool,
    pub definition: bool,
    pub references: bool,
    pub implementation: bool,
    pub type_definition: bool,
    pub document_symbol: bool,
    pub formatting: bool,
    pub rename: bool,
    /// 0 none, 1 full, 2 incremental (the client always sends full text).
    pub sync_kind: u8,
}

impl Default for Capabilities {
    fn default() -> Self {
        Self {
            position_encoding: Encoding::Utf16,
            completion: false,
            completion_triggers: Vec::new(),
            hover: false,
            definition: false,
            references: false,
            implementation: false,
            type_definition: false,
            document_symbol: false,
            formatting: false,
            rename: false,
            sync_kind: 1,
        }
    }
}

impl Capabilities {
    fn parse(v: &Value) -> Self {
        let caps = v.get("capabilities").cloned().unwrap_or(Value::Null);
        let has = |k: &str| {
            !matches!(
                caps.get(k),
                None | Some(Value::Null) | Some(Value::Bool(false))
            )
        };
        let sync_kind = match caps.get("textDocumentSync") {
            Some(Value::Number(n)) => n.as_u64().unwrap_or(1) as u8,
            Some(Value::Object(o)) => o.get("change").and_then(Value::as_u64).unwrap_or(1) as u8,
            _ => 1,
        };
        Self {
            position_encoding: caps
                .get("positionEncoding")
                .and_then(Value::as_str)
                .map(Encoding::parse)
                .unwrap_or_default(),
            completion: has("completionProvider"),
            completion_triggers: caps
                .get("completionProvider")
                .and_then(|c| c.get("triggerCharacters"))
                .and_then(Value::as_array)
                .map(|a| {
                    a.iter()
                        .filter_map(Value::as_str)
                        .map(str::to_string)
                        .collect()
                })
                .unwrap_or_default(),
            hover: has("hoverProvider"),
            definition: has("definitionProvider"),
            references: has("referencesProvider"),
            implementation: has("implementationProvider"),
            type_definition: has("typeDefinitionProvider"),
            document_symbol: has("documentSymbolProvider"),
            formatting: has("documentFormattingProvider"),
            rename: has("renameProvider"),
            sync_kind,
        }
    }
}

/// One message on its way to the server.
struct Message {
    body: Vec<u8>,
    /// The document this is the whole new text of.
    text_of: Option<String>,
}

impl From<Vec<u8>> for Message {
    fn from(body: Vec<u8>) -> Self {
        Self {
            body,
            text_of: None,
        }
    }
}

/// Add `m` to what waits. A document's new text takes the place of an older
/// one that has not gone out, so a slow server costs one text a document.
fn enqueue(waiting: &mut VecDeque<Message>, m: Message) {
    if m.text_of.is_some() {
        waiting.retain(|w| w.text_of != m.text_of);
    }
    waiting.push_back(m);
}

/// What the writer thread has still to send.
#[derive(Default)]
struct Outbox {
    /// The messages, and whether the server is gone.
    waiting: Mutex<(VecDeque<Message>, bool)>,
    changed: Condvar,
}

impl Outbox {
    fn put(&self, m: Message) {
        let mut w = self.waiting.lock().unwrap();
        if !w.1 {
            enqueue(&mut w.0, m);
            self.changed.notify_one();
        }
    }

    /// End the writer thread, which lets go of the server's input.
    fn close(&self) {
        let mut w = self.waiting.lock().unwrap();
        w.0.clear();
        w.1 = true;
        self.changed.notify_one();
    }

    /// The next message, waited for; `None` once closed.
    fn next(&self) -> Option<Message> {
        let mut w = self.waiting.lock().unwrap();
        loop {
            if w.1 {
                return None;
            }
            match w.0.pop_front() {
                Some(m) => return Some(m),
                None => w = self.changed.wait(w).unwrap(),
            }
        }
    }
}

struct Inner {
    name: String,
    child: Mutex<Option<Child>>,
    out: Arc<Outbox>,
    next_id: AtomicI64,
    pending: Mutex<HashMap<i64, (String, Callback)>>,
    state: Mutex<State>,
    caps: Mutex<Capabilities>,
    /// Messages written before `initialize` was answered.
    queue: Mutex<VecDeque<Message>>,
    /// The last lines the server wrote to stderr, for the exit report.
    stderr_tail: Mutex<Vec<String>>,
    events: mpsc::Sender<Event>,
    wake: Arc<dyn Fn() + Send + Sync>,
}

/// A running language server.
#[derive(Clone)]
pub struct Client {
    inner: Arc<Inner>,
}

impl Client {
    /// Start `command args…` for the project at `root`. Events go to
    /// `events`; `wake` is called after each so the UI repaints.
    /// `options` is the server's own `initializationOptions`, when it
    /// takes any (the Java server's `bundles`).
    pub fn spawn(
        name: &str,
        command: &Path,
        args: &[String],
        root: &Path,
        options: Option<Value>,
        events: mpsc::Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> std::io::Result<Self> {
        let mut cmd = Command::new(command);
        cmd.args(args)
            .current_dir(root)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        let mut child = cmd.spawn()?;
        let stdin = child.stdin.take().expect("piped stdin");
        let stdout = child.stdout.take().expect("piped stdout");
        let stderr = child.stderr.take();
        let client = Self::from_streams(
            name,
            stdout,
            stdin,
            Some(child),
            root,
            options,
            events,
            wake,
        );
        if let Some(err) = stderr {
            let inner = client.inner.clone();
            std::thread::Builder::new()
                .name(format!("lsp-{name}-stderr"))
                .spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        tracing::debug!(server = %inner.name, "{line}");
                        let mut tail = inner.stderr_tail.lock().unwrap();
                        tail.push(line);
                        if tail.len() > 20 {
                            tail.remove(0);
                        }
                    }
                })
                .ok();
        }
        Ok(client)
    }

    /// A client over any pair of streams (tests use an in-process pipe).
    /// `initialize` is sent at once.
    #[allow(clippy::too_many_arguments)] // reason: a constructor over two streams and two sinks
    pub fn from_streams(
        name: &str,
        reader: impl Read + Send + 'static,
        writer: impl Write + Send + 'static,
        child: Option<Child>,
        root: &Path,
        options: Option<Value>,
        events: mpsc::Sender<Event>,
        wake: Arc<dyn Fn() + Send + Sync>,
    ) -> Self {
        let out = Arc::new(Outbox::default());
        {
            let (out, name) = (out.clone(), name.to_string());
            std::thread::Builder::new()
                .name(format!("lsp-{name}-write"))
                .spawn(move || writer_loop(&out, writer, &name))
                .expect("spawn writer thread");
        }
        let inner = Arc::new(Inner {
            name: name.to_string(),
            child: Mutex::new(child),
            out,
            next_id: AtomicI64::new(1),
            pending: Mutex::new(HashMap::new()),
            state: Mutex::new(State::Starting),
            caps: Mutex::new(Capabilities::default()),
            queue: Mutex::new(VecDeque::new()),
            stderr_tail: Mutex::new(Vec::new()),
            events,
            wake,
        });
        let client = Self { inner };
        {
            let inner = client.inner.clone();
            std::thread::Builder::new()
                .name(format!("lsp-{name}"))
                .spawn(move || reader_loop(inner, reader))
                .expect("spawn reader thread");
        }
        client.initialize(root, options);
        client
    }

    pub fn name(&self) -> &str {
        &self.inner.name
    }

    pub fn state(&self) -> State {
        *self.inner.state.lock().unwrap()
    }

    pub fn capabilities(&self) -> Capabilities {
        self.inner.caps.lock().unwrap().clone()
    }

    pub fn encoding(&self) -> Encoding {
        self.inner.caps.lock().unwrap().position_encoding
    }

    fn initialize(&self, root: &Path, options: Option<Value>) {
        let root_uri = crate::uri::from_path(root);
        let name = root
            .file_name()
            .map(|n| n.to_string_lossy().to_string())
            .unwrap_or_default();
        let mut params = json!({
            "processId": std::process::id(),
            "clientInfo": {"name": "HyperStack", "version": env!("CARGO_PKG_VERSION")},
            "rootUri": root_uri,
            "workspaceFolders": [{"uri": root_uri, "name": name}],
            "capabilities": {
                "general": {"positionEncodings": ["utf-8", "utf-16"]},
                "workspace": {
                    "applyEdit": true,
                    "workspaceEdit": {"documentChanges": true},
                    "configuration": true,
                    "workspaceFolders": true,
                    "didChangeWatchedFiles": {"dynamicRegistration": false}
                },
                "textDocument": {
                    "synchronization": {"didSave": true, "dynamicRegistration": false},
                    "completion": {
                        "completionItem": {
                            "snippetSupport": true,
                            "documentationFormat": ["markdown", "plaintext"],
                            "insertReplaceSupport": true,
                            "deprecatedSupport": true
                        },
                        "completionItemKind": {"valueSet": (1..=25).collect::<Vec<u8>>()},
                        "contextSupport": true
                    },
                    "hover": {"contentFormat": ["markdown", "plaintext"]},
                    "definition": {"linkSupport": true},
                    "references": {},
                    "implementation": {"linkSupport": true},
                    "typeDefinition": {"linkSupport": true},
                    "documentSymbol": {"hierarchicalDocumentSymbolSupport": true},
                    "publishDiagnostics": {"relatedInformation": false},
                    "formatting": {},
                    "rename": {"prepareSupport": false}
                },
                "window": {"workDoneProgress": true}
            },
            "trace": "off"
        });
        if let Some(options) = options {
            params["initializationOptions"] = options;
        }
        let inner = self.inner.clone();
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        self.inner.pending.lock().unwrap().insert(
            id,
            (
                "initialize".into(),
                Box::new(move |result| match result {
                    Ok(v) => {
                        *inner.caps.lock().unwrap() = Capabilities::parse(&v);
                        let (name, version) = v
                            .get("serverInfo")
                            .map(|s| {
                                (
                                    s.get("name")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                    s.get("version")
                                        .and_then(Value::as_str)
                                        .unwrap_or_default()
                                        .to_string(),
                                )
                            })
                            .unwrap_or_default();
                        *inner.state.lock().unwrap() = State::Ready;
                        inner.out.put(notification("initialized", json!({})).into());
                        let queued = std::mem::take(&mut *inner.queue.lock().unwrap());
                        for m in queued {
                            inner.out.put(m);
                        }
                        emit(&inner, Event::Ready { name, version });
                    }
                    Err(e) => {
                        tracing::warn!(server = %inner.name, "initialize failed: {e}");
                        *inner.state.lock().unwrap() = State::Dead;
                        emit(
                            &inner,
                            Event::Exited {
                                error: Some(format!("initialize failed: {e}")),
                            },
                        );
                    }
                }),
            ),
        );
        self.inner.out.put(request(id, "initialize", params).into());
    }

    /// Send a request; `cb` runs on the reader thread with the result.
    pub fn request(&self, method: &str, params: Value, cb: Callback) {
        let state = self.state();
        if matches!(state, State::Dead | State::Stopping) {
            cb(Err(RpcError {
                code: -32099,
                message: format!("{} is not running", self.inner.name),
            }));
            return;
        }
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        self.inner
            .pending
            .lock()
            .unwrap()
            .insert(id, (method.to_string(), cb));
        let msg = request(id, method, params);
        if state == State::Starting {
            enqueue(&mut self.inner.queue.lock().unwrap(), msg.into());
        } else {
            self.inner.out.put(msg.into());
        }
    }

    pub fn notify(&self, method: &str, params: Value) {
        self.tell(notification(method, params).into());
    }

    fn tell(&self, m: Message) {
        match self.state() {
            State::Dead | State::Stopping => {}
            State::Starting => enqueue(&mut self.inner.queue.lock().unwrap(), m),
            State::Ready => self.inner.out.put(m),
        }
    }

    // ---- document sync -------------------------------------------------

    pub fn did_open(&self, uri: &str, language_id: &str, version: i64, text: &str) {
        self.notify(
            "textDocument/didOpen",
            json!({"textDocument": {"uri": uri, "languageId": language_id, "version": version, "text": text}}),
        );
    }

    /// Full-text sync: the whole document after every (debounced) change.
    pub fn did_change_full(&self, uri: &str, version: i64, text: &str) {
        self.tell(Message {
            body: notification(
                "textDocument/didChange",
                json!({"textDocument": {"uri": uri, "version": version}, "contentChanges": [{"text": text}]}),
            ),
            text_of: Some(uri.to_string()),
        });
    }

    pub fn did_save(&self, uri: &str, text: Option<&str>) {
        let mut params = json!({"textDocument": {"uri": uri}});
        if let Some(t) = text {
            params["text"] = Value::String(t.to_string());
        }
        self.notify("textDocument/didSave", params);
    }

    pub fn did_close(&self, uri: &str) {
        self.notify(
            "textDocument/didClose",
            json!({"textDocument": {"uri": uri}}),
        );
    }

    // ---- requests --------------------------------------------------------

    pub fn completion(&self, uri: &str, pos: Position, trigger: Option<&str>, cb: Callback) {
        let context = match trigger {
            Some(t) => json!({"triggerKind": 2, "triggerCharacter": t}),
            None => json!({"triggerKind": 1}),
        };
        self.request(
            "textDocument/completion",
            json!({"textDocument": {"uri": uri}, "position": pos, "context": context}),
            cb,
        );
    }

    pub fn hover(&self, uri: &str, pos: Position, cb: Callback) {
        self.request(
            "textDocument/hover",
            json!({"textDocument": {"uri": uri}, "position": pos}),
            cb,
        );
    }

    pub fn definition(&self, uri: &str, pos: Position, cb: Callback) {
        self.request(
            "textDocument/definition",
            json!({"textDocument": {"uri": uri}, "position": pos}),
            cb,
        );
    }

    pub fn references(&self, uri: &str, pos: Position, cb: Callback) {
        self.request(
            "textDocument/references",
            json!({"textDocument": {"uri": uri}, "position": pos, "context": {"includeDeclaration": true}}),
            cb,
        );
    }

    /// The implementations of the interface, trait or abstract method at
    /// `pos`.
    pub fn implementation(&self, uri: &str, pos: Position, cb: Callback) {
        self.request(
            "textDocument/implementation",
            json!({"textDocument": {"uri": uri}, "position": pos}),
            cb,
        );
    }

    /// Where the type of the symbol at `pos` is declared.
    pub fn type_definition(&self, uri: &str, pos: Position, cb: Callback) {
        self.request(
            "textDocument/typeDefinition",
            json!({"textDocument": {"uri": uri}, "position": pos}),
            cb,
        );
    }

    /// The document's outline: classes, methods, fields.
    pub fn document_symbols(&self, uri: &str, cb: Callback) {
        self.request(
            "textDocument/documentSymbol",
            json!({"textDocument": {"uri": uri}}),
            cb,
        );
    }

    pub fn formatting(&self, uri: &str, tab_size: u32, insert_spaces: bool, cb: Callback) {
        self.request(
            "textDocument/formatting",
            json!({"textDocument": {"uri": uri}, "options": {"tabSize": tab_size, "insertSpaces": insert_spaces}}),
            cb,
        );
    }

    pub fn rename(&self, uri: &str, pos: Position, new_name: &str, cb: Callback) {
        self.request(
            "textDocument/rename",
            json!({"textDocument": {"uri": uri}, "position": pos, "newName": new_name}),
            cb,
        );
    }

    /// Ask the server to stop: `shutdown`, then `exit` once it answers;
    /// the process is killed if it is still there after a moment.
    /// `workspace/executeCommand`: one of the commands the server (or a
    /// plugin loaded into it) offers, with its arguments.
    pub fn execute_command(&self, command: &str, arguments: Value, cb: Callback) {
        self.request(
            "workspace/executeCommand",
            json!({"command": command, "arguments": arguments}),
            cb,
        );
    }

    pub fn shutdown(&self) {
        if matches!(self.state(), State::Dead | State::Stopping) {
            return;
        }
        let inner = self.inner.clone();
        let id = self.inner.next_id.fetch_add(1, Ordering::Relaxed);
        self.inner.pending.lock().unwrap().insert(
            id,
            (
                "shutdown".into(),
                Box::new(move |_| {
                    inner.out.put(notification("exit", Value::Null).into());
                }),
            ),
        );
        let was_ready = self.state() == State::Ready;
        *self.inner.state.lock().unwrap() = State::Stopping;
        if was_ready {
            self.inner
                .out
                .put(request(id, "shutdown", Value::Null).into());
        } else {
            // Never initialised: nothing to wait for.
            self.inner.out.put(notification("exit", Value::Null).into());
        }
        let inner = self.inner.clone();
        std::thread::spawn(move || {
            for _ in 0..20 {
                std::thread::sleep(Duration::from_millis(100));
                let mut child = inner.child.lock().unwrap();
                match child.as_mut().map(|c| c.try_wait()) {
                    Some(Ok(None)) => continue,
                    _ => return,
                }
            }
            if let Some(c) = inner.child.lock().unwrap().as_mut() {
                let _ = c.kill();
            }
        });
    }
}

impl Drop for Inner {
    fn drop(&mut self) {
        self.out.close();
        if let Some(c) = self.child.get_mut().unwrap().as_mut() {
            let _ = c.kill();
            let _ = c.wait();
        }
    }
}

fn request(id: i64, method: &str, params: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "method": method, "params": params}))
        .unwrap_or_default()
}

fn notification(method: &str, params: Value) -> Vec<u8> {
    let mut m = json!({"jsonrpc": "2.0", "method": method});
    if !params.is_null() {
        m["params"] = params;
    }
    serde_json::to_vec(&m).unwrap_or_default()
}

fn response(id: &Value, result: Value) -> Vec<u8> {
    serde_json::to_vec(&json!({"jsonrpc": "2.0", "id": id, "result": result})).unwrap_or_default()
}

fn error_response(id: &Value, code: i64, message: &str) -> Vec<u8> {
    serde_json::to_vec(
        &json!({"jsonrpc": "2.0", "id": id, "error": {"code": code, "message": message}}),
    )
    .unwrap_or_default()
}

fn writer_loop(out: &Outbox, mut w: impl Write, name: &str) {
    while let Some(m) = out.next() {
        let header = format!("Content-Length: {}\r\n\r\n", m.body.len());
        let ok = w
            .write_all(header.as_bytes())
            .and_then(|_| w.write_all(&m.body))
            .and_then(|_| w.flush());
        if let Err(e) = ok {
            tracing::warn!(server = %name, "write failed: {e}");
            out.close();
        }
    }
}

fn emit(inner: &Inner, ev: Event) {
    let _ = inner.events.send(ev);
    (inner.wake)();
}

fn reader_loop(inner: Arc<Inner>, reader: impl Read) {
    let mut reader = BufReader::new(reader);
    while let Some(body) = read_frame(&mut reader) {
        let msg: Value = match serde_json::from_slice(&body) {
            Ok(v) => v,
            Err(e) => {
                tracing::warn!(server = %inner.name, "bad JSON from server: {e}");
                continue;
            }
        };
        handle_message(&inner, msg);
    }
    // The stream closed: fail what is still pending and report.
    let was_stopping = matches!(*inner.state.lock().unwrap(), State::Stopping);
    *inner.state.lock().unwrap() = State::Dead;
    inner.out.close();
    let pending: Vec<(i64, (String, Callback))> = inner.pending.lock().unwrap().drain().collect();
    for (_, (_, cb)) in pending {
        cb(Err(RpcError {
            code: -32099,
            message: "server exited".into(),
        }));
    }
    let error = if was_stopping {
        None
    } else {
        let tail = inner.stderr_tail.lock().unwrap();
        Some(
            tail.iter()
                .rev()
                .find(|l| !l.trim().is_empty())
                .cloned()
                .unwrap_or_else(|| "server exited".into()),
        )
    };
    emit(&inner, Event::Exited { error });
}

/// One `Content-Length`-framed message, `None` at end of stream.
fn read_frame(reader: &mut impl BufRead) -> Option<Vec<u8>> {
    let mut len: Option<usize> = None;
    loop {
        let mut line = String::new();
        if reader.read_line(&mut line).ok()? == 0 {
            return None;
        }
        let line = line.trim_end_matches(['\r', '\n']);
        if line.is_empty() {
            if len.is_some() {
                break;
            }
            continue;
        }
        if let Some(v) = line
            .strip_prefix("Content-Length:")
            .or_else(|| line.strip_prefix("content-length:"))
        {
            len = v.trim().parse().ok();
        }
    }
    let len = len?;
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body).ok()?;
    Some(body)
}

fn handle_message(inner: &Arc<Inner>, msg: Value) {
    let id = msg.get("id").cloned();
    let method = msg
        .get("method")
        .and_then(Value::as_str)
        .map(str::to_string);
    match (id, method) {
        (Some(id), None) => {
            // A response to one of ours.
            let Some(id_num) = id.as_i64() else { return };
            let Some((method, cb)) = inner.pending.lock().unwrap().remove(&id_num) else {
                return;
            };
            if let Some(err) = msg.get("error") {
                let e = RpcError {
                    code: err.get("code").and_then(Value::as_i64).unwrap_or(0),
                    message: err
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("error")
                        .to_string(),
                };
                tracing::debug!(server = %inner.name, "{method} failed: {e}");
                cb(Err(e));
            } else {
                cb(Ok(msg.get("result").cloned().unwrap_or(Value::Null)));
            }
        }
        (Some(id), Some(method)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            server_request(inner, &id, &method, params);
        }
        (None, Some(method)) => {
            let params = msg.get("params").cloned().unwrap_or(Value::Null);
            server_notification(inner, &method, params);
        }
        _ => {}
    }
}

fn server_request(inner: &Arc<Inner>, id: &Value, method: &str, params: Value) {
    let reply = match method {
        "workspace/configuration" => {
            let n = params
                .get("items")
                .and_then(Value::as_array)
                .map(Vec::len)
                .unwrap_or(1);
            response(id, Value::Array(vec![Value::Null; n]))
        }
        "client/registerCapability"
        | "client/unregisterCapability"
        | "window/workDoneProgress/create"
        | "workspace/semanticTokens/refresh"
        | "workspace/inlayHint/refresh"
        | "workspace/codeLens/refresh"
        | "workspace/diagnostic/refresh"
        | "workspace/inlineValue/refresh"
        | "workspace/foldingRange/refresh" => response(id, Value::Null),
        "workspace/workspaceFolders" => response(id, Value::Null),
        "workspace/applyEdit" => {
            let label = params
                .get("label")
                .and_then(Value::as_str)
                .map(str::to_string);
            let edits = params
                .get("edit")
                .map(crate::types::workspace_edits)
                .unwrap_or_default();
            emit(inner, Event::ApplyEdit { label, edits });
            response(id, json!({"applied": true}))
        }
        "window/showMessageRequest" => {
            let text = params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let kind = params.get("type").and_then(Value::as_u64).unwrap_or(3) as u8;
            emit(inner, Event::ShowMessage { kind, text });
            response(id, Value::Null)
        }
        "window/showDocument" => response(id, json!({"success": false})),
        _ => error_response(id, -32601, "method not found"),
    };
    inner.out.put(reply.into());
}

fn server_notification(inner: &Arc<Inner>, method: &str, params: Value) {
    match method {
        "textDocument/publishDiagnostics" => {
            let uri = params
                .get("uri")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let version = params.get("version").and_then(Value::as_i64);
            let diagnostics: Vec<Diagnostic> = params
                .get("diagnostics")
                .and_then(|d| serde_json::from_value(d.clone()).ok())
                .unwrap_or_default();
            emit(
                inner,
                Event::Diagnostics {
                    uri,
                    version,
                    diagnostics,
                },
            );
        }
        "$/progress" => {
            let token = match params.get("token") {
                Some(Value::String(s)) => s.clone(),
                Some(v) => v.to_string(),
                None => String::new(),
            };
            let value = params.get("value").cloned().unwrap_or(Value::Null);
            let kind = value.get("kind").and_then(Value::as_str).unwrap_or("");
            let title = value
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let message = value
                .get("message")
                .and_then(Value::as_str)
                .map(str::to_string);
            let percentage = value
                .get("percentage")
                .and_then(Value::as_u64)
                .map(|p| p as u32);
            emit(
                inner,
                Event::Progress {
                    token,
                    title,
                    message,
                    percentage,
                    done: kind == "end",
                },
            );
        }
        "window/logMessage" => {
            let text = params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            tracing::debug!(server = %inner.name, "{text}");
            emit(inner, Event::Log { text });
        }
        "window/showMessage" => {
            let text = params
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_string();
            let kind = params.get("type").and_then(Value::as_u64).unwrap_or(3) as u8;
            emit(inner, Event::ShowMessage { kind, text });
        }
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::PipeWriter;
    use std::sync::mpsc::channel;

    /// A fake server on the other end of two pipes: answers `initialize`,
    /// echoes a completion, publishes a diagnostic on open and asks for
    /// configuration.
    fn fake_server(mut from_client: impl Read + Send + 'static, mut to_client: PipeWriter) {
        std::thread::spawn(move || {
            let mut reader = BufReader::new(&mut from_client);
            let send = |w: &mut PipeWriter, v: Value| {
                let body = serde_json::to_vec(&v).unwrap();
                write!(w, "Content-Length: {}\r\n\r\n", body.len()).unwrap();
                w.write_all(&body).unwrap();
                w.flush().unwrap();
            };
            let mut options = Value::Null;
            while let Some(body) = read_frame(&mut reader) {
                let msg: Value = serde_json::from_slice(&body).unwrap();
                let method = msg.get("method").and_then(Value::as_str).unwrap_or("");
                let id = msg.get("id").cloned();
                if method == "initialize" {
                    options = msg["params"]["initializationOptions"].clone();
                }
                match method {
                    "initialize" => send(
                        &mut to_client,
                        json!({"jsonrpc": "2.0", "id": id, "result": {
                            "capabilities": {"completionProvider": {"triggerCharacters": [".", "::"]}, "hoverProvider": true,
                                             "positionEncoding": "utf-8", "textDocumentSync": 1},
                            "serverInfo": {"name": "fake", "version": "0.1"}}}),
                    ),
                    "initialized" => send(
                        &mut to_client,
                        json!({"jsonrpc": "2.0", "id": 77, "method": "workspace/configuration", "params": {"items": [{"section": "x"}, {"section": "y"}]}}),
                    ),
                    "textDocument/didOpen" => send(
                        &mut to_client,
                        json!({"jsonrpc": "2.0", "method": "textDocument/publishDiagnostics", "params": {
                            "uri": msg["params"]["textDocument"]["uri"], "version": 1,
                            "diagnostics": [{"range": {"start": {"line": 0, "character": 0}, "end": {"line": 0, "character": 2}}, "severity": 2, "message": "unused"}]}}),
                    ),
                    "textDocument/completion" => send(
                        &mut to_client,
                        json!({"jsonrpc": "2.0", "id": id, "result": {"isIncomplete": false, "items": [{"label": "alpha", "kind": 6}]}}),
                    ),
                    "textDocument/hover" => send(
                        &mut to_client,
                        json!({"jsonrpc": "2.0", "id": id, "error": {"code": -32603, "message": "boom"}}),
                    ),
                    // Answers with what it was asked and what it was
                    // started with.
                    "workspace/executeCommand" => {
                        send(
                            &mut to_client,
                            json!({"jsonrpc": "2.0", "id": id, "result": {
                                "asked": msg["params"], "options": options}}),
                        );
                    }
                    "shutdown" => {
                        send(
                            &mut to_client,
                            json!({"jsonrpc": "2.0", "id": id, "result": null}),
                        );
                    }
                    "exit" => return,
                    _ => {
                        // The configuration answer arrives here as a response.
                        if msg.get("id").is_some() && msg.get("result").is_some() {
                            assert_eq!(msg["result"], json!([null, null]));
                        }
                    }
                }
            }
        });
    }

    /// FEAT-0193: a server is started with its options (the Java
    /// server's bundles) and runs a command of its own when asked.
    #[test]
    fn a_server_gets_its_options_and_runs_a_command() {
        let (server_reads, client_writes) = std::io::pipe().unwrap();
        let (client_reads, server_writes) = std::io::pipe().unwrap();
        fake_server(server_reads, server_writes);
        let (tx, _rx) = channel();
        let client = Client::from_streams(
            "fake",
            client_reads,
            client_writes,
            None,
            Path::new("."),
            Some(json!({"bundles": ["debug.jar"]})),
            tx,
            Arc::new(|| {}),
        );
        let (ctx, crx) = channel();
        client.execute_command(
            "vscode.java.startDebugSession",
            json!([]),
            Box::new(move |r| {
                let _ = ctx.send(r);
            }),
        );
        let got = crx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        assert_eq!(got["options"], json!({"bundles": ["debug.jar"]}));
        assert_eq!(
            got["asked"],
            json!({"command": "vscode.java.startDebugSession", "arguments": []})
        );
        client.shutdown();
    }

    /// BUG-0214: a server that takes nothing in does not hold the caller,
    /// and only the newest text of a document waits for it.
    #[test]
    fn a_server_that_never_reads_does_not_hold_the_caller() {
        /// A pipe that is full.
        struct Stuck(std::sync::mpsc::Receiver<()>);
        impl Write for Stuck {
            fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
                let _ = self.0.recv();
                Err(std::io::ErrorKind::BrokenPipe.into())
            }
            fn flush(&mut self) -> std::io::Result<()> {
                Ok(())
            }
        }
        let (client_reads, mut server_writes) = std::io::pipe().unwrap();
        let (free, stuck) = channel();
        let (tx, rx) = channel();
        let client = Client::from_streams(
            "stuck",
            client_reads,
            Stuck(stuck),
            None,
            Path::new("."),
            None,
            tx,
            Arc::new(|| {}),
        );
        let text = "x".repeat(200_000);
        // While it starts, and once it is ready.
        for v in 0..50 {
            client.did_change_full("file:///a.rs", v, &text);
        }
        assert_eq!(client.inner.queue.lock().unwrap().len(), 1);
        let reply = r#"{"jsonrpc":"2.0","id":1,"result":{"capabilities":{}}}"#;
        write!(
            server_writes,
            "Content-Length: {}\r\n\r\n{reply}",
            reply.len()
        )
        .unwrap();
        rx.recv_timeout(Duration::from_secs(5)).expect("ready");
        let started = std::time::Instant::now();
        for v in 50..100 {
            client.did_change_full("file:///a.rs", v, &text);
            client.did_change_full("file:///b.rs", v, "b");
            client.did_save("file:///a.rs", None);
        }
        assert!(started.elapsed() < Duration::from_secs(5));
        let waiting = client.inner.out.waiting.lock().unwrap();
        let texts: Vec<&Message> = waiting.0.iter().filter(|m| m.text_of.is_some()).collect();
        assert_eq!(texts.len(), 2, "one text for each document");
        assert!(String::from_utf8_lossy(&texts[0].body).contains(r#""version":99"#));
        drop(waiting);
        drop(free);
    }

    #[test]
    fn client_initialises_syncs_and_answers_requests() {
        let (server_reads, client_writes) = std::io::pipe().unwrap();
        let (client_reads, server_writes) = std::io::pipe().unwrap();
        fake_server(server_reads, server_writes);
        let (tx, rx) = channel();
        let client = Client::from_streams(
            "fake",
            client_reads,
            client_writes,
            None,
            Path::new("."),
            None,
            tx,
            Arc::new(|| {}),
        );
        // Queued before Ready, sent after.
        client.did_open("file:///a.rs", "rust", 1, "ab\n");
        let (ctx, crx) = channel();
        client.completion(
            "file:///a.rs",
            Position::new(0, 1),
            Some("."),
            Box::new(move |r| {
                let _ = ctx.send(r);
            }),
        );
        let first = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(
            first,
            Event::Ready {
                name: "fake".into(),
                version: "0.1".into()
            }
        );
        let caps = client.capabilities();
        assert!(caps.completion && caps.hover && !caps.definition);
        assert_eq!(caps.position_encoding, Encoding::Utf8);
        assert_eq!(caps.completion_triggers, vec![".", "::"]);
        let diag = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        match diag {
            Event::Diagnostics {
                uri, diagnostics, ..
            } => {
                assert_eq!(uri, "file:///a.rs");
                assert_eq!(diagnostics[0].message, "unused");
                assert_eq!(diagnostics[0].severity(), crate::types::Severity::Warning);
            }
            other => panic!("unexpected {other:?}"),
        }
        let completion = crx.recv_timeout(Duration::from_secs(5)).unwrap().unwrap();
        let (items, incomplete) =
            serde_json::from_value::<crate::types::CompletionResponse>(completion)
                .unwrap()
                .into_items();
        assert_eq!((items[0].label.as_str(), incomplete), ("alpha", false));
        let (htx, hrx) = channel();
        client.hover(
            "file:///a.rs",
            Position::new(0, 0),
            Box::new(move |r| {
                let _ = htx.send(r);
            }),
        );
        let err = hrx
            .recv_timeout(Duration::from_secs(5))
            .unwrap()
            .unwrap_err();
        assert_eq!(err.message, "boom");
        client.shutdown();
        let exited = rx.recv_timeout(Duration::from_secs(5)).unwrap();
        assert_eq!(exited, Event::Exited { error: None });
        assert_eq!(client.state(), State::Dead);
        // Requests after the end fail at once.
        let (ltx, lrx) = channel();
        client.definition(
            "file:///a.rs",
            Position::new(0, 0),
            Box::new(move |r| {
                let _ = ltx.send(r);
            }),
        );
        assert!(lrx.recv_timeout(Duration::from_secs(1)).unwrap().is_err());
    }

    #[test]
    fn frames_are_read_with_any_header_case() {
        let data = b"content-length: 2\r\nOther: x\r\n\r\n{}Content-Length: 4\r\n\r\nnull";
        let mut r = BufReader::new(&data[..]);
        assert_eq!(read_frame(&mut r).unwrap(), b"{}");
        assert_eq!(read_frame(&mut r).unwrap(), b"null");
        assert!(read_frame(&mut r).is_none());
    }
}
