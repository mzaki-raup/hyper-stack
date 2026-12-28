//! gRPC calls (docs/tools/api-client.md §12, ADR-045): a server's services
//! read by reflection or from `.proto` files, a message written as JSON,
//! and the call, over the app's own HTTP client.
//!
//! On the wire a call is an HTTP/2 POST to `/package.Service/Method`. Each
//! message goes with five bytes before it, a flag and its length, and the
//! outcome comes in the trailers after the last one.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock};
use std::time::Duration;

use hs_core::i18n::I18n;
use http_body_util::BodyExt;
use hyper::HeaderMap;
use parking_lot::Mutex;
use prost::Message;
use prost_reflect::prost_types::FileDescriptorProto;
use prost_reflect::{
    DescriptorPool, DynamicMessage, FieldDescriptor, Kind, MessageDescriptor, MethodDescriptor,
    SerializeOptions, ServiceDescriptor,
};
use serde_json::{Value, json};

use crate::model::Grpc;
use crate::send::{self, BodyData, Prepared};
use crate::ws::{self, Entry, State, Tell, Way, What};

/// A message over this ends the call.
const MAX_MESSAGE: usize = 16 * 1024 * 1024;

/// How long the questions of one reflection may take together.
const REFLECT_WAIT: Duration = Duration::from_secs(60);

/// Whether a resolved URL is a gRPC server's.
pub fn is_grpc(url: &str) -> bool {
    url.trim_start()
        .split_once("://")
        .is_some_and(|(s, _)| s.eq_ignore_ascii_case("grpc") || s.eq_ignore_ascii_case("grpcs"))
}

/// The `http(s)` address behind a gRPC one, which is plain unless it says
/// `grpcs://` or `https://`.
pub(crate) fn http_url(url: &str) -> String {
    match url.split_once("://") {
        Some((s, rest)) if s.eq_ignore_ascii_case("grpc") => format!("http://{rest}"),
        Some((s, rest)) if s.eq_ignore_ascii_case("grpcs") => format!("https://{rest}"),
        Some(_) => url.to_string(),
        None => format!("http://{url}"),
    }
}

/// `url` as a gRPC server's, or as HTTP's: encrypted stays encrypted, and
/// an empty one starts as `grpcs://`.
pub fn with_scheme(url: &str, grpc: bool) -> String {
    match (url.split_once("://"), grpc) {
        (None, true) if url.trim().is_empty() => "grpcs://".into(),
        (Some((s, rest)), true) if s.eq_ignore_ascii_case("http") => format!("grpc://{rest}"),
        (Some((s, rest)), true) if s.eq_ignore_ascii_case("https") => format!("grpcs://{rest}"),
        (Some(_), false) => http_url(url),
        _ => url.to_string(),
    }
}

/// The services a server or a set of files has. Their descriptors hold
/// the pool with every message they use.
pub struct Api {
    pub services: Vec<ServiceDescriptor>,
}

impl Api {
    fn of(mut services: Vec<ServiceDescriptor>) -> Self {
        services.sort_by(|a, b| a.full_name().cmp(b.full_name()));
        Self { services }
    }

    pub fn service(&self, name: &str) -> Option<&ServiceDescriptor> {
        self.services.iter().find(|s| s.full_name() == name)
    }

    pub fn method(&self, service: &str, method: &str) -> Option<MethodDescriptor> {
        self.service(service)?
            .methods()
            .find(|m| m.name() == method)
    }
}

/// The services read since the app started, so every tab of a server has
/// them. The key is [`key`]'s.
static APIS: LazyLock<Mutex<HashMap<String, Arc<Api>>>> = LazyLock::new(Default::default);

/// Where a request's services come from: its files, else the server in
/// `env`, with the URL as written.
pub(crate) fn key(env: &str, url: &str, g: &Grpc) -> String {
    if g.protos.is_empty() {
        format!("{env}|{}", url.trim())
    } else {
        format!("files|{}|{}", g.protos.join("|"), g.imports.join("|"))
    }
}

pub(crate) fn known(key: &str) -> Option<Arc<Api>> {
    APIS.lock().get(key).cloned()
}

