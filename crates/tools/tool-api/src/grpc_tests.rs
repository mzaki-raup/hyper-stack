use super::*;
use crate::client::{ClientSpec, ProxySpec};
use crate::grpc_testserver::{Reflection, Seen, serve, serve_tls, write_protos};
use crate::send::DynamicAuth;
use crate::ws::Talk;

fn i18n() -> Arc<I18n> {
    Arc::new(I18n::load("en"))
}

fn grpc(method: &str) -> Grpc {
    Grpc {
        service: "shop.v1.Orders".into(),
        method: method.into(),
        ..Default::default()
    }
}

fn prepared(at: std::net::SocketAddr) -> Prepared {
    Prepared {
        method: "POST".into(),
        url: format!("http://{at}"),
        headers: vec![("X-Tenant".into(), "north".into())],
        body: BodyData::None,
        timeout_secs: 10,
        auth: DynamicAuth::None,
        client: ClientSpec {
            proxy: ProxySpec::None,
            http2: true,
            ..Default::default()
        },
    }
}

async fn server(reflection: Reflection) -> (Prepared, Arc<Seen>) {
    let (at, seen) = serve(([127, 0, 0, 1], 0).into(), reflection)
        .await
        .expect("a server");
    (prepared(at), seen)
}

/// Make a call to its end.
async fn called(p: &Prepared, g: Grpc, message: &str) -> Talk {
    let talk = Arc::new(Mutex::new(Talk::default()));
    let call = Call {
        key: key("", &p.url, &g),
        prepared: p.clone(),
        grpc: g,
        message: message.into(),
    };
    run(call, Tell::silent(talk.clone()), i18n()).await;
    std::mem::take(&mut *talk.lock())
}

fn said(talk: &Talk, what: What) -> Vec<&str> {
    let it = talk.log.entries().iter();
    it.filter(|e| e.what == what)
        .map(|e| e.text.as_str())
        .collect()
}

#[test]
fn a_url_says_whether_it_is_grpc_and_whether_it_is_encrypted() {
    assert!(is_grpc("grpc://h:1") && is_grpc(" GRPCS://h"));
    assert!(!is_grpc("http://h/?next=grpc://x") && !is_grpc("h:50051"));
    assert_eq!(http_url("grpc://h:1"), "http://h:1");
    assert_eq!(http_url("grpcs://h"), "https://h");
    assert_eq!(http_url("h:50051"), "http://h:50051");
    assert_eq!(with_scheme("https://h", true), "grpcs://h");
    assert_eq!(with_scheme("grpc://h", false), "http://h");
    assert_eq!(with_scheme("", true), "grpcs://");
    assert_eq!(with_scheme("{{host}}", true), "{{host}}");
}

#[tokio::test]
async fn reflection_lists_the_services_and_their_methods() {
    for how in [Reflection::V1, Reflection::V1Alpha] {
        let (p, _) = server(how).await;
        let api = reflect(&p, &i18n()).await.expect("reflection");
        let names: Vec<_> = api.services.iter().map(|s| s.full_name()).collect();
        assert_eq!(names, ["shop.v1.Orders"], "{how:?}: its own is left out");
        let methods: Vec<_> = api.services[0]
            .methods()
            .map(|m| (m.name().to_string(), m.is_server_streaming()))
            .collect();
        assert_eq!(methods.len(), 4);
        assert!(methods.contains(&("WatchOrder".into(), true)));
    }
    let (p, _) = server(Reflection::None).await;
    let e = reflect(&p, &i18n()).await.err().expect("none");
    assert_eq!(e, i18n().t("api-grpc-no-reflection"));
}

/// Every scalar at a value that a wrong width, sign or default would lose.
const EVERY: &str = r#"{
  "aDouble": 1.5, "aFloat": -0.25, "anInt32": -7, "anInt64": "-9007199254740993",
  "aUint32": 4294967295, "aUint64": "18446744073709551615", "aSint32": -2147483648,
  "aSint64": "-9223372036854775808", "aFixed32": 1, "aFixed64": "2", "aSfixed32": -3,
  "aSfixed64": "-4", "aBool": true, "aString": "héllo\n", "someBytes": "AAEC/w==",
  "colour": "GREEN", "counts": {"a": 1}, "names": ["x", "y"],
  "inner": {"aString": "in"}, "byNumber": 0, "wrapped": "w", "wait": "1.500s",
  "extra": {"k": [1.5, null]}, "anyValue": "v"
}"#;

