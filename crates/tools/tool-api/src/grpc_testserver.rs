//! A gRPC server for the tests and for trying the tab out
//! (`cargo run -p tool-api --example grpc_server --features testserver`):
//! a shop with an answer, a stream, an echo of every kind of field and
//! reflection, over plain HTTP/2.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

use http_body_util::{BodyExt, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::{HeaderMap, Request, Response};
use hyper_util::rt::{TokioExecutor, TokioIo};
use prost::Message;
use prost_reflect::{DescriptorPool, MethodDescriptor};
use serde_json::{Value, json};
use tokio::net::TcpListener;
use tokio::sync::mpsc::{Sender, channel};
use tokio_rustls::TlsAcceptor;
use tokio_rustls::rustls::ServerConfig;

use crate::grpc::{self, Files, Name, Names, Question, Refusal, Reply};

/// The order file, which imports the other two.
pub const SHOP: &str = r#"syntax = "proto3";
package shop.v1;

import "google/protobuf/timestamp.proto";
import "shop/kinds.proto";

// Orders of the shop.
service Orders {
  rpc GetOrder(GetOrderRequest) returns (Order);
  rpc WatchOrder(WatchOrderRequest) returns (stream OrderEvent);
  rpc Echo(shop.kinds.Everything) returns (shop.kinds.Everything);
  rpc Upload(stream Order) returns (Order);
}

message GetOrderRequest { string order_id = 1; }
message Order {
  string order_id = 1;
  string customer = 2;
  int64 total_cents = 3;
  Status status = 4;
  repeated Line lines = 5;
  google.protobuf.Timestamp placed_at = 6;
  string note = 7;
}
message Line { string sku = 1; int32 quantity = 2; }
enum Status { STATUS_UNSPECIFIED = 0; PAID = 1; SHIPPED = 2; DELIVERED = 3; }
message WatchOrderRequest { string order_id = 1; int32 events = 2; int32 pause_ms = 3; }
message OrderEvent { int32 number = 1; Status status = 2; google.protobuf.Timestamp at = 3; }
"#;

pub const KINDS: &str = r#"syntax = "proto3";
package shop.kinds;

import "google/protobuf/wrappers.proto";
import "google/protobuf/duration.proto";
import "google/protobuf/struct.proto";

message Everything {
  double a_double = 1;
  float a_float = 2;
  int32 an_int32 = 3;
  int64 an_int64 = 4;
  uint32 a_uint32 = 5;
  uint64 a_uint64 = 6;
  sint32 a_sint32 = 7;
  sint64 a_sint64 = 8;
  fixed32 a_fixed32 = 9;
  fixed64 a_fixed64 = 10;
  sfixed32 a_sfixed32 = 11;
  sfixed64 a_sfixed64 = 12;
  bool a_bool = 13;
  string a_string = 14;
  bytes some_bytes = 15;
  Colour colour = 16;
  map<string, int32> counts = 17;
  repeated string names = 18;
  Everything inner = 19;
  repeated Everything more = 20;
  oneof choice { string by_name = 21; int32 by_number = 22; }
  google.protobuf.StringValue wrapped = 23;
  google.protobuf.Duration wait = 24;
  google.protobuf.Struct extra = 25;
  google.protobuf.Value any_value = 26;
}
enum Colour { RED = 0; GREEN = 1; }
"#;

/// Put the two files under `dir` as they import each other.
pub fn write_protos(dir: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(dir.join("shop"))?;
    std::fs::write(dir.join("shop/orders.proto"), SHOP)?;
    std::fs::write(dir.join("shop/kinds.proto"), KINDS)
}

/// How the server's reflection behaves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reflection {
    V1,
    /// Only under the older name.
    V1Alpha,
    None,
}

/// What the server has seen.
#[derive(Default)]
pub struct Seen {
    /// The headers of the last call that is not reflection's.
    pub metadata: parking_lot::Mutex<HeaderMap>,
    /// Streams the client left before their end.
    pub left: AtomicUsize,
}