/// Read the services anew, from the files of `g` or by asking the server
/// `p` is for.
pub(crate) async fn load(
    key: String,
    g: Grpc,
    p: Option<&Prepared>,
    i18n: &I18n,
) -> Result<Arc<Api>, String> {
    let api = if let (true, Some(p)) = (g.protos.is_empty(), p) {
        tokio::time::timeout(REFLECT_WAIT, reflect(p, i18n))
            .await
            .map_err(|_| {
                let wait = REFLECT_WAIT.as_secs().to_string();
                i18n.t_args("api-send-timeout", &[("seconds", &wait)])
            })??
    } else {
        tokio::task::spawn_blocking(move || compile(&g.protos, &g.imports))
            .await
            .map_err(|e| e.to_string())??
    };
    let api = Arc::new(api);
    APIS.lock().insert(key, api.clone());
    Ok(api)
}

/// The services of `.proto` files. An import is looked for in `imports`,
/// then beside each file; Google's own files are known.
pub fn compile(protos: &[String], imports: &[String]) -> Result<Api, String> {
    let mut roots: Vec<PathBuf> = imports.iter().map(PathBuf::from).collect();
    for file in protos {
        let beside = Path::new(file).parent().unwrap_or(Path::new("."));
        // A file inside a folder that is given is named from that folder,
        // as the files that import it name it.
        if !roots.iter().any(|r| beside.starts_with(r)) {
            roots.push(beside.to_path_buf());
        }
    }
    let mut compiler = protox::Compiler::new(roots).map_err(|e| e.to_string())?;
    compiler.include_imports(true);
    for file in protos {
        compiler.open_file(file).map_err(|e| {
            // Its own words name the file for some errors only.
            let said = e.to_string();
            if said.contains(e.file().unwrap_or(file)) {
                said
            } else {
                format!("{}: {said}", e.file().unwrap_or(file))
            }
        })?;
    }
    Ok(Api::of(compiler.descriptor_pool().services().collect()))
}

/// What a call can fail with.
struct Failure {
    /// The server's status, when it gave one.
    code: Option<u32>,
    text: String,
}

impl From<String> for Failure {
    fn from(text: String) -> Self {
        Self { code: None, text }
    }
}

const UNIMPLEMENTED: u32 = 12;

/// The names of the status codes, by number.
const CODES: [&str; 17] = [
    "OK",
    "CANCELLED",
    "UNKNOWN",
    "INVALID_ARGUMENT",
    "DEADLINE_EXCEEDED",
    "NOT_FOUND",
    "ALREADY_EXISTS",
    "PERMISSION_DENIED",
    "RESOURCE_EXHAUSTED",
    "FAILED_PRECONDITION",
    "ABORTED",
    "OUT_OF_RANGE",
    "UNIMPLEMENTED",
    "INTERNAL",
    "UNAVAILABLE",
    "DATA_LOSS",
    "UNAUTHENTICATED",
];

fn header<'a>(headers: &'a HeaderMap, name: &str) -> &'a str {
    headers
        .get(name)
        .and_then(|v| v.to_str().ok())
        .unwrap_or_default()
}

/// The outcome in the trailers, or in the headers of an answer that is
/// nothing else: its code, and `5 NOT_FOUND: no such order`.
fn status(headers: &HeaderMap) -> Option<(u32, String)> {
    let code: u32 = header(headers, "grpc-status").trim().parse().ok()?;
    let name = CODES.get(code as usize).copied().unwrap_or("?");
    let message = crate::mock::decode(header(headers, "grpc-message"), false);
    let text = if message.is_empty() {
        format!("{code} {name}")
    } else {
        format!("{code} {name}: {message}")
    };
    Some((code, text))
}

/// The metadata among `headers`, a line each.
fn metadata(headers: &HeaderMap) -> String {
    let mut out = String::new();
    for (k, v) in headers {
        if !matches!(k.as_str(), "grpc-status" | "grpc-message") {
            let v = String::from_utf8_lossy(v.as_bytes());
            out.push_str(&format!("{k}: {v}\n"));
        }
    }
    out.trim_end().to_string()
}

/// `message` as it goes on the wire.
pub(crate) fn frame(message: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(message.len() + 5);
    out.push(0);
    out.extend((message.len() as u32).to_be_bytes());
    out.extend_from_slice(message);
    out
}

/// The answer to a call, read a message at a time.
struct Reading {
    body: reqwest::Body,
    /// What came in and is not a whole message yet.
    kept: Vec<u8>,
    trailers: HeaderMap,
}