#[tokio::test]
async fn a_message_with_every_kind_of_field_comes_back_as_it_went() {
    let (p, seen) = server(Reflection::V1).await;
    let t = called(&p, grpc("Echo"), EVERY).await;
    assert_eq!(t.state, State::Closed, "{:?}", t.log);
    let both = said(&t, What::Message);
    assert_eq!(both.len(), 2, "sent and received");
    let sent: Value = serde_json::from_str(EVERY).unwrap();
    for text in both {
        let got: Value = serde_json::from_str(text).unwrap();
        for (k, v) in sent.as_object().unwrap() {
            if k == "inner" {
                assert_eq!(got[k]["aString"], v["aString"]);
            } else {
                assert_eq!(&got[k], v, "{k}");
            }
        }
        // One at its default is shown too.
        assert_eq!(got["inner"]["anInt32"], 0);
    }
    assert_eq!(seen.metadata.lock()["x-tenant"], "north");
    assert_eq!(seen.metadata.lock()["te"], "trailers");
    assert!(said(&t, What::Metadata)[0].contains("shop-region: eu"));
    assert_eq!(said(&t, What::Status), ["0 OK\nshop-served-by: bench"]);
}

#[tokio::test]
async fn a_stream_is_read_to_its_end() {
    let (p, _) = server(Reflection::V1).await;
    let t = called(&p, grpc("WatchOrder"), r#"{"events": 5}"#).await;
    assert_eq!(t.state, State::Closed);
    let events = said(&t, What::Message);
    assert_eq!(events.len(), 6, "the request and five events");
    assert!(events[5].contains(r#""number": 5"#), "{}", events[5]);
}

#[tokio::test]
async fn a_stream_that_is_dropped_ends_at_the_server() {
    let (p, seen) = server(Reflection::V1).await;
    let talk = Arc::new(Mutex::new(Talk::default()));
    let g = grpc("WatchOrder");
    let call = Call {
        key: key("", &p.url, &g),
        prepared: p,
        grpc: g,
        message: r#"{"events": 100000, "pauseMs": 1}"#.into(),
    };
    let task = tokio::spawn(run(call, Tell::silent(talk.clone()), i18n()));
    let until = |what: &'static str, ok: Box<dyn Fn() -> bool + Send>| async move {
        for _ in 0..500 {
            if ok() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("{what}");
    };
    let t = talk.clone();
    until(
        "events come",
        Box::new(move || t.lock().log.entries().len() > 5),
    )
    .await;
    assert!(matches!(talk.lock().state, State::Open(_)));
    task.abort();
    let left = seen.clone();
    until(
        "the server hears of it",
        Box::new(move || left.left.load(std::sync::atomic::Ordering::SeqCst) == 1),
    )
    .await;
}

#[tokio::test]
async fn a_bad_field_a_missing_method_and_a_refusal_are_said() {
    let (p, seen) = server(Reflection::V1).await;
    let t = called(&p, grpc("GetOrder"), r#"{"orderNumber": 1}"#).await;
    let State::Failed(why) = &t.state else {
        panic!("{:?}", t.state)
    };
    assert!(why.contains("orderNumber"), "{why}");
    assert!(t.log.entries().is_empty(), "nothing went out");
    assert!(seen.metadata.lock().is_empty(), "nor came in");

    let t = called(&p, grpc("GetOrder"), r#"{"orderId": "404"}"#).await;
    assert_eq!(
        t.state,
        State::Failed("5 NOT_FOUND: no such order: 404".into())
    );
    assert!(said(&t, What::Status)[0].starts_with("5 NOT_FOUND"));

    for (method, says) in [("Nothing", "shop.v1.Orders/Nothing"), ("Upload", "Upload")] {
        let t = called(&p, grpc(method), "").await;
        assert!(matches!(&t.state, State::Failed(e) if e.contains(says)));
    }
}

#[tokio::test]
async fn proto_files_do_without_reflection() {
    let dir = tempfile::tempdir().unwrap();
    write_protos(dir.path()).unwrap();
    let file = |f: &str| dir.path().join(f).to_string_lossy().into_owned();
    let (p, _) = server(Reflection::None).await;
    let mut g = grpc("GetOrder");
    g.protos = vec![file("shop/orders.proto")];
    // Its import is named from the folder above.
    let t = called(&p, g.clone(), r#"{"order_id": "7"}"#).await;
    assert!(
        matches!(&t.state, State::Failed(e) if e.contains("shop/kinds.proto")),
        "{:?}",
        t.state
    );
    g.imports = vec![file("")];
    let t = called(&p, g, r#"{"order_id": "7"}"#).await;
    assert_eq!(t.state, State::Closed);
    assert!(said(&t, What::Message)[1].contains(r#""customer": "Ada""#));
}

#[tokio::test]
async fn a_server_of_another_kind_is_named_as_one() {
    // It takes the connection and speaks HTTP/1.
    let l = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let at = l.local_addr().unwrap();
    tokio::spawn(async move {
        while let Ok((mut s, _)) = l.accept().await {
            use tokio::io::AsyncWriteExt;
            let _ = s
                .write_all(b"HTTP/1.1 400 Bad Request\r\ncontent-length: 0\r\n\r\n")
                .await;
        }
    });
    let t = called(&prepared(at), grpc("GetOrder"), "").await;
    let State::Failed(why) = &t.state else {
        panic!("{:?}", t.state)
    };
    assert!(why.contains("HTTP/2"), "what may be wrong is told: {why}");
}

/// A server that takes only clients of the fixtures' authority
/// (`tests/fixtures/mtls`), and offers HTTP/2 as gRPC servers do.
fn mutual_tls() -> tokio_rustls::rustls::ServerConfig {
    use tokio_rustls::rustls;
    use tokio_rustls::rustls::pki_types::pem::PemObject;
    use tokio_rustls::rustls::pki_types::{CertificateDer, PrivateKeyDer};
    let certs = |name: &str| -> Vec<CertificateDer<'static>> {
        CertificateDer::pem_file_iter(fixture(name))
            .unwrap()
            .map(Result::unwrap)
            .collect()
    };
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let mut roots = rustls::RootCertStore::empty();
    for ca in certs("ca.pem") {
        roots.add(ca).unwrap();
    }
    let verifier = rustls::server::WebPkiClientVerifier::builder_with_provider(
        Arc::new(roots),
        provider.clone(),
    )
    .build()
    .unwrap();
    let key = PrivateKeyDer::from_pem_file(fixture("server.key")).unwrap();
    let mut config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .unwrap()
        .with_client_cert_verifier(verifier)
        .with_single_cert(certs("server.pem"), key)
        .unwrap();
    config.alpn_protocols = vec![b"h2".to_vec()];
    config
}

fn fixture(name: &str) -> String {
    format!(
        "{}/tests/fixtures/mtls/{name}",
        env!("CARGO_MANIFEST_DIR").replace('\\', "/")
    )
}

#[tokio::test]
async fn an_encrypted_call_shows_the_hosts_client_certificate() {
    let (at, seen) = serve_tls(([127, 0, 0, 1], 0).into(), Reflection::V1, mutual_tls())
        .await
        .expect("a server");
    let mut p = prepared(at);
    p.url = http_url(&format!("grpcs://{at}"));
    let mut tls = crate::tls::TlsSpec {
        cert: String::new(),
        key: String::new(),
        passphrase: String::new(),
        ca: fixture("ca.pem"),
    };

    // Trusted, but it wants a certificate and is shown none.
    p.client.tls = Some(tls.clone());
    let t = called(&p, grpc("GetOrder"), r#"{"orderId": "7"}"#).await;
    assert!(matches!(t.state, State::Failed(_)), "{:?}", t.state);
    assert!(seen.metadata.lock().is_empty(), "nothing was let in");

    tls.cert = fixture("client.pem");
    tls.key = fixture("client.key");
    p.client.tls = Some(tls);
    let t = called(&p, grpc("GetOrder"), r#"{"orderId": "7"}"#).await;
    assert!(!matches!(t.state, State::Failed(_)), "{:?}", t.state);
    assert!(said(&t, What::Message)[1].contains("Ada"));
}

#[test]
fn a_skeleton_is_a_message_the_method_takes() {
    let dir = tempfile::tempdir().unwrap();
    write_protos(dir.path()).unwrap();
    let root = dir.path().to_string_lossy().into_owned();
    let api = compile(&[format!("{root}/shop/orders.proto")], &[root]).unwrap();
    for m in api.services[0].methods() {
        let text = skeleton(&m.input());
        encode(&m.input(), &text).unwrap_or_else(|e| panic!("{}: {e}\n{text}", m.name()));
    }
    let every = api.method("shop.v1.Orders", "Echo").unwrap();
    let v: Value = serde_json::from_str(&skeleton(&every.input())).unwrap();
    assert_eq!(v["colour"], "RED");
    assert_eq!(v["byName"], "");
    assert!(v.get("byNumber").is_none(), "one of a oneof");
    assert!(v.get("inner").is_none(), "a type inside itself stops");
}

#[test]
fn messages_are_cut_from_the_bytes_whatever_the_pieces() {
    let i18n = i18n();
    let mut wire = frame(b"one");
    wire.extend(frame(b""));
    wire.extend(frame(b"three"));
    let (mut kept, mut got) = (Vec::new(), Vec::new());
    for b in wire {
        kept.push(b);
        while let Some(m) = take_frame(&mut kept, &i18n).unwrap() {
            got.push(m);
        }
    }
    assert_eq!(got, [b"one".to_vec(), Vec::new(), b"three".to_vec()]);
    assert!(kept.is_empty());
    assert!(
        take_frame(&mut vec![1, 0, 0, 0, 0], &i18n).is_err(),
        "compressed"
    );
    assert!(
        take_frame(&mut vec![0, 255, 0, 0, 0], &i18n).is_err(),
        "too big"
    );
}
