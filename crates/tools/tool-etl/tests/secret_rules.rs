//! The secret rules over a project that holds Hop's encoded password
//! (docs/tools/etl.md §6, §8.5): the string never reaches the model the
//! screens read, the assistant's context, an error or a log line, and
//! nothing the activity stores holds it.

use std::path::{Path, PathBuf};

use tool_etl::fields::Value;
use tool_etl::graph::{self, Read};
use tool_etl::hopfile::Kind;
use tool_etl::metadata;
use tool_etl::project::walk;
use tool_etl::search::Index;
use tool_etl::{context, open_db, secrets};

/// The hex of the fixture's encoded password, and the values of its two
/// secret variables.
const HEX: &str = "2be98afc86aa7f2e4cb79ce71da9fa6d4";

fn fixture() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/secrets")
}

fn holds(dir: &Path, needle: &str) -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(d) = pending.pop() {
        for entry in std::fs::read_dir(&d).expect("a folder").flatten() {
            let path = entry.path();
            if path.is_dir() {
                pending.push(path);
            } else if String::from_utf8_lossy(&std::fs::read(&path).expect("a file"))
                .contains(needle)
            {
                found.push(path);
            }
        }
    }
    found
}

#[test]
fn the_fixture_really_holds_an_encoded_password() {
    // Or the tests below would pass on a fixture with nothing to hide.
    let files = holds(&fixture(), HEX);
    assert_eq!(
        files.len(),
        4,
        "a connection, a broken one, a pipeline and a variable: {files:?}"
    );
}

#[test]
fn the_metadata_kinds_and_the_variables_are_read() {
    let root = fixture();
    let w = walk(&root, &|| false).expect("walks");
    let names: Vec<&str> = w.config.variables.iter().map(|v| v.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "DB_HOST",
            "DB_PORT",
            "SMTP_PASS",
            "dbPassword",
            "AUTH_LOCKOUT_THRESHOLD",
            "HOP_DB_PW"
        ]
    );
    let m = metadata::read(&w.config.metadata_folder, &|| false).expect("reads");
    let kinds: Vec<&str> = m.kinds.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(
        kinds,
        [
            "dataset",
            "pipeline-run-configuration",
            "rdbms",
            "unit-test"
        ]
    );
    let warehouse = m
        .entries(metadata::CONNECTIONS)
        .iter()
        .find(|e| e.name == "warehouse")
        .expect("the connection");
    assert_eq!(
        warehouse.cells,
        ["POSTGRESQL", "${DB_HOST}", "${DB_PORT}", "sales", "hop"]
    );
    assert_eq!(
        m.entries(metadata::DATASETS)[0].cells,
        ["customers.csv", "id, name"]
    );
    assert_eq!(
        m.entries(metadata::UNIT_TESTS)[0].cells,
        ["./staging/load-customers.hpl", "Unit Test", "1", "1"]
    );
    assert_eq!(
        m.entries(metadata::PIPELINE_RUN)[0].cells,
        ["Local", "Runs on this machine"]
    );
    // The connection's variables are put in before it is matched: the
    // fixture's host is this machine, by either of its names.
    let mut db = toml::Table::new();
    db.insert("engine".into(), "postgres".into());
    db.insert("host".into(), "LOCALHOST".into());
    db.insert("port".into(), 5432.into());
    db.insert("database".into(), "sales".into());
    let mut fields = toml::Table::new();
    fields.insert("db".into(), toml::Value::Table(db));
    let saved = hs_core::connections::ConnectionProfile {
        id: "saved-1".into(),
        kind: "db".into(),
        fields,
        ..Default::default()
    };
    let connection = warehouse.connection.as_ref().expect("its identity");
    assert_eq!(
        open_db::candidates(connection, &w.config.variables, &[saved]),
        ["saved-1"]
    );
}

#[test]
fn the_whole_word_mask_tells_a_secret_from_a_setting() {
    for key in [
        "SMTP_PASS",
        "dbPassword",
        "API_TOKEN",
        "auth_password",
        "privateKey",
    ] {
        assert!(secrets::is_secret_key(key), "{key} is masked");
    }
    for key in [
        "AUTH_LOCKOUT_THRESHOLD",
        "BYPASS_CACHE",
        "PASSENGER_COUNT",
        "hostname",
    ] {
        assert!(!secrets::is_secret_key(key), "{key} is shown");
    }
}

