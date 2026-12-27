//! Driver tests against real servers, skipped unless the environment names
//! them: `HS_MONGO=127.0.0.1:27017`,
//! `HS_COUCH=http://admin:password@127.0.0.1:5984`,
//! `HS_DYNAMO=http://access:secret@127.0.0.1:8000` and
//! `HS_CASSANDRA=127.0.0.1:9042:dev:password:shop` (bench/README.md). What
//! they write - the documents, and the indexes of FEAT-0207 - is inside a
//! database or keyspace called `hstest`, and they clean up after themselves.
//!
//! `docker run -d -p 27017:27017 mongo:7` and
//! `docker run -d -p 5984:5984 -e COUCHDB_USER=admin -e COUCHDB_PASSWORD=… couchdb:3`
//! are enough.

use std::time::Duration;

use tool_nosql::cassandra::{self, CassandraStore};
use tool_nosql::copy::{self, Change, CopyAsk, FieldChange};
use tool_nosql::couch::{self, CouchStore};
use tool_nosql::dynamo::{self, DynamoStore};
use tool_nosql::export::Format;
use tool_nosql::mongo::{self, MongoStore};
use tool_nosql::store::{
    ContainerRef, DocStore, Document, PutMode, Query, Scope, StoreKind, WriteMode,
};
use tool_nosql::transfer::{self, Import};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn mongo_config() -> Option<mongo::ConnectConfig> {
    let spec = std::env::var("HS_MONGO").ok()?;
    let (host, port) = spec.split_once(':')?;
    Some(mongo::ConnectConfig {
        host: host.to_string(),
        port: port.parse().ok()?,
        auth_source: "admin".into(),
        connect_timeout: Duration::from_secs(5),
        ..Default::default()
    })
}

fn couch_config() -> Option<couch::ConnectConfig> {
    let url = std::env::var("HS_COUCH").ok()?;
    // http://user:password@host:port
    let (scheme, rest) = url.split_once("://")?;
    let (auth, hostport) = match rest.rsplit_once('@') {
        Some((a, h)) => (Some(a), h),
        None => (None, rest),
    };
    let (user, password) = match auth {
        Some(a) => match a.split_once(':') {
            Some((u, p)) => (u.to_string(), Some(p.to_string())),
            None => (a.to_string(), None),
        },
        None => (String::new(), None),
    };
    Some(couch::ConnectConfig {
        url: format!("{scheme}://{hostport}"),
        user,
        password,
        connect_timeout: Duration::from_secs(5),
        ..Default::default()
    })
}

#[test]
fn mongo_documents_round_trip_with_their_types() {
    let Some(cfg) = mongo_config() else {
        eprintln!("HS_MONGO not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = MongoStore::connect(&cfg).await.expect("connect");
        assert!(!s.version().is_empty(), "buildInfo should answer");
        let c = ContainerRef::new("hstest", "orders");
        // A clean slate, however the last run ended.
        let _ = s.delete_many(&c, r#"{"test": true}"#, false).await;

        let doc = Document::new(
            serde_json::json!({"_id": "order-1", "test": true, "total": 129.9, "status": "failed"}),
            "order-1",
            None,
        );
        let saved = s.put(&c, &doc, PutMode::Insert).await.expect("insert");
        assert_eq!(saved.id, "order-1");

        // The database and the collection now exist.
        let dbs = s.databases().await.unwrap();
        assert!(dbs.iter().any(|d| d == "hstest"), "{dbs:?}");
        let containers = s
            .containers(&Scope {
                database: "hstest".into(),
            })
            .await
            .unwrap();
        assert!(containers.iter().any(|x| x.name == "orders"));

        // Find with a filter, a projection and a sort.
        let q = Query {
            filter: r#"{"status": "failed"}"#.into(),
            projection: r#"{"total": 1}"#.into(),
            sort: r#"{"_id": 1}"#.into(),
            limit: 10,
            skip: 0,
            page: None,
        };
        let (docs, summary) = s.find(&c, &q).await.expect("find");
        assert_eq!(summary.returned, 1);
        assert!(!summary.more);
        assert_eq!(
            docs[0].json.pointer("/total").and_then(|v| v.as_f64()),
            Some(129.9)
        );
        // The projection left the other fields out.
        assert!(docs[0].json.get("status").is_none());

        assert_eq!(s.count(&c, r#"{"status": "failed"}"#).await.unwrap(), 1);
        assert_eq!(s.count(&c, "").await.unwrap(), 1);

        // Edit and save it back.
        let mut edited = docs[0].clone();
        edited.json = serde_json::json!({"_id": "order-1", "test": true, "status": "paid"});
        s.put(&c, &edited, PutMode::Replace { rev: None })
            .await
            .expect("replace");
        let (docs, _) = s
            .find(
                &c,
                &Query {
                    filter: r#"{"_id": "order-1"}"#.into(),
                    limit: 1,
                    ..Default::default()
                },
            )
            .await
            .unwrap();
        assert_eq!(
            docs[0].json.pointer("/status").and_then(|v| v.as_str()),
            Some("paid")
        );

        // An aggregation and the indexes both answer.
        let out = s
            .aggregate(&c, r#"[{"$match": {"test": true}}]"#, 10)
            .await
            .expect("aggregate");
        assert_eq!(out.len(), 1);
        let indexes = s.indexes(&c).await.expect("indexes");
        assert!(indexes.iter().any(|i| i.name == "_id_"), "{indexes:?}");
        assert!(s.explain(&c, &q).await.is_ok());

        // A dry run counts without deleting; the real one deletes.
        let dry = s.delete_many(&c, r#"{"test": true}"#, true).await.unwrap();
        assert_eq!((dry.matched, dry.changed, dry.dry_run), (1, 0, true));
        let real = s.delete_many(&c, r#"{"test": true}"#, false).await.unwrap();
        assert_eq!(real.changed, 1);
        assert_eq!(s.count(&c, "").await.unwrap(), 0);
    });
}

#[test]
fn couch_documents_round_trip_with_their_revisions() {
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        assert!(
            !s.version().is_empty(),
            "the welcome document names a version"
        );
        let c = ContainerRef::new("hstest", "hstest");
        // CouchDB needs the database created; PUT is idempotent enough here.
        let http = reqwest::Client::new();
        let _ = http
            .put(format!("{}/hstest", cfg.url))
            .basic_auth(&cfg.user, cfg.password.clone())
            .send()
            .await;

        let doc = Document::new(
            serde_json::json!({"_id": "order-1", "test": true, "status": "failed"}),
            "order-1",
            None,
        );
        let saved = s.put(&c, &doc, PutMode::Insert).await.expect("insert");
        assert_eq!(saved.id, "order-1");
        let rev = saved.rev.clone().expect("a saved document has a rev");

        let dbs = s.databases().await.unwrap();
        assert!(dbs.iter().any(|d| d == "hstest"), "{dbs:?}");
        let containers = s
            .containers(&Scope {
                database: "hstest".into(),
            })
            .await
            .unwrap();
        assert_eq!(containers[0].count, Some(1));

        // `_all_docs` with no selector, then a Mango selector.
        let (docs, summary) = s.find(&c, &Query::with_limit(10)).await.expect("all docs");
        assert_eq!(summary.returned, 1);
        assert_eq!(docs[0].id, "order-1");
        let (docs, _) = s
            .find(
                &c,
                &Query {
                    filter: r#"{"status": "failed"}"#.into(),
                    limit: 10,
                    ..Default::default()
                },
            )
            .await
            .expect("mango");
        assert_eq!(docs.len(), 1);

        // Saving without the current rev is a conflict, which is the point.
        let stale = Document::new(
            serde_json::json!({"_id": "order-1", "status": "paid"}),
            "order-1",
            Some("1-wrong".into()),
        );
        assert!(
            s.put(&c, &stale, PutMode::Replace { rev: None })
                .await
                .is_err()
        );

        let mut edited = saved.clone();
        edited.json = serde_json::json!({"_id": "order-1", "test": true, "status": "paid"});
        let saved = s
            .put(&c, &edited, PutMode::Replace { rev: Some(rev) })
            .await
            .expect("replace");
        assert_ne!(saved.rev, edited.rev, "a save moves the revision on");

        assert_eq!(s.count(&c, "").await.unwrap(), 1);
        s.delete(&c, &saved).await.expect("delete");
        assert_eq!(s.count(&c, "").await.unwrap(), 0);
        let _ = http
            .delete(format!("{}/hstest", cfg.url))
            .basic_auth(&cfg.user, cfg.password.clone())
            .send()
            .await;
    });
}

/// `HS_CASSANDRA=host:port:user:password:keyspace` (bench/README.md). The
/// password may hold colons: the keyspace is taken from the right.
fn cassandra_config() -> Option<cassandra::ConnectConfig> {
    let spec = std::env::var("HS_CASSANDRA").ok()?;
    let (host, rest) = spec.split_once(':')?;
    let (port, rest) = rest.split_once(':')?;
    let (user, rest) = rest.split_once(':')?;
    let (password, keyspace) = rest.rsplit_once(':')?;
    Some(cassandra::ConnectConfig {
        contact_points: vec![format!("{host}:{port}")],
        user: user.to_string(),
        password: Some(password.to_string()),
        keyspace: keyspace.to_string(),
        tls_verify: true,
        connect_timeout: Duration::from_secs(10),
        request_timeout: Duration::from_secs(30),
        ..Default::default()
    })
}

/// FEAT-0172: the connection only - the session, the server's release,
/// cluster and datacenter from `system.local`, the keyspaces. Nothing is
/// written. Needs the node's advertised address (`broadcast_rpc_address`)
/// to be reachable from here: the driver queries a node at that address,
/// not at the contact point it was found through.
#[test]
fn cassandra_connects_names_the_server_and_lists_its_keyspaces() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CassandraStore::connect(&cfg).await.expect("connect");
        assert_eq!(s.kind(), tool_nosql::store::StoreKind::Cassandra);
        assert!(!s.version().is_empty(), "system.local names a release");
        assert_eq!(s.product(), &cassandra::Product::Cassandra);
        assert!(!s.cluster().is_empty() && !s.datacenter().is_empty());
        let described = s.describe(&hs_core::i18n::I18n::load("en"));
        assert!(
            described.starts_with(&format!("Cassandra {}", s.version())),
            "{described}"
        );
        assert!(described.contains(s.datacenter()), "{described}");
        eprintln!("Test Connection would say: Connected. {described}");
        // The form's Datacenter picker, from the same session.
        let datacenters = s.datacenters();
        assert!(datacenters.iter().any(|d| d == "dc1"), "{datacenters:?}");
        eprintln!("datacenters: {datacenters:?}");
        let keyspaces = s.databases().await.expect("keyspaces");
        eprintln!("keyspaces: {keyspaces:?}");
        for k in ["shop", "audit", "hstest"] {
            assert!(keyspaces.iter().any(|x| x == k), "{k}: {keyspaces:?}");
        }
        use tool_nosql::cassandra::is_system_keyspace;
        let first_system = keyspaces.iter().position(|k| is_system_keyspace(k));
        let last_user = keyspaces.iter().rposition(|k| !is_system_keyspace(k));
        assert!(first_system > last_user, "{keyspaces:?}");
        // A keyspace's tables (FEAT-0173).
        let tables = s
            .containers(&Scope {
                database: "shop".into(),
            })
            .await
            .expect("tables");
        for t in ["all_types", "orders_by_customer", "page_views", "products"] {
            assert!(tables.iter().any(|x| x.name == t), "{t}: {tables:?}");
        }
        // The datacenter the server reports is accepted by name.
        let named = cassandra::ConnectConfig {
            datacenter: s.datacenter().to_string(),
            ..cfg.clone()
        };
        CassandraStore::connect(&named)
            .await
            .expect("the reported datacenter");
    });
}

/// FEAT-0172: what is refused comes back as a sentence, never a panic - a
/// wrong password (without the password in it), a datacenter the cluster
/// lacks (naming the ones it has), and TLS against the bench's plaintext
/// port, where rustls runs on the client side with the workspace's ring
/// configuration. No role's password is changed (Cassandra 5 allows one
/// change in five seconds).
#[test]
fn cassandra_refusals_are_sentences() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    let password = cfg.password.clone().unwrap_or_default();
    runtime().block_on(async {
        let wrong_dc = cassandra::ConnectConfig {
            datacenter: "no-such-dc".into(),
            ..cfg.clone()
        };
        let e = CassandraStore::connect(&wrong_dc)
            .await
            .err()
            .expect("a datacenter the cluster lacks is refused");
        eprintln!("a wrong datacenter says: {e}");
        assert!(e.message.contains("no-such-dc"), "{e}");
        assert!(e.message.contains("it has"), "{e}");

        let wrong_pw = cassandra::ConnectConfig {
            password: Some(format!("{password}-wrong")),
            ..cfg.clone()
        };
        let e = CassandraStore::connect(&wrong_pw)
            .await
            .err()
            .expect("a wrong password is refused");
        eprintln!("a wrong password says: {e}");
        assert!(!e.message.is_empty());
        assert!(
            password.is_empty() || !e.message.contains(&password),
            "the refusal must not carry the password"
        );

        let tls = cassandra::ConnectConfig {
            tls: true,
            tls_verify: false,
            connect_timeout: Duration::from_secs(5),
            ..cfg.clone()
        };
        let e = CassandraStore::connect(&tls)
            .await
            .err()
            .expect("TLS to a plaintext port fails");
        eprintln!("TLS to the plaintext port says: {e}");
        assert!(!e.message.is_empty());
    });
}

