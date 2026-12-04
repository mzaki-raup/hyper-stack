//! `hs_core::elastic::kibana` against a mock server over a real socket
//! (docs/tools/elk.md §7; FEAT-0170): the saved-objects read - the path
//! under a space, the credential on the wire for each kind, the answer
//! read, Kibana's refusals and OpenSearch Dashboards told apart.
//!
//! The `_find` answer and the 401 were recorded from the bench's Kibana
//! 8.15.3 (`bench/README.md`, profile `elk`) on 2026-12-04; the dashboard
//! and the saved search beside the data view are written from the API's
//! reference. OpenSearch Dashboards' `osd-name` header is from its
//! documentation: no OpenSearch Dashboards runs on the bench.

mod common;

use std::sync::Arc;
use std::time::Duration;

use common::{Seen, run, serve};
use hs_core::elastic::kibana::{Dashboards, Kibana, KibanaConfig, SavedKind};
use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;

const FIND: &str = r#"{"page":1,"per_page":1000,"total":3,"saved_objects":[
{"type":"index-pattern","id":"eb7f55dc-945e-4fe3-8405-82687953be34","namespaces":["default"],"attributes":{"title":"hs-logs","timeFieldName":"@timestamp","name":"HyperStack logs"},"references":[],"managed":false,"updated_at":"2026-11-27T17:58:27.582Z","created_at":"2026-11-27T17:58:27.582Z","version":"WzUsMV0=","coreMigrationVersion":"8.8.0","typeMigrationVersion":"8.0.0","score":0},
{"type":"dashboard","id":"7adfa750-4c81-11e8-b3d7-01146121b73d","attributes":{"title":"Orders Overview"},"references":[],"score":0},
{"type":"search","id":"571aaf70-4c88-11e8-b3d7-01146121b73d","attributes":{"title":"Payment errors"},"references":[],"score":0}
]}"#;

const UNAUTHORIZED: &str = r#"{"statusCode":401,"error":"Unauthorized","message":"[security_exception\n\tRoot causes:\n\t\tsecurity_exception: unable to authenticate user [elastic] for REST request [/_security/_authenticate]]: unable to authenticate user [elastic] for REST request [/_security/_authenticate]"}"#;

const PATH: &str = "/s/team/api/saved_objects/_find?type=dashboard&type=search&type=index-pattern&fields=title&fields=name&per_page=1000";

/// The data views' own read.
const VIEWS_PATH: &str =
    "/s/team/api/saved_objects/_find?type=index-pattern&fields=title&fields=name&per_page=1000";

/// The bench Kibana's data view, as the views' own read answers it.
const VIEWS: &str = r#"{"page":1,"per_page":1000,"total":1,"saved_objects":[{"type":"index-pattern","id":"eb7f55dc-945e-4fe3-8405-82687953be34","attributes":{"title":"hs-logs","name":"HyperStack logs"},"references":[],"score":0}]}"#;

fn reply(status: u16, body: &str) -> (u16, &'static str, Vec<u8>) {
    (status, "application/json", body.as_bytes().to_vec())
}

fn kibana(base: &str, auth: Auth) -> Kibana {
    Kibana::new(KibanaConfig {
        url: format!("{base}/s/team/"),
        auth,
        tls: Tls::default(),
        timeout: Duration::from_secs(5),
    })
    .expect("client")
}

#[test]
fn saved_objects_are_read_under_the_space_with_the_profiles_credential() {
    let mock = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        PATH => reply(200, FIND),
        VIEWS_PATH => reply(200, VIEWS),
        _ => reply(
            404,
            r#"{"statusCode":404,"error":"Not Found","message":"Not Found"}"#,
        ),
    }));
    let cases = [
        (
            Auth::Password {
                user: "elastic".into(),
                password: "pw-71c".into(),
            },
            // base64("elastic:pw-71c")
            Some("Basic ZWxhc3RpYzpwdy03MWM="),
        ),
        (
            Auth::Token {
                user: "ignored".into(),
                token: "tok-9e2".into(),
            },
            Some("Bearer tok-9e2"),
        ),
        (
            // Whatever header the profile holds, the key is sent as
            // Elasticsearch's scheme in Authorization, as to the cluster.
            Auth::ApiKey {
                header: "X-Api-Key".into(),
                key: " a2V5LTQ0Yg== ".into(),
            },
            Some("ApiKey a2V5LTQ0Yg=="),
        ),
        (Auth::None, None),
    ];
    for (auth, header) in cases {
        mock.seen.lock().unwrap().clear();
        let saved = run(kibana(&mock.base, auth).saved_objects()).expect("saved objects");
        assert_eq!(saved.product, Dashboards::Kibana);
        assert_eq!(saved.total, 3);
        let brief: Vec<(SavedKind, &str)> = saved
            .objects
            .iter()
            .map(|o| (o.kind, o.title.as_str()))
            .collect();
        assert_eq!(
            brief,
            [
                (SavedKind::Dashboard, "Orders Overview"),
                (SavedKind::Search, "Payment errors"),
                (SavedKind::DataView, "HyperStack logs"),
            ]
        );
        assert_eq!(saved.objects[2].pattern, "hs-logs");
        let seen = mock.seen.lock().unwrap().clone();
        // The list, and the data views on their own.
        let mut paths: Vec<&str> = seen.iter().map(|r| r.path.as_str()).collect();
        paths.sort();
        assert_eq!(paths, [PATH, VIEWS_PATH]);
        for r in &seen {
            assert_eq!(r.method, "GET");
            assert_eq!(r.headers.get("authorization").map(String::as_str), header);
            assert!(!r.headers.contains_key("x-api-key"));
        }
        assert_eq!(saved.views.len(), 1);
        assert!(!saved.views_full);
    }
}