type Out = Sender<Result<Frame<Bytes>, Infallible>>;

/// Serve on `addr` until the runtime ends.
pub async fn serve(
    addr: SocketAddr,
    reflection: Reflection,
) -> std::io::Result<(SocketAddr, Arc<Seen>)> {
    serve_on(addr, reflection, None).await
}

/// Serve over TLS, as `config` says.
pub async fn serve_tls(
    addr: SocketAddr,
    reflection: Reflection,
    config: ServerConfig,
) -> std::io::Result<(SocketAddr, Arc<Seen>)> {
    serve_on(addr, reflection, Some(Arc::new(config).into())).await
}

async fn serve_on(
    addr: SocketAddr,
    reflection: Reflection,
    tls: Option<TlsAcceptor>,
) -> std::io::Result<(SocketAddr, Arc<Seen>)> {
    let dir = tempfile::tempdir()?;
    write_protos(dir.path())?;
    let mut compiler = protox::Compiler::new([dir.path()]).map_err(std::io::Error::other)?;
    compiler
        .include_imports(true)
        .open_file("shop/orders.proto")
        .map_err(std::io::Error::other)?;
    let pool = compiler.descriptor_pool();
    let listener = TcpListener::bind(addr).await?;
    let at = listener.local_addr()?;
    let seen = Arc::new(Seen::default());
    let kept = seen.clone();
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (pool, seen) = (pool.clone(), seen.clone());
            let service = hyper::service::service_fn(move |req| {
                answer(req, pool.clone(), seen.clone(), reflection)
            });
            let tls = tls.clone();
            tokio::spawn(async move {
                let http = hyper::server::conn::http2::Builder::new(TokioExecutor::new());
                match tls {
                    None => {
                        let _ = http.serve_connection(TokioIo::new(socket), service).await;
                    }
                    Some(tls) => {
                        if let Ok(socket) = tls.accept(socket).await {
                            let _ = http.serve_connection(TokioIo::new(socket), service).await;
                        }
                    }
                }
            });
        }
    });
    Ok((at, kept))
}

type Streamed = http_body_util::combinators::UnsyncBoxBody<Bytes, Infallible>;

async fn answer(
    req: Request<Incoming>,
    pool: DescriptorPool,
    seen: Arc<Seen>,
    reflection: Reflection,
) -> Result<Response<Streamed>, Infallible> {
    let path = req.uri().path().trim_start_matches('/').to_string();
    let headers = req.headers().clone();
    let body = req.into_body().collect().await.map(|b| b.to_bytes());
    let message = body.unwrap_or_default().slice_ref_after(5);
    let (out, inbox) = channel(4);
    tokio::spawn(async move {
        let (code, text) = if path.contains("ServerReflection/") {
            reflect(&path, reflection, &pool, &message, &out).await
        } else {
            *seen.metadata.lock() = headers;
            shop(&path, &pool, &message, &out, &seen).await
        };
        let mut t = HeaderMap::new();
        t.insert("grpc-status", code.into());
        if !text.is_empty() {
            t.insert("grpc-message", text.parse().expect("plain text"));
        }
        t.insert("shop-served-by", "bench".parse().expect("plain text"));
        let _ = out.send(Ok(Frame::trailers(t))).await;
    });
    let frames = futures_util::stream::unfold(inbox, |mut inbox| async move {
        inbox.recv().await.map(|f| (f, inbox))
    });
    Ok(Response::builder()
        .header("content-type", "application/grpc")
        .header("shop-region", "eu")
        .body(StreamBody::new(frames).boxed_unsync())
        .expect("a valid answer"))
}

/// The bytes after a message's prefix.
trait After {
    fn slice_ref_after(self, n: usize) -> Bytes;
}

impl After for Bytes {
    fn slice_ref_after(self, n: usize) -> Bytes {
        self.slice(n.min(self.len())..)
    }
}