/// FEAT-0173: customer 42's 260 orders read 100 at a time by the driver's
/// paging state - three pages forwards, then the second again from the
/// state it started at - with the key columns first; the filter the server
/// refuses without ALLOW FILTERING is its refusal, in its words; and a
/// row's key, written as literals by the pane's own code, finds that row
/// again (the timestamp and uuid literals of a real key). Reads only.
#[test]
fn cassandra_pages_a_large_partition_by_state() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CassandraStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("shop", "orders_by_customer");
        let page = |page: Option<Vec<u8>>| Query {
            filter: "customer_id = 42".into(),
            limit: 100,
            page,
            ..Default::default()
        };
        let (p1, s1) = s.find(&c, &page(None)).await.expect("page 1");
        assert_eq!(p1.len(), 100);
        assert_eq!(&s1.columns[..3], ["customer_id", "placed_at", "order_id"]);
        assert_eq!(s1.keys, ["customer_id", "placed_at", "order_id"]);
        let start2 = s1.next_page.clone().expect("a second page");
        let (p2, s2) = s
            .find(&c, &page(Some(start2.clone())))
            .await
            .expect("page 2");
        assert_eq!(p2.len(), 100);
        assert_ne!(p1[0].id, p2[0].id);
        let (p3, s3) = s
            .find(&c, &page(s2.next_page.clone()))
            .await
            .expect("page 3");
        let mut total = p1.len() + p2.len() + p3.len();
        // A page that ends at the partition's last row may still hand back
        // a state; the page after it is then empty, not an error.
        if let Some(more) = s3.next_page.clone() {
            let (p4, s4) = s.find(&c, &page(Some(more))).await.expect("page 4");
            total += p4.len();
            assert!(s4.next_page.is_none());
        }
        assert_eq!(total, 260);
        eprintln!(
            "pages of customer 42: {} · {} · {}",
            p1.len(),
            p2.len(),
            p3.len()
        );
        // Previous: the second page again, from where it started.
        let (again, _) = s.find(&c, &page(Some(start2))).await.expect("page 2 again");
        assert_eq!(again[0].id, p2[0].id);
        // The newest first, as the table clusters it.
        let first = p1[0].json.as_object().unwrap();
        assert_eq!(first["customer_id"], 42);
        assert!(first["placed_at"].as_str().unwrap().ends_with('Z'));

        // The refused filter is the server's sentence; the pane adds
        // nothing to the statement.
        let refused = s
            .find(
                &c,
                &Query {
                    filter: "status = 'paid'".into(),
                    limit: 10,
                    ..Default::default()
                },
            )
            .await
            .unwrap_err();
        eprintln!("a filter that needs ALLOW FILTERING says: {refused}");
        assert!(refused.message.contains("ALLOW FILTERING"), "{refused}");

        // A real key, as literals, selects exactly its row.
        let shape = s.shape(&c).await.expect("shape");
        let row = p2[7].json.as_object().unwrap();
        let key = tool_nosql::cassandra::cql::key_where(&shape, row).expect("key");
        eprintln!("a key as literals: {key}");
        let (one, _) = s
            .find(
                &c,
                &Query {
                    filter: key,
                    limit: 10,
                    ..Default::default()
                },
            )
            .await
            .expect("the row by its key");
        assert_eq!(one.len(), 1);
        assert_eq!(one[0].id, p2[7].id);

        // The tree: tables with their keys; Count; Indexes.
        let tables = s
            .containers(&Scope {
                database: "shop".into(),
            })
            .await
            .expect("tables");
        let t = tables
            .iter()
            .find(|t| t.name == "orders_by_customer")
            .expect("listed");
        let keys = t.keys.clone().expect("its key");
        assert_eq!(keys.partition, ["customer_id"]);
        assert_eq!(keys.clustering, ["placed_at", "order_id"]);
        assert_eq!(s.count(&c, "customer_id = 42").await.expect("count"), 260);
        let indexes = s
            .indexes(&ContainerRef::new("shop", "products"))
            .await
            .expect("indexes");
        eprintln!("shop.products indexes: {indexes:?}");
        assert_eq!(indexes[0].definition, "((id))");
        // Cassandra 5 names the storage-attached index's class `sai`.
        assert!(indexes.iter().any(|i| i.definition == "stock · sai"));
        assert_eq!(indexes.len(), 4);
        let pk = s.indexes(&c).await.expect("indexes");
        assert_eq!(
            pk[0].definition,
            "((customer_id), placed_at DESC, order_id ASC)"
        );
    });
}