impl Reading {
    /// The next message; `None` after the last.
    async fn next(&mut self, i18n: &I18n) -> Result<Option<Vec<u8>>, String> {
        loop {
            if let Some(m) = take_frame(&mut self.kept, i18n)? {
                return Ok(Some(m));
            }
            match self.body.frame().await {
                Some(Ok(f)) => match f.into_data() {
                    Ok(data) => self.kept.extend_from_slice(&data),
                    Err(f) => {
                        if let Ok(t) = f.into_trailers() {
                            self.trailers.extend(t);
                        }
                    }
                },
                Some(Err(e)) => return Err(whole_error(&e, i18n)),
                None if self.kept.is_empty() => return Ok(None),
                None => return Err(i18n.t("api-grpc-cut")),
            }
        }
    }
}

/// The first whole message of `kept`, taken out of it.
fn take_frame(kept: &mut Vec<u8>, i18n: &I18n) -> Result<Option<Vec<u8>>, String> {
    let Some((head, _)) = kept.split_first_chunk::<5>() else {
        return Ok(None);
    };
    let len = u32::from_be_bytes([head[1], head[2], head[3], head[4]]) as usize;
    if len > MAX_MESSAGE {
        let size = (len / (1024 * 1024)).to_string();
        return Err(i18n.t_args("api-grpc-too-big", &[("size", &size)]));
    }
    // It was told that only `identity` is understood.
    if head[0] != 0 {
        return Err(i18n.t("api-grpc-compressed"));
    }
    if kept.len() < 5 + len {
        return Ok(None);
    }
    let rest = kept.split_off(5 + len);
    let mut message = std::mem::replace(kept, rest);
    message.drain(..5);
    Ok(Some(message))
}

/// An error with every cause: "error sending request" alone says nothing
/// of a server that speaks no HTTP/2.
fn whole_error(e: &reqwest::Error, i18n: &I18n) -> String {
    let said = send::send_error(e, i18n);
    let causes = send::causes(e);
    if causes.is_empty() {
        said
    } else {
        format!("{said}: {}", causes.trim_end())
    }
}

/// Send one message to `path` (`package.Service/Method`), and wait for the
/// answer's headers.
async fn post(
    p: &Prepared,
    path: &str,
    message: &[u8],
    i18n: &I18n,
) -> Result<(HeaderMap, Reading), Failure> {
    let client = send::client_for(p, i18n)?;
    let mut p = p.clone();
    p.url = format!("{}/{path}", p.url.trim_end_matches('/'));
    p.body = BodyData::Binary {
        content_type: "application/grpc".into(),
        bytes: frame(message),
    };
    let mut req = client
        .post(&p.url)
        .header("content-type", "application/grpc")
        .header("te", "trailers")
        .header("grpc-accept-encoding", "identity");
    for (k, v) in &p.headers {
        let k = k.to_ascii_lowercase();
        if !matches!(
            k.as_str(),
            "content-type" | "te" | "grpc-encoding" | "grpc-accept-encoding"
        ) {
            req = req.header(k, v.as_str());
        }
    }
    for (k, v) in send::dynamic_headers(&client, &p).await? {
        req = req.header(k.as_str(), v.as_str());
    }
    let BodyData::Binary { bytes, .. } = p.body else {
        unreachable!("set above")
    };
    let resp = send::go(req.body(bytes)).await.map_err(|e| {
        let said = whole_error(&e, i18n);
        // Reached, and hung up on: what a server of another kind does.
        if e.is_connect() || e.is_timeout() {
            said
        } else {
            i18n.t_args("api-grpc-hung-up", &[("detail", &said)])
        }
    })?;
    let resp: hyper::Response<reqwest::Body> = resp.into();
    let (head, body) = resp.into_parts();
    if let Some((code, text)) = status(&head.headers)
        && code != 0
    {
        return Err(Failure {
            code: Some(code),
            text,
        });
    }
    if !head.status.is_success()
        || !header(&head.headers, "content-type").starts_with("application/grpc")
    {
        return Err(i18n
            .t_args("api-grpc-not-grpc", &[("status", &head.status.to_string())])
            .into());
    }
    let reading = Reading {
        body,
        kept: Vec::new(),
        trailers: HeaderMap::new(),
    };
    Ok((head.headers, reading))
}