async fn send(out: &Out, message: &[u8]) -> bool {
    out.send(Ok(Frame::data(grpc::frame(message).into())))
        .await
        .is_ok()
}

async fn reflect(
    path: &str,
    how: Reflection,
    pool: &DescriptorPool,
    message: &[u8],
    out: &Out,
) -> (i32, &'static str) {
    let has = match how {
        Reflection::V1 => path.starts_with("grpc.reflection.v1."),
        Reflection::V1Alpha => path.starts_with("grpc.reflection.v1alpha."),
        Reflection::None => false,
    };
    if !has {
        return (12, "unknown%20service");
    }
    let Ok(q) = Question::decode(message) else {
        return (3, "");
    };
    let mut reply = Reply::default();
    if q.list_services.is_some() {
        let mut names = vec!["grpc.reflection.v1.ServerReflection".to_string()];
        names.extend(pool.services().map(|s| s.full_name().to_string()));
        reply.services = Some(Names {
            service: names.into_iter().map(|name| Name { name }).collect(),
        });
    } else {
        // Only the file itself, as some servers do: its imports are asked
        // for by name.
        let file = match (&q.file_containing_symbol, &q.file_by_filename) {
            (Some(s), _) => pool.get_service_by_name(s).map(|s| s.parent_file()),
            (_, Some(f)) => pool.get_file_by_name(f),
            _ => None,
        };
        match file {
            Some(f) => {
                reply.files = Some(Files {
                    file: vec![f.file_descriptor_proto().encode_to_vec()],
                });
            }
            None => {
                reply.error = Some(Refusal {
                    code: 5,
                    message: "not here".into(),
                });
            }
        }
    }
    send(out, &reply.encode_to_vec()).await;
    (0, "")
}

async fn shop(
    path: &str,
    pool: &DescriptorPool,
    message: &[u8],
    out: &Out,
    seen: &Seen,
) -> (i32, &'static str) {
    let find = |path: &str| -> Option<MethodDescriptor> {
        let (service, method) = path.split_once('/')?;
        pool.get_service_by_name(service)?
            .methods()
            .find(|m| m.name() == method)
    };
    let Some(m) = find(path) else {
        return (12, "unknown%20method");
    };
    let Ok(text) = grpc::decode(&m.input(), message) else {
        return (3, "not%20a%20message%20of%20this%20method");
    };
    let asked: Value = serde_json::from_str(&text).unwrap_or_default();
    let make = |v: Value| grpc::encode(&m.output(), &v.to_string()).expect("the shop's own answer");
    let id = asked["orderId"].as_str().unwrap_or_default();
    match m.name() {
        "Echo" => {
            send(out, message).await;
            (0, "")
        }
        "GetOrder" if id == "404" => (5, "no%20such%20order%3A%20404"),
        "GetOrder" => {
            let order = json!({
                "orderId": id, "customer": "Ada", "totalCents": "4200", "status": "SHIPPED",
                "lines": [{"sku": "MUG-1", "quantity": 2}], "placedAt": "2026-12-01T09:30:00Z",
            });
            send(out, &make(order)).await;
            (0, "")
        }
        "WatchOrder" => {
            let events = asked["events"].as_i64().unwrap_or(0);
            let pause = Duration::from_millis(asked["pauseMs"].as_u64().unwrap_or(0));
            for n in 1..=events {
                tokio::time::sleep(pause).await;
                let status = ["PAID", "SHIPPED", "DELIVERED"][(n - 1) as usize % 3];
                let event = json!({
                    "number": n, "status": status, "at": format!("2026-12-01T09:30:{:02}Z", n % 60),
                });
                if !send(out, &make(event)).await {
                    seen.left.fetch_add(1, Ordering::SeqCst);
                    return (1, "");
                }
            }
            (0, "")
        }
        _ => (12, "not%20built"),
    }
}