/// FEAT-0173: `shop.all_types` read back as documents, one column per CQL
/// type - typical values, the extremes (a 30-digit varint and decimal, a
/// nanosecond time, the smallest bigint), nulls, and the floats JSON
/// cannot hold. Reads only.
#[test]
fn cassandra_reads_every_type_into_its_document_value() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CassandraStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("shop", "all_types");
        let (docs, _) = s.find(&c, &Query::with_limit(10)).await.expect("rows");
        assert_eq!(docs.len(), 4);
        let row = |id: i64| {
            docs.iter()
                .find(|d| d.json["id"] == id)
                .unwrap_or_else(|| panic!("row {id}"))
                .json
                .clone()
        };
        let typical = row(1);
        let expect = serde_json::json!({
            "c_ascii": "plain ascii",
            "c_bigint": 1234567890123_i64,
            "c_blob": "4 bytes: 0xcafebabe",
            "c_boolean": true,
            "c_date": "2026-12-01",
            "c_decimal": "19.99",
            "c_duration": "1h30m",
            "c_inet": "192.168.1.10",
            "c_int": 42,
            "c_smallint": 1200,
            "c_text": "Hello, bench",
            "c_time": "13:30:54.234",
            "c_timestamp": "2026-12-01T13:30:54.234Z",
            "c_timeuuid": "bbf12000-ed7e-11f1-8fa1-0242ac110002",
            "c_tinyint": 7,
            "c_uuid": "6f1c2d3e-4b5a-4c6d-8e7f-90a1b2c3d4e5",
            "c_varchar": "a varchar",
            "c_varint": "1000000",
            "c_list": [1, 2, 3],
            "c_set": ["blue", "green"],
            "c_map": {"a": 1.5, "b": 2.5},
            "c_tuple": [1, "one", true],
            "c_frozen_list": ["x", "y"],
            "c_nested": {"even": [2, 4], "odd": [1, 3]},
        });
        for (k, v) in expect.as_object().unwrap() {
            assert_eq!(&typical[k], v, "row 1, {k}");
        }
        assert_eq!(typical["c_udt"]["weight_kg"], 1.25);
        // A float reads as its shortest text, not as the f64 it widens to.
        assert_eq!(typical["c_float"].to_string(), "3.14");
        let extremes = row(2);
        assert_eq!(extremes["c_varint"], "-123456789012345678901234567890");
        assert_eq!(extremes["c_decimal"], "-1234567890.123456789012345678");
        assert_eq!(extremes["c_time"], "23:59:59.999999999");
        assert_eq!(extremes["c_bigint"], i64::MIN);
        assert_eq!(extremes["c_blob"], "0 bytes");
        assert_eq!(extremes["c_ascii"], "");
        assert_eq!(extremes["c_date"], "1970-01-01");
        assert_eq!(extremes["c_timestamp"], "1999-12-31T23:59:59.999Z");
        assert_eq!(extremes["c_duration"], "1y2mo3d4h5m6s7ms");
        assert_eq!(
            extremes["c_tuple"],
            serde_json::json!([null, "no number", false])
        );
        assert_eq!(extremes["c_text"], "naïve café — 日本語 🚀 it's \"quoted\"");
        let nulls = row(3);
        assert!(nulls["c_text"].is_null() && nulls["c_list"].is_null());
        let floats = row(4);
        assert_eq!(floats["c_double"], "NaN");
        assert_eq!(floats["c_float"], "-Infinity");
        eprintln!("all_types row 2: {extremes}");
    });
}

/// FEAT-0173: a write is a statement shown before it runs, and the
/// statement is what runs - on `hstest.orders` only: insert, read back,
/// update one column, a key edit refused, delete. A read-only connection,
/// a statement that is not a row write, and a keyspace the login may only
/// read (`audit`) are refused, in words.
#[test]
fn cassandra_writes_go_through_a_reviewed_statement() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CassandraStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest", "orders");
        let mine = Query {
            filter: "customer_id = 9042".into(),
            limit: 50,
            ..Default::default()
        };
        // A clean slate, however the last run ended.
        let (old, _) = s.find(&c, &mine).await.expect("read");
        for d in &old {
            let del = s.plan_delete(&c, d).await.expect("plan");
            s.run_reviewed(&c, &del).await.expect("clean");
        }
        let row = Document::new(
            serde_json::json!({
                "customer_id": 9042,
                "order_id": "0f8e3c2a-1b4d-4e6f-8a9b-0c1d2e3f4a5b",
                "status": "new",
                "total": "12.50",
                "note": "it's a test"
            }),
            "",
            None,
        );
        let insert = s.plan_put(&c, None, &row).await.expect("plan insert");
        eprintln!("insert: {insert}");
        assert!(insert.starts_with(r#"INSERT INTO "hstest"."orders""#), "{insert}");
        s.run_reviewed(&c, &insert).await.expect("insert");
        let (got, _) = s.find(&c, &mine).await.expect("read back");
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].json["note"], "it's a test");
        assert_eq!(got[0].json["total"], "12.50");

        let mut edited = got[0].clone();
        edited.json["status"] = serde_json::json!("paid");
        let update = s.plan_put(&c, Some(&got[0]), &edited).await.expect("plan update");
        eprintln!("update: {update}");
        assert_eq!(
            update,
            r#"UPDATE "hstest"."orders" SET "status" = 'paid' WHERE "customer_id" = 9042 AND "order_id" = 0f8e3c2a-1b4d-4e6f-8a9b-0c1d2e3f4a5b"#
        );
        s.run_reviewed(&c, &update).await.expect("update");
        let (got, _) = s.find(&c, &mine).await.expect("read back");
        assert_eq!(got[0].json["status"], "paid");

        let mut moved = got[0].clone();
        moved.json["customer_id"] = serde_json::json!(9043);
        let refused = s.plan_put(&c, Some(&got[0]), &moved).await.unwrap_err();
        assert!(refused.message.contains("primary key"), "{refused}");

        let not_a_row_write = s.run_reviewed(&c, "TRUNCATE hstest.orders").await.unwrap_err();
        assert!(not_a_row_write.message.contains("INSERT, UPDATE or DELETE"));

        let delete = s.plan_delete(&c, &got[0]).await.expect("plan delete");
        eprintln!("delete: {delete}");
        s.run_reviewed(&c, &delete).await.expect("delete");
        assert!(s.find(&c, &mine).await.expect("read").0.is_empty());

        // A read-only profile's session refuses a reviewed write itself.
        let ro = cassandra::ConnectConfig {
            read_only: true,
            ..cfg.clone()
        };
        let mut r = CassandraStore::connect(&ro).await.expect("connect");
        let e = r.run_reviewed(&c, &insert).await.unwrap_err();
        assert!(e.message.contains("read-only"), "{e}");
        assert!(s.find(&c, &mine).await.expect("read").0.is_empty());

        // `dev` may only read `audit`: the server refuses, in its words.
        let a = ContainerRef::new("audit", "changes");
        let (rows, _) = s.find(&a, &Query::with_limit(1)).await.expect("audit");
        // Built so that, were it ever allowed, it would write back the
        // value already there: "from" a row that differs only in `actor`
        // "to" the real one. Only `hstest` is ever really written.
        let real = rows[0].json.as_object().unwrap().clone();
        let mut fake = real.clone();
        fake.insert("actor".into(), serde_json::json!("not-the-actor"));
        let shape = s.shape(&a).await.expect("shape");
        let plan = tool_nosql::cassandra::cql::update(&shape, &fake, &real).expect("plan");
        assert!(plan.contains(r#"SET "actor" = '"#), "{plan}");
        let e = s.run_reviewed(&a, &plan).await.unwrap_err();
        eprintln!("a write to audit says: {e}");
        assert!(e.message.contains("MODIFY"), "{e}");
    });
}

/// FEAT-0174: the CQL console's run path - a read a page at a time, a
/// server-side DESCRIBE, the schema for completion, and a scratch table in
/// `hstest` made, written, truncated and dropped (the tab asks first; the
/// session runs what it is given, and a read-only one only reads). More
/// than one statement is refused.
#[test]
fn cassandra_console_runs_one_statement_at_a_time() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CassandraStore::connect(&cfg).await.expect("connect");
        let (p1, s1) = s
            .run_statement(
                "SELECT * FROM shop.orders_by_customer WHERE customer_id = 42;",
                100,
                None,
            )
            .await
            .expect("read");
        assert_eq!(p1.len(), 100);
        assert_eq!(s1.columns[0], "customer_id");
        let (p2, _) = s
            .run_statement(
                "SELECT * FROM shop.orders_by_customer WHERE customer_id = 42;",
                100,
                s1.next_page.clone(),
            )
            .await
            .expect("page 2");
        assert_eq!(p2.len(), 100);
        assert_ne!(p1[0].json, p2[0].json);

        let (described, _) = s
            .run_statement("DESCRIBE KEYSPACES", 100, None)
            .await
            .expect("describe");
        eprintln!("DESCRIBE KEYSPACES: {} rows", described.len());
        assert!(!described.is_empty());

        let catalog = s.catalog().await.expect("catalog");
        assert_eq!(
            catalog["shop"]["orders_by_customer"][..3],
            ["customer_id", "placed_at", "order_id"]
        );

        let two = s
            .run_statement(
                "SELECT * FROM shop.products; DROP TABLE shop.products",
                10,
                None,
            )
            .await
            .unwrap_err();
        assert!(two.message.contains("one statement"), "{two}");

        let run = |text: &'static str| text;
        for stmt in [
            run("DROP TABLE IF EXISTS hstest.console_scratch"),
            run("CREATE TABLE hstest.console_scratch (k int PRIMARY KEY, v text)"),
            run("INSERT INTO hstest.console_scratch (k, v) VALUES (1, 'one')"),
        ] {
            let (rows, sum) = s.run_statement(stmt, 10, None).await.expect(stmt);
            assert!(rows.is_empty() && sum.columns.is_empty(), "{stmt}");
        }
        let (rows, _) = s
            .run_statement("SELECT * FROM hstest.console_scratch", 10, None)
            .await
            .expect("read back");
        assert_eq!(rows[0].json["v"], "one");

        // A read-only profile's session runs only reads.
        let ro = cassandra::ConnectConfig {
            read_only: true,
            ..cfg.clone()
        };
        let mut r = CassandraStore::connect(&ro).await.expect("connect");
        let e = r
            .run_statement("TRUNCATE hstest.console_scratch", 10, None)
            .await
            .unwrap_err();
        assert!(e.message.contains("read-only"), "{e}");
        assert!(
            r.run_statement("SELECT * FROM hstest.console_scratch", 10, None)
                .await
                .is_ok()
        );

        s.run_statement("TRUNCATE hstest.console_scratch", 10, None)
            .await
            .expect("truncate");
        let (rows, _) = s
            .run_statement("SELECT * FROM hstest.console_scratch", 10, None)
            .await
            .expect("read");
        assert!(rows.is_empty());
        s.run_statement("DROP TABLE hstest.console_scratch", 10, None)
            .await
            .expect("drop");
    });
}