/// How a call that was read to its end came out.
fn outcome(head: &HeaderMap, r: &Reading, i18n: &I18n) -> Result<String, Failure> {
    match status(&r.trailers).or_else(|| status(head)) {
        Some((0, text)) => Ok(text),
        Some((code, text)) => Err(Failure {
            code: Some(code),
            text,
        }),
        None => Err(i18n.t("api-grpc-no-status").into()),
    }
}

// Reflection -------------------------------------------------------------

/// `ServerReflectionRequest`, the fields used here. Of the last three, a
/// oneof, only one is set.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Question {
    #[prost(string, optional, tag = "3")]
    pub file_by_filename: Option<String>,
    #[prost(string, optional, tag = "4")]
    pub file_containing_symbol: Option<String>,
    #[prost(string, optional, tag = "7")]
    pub list_services: Option<String>,
}

/// `ServerReflectionResponse`.
#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Reply {
    #[prost(message, optional, tag = "4")]
    pub files: Option<Files>,
    #[prost(message, optional, tag = "6")]
    pub services: Option<Names>,
    #[prost(message, optional, tag = "7")]
    pub error: Option<Refusal>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Files {
    /// Each a `FileDescriptorProto`.
    #[prost(bytes = "vec", repeated, tag = "1")]
    pub file: Vec<Vec<u8>>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Names {
    #[prost(message, repeated, tag = "1")]
    pub service: Vec<Name>,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Name {
    #[prost(string, tag = "1")]
    pub name: String,
}

#[derive(Clone, PartialEq, prost::Message)]
pub(crate) struct Refusal {
    #[prost(int32, tag = "1")]
    pub code: i32,
    #[prost(string, tag = "2")]
    pub message: String,
}

/// The two names the reflection service has had; the messages are one.
const REFLECTION: [&str; 2] = ["grpc.reflection.v1", "grpc.reflection.v1alpha"];

/// Ask one question. The method is a stream both ways: this sends one
/// message and closes its side, so each question is a call of its own.
async fn question(
    p: &Prepared,
    package: &str,
    q: &Question,
    i18n: &I18n,
) -> Result<Reply, Failure> {
    let path = format!("{package}.ServerReflection/ServerReflectionInfo");
    let (head, mut r) = post(p, &path, &q.encode_to_vec(), i18n).await?;
    let mut reply = None;
    while let Some(m) = r.next(i18n).await? {
        reply = Some(Reply::decode(m.as_slice()).map_err(|e| e.to_string())?);
    }
    outcome(&head, &r, i18n)?;
    let reply = reply.ok_or_else(|| i18n.t("api-grpc-no-answer"))?;
    match &reply.error {
        Some(e) => Err(format!("{} {}", e.code, e.message).into()),
        None => Ok(reply),
    }
}

/// Ask the server what services it has and for the files they are in.
async fn reflect(p: &Prepared, i18n: &I18n) -> Result<Api, String> {
    let list = Question {
        list_services: Some(String::new()),
        ..Default::default()
    };
    let mut package = REFLECTION[0];
    let mut reply = question(p, package, &list, i18n).await;
    if matches!(&reply, Err(f) if f.code == Some(UNIMPLEMENTED)) {
        package = REFLECTION[1];
        reply = question(p, package, &list, i18n).await;
    }
    let names: Vec<String> = match reply {
        Err(f) if f.code == Some(UNIMPLEMENTED) => return Err(i18n.t("api-grpc-no-reflection")),
        Err(f) => return Err(f.text),
        Ok(r) => r.services.unwrap_or_default().service,
    }
    .into_iter()
    .map(|n| n.name)
    .filter(|n| !REFLECTION.iter().any(|r| n.starts_with(r)))
    .collect();

    let mut files = BTreeMap::new();
    for name in &names {
        let q = Question {
            file_containing_symbol: Some(name.clone()),
            ..Default::default()
        };
        let reply = question(p, package, &q, i18n)
            .await
            .map_err(|f| format!("{name}: {}", f.text))?;
        keep(&mut files, reply)?;
    }
    // Most servers send a file with all it imports, some only the file.
    while let Some(name) = missing(&files) {
        // Google's own are known, and a server may not have them.
        if let Some(f) = DescriptorPool::global().get_file_by_name(&name) {
            files.insert(name, f.file_descriptor_proto().clone());
            continue;
        }
        let q = Question {
            file_by_filename: Some(name.clone()),
            ..Default::default()
        };
        let reply = question(p, package, &q, i18n)
            .await
            .map_err(|f| format!("{name}: {}", f.text))?;
        keep(&mut files, reply)?;
        if !files.contains_key(&name) {
            return Err(i18n.t_args("api-grpc-no-file", &[("name", &name)]));
        }
    }
    let mut pool = DescriptorPool::new();
    pool.add_file_descriptor_protos(files.into_values())
        .map_err(|e| e.to_string())?;
    Ok(Api::of(
        names
            .iter()
            .filter_map(|n| pool.get_service_by_name(n))
            .collect(),
    ))
}

fn keep(files: &mut BTreeMap<String, FileDescriptorProto>, reply: Reply) -> Result<(), String> {
    for bytes in reply.files.unwrap_or_default().file {
        let f = FileDescriptorProto::decode(bytes.as_slice()).map_err(|e| e.to_string())?;
        files.insert(f.name().to_string(), f);
    }
    Ok(())
}

/// A file one of `files` imports and that is not among them.
fn missing(files: &BTreeMap<String, FileDescriptorProto>) -> Option<String> {
    files
        .values()
        .flat_map(|f| &f.dependency)
        .find(|d| !files.contains_key(*d))
        .cloned()
}

// Messages ---------------------------------------------------------------

/// JSON as a message of type `of`. A field it has not is refused, with
/// its name and place.
pub fn encode(of: &MessageDescriptor, text: &str) -> Result<Vec<u8>, String> {
    let text = if text.trim().is_empty() { "{}" } else { text };
    let mut de = serde_json::Deserializer::from_str(text);
    let m = DynamicMessage::deserialize(of.clone(), &mut de).map_err(|e| e.to_string())?;
    de.end().map_err(|e| e.to_string())?;
    Ok(m.encode_to_vec())
}

/// A message as JSON, the fields at their default included: proto3 does
/// not send them, and a missing one would look like the server forgot it.
pub fn decode(of: &MessageDescriptor, bytes: &[u8]) -> Result<String, String> {
    let m = DynamicMessage::decode(of.clone(), bytes).map_err(|e| e.to_string())?;
    let mut out = Vec::new();
    m.serialize_with_options(
        &mut serde_json::Serializer::pretty(&mut out),
        &SerializeOptions::new().skip_default_fields(false),
    )
    .map_err(|e| e.to_string())?;
    String::from_utf8(out).map_err(|e| e.to_string())
}

/// A message of type `of` with every field in it, to be filled in: one
/// item in a list, the first choice of a oneof.
pub fn skeleton(of: &MessageDescriptor) -> String {
    let v = blank(of, &mut Vec::new());
    serde_json::to_string_pretty(&v).unwrap_or_default()
}

fn blank(of: &MessageDescriptor, inside: &mut Vec<String>) -> Value {
    let name = of.full_name();
    match name {
        "google.protobuf.Timestamp" => return json!("2026-01-01T00:00:00Z"),
        "google.protobuf.Duration" => return json!("0s"),
        "google.protobuf.FieldMask" => return json!(""),
        "google.protobuf.ListValue" => return json!([]),
        // Any cannot be filled without its type's name.
        "google.protobuf.Struct" | "google.protobuf.Any" => return json!({}),
        "google.protobuf.Value" => return Value::Null,
        _ => {}
    }
    // A wrapper (`StringValue`) is written as what it holds.
    if name.starts_with("google.protobuf.")
        && name.ends_with("Value")
        && let Some(f) = of.get_field_by_name("value")
    {
        return blank_of(&f, inside);
    }
    inside.push(name.to_string());
    let mut out = serde_json::Map::new();
    for f in of.fields() {
        let first = f
            .containing_oneof()
            .is_none_or(|o| o.fields().next().is_some_and(|x| x == f));
        // A type inside itself would go on for ever.
        let again =
            matches!(f.kind(), Kind::Message(m) if inside.iter().any(|n| n == m.full_name()));
        if !first || (again && !f.is_list()) {
            continue;
        }
        let v = if f.is_map() {
            json!({})
        } else if again {
            json!([])
        } else if f.is_list() {
            Value::Array(vec![blank_of(&f, inside)])
        } else {
            blank_of(&f, inside)
        };
        out.insert(f.json_name().to_string(), v);
    }
    inside.pop();
    Value::Object(out)
}

fn blank_of(f: &FieldDescriptor, inside: &mut Vec<String>) -> Value {
    match f.kind() {
        Kind::Message(m) => blank(&m, inside),
        Kind::Enum(e) if e.full_name() == "google.protobuf.NullValue" => Value::Null,
        Kind::Enum(e) => json!(e.default_value().name()),
        Kind::Bool => json!(false),
        Kind::String | Kind::Bytes => json!(""),
        // JSON has no whole number of 64 bits: they are written as text.
        Kind::Int64 | Kind::Uint64 | Kind::Sint64 | Kind::Fixed64 | Kind::Sfixed64 => json!("0"),
        _ => json!(0),
    }
}

// The call ---------------------------------------------------------------

/// A call to make.
pub(crate) struct Call {
    pub prepared: Prepared,
    /// Where its services are kept; see [`key`].
    pub key: String,
    pub grpc: Grpc,
    /// The message, its variables in place.
    pub message: String,
}

/// Make the call and write it down as a conversation: what was sent, each
/// message that came, and the status with the trailers.
pub(crate) async fn run(call: Call, tell: Tell, i18n: Arc<I18n>) {
    let limit = Duration::from_secs(call.prepared.timeout_secs.max(1));
    let ended = match method_of(&call, &i18n).await {
        Err(e) => Err(e),
        // A stream lasts as long as the server likes; a single answer has
        // the time any request has.
        Ok(m) if m.is_server_streaming() => talk(&call, &m, &tell, &i18n).await,
        Ok(m) => tokio::time::timeout(limit, talk(&call, &m, &tell, &i18n))
            .await
            .unwrap_or_else(|_| {
                let wait = limit.as_secs().to_string();
                Err(i18n.t_args("api-send-timeout", &[("seconds", &wait)]))
            }),
    };
    tell.state(ended.map_or_else(State::Failed, |()| State::Closed));
}

async fn method_of(call: &Call, i18n: &I18n) -> Result<MethodDescriptor, String> {
    let g = &call.grpc;
    if g.service.is_empty() || g.method.is_empty() {
        return Err(i18n.t("api-grpc-pick"));
    }
    let api = match known(&call.key) {
        Some(api) => api,
        None => load(call.key.clone(), g.clone(), Some(&call.prepared), i18n).await?,
    };
    let name = format!("{}/{}", g.service, g.method);
    let m = api
        .method(&g.service, &g.method)
        .ok_or_else(|| i18n.t_args("api-grpc-no-method", &[("name", &name)]))?;
    if m.is_client_streaming() {
        return Err(i18n.t_args("api-grpc-client-stream", &[("name", &name)]));
    }
    Ok(m)
}

async fn talk(call: &Call, m: &MethodDescriptor, tell: &Tell, i18n: &I18n) -> Result<(), String> {
    let message = encode(&m.input(), &call.message)
        .map_err(|e| i18n.t_args("api-grpc-bad-message", &[("detail", &e)]))?;
    let say = |way, what, size, text| {
        tell.push(Entry {
            way,
            what,
            at: ws::now(),
            size,
            name: String::new(),
            id: String::new(),
            text,
        })
    };
    say(
        Way::Sent,
        What::Message,
        message.len(),
        decode(&m.input(), &message)?,
    );
    let path = format!("{}/{}", m.parent_service().full_name(), m.name());
    let (head, mut r) = match post(&call.prepared, &path, &message, i18n).await {
        Ok(x) => x,
        Err(f) => {
            if f.code.is_some() {
                say(Way::Received, What::Status, 0, f.text.clone());
            }
            return Err(f.text);
        }
    };
    let text = metadata(&head);
    say(Way::Received, What::Metadata, text.len(), text);
    tell.state(State::Open(String::new()));
    while let Some(bytes) = r.next(i18n).await? {
        let text = decode(&m.output(), &bytes)?;
        say(Way::Received, What::Message, bytes.len(), text);
    }
    let end = outcome(&head, &r, i18n);
    let trailers = metadata(&r.trailers);
    let said = match &end {
        Ok(text) => text,
        Err(f) => &f.text,
    };
    let text = format!("{said}\n{trailers}").trim_end().to_string();
    say(Way::Received, What::Status, 0, text);
    end.map(|_| ()).map_err(|f| f.text)
}

#[cfg(test)]
#[path = "grpc_tests.rs"]
mod tests;
