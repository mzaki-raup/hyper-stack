//! Driver tests against real servers, skipped unless the environment names
//! them: `HS_MONGO=127.0.0.1:27017`,
//! `HS_COUCH=http://admin:password@127.0.0.1:5984` and
//! `HS_CASSANDRA=127.0.0.1:9042:dev:password:shop` (bench/README.md; the
//! Cassandra test only reads). The MongoDB and CouchDB tests write only
//! inside a database called `hstest` and clean up after themselves.
//!
//! `docker run -d -p 27017:27017 mongo:7` and
//! `docker run -d -p 5984:5984 -e COUCHDB_USER=admin -e COUCHDB_PASSWORD=… couchdb:3`
//! are enough.

use std::time::Duration;

use tool_nosql::cassandra::{self, CassandraStore};
use tool_nosql::couch::{self, CouchStore};
use tool_nosql::mongo::{self, MongoStore};
use tool_nosql::store::{ContainerRef, DocStore, Document, PutMode, Query, Scope};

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
        let first_system = keyspaces.iter().position(|k| k.starts_with("system"));
        let last_user = keyspaces.iter().rposition(|k| !k.starts_with("system"));
        assert!(first_system > last_user, "{keyspaces:?}");
        // The parts FEAT-0173 builds say so.
        let not_yet = s
            .containers(&Scope {
                database: "shop".into(),
            })
            .await
            .unwrap_err();
        assert!(not_yet.message.contains("cannot be browsed"), "{not_yet}");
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