/// FEAT-0175: Address Translation against the bench, whose node advertises
/// 127.0.0.1:9042. Sent to a port nothing listens on, the connect fails
/// and names both the advertised and the translated address (so Add a
/// Translation can read the advertised one back); mapped to
/// `localhost:9042` - a name, resolved when the session opens - it
/// connects and names the version. (127.0.0.2 does not reach the bench
/// here: WSL forwards 127.0.0.1 only.)
#[test]
fn cassandra_address_translation_moves_a_node() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    let advertised: std::net::SocketAddr = "127.0.0.1:9042".parse().unwrap();
    runtime().block_on(async {
        let broken = cassandra::ConnectConfig {
            translations: vec![(advertised, "127.0.0.1:1".into())],
            connect_timeout: Duration::from_secs(5),
            ..cfg.clone()
        };
        let e = CassandraStore::connect(&broken)
            .await
            .err()
            .expect("a node sent to a closed port does not answer");
        eprintln!("a translation to a closed port says: {e}");
        assert!(e.message.contains("127.0.0.1:1"), "{e}");
        assert_eq!(
            cassandra::advertised_addresses(&e.message),
            ["127.0.0.1:9042"]
        );

        let working = cassandra::ConnectConfig {
            translations: vec![(advertised, "localhost:9042".into())],
            ..cfg.clone()
        };
        let s = CassandraStore::connect(&working).await.expect("connect");
        assert!(!s.version().is_empty());
        eprintln!("translated to localhost:9042: Cassandra {}", s.version());
    });
}

/// An index on one field made from its form, listed, and dropped by the
/// handle the list gives (FEAT-0207).
async fn an_index_comes_and_goes(s: &mut dyn DocStore, c: &ContainerRef, field: &str) {
    use tool_nosql::indexes::{IndexField, IndexSpec};
    const NAME: &str = "hs_test_index";
    // A clean slate, however the last run ended.
    for i in s.indexes(c).await.expect("indexes") {
        if i.name == NAME {
            s.drop_index(c, &i.handle.expect("droppable"))
                .await
                .expect("drop");
        }
    }
    let spec = IndexSpec {
        name: NAME.into(),
        fields: vec![IndexField {
            name: field.into(),
            descending: false,
        }],
        ..Default::default()
    };
    s.create_index(c, &spec).await.expect("create");
    let list = s.indexes(c).await.expect("indexes");
    let made = list.iter().find(|i| i.name == NAME).expect("listed");
    assert!(made.definition.contains(field), "{}", made.definition);
    // Its own key cannot be dropped.
    assert!(list.iter().any(|i| i.handle.is_none()), "{list:?}");
    let handle = made.handle.clone().expect("droppable");
    s.drop_index(c, &handle).await.expect("drop");
    let list = s.indexes(c).await.expect("indexes");
    assert!(list.iter().all(|i| i.name != NAME), "{list:?}");
}

#[test]
fn mongo_makes_and_drops_an_index_with_its_options() {
    use tool_nosql::indexes::{IndexField, IndexSpec};
    let Some(cfg) = mongo_config() else {
        eprintln!("HS_MONGO not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = MongoStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest", "index_orders");
        // The collection has to be there for its indexes to be listed.
        let doc = Document::new(
            serde_json::json!({"_id": "one", "status": "paid"}),
            "one",
            None,
        );
        let _ = s.put(&c, &doc, PutMode::Insert).await;
        an_index_comes_and_goes(&mut s, &c, "status").await;
        // `z` before `a`: the order typed, which a sorted map would lose.
        let field = |name: &str, descending| IndexField {
            name: name.into(),
            descending,
        };
        let spec = IndexSpec {
            fields: vec![field("z", true), field("a", false)],
            unique: true,
            partial: r#"{"total": {"$gt": 5}}"#.into(),
            ..Default::default()
        };
        s.create_index(&c, &spec).await.expect("create");
        let list = s.indexes(&c).await.expect("indexes");
        let made = list
            .iter()
            .find(|i| i.name == "z_-1_a_1")
            .expect("named by the shell's rule");
        assert_eq!(made.unique, Some(true));
        // Which the server does not say of its own key, though it is.
        let own = list.iter().find(|i| i.name == "_id_").expect("its own key");
        assert_eq!(own.unique, Some(true));
        // What the server refuses is said: a name taken by other fields.
        let clash = IndexSpec {
            name: made.name.clone(),
            fields: vec![field("other", false)],
            ..Default::default()
        };
        let e = s.create_index(&c, &clash).await.unwrap_err();
        eprintln!("a clash says: {e}");
        assert!(e.message.contains(&made.name), "{e}");
        // BUG-0187: the server's sentence, not the driver's debug dump.
        for noise in ["RawDocumentBuf", "labels:", "source:"] {
            assert!(!e.message.contains(noise), "{e}");
        }
        // The same of a write it refuses: a second document called `one`.
        let e = s.put(&c, &doc, PutMode::Insert).await.unwrap_err();
        eprintln!("a duplicate says: {e}");
        assert!(e.message.starts_with("E11000"), "{e}");
        let ttl = IndexSpec {
            fields: vec![field("seen", false)],
            ttl_secs: Some(3600),
            ..Default::default()
        };
        s.create_index(&c, &ttl).await.expect("a time to live");
        for name in ["z_-1_a_1", "seen_1"] {
            s.drop_index(&c, name).await.expect("drop");
        }
        s.delete_many(&c, "{}", false).await.expect("clean up");
    });
}

#[test]
fn couch_makes_and_drops_a_mango_index() {
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    runtime().block_on(async {
        // A database of its own: the test beside this one deletes `hstest`.
        let http = reqwest::Client::new();
        let db = format!("{}/hstest_indexes", cfg.url);
        let r = http
            .put(&db)
            .basic_auth(&cfg.user, cfg.password.clone())
            .send()
            .await
            .expect("create");
        assert!(
            r.status().is_success() || r.status() == 412,
            "{}",
            r.status()
        );
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest_indexes", "hstest_indexes");
        an_index_comes_and_goes(&mut s, &c, "status").await;
        http.delete(&db)
            .basic_auth(&cfg.user, cfg.password.clone())
            .send()
            .await
            .expect("clean up");
    });
}

/// FEAT-0213: a view made, asked with and without its reduce, edited, a
/// stale revision refused, and gone with its document.
#[test]
fn couch_views_are_made_asked_edited_and_deleted() {
    use tool_nosql::couch_run::ViewRef;
    use tool_nosql::views::{View, ViewQuery, with_view, without_view};
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    runtime().block_on(async {
        let http = reqwest::Client::new();
        let db = "hstest_views";
        let url = format!("{}/{db}", cfg.url);
        let ask = |m| {
            http.request(m, &url)
                .basic_auth(&cfg.user, cfg.password.clone())
        };
        // Left by a run that stopped halfway, if at all.
        let _ = ask(reqwest::Method::DELETE).send().await;
        let r = ask(reqwest::Method::PUT).send().await.expect("create");
        assert!(r.status().is_success(), "{}", r.status());
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new(db, db);
        for (id, status, total) in [("a", "open", 1), ("b", "open", 2), ("c", "paid", 5)] {
            let doc = serde_json::json!({"_id": id, "status": status, "total": total});
            s.put(&c, &Document::new(doc, id, None), PutMode::Insert)
                .await
                .expect("insert");
        }
        let view = View {
            name: "by_status".into(),
            map: "function (doc) { emit(doc.status, doc.total); }".into(),
            reduce: "_sum".into(),
        };
        let doc = with_view(None, "orders", None, &view).unwrap();
        s.save_design(db, "orders", "", Some(&doc))
            .await
            .expect("save");
        let first = s.designs(db).await.expect("list").remove(0);
        assert_eq!(
            (first.name.as_str(), &first.views),
            ("orders", &vec![view.clone()])
        );

        let at = ViewRef {
            db: db.into(),
            design: "orders".into(),
            view: "by_status".into(),
        };
        let q = ViewQuery {
            limit: 2,
            ..Default::default()
        };
        let p = s.view(&at, &q, true).await.expect("rows");
        assert_eq!((p.rows.len(), p.total, p.more), (2, Some(3), true));
        assert_eq!(p.rows[0].id.as_deref(), Some("a"));
        let open = ViewQuery {
            key: "\"open\"".into(),
            ..q.clone()
        };
        assert!(!s.view(&at, &open, true).await.expect("a key").more);
        let sums = ViewQuery {
            reduce: true,
            group: true,
            ..q.clone()
        };
        let p = s.view(&at, &sums, true).await.expect("reduced");
        let sums: Vec<_> = p
            .rows
            .iter()
            .map(|r| (r.key.as_str(), r.value.as_i64()))
            .collect();
        assert_eq!(sums, [(Some("open"), Some(3)), (Some("paid"), Some(5))]);

        // Without its reduce, a view cannot be told to reduce or not to.
        let plain = View {
            reduce: String::new(),
            ..view.clone()
        };
        let doc = with_view(Some(&first), "orders", Some("by_status"), &plain).unwrap();
        s.save_design(db, "orders", &first.rev, Some(&doc))
            .await
            .expect("edit");
        assert_eq!(
            s.view(&at, &q, false).await.expect("no reduce").rows.len(),
            2
        );
        // The revision that was edited is not the last one any more.
        let e = s
            .save_design(db, "orders", &first.rev, Some(&doc))
            .await
            .unwrap_err();
        assert!(e.message.contains("changed on the server"), "{e}");
        // A function that is none is refused, in the server's words.
        let now = s.designs(db).await.expect("list").remove(0);
        let bad = View {
            map: "function (doc) {".into(),
            ..plain
        };
        let doc = with_view(Some(&now), "orders", Some("by_status"), &bad).unwrap();
        let e = s
            .save_design(db, "orders", &now.rev, Some(&doc))
            .await
            .unwrap_err();
        assert!(e.message.to_lowercase().contains("compil"), "{e}");
        eprintln!("a bad function says: {e}");

        assert_eq!(
            s.document(db, "c").await.expect("a row's document")["total"],
            5
        );
        assert_eq!(without_view(&now, "by_status").unwrap(), None);
        s.save_design(db, "orders", &now.rev, None)
            .await
            .expect("delete");
        assert!(s.designs(db).await.expect("list").is_empty());
        ask(reqwest::Method::DELETE).send().await.expect("clean up");
    });
}