#[test]
fn an_encoded_password_reaches_no_model_no_context_no_error_and_no_file() {
    let root = fixture();
    let w = walk(&root, &|| false).expect("walks");
    let m = metadata::read(&w.config.metadata_folder, &|| false).expect("reads");
    let index = Index::build(&root, &w, 16, &|| false, &|_, _| {}).expect("indexes");
    let text = std::fs::read_to_string(root.join("staging/load-customers.hpl")).expect("the file");
    let Ok(Read::Graph(g)) = graph::read(Kind::Pipeline, &text, 2000) else {
        panic!("a graph");
    };

    // The model the screens read.
    for (what, model) in [
        ("the walk", format!("{w:?}")),
        ("the metadata", format!("{m:?}")),
        ("the index", format!("{:?}", index.files())),
        ("the graph", format!("{g:?}")),
    ] {
        assert!(!model.contains(HEX), "{what} holds the encoded password");
        assert!(!model.contains("Encrypted "), "{what} holds its prefix");
    }
    // A variable holding the encoded form keeps its name and no value.
    let encoded = w
        .config
        .variables
        .iter()
        .find(|v| v.name == "HOP_DB_PW")
        .expect("the variable");
    assert!(encoded.withheld && encoded.value.is_empty());
    // The connection's password and the transform's are withheld: their
    // places are kept, with nothing in them.
    let warehouse = &m
        .entries(metadata::CONNECTIONS)
        .iter()
        .find(|e| e.name == "warehouse")
        .unwrap();
    let password = warehouse
        .fields
        .list
        .iter()
        .find(|f| f.key.ends_with(".password"))
        .expect("the field's place");
    assert_eq!(password.value, Value::Withheld);
    let notify = g
        .nodes
        .iter()
        .find(|n| n.name == "Notify")
        .expect("the node");
    let auth = notify
        .fields
        .list
        .iter()
        .find(|f| f.key == "auth_password")
        .unwrap();
    assert_eq!(auth.value, Value::Withheld);
    // A reference to a variable is no encoded password: kept, and masked.
    let proxy = notify
        .fields
        .list
        .iter()
        .find(|f| f.key == "proxy_password")
        .unwrap();
    assert!(proxy.secret);
    assert_eq!(proxy.value, Value::Text("${SMTP_PASS}".into()));

    // The assistant's context, with the node that held it selected.
    let told = context::assistant(
        "Fixture",
        Some((w.pipelines.len(), w.workflows.len())),
        Some(("staging/load-customers.hpl", Kind::Pipeline, &g)),
        Some(notify),
    );
    assert!(told.contains("- Notify: Mail"), "{told}");
    assert!(told.contains("server = smtp.example.com"), "{told}");
    assert!(!told.contains(HEX) && !told.contains("Encrypted"), "{told}");
    assert!(
        !told.contains("proxy_password") && !told.contains("SMTP_PASS"),
        "{told}"
    );
    assert!(
        !told.contains("fixture-smtp-pass") && !told.contains("fixture-db-password"),
        "{told}"
    );

    // An error: the broken connection's reason, and a line that quotes it.
    let broken = m
        .entries(metadata::CONNECTIONS)
        .iter()
        .find(|e| e.name == "broken")
        .unwrap();
    let why = broken.problem.as_deref().expect("a reason");
    assert!(why.contains("not valid JSON"), "{why}");
    assert!(!why.contains(HEX), "{why}");
    let line = secrets::redact(&format!("etl: could not read {text}"));
    assert!(!line.contains(HEX), "a log line is redacted");
    assert!(line.contains(secrets::REDACTED));

    // What the activity stores: the project list and the recent files,
    // written to a data folder and searched.
    let data = tempfile::tempdir().expect("a data folder");
    let mut list =
        hs_core::projects::Projects::load(&data.path().join(tool_etl::project::LIST_FILE));
    let entry = hs_core::projects::ProjectEntry::for_root(root.clone());
    let id = entry.id.clone();
    list.upsert(entry).expect("saved");
    let mut recents = tool_etl::recent::Recents::load(&data.path().join(tool_etl::recent::FILE));
    recents.touch(&id, "staging/load-customers.hpl", Kind::Pipeline);
    recents.save().expect("saved");
    assert!(
        holds(data.path(), HEX).is_empty(),
        "the data folder holds the encoded password"
    );
    assert!(holds(data.path(), "Encrypted").is_empty());
    assert!(holds(data.path(), "fixture-smtp-pass").is_empty());
    assert_eq!(
        holds(data.path(), "load-customers.hpl").len(),
        1,
        "the search itself works"
    );
}