#[test]
fn a_refused_credential_is_a_short_sentence_without_the_secret() {
    let mock = serve(Arc::new(|_: &Seen| reply(401, UNAUTHORIZED)));
    let e = run(kibana(
        &mock.base,
        Auth::Password {
            user: "elastic".into(),
            password: "wrong-pw-5d".into(),
        },
    )
    .saved_objects())
    .unwrap_err();
    assert_eq!(e, "Kibana refused this connection's credential (401)");
    assert!(!e.contains("wrong-pw-5d"));
}

#[test]
fn opensearch_dashboards_is_told_apart_and_not_read() {
    // The mock writes a reply's headers from its content type's line, so
    // the product's own header rides there.
    let mock = serve(Arc::new(|_: &Seen| {
        (
            200,
            "application/json\r\nosd-name: opensearch-dashboards",
            br#"{"page":1,"per_page":1000,"total":0,"saved_objects":[]}"#.to_vec(),
        )
    }));
    let saved = run(kibana(&mock.base, Auth::None).saved_objects()).expect("an answer");
    assert_eq!(saved.product, Dashboards::OpenSearch);
    assert!(saved.objects.is_empty());
}

#[test]
fn an_address_that_is_not_kibana_is_said() {
    let mock = serve(Arc::new(|_: &Seen| {
        (200, "text/html", b"<html>Welcome to nginx!</html>".to_vec())
    }));
    let e = run(kibana(&mock.base, Auth::None).saved_objects()).unwrap_err();
    assert!(e.contains("not as Kibana does"), "{e}");
    let mock = serve(Arc::new(|_: &Seen| reply(200, r#"{"status":"ok"}"#)));
    let e = run(kibana(&mock.base, Auth::None).saved_objects()).unwrap_err();
    assert!(e.contains("not as Kibana does"), "{e}");
}

/// A Kibana with more dashboards and searches than one page holds: the
/// list's page is full of them, and the data views are still found,
/// because they are read on their own (review of 2026-12-04).
#[test]
fn the_data_views_are_found_past_a_page_full_of_dashboards() {
    let dashboards: Vec<String> = (0..1000)
        .map(|i| {
            format!(
                r#"{{"type":"dashboard","id":"d-{i}","attributes":{{"title":"Board {i:04}"}}}}"#
            )
        })
        .collect();
    let list = format!(
        r#"{{"page":1,"per_page":1000,"total":1500,"saved_objects":[{}]}}"#,
        dashboards.join(",")
    );
    let list: &'static str = Box::leak(list.into_boxed_str());
    let mock = serve(Arc::new(move |r: &Seen| match r.path.as_str() {
        PATH => reply(200, list),
        VIEWS_PATH => reply(200, VIEWS),
        _ => reply(404, "{}"),
    }));
    let saved = run(kibana(&mock.base, Auth::None).saved_objects()).expect("saved objects");
    assert_eq!((saved.objects.len(), saved.total), (1000, 1500));
    assert!(saved.objects.iter().all(|o| o.kind == SavedKind::Dashboard));
    let view = hs_core::elastic::kibana::data_view_for(&saved.views, "hs-logs").expect("found");
    assert_eq!(view.title, "HyperStack logs");

    // More data views than one read brings: said, not taken for none.
    let many = serve(Arc::new(|r: &Seen| match r.path.as_str() {
        PATH => reply(200, FIND),
        _ => reply(
            200,
            r#"{"page":1,"per_page":1000,"total":1200,"saved_objects":[{"type":"index-pattern","id":"v","attributes":{"title":"other-*"}}]}"#,
        ),
    }));
    let saved = run(kibana(&many.base, Auth::None).saved_objects()).expect("saved objects");
    assert!(saved.views_full);
}