/// FEAT-0214: a one-shot replication completes with every document there,
/// its password is not in what the list shows, and its record is removed.
/// The server reaches itself at the port it listens on, 5984.
#[test]
fn couch_replicates_one_database_into_another() {
    use tool_nosql::replication::{Side, State, document};
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    runtime().block_on(async {
        let http = reqwest::Client::new();
        let (from, to) = ("hstest_repl_from", "hstest_repl_to");
        let ask = |m, db: &str| {
            http.request(m, format!("{}/{db}", cfg.url))
                .basic_auth(&cfg.user, cfg.password.clone())
        };
        for db in [from, to] {
            let _ = ask(reqwest::Method::DELETE, db).send().await;
        }
        let r = ask(reqwest::Method::PUT, from)
            .send()
            .await
            .expect("create");
        assert!(r.status().is_success(), "{}", r.status());
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new(from, from);
        for id in ["a", "b", "c"] {
            let doc = serde_json::json!({"_id": id, "total": 1});
            s.put(&c, &Document::new(doc, id, None), PutMode::Insert)
                .await
                .expect("insert");
        }
        let side = |db: &str| Side {
            address: "http://127.0.0.1:5984".into(),
            database: db.into(),
            user: cfg.user.clone(),
            password: cfg.password.clone().unwrap_or_default(),
        };
        let doc = document(&side(from), &side(to), false, true).unwrap();
        s.replicate(&doc).await.expect("start");
        let mut mine = None;
        for _ in 0..60 {
            let list = s.replications().await.expect("list");
            mine = list.into_iter().find(|r| r.target.contains(to));
            if mine.as_ref().is_some_and(|r| r.state == State::Completed) {
                break;
            }
            tokio::time::sleep(Duration::from_millis(500)).await;
        }
        let mine = mine.expect("in the list");
        assert_eq!(
            (mine.state, mine.written, mine.refused),
            (State::Completed, Some(3), 0)
        );
        let password = cfg.password.clone().expect("a password");
        assert!(
            !format!("{mine:?}").contains(&password),
            "the list shows a password"
        );
        let n = s
            .count(&ContainerRef::new(to, to), "")
            .await
            .expect("count");
        assert_eq!(n, 3);
        s.stop_replication(&mine.doc_id).await.expect("remove");
        let left = s.replications().await.expect("list");
        assert!(left.iter().all(|r| r.doc_id != mine.doc_id));
        for db in [from, to] {
            ask(reqwest::Method::DELETE, db)
                .send()
                .await
                .expect("clean up");
        }
    });
}

#[test]
fn cassandra_makes_and_drops_an_index() {
    let Some(cfg) = cassandra_config() else {
        eprintln!("HS_CASSANDRA not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = CassandraStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest", "orders");
        an_index_comes_and_goes(&mut s, &c, "status").await;
        // A session opened for reading refuses both, whatever the tab does.
        let ro = cassandra::ConnectConfig {
            read_only: true,
            ..cfg.clone()
        };
        let mut r = CassandraStore::connect(&ro).await.expect("connect");
        let spec = tool_nosql::indexes::IndexSpec {
            fields: vec![tool_nosql::indexes::IndexField {
                name: "status".into(),
                descending: false,
            }],
            ..Default::default()
        };
        let made = r.create_index(&c, &spec).await.unwrap_err();
        let dropped = r.drop_index(&c, "orders_status_idx").await.unwrap_err();
        for e in [made, dropped] {
            assert!(e.message.contains("read-only"), "{e}");
        }
    });
}

/// Explain, on a filter no index serves and on one that an index does.
async fn a_plan_names_its_index(s: &mut dyn DocStore, c: &ContainerRef) {
    use tool_nosql::plan::{self, Access};
    let query = |filter: &str| Query {
        filter: filter.into(),
        ..Query::with_limit(10)
    };
    for id in ["one", "two"] {
        let doc = serde_json::json!({"_id": id, "status": id, "total": 1});
        s.put(c, &Document::new(doc, id, None), PutMode::Insert)
            .await
            .expect("insert");
    }
    let spec = tool_nosql::indexes::IndexSpec {
        fields: vec![tool_nosql::indexes::IndexField {
            name: "status".into(),
            descending: false,
        }],
        ..Default::default()
    };
    s.create_index(c, &spec).await.expect("index");
    let kind = s.kind();
    let raw = s.explain(c, &query(r#"{"total": 1}"#)).await.expect("scan");
    let scan = plan::read(kind, &raw).expect("a plan");
    assert_eq!(scan.access, Access::FullScan, "{raw}");
    let raw = s
        .explain(c, &query(r#"{"status": "one"}"#))
        .await
        .expect("index");
    let by = plan::read(kind, &raw).expect("a plan");
    assert_eq!(by.access, Access::Index(vec!["status_1".into()]), "{raw}");
    if kind == StoreKind::Mongo {
        assert_eq!((scan.docs, scan.returned), (Some(2), Some(2)));
        assert_eq!((by.docs, by.keys, by.returned), (Some(1), Some(1), Some(1)));
        // The plan is of the query Run sends: covered by the index alone.
        let covered = Query {
            projection: r#"{"_id": 0, "status": 1}"#.into(),
            ..query(r#"{"status": "one"}"#)
        };
        let raw = s.explain(c, &covered).await.expect("covered");
        assert_eq!(plan::read(kind, &raw).expect("a plan").docs, Some(0));
    }
    assert!(s.explain(c, &query("{\"$nope\": 1}")).await.is_err());
}

/// Make (or delete) a CouchDB database of a test's own: another test beside
/// it deletes `hstest`.
async fn couch_db(cfg: &couch::ConnectConfig, method: reqwest::Method, name: &str) {
    // Made already, or gone already, is as asked.
    let already = if method == reqwest::Method::PUT {
        412
    } else {
        404
    };
    let r = reqwest::Client::new()
        .request(method, format!("{}/{name}", cfg.url))
        .basic_auth(&cfg.user, cfg.password.clone())
        .send()
        .await
        .expect("reached");
    assert!(
        r.status().is_success() || r.status() == already,
        "{}",
        r.status()
    );
}

#[test]
fn mongo_explains_a_query() {
    let Some(cfg) = mongo_config() else {
        eprintln!("HS_MONGO not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = MongoStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest", "plan_orders");
        s.delete_many(&c, "{}", false).await.expect("empty");
        a_plan_names_its_index(&mut s, &c).await;
        s.drop_index(&c, "status_1").await.expect("drop");
        s.delete_many(&c, "{}", false).await.expect("clean up");
    });
}

#[test]
fn couch_explains_a_query() {
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    runtime().block_on(async {
        couch_db(&cfg, reqwest::Method::PUT, "hstest_plans").await;
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest_plans", "hstest_plans");
        a_plan_names_its_index(&mut s, &c).await;
        couch_db(&cfg, reqwest::Method::DELETE, "hstest_plans").await;
    });
}

/// Read in batches of 7: every document once, in whatever order, and the
/// schema a sample of them gives.
async fn batches_read_everything_once(
    s: &mut dyn DocStore,
    c: &ContainerRef,
    q: &Query,
    want: usize,
) {
    let (mut ids, mut from, mut calls) = (Vec::new(), None, 0);
    loop {
        let (docs, next) = s.read_batch(c, q, from, 7).await.expect("a batch");
        assert!(docs.len() <= 7);
        ids.extend(docs.into_iter().map(|d| d.id));
        calls += 1;
        from = next;
        if from.is_none() {
            break;
        }
    }
    let read = ids.len();
    ids.sort();
    ids.dedup();
    assert_eq!((read, ids.len()), (want, want), "in {calls} batches");
    assert!(!ids.iter().any(|i| i.starts_with("_design/")), "{ids:?}");
}

async fn twenty_documents(s: &mut dyn DocStore, c: &ContainerRef) {
    for i in 0..20 {
        let id = format!("doc-{i:02}");
        // `extra` on every other one, and one whole document out of kind.
        let mut doc = serde_json::json!({"_id": id, "n": i, "even": i % 2 == 0});
        if i % 2 == 0 {
            doc["extra"] = serde_json::json!({"deep": "x"});
        }
        if i == 3 {
            doc["n"] = serde_json::json!("three");
        }
        s.put(c, &Document::new(doc, id, None), PutMode::Insert)
            .await
            .expect("insert");
    }
}

async fn a_sample_says_the_fields(s: &mut dyn DocStore, c: &ContainerRef, random: bool) {
    let schema = tool_nosql::sample::read(s, c, 1_000, random, |_| {})
        .await
        .expect("a sample");
    assert_eq!(schema.docs, 20);
    let fields = schema.fields();
    let field = |p: &str| {
        let f = fields.iter().find(|f| f.path == p);
        f.unwrap_or_else(|| panic!("no {p} in {fields:?}")).clone()
    };
    assert_eq!(field("n").types_text(), "integer 95% · string 5%");
    assert_eq!(field("extra").present_text(), "50%");
    assert_eq!(field("extra.deep").present_text(), "100%");
    let few = tool_nosql::sample::read(s, c, 5, random, |_| {})
        .await
        .expect("a small sample");
    assert_eq!(few.docs, 5);
}

#[test]
fn mongo_reads_in_batches_and_samples() {
    let Some(cfg) = mongo_config() else {
        eprintln!("HS_MONGO not set; skipping");
        return;
    };
    runtime().block_on(async {
        let mut s = MongoStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest", "batch_docs");
        s.delete_many(&c, "{}", false).await.expect("empty");
        twenty_documents(&mut s, &c).await;
        let even = Query {
            filter: r#"{"even": true}"#.into(),
            sort: r#"{"_id": -1}"#.into(),
            ..Default::default()
        };
        batches_read_everything_once(&mut s, &c, &Query::default(), 20).await;
        batches_read_everything_once(&mut s, &c, &even, 10).await;
        a_sample_says_the_fields(&mut s, &c, true).await;
        a_sample_says_the_fields(&mut s, &c, false).await;
        s.delete_many(&c, "{}", false).await.expect("clean up");
    });
}

#[test]
fn couch_reads_in_batches_and_samples() {
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    runtime().block_on(async {
        couch_db(&cfg, reqwest::Method::PUT, "hstest_batches").await;
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest_batches", "hstest_batches");
        twenty_documents(&mut s, &c).await;
        // An index is a design document: it is no document of the data.
        let spec = tool_nosql::indexes::IndexSpec {
            fields: vec![tool_nosql::indexes::IndexField {
                name: "even".into(),
                descending: false,
            }],
            ..Default::default()
        };
        s.create_index(&c, &spec).await.expect("index");
        let even = Query {
            filter: r#"{"even": true}"#.into(),
            ..Default::default()
        };
        batches_read_everything_once(&mut s, &c, &Query::default(), 20).await;
        batches_read_everything_once(&mut s, &c, &even, 10).await;
        a_sample_says_the_fields(&mut s, &c, false).await;
        couch_db(&cfg, reqwest::Method::DELETE, "hstest_batches").await;
    });
}

/// Run `work` as a Job, as the tab does, and give what it came to.
fn in_job<T, F, Fut>(work: F) -> T
where
    T: Send + 'static,
    F: FnOnce(hs_core::jobs::JobHandle) -> Fut + Send + 'static,
    Fut: std::future::Future<Output = T> + Send,
{
    let rt = hs_core::runtime::AppRuntime::new(std::sync::Arc::new(hs_core::runtime::NoopWaker))
        .expect("runtime");
    let (tx, rx) = std::sync::mpsc::channel();
    hs_core::jobs::Jobs::new(rt.clone()).spawn("test", "nosql", move |h| async move {
        let _ = tx.send(work(h).await);
        Ok(())
    });
    rx.recv_timeout(Duration::from_secs(120)).expect("the job")
}

fn import_of(path: &std::path::Path, mode: WriteMode) -> Import {
    Import {
        path: path.to_path_buf(),
        columns: tool_nosql::import::csv_columns(path, true).unwrap_or_default(),
        mode,
        batch: 7,
        skip_bad: true,
        dry_run: false,
    }
}

/// Each format out and in again gives the same documents, dates and ids
/// with their types where the format has them.
#[test]
fn mongo_exports_come_back_as_they_were() {
    let Some(cfg) = mongo_config() else {
        eprintln!("HS_MONGO not set; skipping");
        return;
    };
    let dir = tempfile::tempdir().expect("a folder");
    let dir = dir.path().to_path_buf();
    in_job(move |h| async move {
        let mut s = MongoStore::connect(&cfg).await.expect("connect");
        let from = ContainerRef::new("hstest", "transfer_from");
        let to = ContainerRef::new("hstest", "transfer_to");
        let all = Query::default();
        s.delete_many(&from, "{}", false).await.expect("empty");
        for i in 0..20 {
            let doc = serde_json::json!({
                "_id": {"$oid": format!("{i:024x}")},
                "n": i,
                "at": {"$date": "2026-12-27T10:00:00Z"},
                "who": {"name": format!("Ada, \"{i}\"")},
                "tags": ["a", {"b": 1}],
                // A small one is still a 64-bit integer when it comes back.
                "views": {"$numberLong": "5"},
            });
            s.put(&from, &Document::new(doc, "", None), PutMode::Insert)
                .await
                .expect("insert");
        }
        let (want, _) = s.read_batch(&from, &all, None, 100).await.expect("read");
        for (format, name) in [
            (Format::Extended, "a.json"),
            (Format::Csv, "a.csv"),
            (Format::Json, "b.json"),
            (Format::JsonLines, "a.jsonl"),
        ] {
            let path = dir.join(name);
            let out = transfer::export(&mut s, &from, &all, (&path, format), Some(20), &h)
                .await
                .expect("export");
            assert_eq!((out.done, out.stopped), (20, false));
            s.delete_many(&to, "{}", false).await.expect("empty");
            let ask = import_of(&path, WriteMode::Insert);
            let dry = Import {
                dry_run: true,
                ..ask.clone()
            };
            let out = transfer::import(&mut s, &to, &dry, &h).await.expect("dry");
            assert_eq!(
                (out.done, s.count(&to, "{}").await.expect("count")),
                (20, 0)
            );
            let out = transfer::import(&mut s, &to, &ask, &h).await.expect("in");
            assert_eq!((out.done, out.failed), (20, 0), "{name}: {:?}", out.bad);
            let (got, _) = s.read_batch(&to, &all, None, 100).await.expect("read");
            // A CSV's number column does not say how wide its numbers are.
            let mut same = vec!["who", "tags", "n"];
            match format {
                Format::Extended => same.extend(["_id", "at", "views"]),
                Format::Csv => same.extend(["_id", "at"]),
                _ => {}
            }
            // Every format keeps the fields where they stood (BUG-0191).
            let order = |d: &Document| {
                let fields = d.json.as_object().expect("a document");
                fields.keys().cloned().collect::<Vec<_>>()
            };
            for (got, want) in got.iter().zip(&want) {
                assert_eq!(order(got), order(want), "{name}");
                for field in &same {
                    assert_eq!(got.json[field], want.json[field], "{name} {field}");
                }
            }
            // A second time each one is there already.
            let again = transfer::import(&mut s, &to, &ask, &h)
                .await
                .expect("again");
            assert_eq!((again.done, again.failed), (0, 20), "{name}");
            assert!(again.bad[0].why.starts_with("E11000"), "{:?}", again.bad[0]);
            let stop = Import {
                skip_bad: false,
                ..ask.clone()
            };
            let out = transfer::import(&mut s, &to, &stop, &h)
                .await
                .expect("stop");
            assert_eq!(out.failed, 7, "one batch, and no other");
            let mode = WriteMode::Upsert { key: "n".into() };
            let out = transfer::import(&mut s, &to, &import_of(&path, mode), &h).await;
            let out = out.expect("upsert");
            assert_eq!((out.done, out.failed), (20, 0), "{name}: {:?}", out.bad);
            assert_eq!(s.count(&to, "{}").await.expect("count"), 20);
        }
        // A cancel keeps what was read, as a whole file.
        let path = dir.join("cut.json");
        h.cancel_token().cancel();
        let to_file = (path.as_path(), Format::Json);
        let out = transfer::export(&mut s, &from, &all, to_file, None, &h).await;
        assert!(out.expect("cut").stopped);
        let text = std::fs::read_to_string(&path).expect("the file");
        serde_json::from_str::<Vec<serde_json::Value>>(&text).expect("a whole array");
        for c in [&from, &to] {
            s.delete_many(c, "{}", false).await.expect("clean up");
        }
    });
}

/// CouchDB: into a database that is made for it, over what is there, and
/// past the rows it would refuse the whole batch for.
#[test]
fn couch_takes_an_import() {
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("a.jsonl");
    let mut text: String = (0..10)
        .map(|i| format!("{{\"_id\":\"d{i}\",\"_rev\":\"9-old\",\"n\":{i}}}\n"))
        .collect();
    text += "{\"_id\":{\"$oid\":\"6adc7e75aba757934f000001\"}}\n";
    text += "{\"_id\":\"x\",\"_mine\":1}\n{\"_id\":\"y\",\n{\"_id\":\"d10\",\"n\":10}\n";
    std::fs::write(&path, text).expect("the file");
    in_job(move |h| async move {
        let mut s = CouchStore::connect(&cfg).await.expect("connect");
        let c = ContainerRef::new("hstest_import", "hstest_import");
        couch_db(&cfg, reqwest::Method::DELETE, "hstest_import").await;
        s.make_container(&c).await.expect("made");
        s.make_container(&c).await.expect("there already");
        let ask = import_of(&path, WriteMode::Insert);
        let out = transfer::import(&mut s, &c, &ask, &h).await.expect("in");
        let rows: Vec<u64> = out.bad.iter().map(|b| b.row).collect();
        assert_eq!((out.done, rows), (11, vec![11, 12, 13]), "{:?}", out.bad);
        let out = transfer::import(&mut s, &c, &ask, &h).await.expect("again");
        assert_eq!((out.done, out.failed), (0, 14));
        let mode = WriteMode::Upsert { key: "_id".into() };
        let ask = import_of(&path, mode);
        let out = transfer::import(&mut s, &c, &ask, &h)
            .await
            .expect("upsert");
        assert_eq!((out.done, out.failed), (11, 3), "{:?}", out.bad);
        let (docs, _) = s
            .read_batch(&c, &Query::default(), None, 50)
            .await
            .expect("read");
        assert_eq!(docs.len(), 11);
        assert!(docs[0].rev.as_ref().expect("a rev").starts_with("2-"));
        couch_db(&cfg, reqwest::Method::DELETE, "hstest_import").await;
    });
}

/// A copy cancelled on its way and gone on with has every document once, a
/// field masked in all of them, and `_id`s of several types.
#[test]
fn mongo_copies_and_goes_on_after_a_cancel() {
    let Some(cfg) = mongo_config() else {
        eprintln!("HS_MONGO not set; skipping");
        return;
    };
    const N: u64 = 20_000;
    let from = ContainerRef::new("hstest", "copy_from");
    let to = ContainerRef::new("hstest_copy", "copy_to");
    let ask = CopyAsk {
        from: from.clone(),
        to: to.clone(),
        to_kind: StoreKind::Mongo,
        changes: vec![
            FieldChange {
                path: "who.email".into(),
                change: Change::Mask,
            },
            FieldChange {
                path: "n".into(),
                change: Change::Rename("number".into()),
            },
        ],
        mode: WriteMode::Insert,
        after: None,
        total: Some(N),
    };
    let (cfg1, ask1) = (cfg.clone(), ask.clone());
    let first = in_job(move |h| async move {
        let mut a = MongoStore::connect(&cfg1).await.expect("connect");
        let mut b = MongoStore::connect(&cfg1).await.expect("connect");
        for c in [&ask1.from, &ask1.to] {
            a.delete_many(c, "{}", false).await.expect("empty");
        }
        let docs: Vec<_> = (0..N)
            .map(|i| {
                let id = match i % 3 {
                    0 => serde_json::json!(i),
                    1 => serde_json::json!(format!("s{i:06}")),
                    _ => serde_json::json!({"$oid": format!("{i:024x}")}),
                };
                serde_json::json!({
                    "_id": id, "n": {"$numberLong": i.to_string()},
                    "who": {"email": "ada@example.com", "name": "Ada"},
                })
            })
            .collect();
        for batch in docs.chunks(5_000) {
            let r = a.write_batch(&ask1.from, batch.to_vec(), &WriteMode::Insert);
            assert_eq!(r.await.expect("seeded"), Vec::new());
        }
        let mut watch = MongoStore::connect(&cfg1).await.expect("connect");
        let (there, token) = (ask1.to.clone(), h.cancel_token());
        tokio::spawn(async move {
            while watch.count(&there, "{}").await.expect("count") == 0 {}
            token.cancel();
        });
        copy::copy(&mut a, &mut b, &ask1, &h).await
    });
    assert!(first.outcome.stopped, "{first:?}");
    assert!((1..N).contains(&first.outcome.done), "{first:?}");
    let ask = CopyAsk {
        after: first.last,
        ..ask
    };
    in_job(move |h| async move {
        let mut a = MongoStore::connect(&cfg).await.expect("connect");
        let mut b = MongoStore::connect(&cfg).await.expect("connect");
        let rest = copy::copy(&mut a, &mut b, &ask, &h).await;
        assert_eq!((rest.error, rest.outcome.failed), (None, 0));
        assert_eq!(first.outcome.done + rest.outcome.done, N);
        assert_eq!(b.count(&to, "{}").await.expect("count"), N);
        let shown = b
            .count(&to, r#"{"who.email": {"$ne": "***"}}"#)
            .await
            .expect("count");
        assert_eq!(shown, 0, "every one is masked");
        let long = r#"{"number": {"$type": "long"}, "who.name": "Ada"}"#;
        assert_eq!(b.count(&to, long).await.expect("count"), N);
        for c in [&from, &to] {
            a.delete_many(c, "{}", false).await.expect("clean up");
        }
    });
}

/// CouchDB to CouchDB, and MongoDB to CouchDB: revisions are each
/// database's own, design documents stay, and an ObjectId becomes text.
#[test]
fn couch_takes_a_copy() {
    let Some(cfg) = couch_config() else {
        eprintln!("HS_COUCH not set; skipping");
        return;
    };
    let mongo = mongo_config();
    in_job(move |h| async move {
        let mut a = CouchStore::connect(&cfg).await.expect("connect");
        let mut b = CouchStore::connect(&cfg).await.expect("connect");
        let place = |name: &str| ContainerRef::new(name, name);
        let (from, to) = (place("hstest_copy_from"), place("hstest_copy_to"));
        for c in [&from, &to] {
            couch_db(&cfg, reqwest::Method::DELETE, &c.name).await;
            a.make_container(c).await.expect("made");
        }
        let docs: Vec<_> = (0..1_200)
            .map(|i| serde_json::json!({"_id": format!("d{i:05}"), "n": i, "ssn": "1"}))
            .collect();
        let r = a.write_batch(&from, docs, &WriteMode::Insert).await;
        assert_eq!(r.expect("seeded"), Vec::new());
        let index = tool_nosql::indexes::IndexSpec {
            fields: vec![tool_nosql::indexes::IndexField {
                name: "n".into(),
                ..Default::default()
            }],
            ..Default::default()
        };
        a.create_index(&from, &index)
            .await
            .expect("a design document");
        let mut ask = CopyAsk {
            from: from.clone(),
            to: to.clone(),
            to_kind: StoreKind::Couch,
            changes: vec![FieldChange {
                path: "ssn".into(),
                change: Change::Drop,
            }],
            mode: WriteMode::Insert,
            after: None,
            total: None,
        };
        let out = copy::copy(&mut a, &mut b, &ask, &h).await;
        assert_eq!((out.error, out.outcome.done), (None, 1_200));
        assert_eq!(out.last, Some(serde_json::json!("d01199")));
        let all = Query::default();
        let (got, _) = b.read_batch(&to, &all, None, 2_000).await.expect("read");
        assert_eq!(got.len(), 1_200);
        assert!(got.iter().all(|d| d.json.get("ssn").is_none()));
        // Once more: each one is there, and is said by its name.
        let out = copy::copy(&mut a, &mut b, &ask, &h).await;
        assert_eq!((out.outcome.done, out.outcome.failed), (0, 1_200));
        assert!(out.outcome.bad[0].why.starts_with("d00000: "));
        if let Some(mongo) = &mongo {
            let mut m = MongoStore::connect(mongo).await.expect("connect");
            let c = ContainerRef::new("hstest", "copy_to_couch");
            m.delete_many(&c, "{}", false).await.expect("empty");
            let doc = serde_json::json!({
                "_id": {"$oid": "6adc7e75aba757934f000001"},
                "at": {"$date": "2026-12-27T10:00:00Z"},
            });
            let r = m.write_batch(&c, vec![doc], &WriteMode::Insert).await;
            assert_eq!(r.expect("seeded"), Vec::new());
            ask.from = c.clone();
            let out = copy::copy(&mut m, &mut b, &ask, &h).await;
            assert_eq!(
                (out.error, out.outcome.done),
                (None, 1),
                "{:?}",
                out.outcome
            );
            let q = Query {
                filter: r#"{"_id": "6adc7e75aba757934f000001"}"#.into(),
                ..Query::with_limit(5)
            };
            let (got, _) = b.find(&to, &q).await.expect("find");
            assert_eq!(got[0].json["at"], "2026-12-27T10:00:00Z");
            m.delete_many(&c, "{}", false).await.expect("clean up");
        }
        for c in [&from, &to] {
            couch_db(&cfg, reqwest::Method::DELETE, &c.name).await;
        }
    });
}

/// `HS_DYNAMO=http://access:secret@127.0.0.1:8000`, DynamoDB Local.
fn dynamo_config() -> Option<dynamo::ConnectConfig> {
    let url = std::env::var("HS_DYNAMO").ok()?;
    let (scheme, rest) = url.split_once("://")?;
    let (keys, place) = rest.rsplit_once('@')?;
    let (access, secret) = keys.split_once(':')?;
    Some(dynamo::ConnectConfig {
        region: "us-east-1".into(),
        endpoint: format!("{scheme}://{place}"),
        credentials: hs_core::objstore::sigv4::Credentials {
            access_key: access.into(),
            secret_key: secret.into(),
            session_token: None,
        },
        read_only: false,
        connect_timeout: Duration::from_secs(5),
    })
}

/// Make the table anew: `customer` and `day` its key, `by_total` a local
/// index, `by_status` a global one that holds the keys alone.
async fn dynamo_table(s: &dynamo::DynamoStore, name: &str) {
    let _ = s
        .call("DeleteTable", serde_json::json!({ "TableName": name }))
        .await;
    let key = |h: &str, r: Option<&str>| {
        let mut k = vec![serde_json::json!({"AttributeName": h, "KeyType": "HASH"})];
        k.extend(r.map(|r| serde_json::json!({"AttributeName": r, "KeyType": "RANGE"})));
        k
    };
    let body = serde_json::json!({
        "TableName": name, "BillingMode": "PAY_PER_REQUEST",
        "AttributeDefinitions": [
            {"AttributeName": "customer", "AttributeType": "S"},
            {"AttributeName": "day", "AttributeType": "S"},
            {"AttributeName": "total", "AttributeType": "N"},
            {"AttributeName": "status", "AttributeType": "S"}],
        "KeySchema": key("customer", Some("day")),
        "LocalSecondaryIndexes": [{"IndexName": "by_total",
            "KeySchema": key("customer", Some("total")),
            "Projection": {"ProjectionType": "KEYS_ONLY"}}],
        "GlobalSecondaryIndexes": [{"IndexName": "by_status",
            "KeySchema": key("status", Some("total")),
            "Projection": {"ProjectionType": "KEYS_ONLY"}}],
    });
    s.call("CreateTable", body).await.expect("a table");
}

#[test]
fn dynamo_reads_by_key_index_and_scan_and_writes_one_item() {
    let Some(cfg) = dynamo_config() else {
        eprintln!("HS_DYNAMO not set; skipping");
        return;
    };
    runtime().block_on(async {
        let name = "hstest-orders";
        let mut s = DynamoStore::connect(&cfg).await.expect("connect");
        dynamo_table(&s, name).await;
        let items: Vec<serde_json::Value> = (0..250)
            .map(|i| {
                serde_json::json!({
                    "customer": {"S": format!("c{}", i % 5)},
                    "day": {"S": format!("2026-{:03}", i)},
                    "total": {"N": i.to_string()},
                    "status": {"S": if i % 2 == 0 { "open" } else { "paid" }},
                    "note": {"S": format!("n{i}")},
                    "tags": {"SS": ["a", "b"]},
                })
            })
            .collect();
        for part in items.chunks(25) {
            let puts: Vec<_> = part
                .iter()
                .map(|i| serde_json::json!({"PutRequest": {"Item": i}}))
                .collect();
            s.call(
                "BatchWriteItem",
                serde_json::json!({"RequestItems": {name: puts}}),
            )
            .await
            .expect("seeded");
        }
        assert_eq!(s.databases().await.expect("region"), ["us-east-1"]);
        let scope = Scope {
            database: "us-east-1".into(),
        };
        let all = s.containers(&scope).await.expect("tables");
        let t = all.iter().find(|t| t.name == name).expect("listed");
        assert_eq!(t.count, Some(250));
        assert_eq!(t.keys.as_ref().expect("a key").clustering, ["day"]);
        let c = ContainerRef::new("us-east-1", name);

        // Every item once, page by page, whatever way it is read.
        for (filter, projection, limit, want, index, scan) in [
            ("", "", 60, 250, None, true),
            (r#"{"note": {"$begins": "n1"}}"#, "", 7, 111, None, true),
            (r#"{"customer": "c1"}"#, "", 20, 50, None, false),
            (
                r#"{"customer": "c1", "total": {"$gte": 101}}"#,
                "",
                20,
                30,
                Some("by_total"),
                false,
            ),
            (
                r#"{"status": "open"}"#,
                "",
                40,
                125,
                Some("by_status"),
                false,
            ),
            // What is asked for lacks the index's own key.
            (
                r#"{"status": "open", "day": {"$gte": "2026-100"}}"#,
                r#"{"note": 1}"#,
                7,
                75,
                Some("by_status"),
                false,
            ),
            // `note` is not in the index, so it is no answer.
            (
                r#"{"status": "open", "note": {"$begins": "n1"}}"#,
                "",
                40,
                55,
                None,
                true,
            ),
        ] {
            let mut seen = std::collections::BTreeSet::new();
            let mut q = Query {
                filter: filter.into(),
                projection: projection.into(),
                ..Query::with_limit(limit)
            };
            loop {
                let (docs, sum) = s.find(&c, &q).await.expect(filter);
                assert!(docs.len() <= limit as usize);
                let how = sum.how.expect("how it was read");
                assert_eq!((how.index.as_deref(), how.scan), (index, scan), "{filter}");
                assert!(how.units > 0.0 || docs.is_empty());
                for d in docs {
                    assert!(d.json["note"].is_string(), "a whole item: {}", d.json);
                    assert!(seen.insert(d.id), "read twice: {filter}");
                }
                q.page = sum.next_page;
                if q.page.is_none() {
                    break;
                }
            }
            assert_eq!(seen.len(), want, "{filter}");
            let n = s.count(&c, filter).await.expect("count");
            assert_eq!(n as usize, want, "{filter}");
        }
        let newest = Query {
            filter: r#"{"customer": "c1"}"#.into(),
            sort: r#"{"day": -1}"#.into(),
            ..Query::with_limit(1)
        };
        let (docs, _) = s.find(&c, &newest).await.expect("sorted");
        assert_eq!(docs[0].json["day"], "2026-246");
        assert_eq!(docs[0].json["tags"], serde_json::json!({"$ss": ["a", "b"]}));

        // A batch goes on where the last one ended.
        let (first, next) = s
            .read_batch(&c, &Query::default(), None, 200)
            .await
            .expect("batch");
        let (rest, end) = s
            .read_batch(&c, &Query::default(), next, 200)
            .await
            .expect("batch");
        assert_eq!((first.len(), rest.len(), end), (200, 50, None));

        // A save sends what changed, and is refused over another's change.
        let read = docs[0].clone();
        let mut mine = read.clone();
        mine.json["status"] = "sent".into();
        mine.json["exact"] = serde_json::json!({"$n": "0.12345678901234567890123456789"});
        let replace = |d: &Document| PutMode::Replace { rev: d.rev.clone() };
        let saved = s.put(&c, &mine, replace(&read)).await.expect("saved");
        let (docs, _) = s.find(&c, &newest).await.expect("read again");
        assert_eq!(docs[0].json, saved.json);
        let mut late = read.clone();
        late.json["status"] = "lost".into();
        let e = s.put(&c, &late, replace(&read)).await.expect_err("stale");
        assert!(e.message.contains("changed"), "{e}");
        late.json = saved.json.clone();
        late.json["day"] = "2027-001".into();
        let e = s.put(&c, &late, replace(&saved)).await.expect_err("a key");
        assert!(e.message.contains("part of the key"), "{e}");
        let e = s.put(&c, &saved, PutMode::Insert).await.expect_err("there");
        assert!(e.message.contains("already"), "{e}");
        late.rev = None;
        s.put(&c, &late, PutMode::Insert).await.expect("a new one");
        s.delete(&c, &saved).await.expect("deleted");
        let e = s.delete(&c, &saved).await.expect_err("gone");
        assert!(e.message.contains("gone"), "{e}");

        let names: Vec<String> = s
            .indexes(&c)
            .await
            .expect("indexes")
            .into_iter()
            .map(|i| i.name)
            .collect();
        assert_eq!(names, ["primary key", "by_total", "by_status"]);

        let mut look = DynamoStore::connect(&dynamo::ConnectConfig {
            read_only: true,
            ..cfg.clone()
        })
        .await
        .expect("connect");
        assert!(look.delete(&c, &read).await.is_err(), "read-only");
        s.call("DeleteTable", serde_json::json!({ "TableName": name }))
            .await
            .expect("clean up");
    });
}

/// Every item, though the server ends a page at 1 MB; a number and a set as
/// they are, and only what a filter matches.
#[test]
fn dynamo_exports_every_page_of_a_table() {
    let Some(cfg) = dynamo_config() else {
        eprintln!("HS_DYNAMO not set; skipping");
        return;
    };
    let dir = tempfile::tempdir().expect("a folder");
    let path = dir.path().join("items.jsonl");
    in_job(move |h| async move {
        let name = "hstest-export";
        let mut s = DynamoStore::connect(&cfg).await.expect("connect");
        dynamo_table(&s, name).await;
        let text = "x".repeat(390 * 1024);
        for i in 0..8 {
            let item = serde_json::json!({"customer": {"S": format!("c{}", i % 2)},
                "day": {"S": i.to_string()}, "total": {"N": "10.50"},
                "tags": {"SS": ["a"]}, "text": {"S": text}});
            let body = serde_json::json!({"TableName": name, "Item": item});
            s.call("PutItem", body).await.expect("seeded");
        }
        let c = ContainerRef::new("us-east-1", name);
        for (filter, want) in [("", 8), (r#"{"customer": "c1"}"#, 4)] {
            let q = Query {
                filter: filter.into(),
                ..Default::default()
            };
            let to = (path.as_path(), Format::JsonLines);
            let out = transfer::export(&mut s, &c, &q, to, None, &h).await;
            assert_eq!(out.expect("export").done, want);
            let text = std::fs::read_to_string(&path).expect("the file");
            let rows: Vec<serde_json::Value> = text
                .lines()
                .map(|l| serde_json::from_str(l).expect("a row"))
                .collect();
            assert_eq!(rows.len() as u64, want);
            let mut days: Vec<&str> = rows.iter().filter_map(|r| r["day"].as_str()).collect();
            days.sort_unstable();
            days.dedup();
            assert_eq!(days.len() as u64, want, "each item once");
        }
        s.call("DeleteTable", serde_json::json!({ "TableName": name }))
            .await
            .expect("clean up");
    });
}

#[test]
fn dynamo_asks_before_it_scans_a_large_table() {
    let Some(cfg) = dynamo_config() else {
        eprintln!("HS_DYNAMO not set; skipping");
        return;
    };
    runtime().block_on(async {
        let name = "hstest-large";
        let mut s = DynamoStore::connect(&cfg).await.expect("connect");
        dynamo_table(&s, name).await;
        let text = "x".repeat(390 * 1024);
        for i in 0..30 {
            let item = serde_json::json!({"customer": {"S": "c"},
                "day": {"S": format!("{i:02}")}, "text": {"S": text}});
            s.call(
                "PutItem",
                serde_json::json!({"TableName": name, "Item": item}),
            )
            .await
            .expect("seeded");
        }
        let c = ContainerRef::new("us-east-1", name);
        let q = |filter: &str| Query {
            filter: filter.into(),
            ..Query::with_limit(5)
        };
        // A page of everything is bounded, and a key is no scan.
        let (docs, sum) = s.find(&c, &Query::with_limit(50)).await.expect("a page");
        assert!(docs.len() < 5 && sum.more, "{} items", docs.len());
        assert!(sum.how.expect("read").units < 200.0);
        s.find(&c, &q(r#"{"customer": "c"}"#)).await.expect("a key");
        let missing = q(r#"{"note": "none"}"#);
        let e = s.find(&c, &missing).await.expect_err("asked first");
        assert_eq!(e.code.as_deref(), Some(dynamo::LARGE_SCAN));
        let e = s.count(&c, "").await.expect_err("asked first");
        assert_eq!(e.code.as_deref(), Some(dynamo::LARGE_SCAN));
        assert!(s.scan_bytes(&c) > 10 * 1024 * 1024);
        s.agree_to_scan(&c);
        assert!(s.find(&c, &missing).await.expect("agreed").0.is_empty());
        assert_eq!(s.count(&c, "").await.expect("agreed"), 30);
        s.call("DeleteTable", serde_json::json!({ "TableName": name }))
            .await
            .expect("clean up");
    });
}
