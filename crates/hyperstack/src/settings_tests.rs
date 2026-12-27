//! Settings driven through egui_kittest: the Add jumps' focus and the Save
//! that opens a new profile in its activity (FEAT-0093).

use std::sync::Arc;

use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use hs_core::Services;
use hs_core::connections::ConnectionProfile;
use hs_core::paths::DataDir;
use hs_core::runtime::NoopWaker;
use hs_core::secrets::KdfParams;
use hs_ui::theme::Theme;

use crate::settings_ui::{self, Page, SettingsEffect, SettingsState};

struct View<'s> {
    services: &'s Services,
    state: SettingsState,
    effects: Vec<SettingsEffect>,
    fonts_ready: bool,
}

fn boot(dir: &std::path::Path) -> crate::bootstrap::Boot {
    let paths = DataDir::resolve(Some(&dir.join("data"))).unwrap();
    crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap()
}

/// Tall enough that a connection form's Save row is on screen: a click
/// lands where the button is drawn, and off screen it lands on nothing.
fn harness<'s>(services: &'s Services, state: SettingsState) -> Harness<'s, View<'s>> {
    Harness::builder()
        .with_size(egui::vec2(1200.0, 2400.0))
        .build_ui_state(
            |ui, st: &mut View| {
                if !st.fonts_ready {
                    hs_ui::icons::install_fonts(ui.ctx());
                    st.fonts_ready = true;
                    return;
                }
                egui::ScrollArea::vertical().show(ui, |ui| {
                    settings_ui::page(
                        ui,
                        &Theme::dark(),
                        st.services,
                        &mut st.state,
                        &mut st.effects,
                    );
                });
            },
            View {
                services,
                state,
                effects: Vec::new(),
                fonts_ready: false,
            },
        )
}

/// What an activity's Add leaves behind: the page for the kind, an empty
/// form of that kind, and the focus flag (as `settings:connection:new:`).
fn jump(kind: &str) -> SettingsState {
    let c = ConnectionProfile {
        name: "new".into(),
        kind: kind.into(),
        ..Default::default()
    };
    SettingsState {
        page: settings_ui::page_for_kind(kind),
        conn_selected: Some(c.id.clone()),
        conn_draft: Some((c, String::new())),
        focus_form: true,
        ..Default::default()
    }
}

#[test]
fn every_kind_jumps_to_the_page_that_holds_it() {
    for (kind, page) in [
        ("ssh", Page::Connections),
        ("db", Page::Connections),
        ("s3", Page::Connections),
        ("redis", Page::Connections),
        ("mongodb", Page::Connections),
        ("docker", Page::Containers),
        ("k8s", Page::Containers),
        ("rabbitmq", Page::Queue),
        ("kafka", Page::Queue),
        ("jenkins", Page::Automation),
        ("github-actions", Page::Automation),
        ("jira", Page::Tracker),
        ("redmine", Page::Tracker),
    ] {
        assert!(settings_ui::page_for_kind(kind) == page, "{kind}");
    }
}

#[test]
fn an_add_jump_focuses_the_empty_form() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let mut h = harness(&boot.services, jump("redis"));
    h.run();
    assert!(!h.state().state.focus_form, "the form took the focus");
    assert!(
        h.ctx.memory(|m| m.focused().is_some()),
        "the name field has the keyboard"
    );
}

/// Add on Containers, Queue, Automation or Tracker lands on an empty
/// form of the page's first kind with the Name field focused, not on the
/// kind buttons with no form open (CR-0044, replacing FEAT-0093's landing).
#[test]
fn an_add_on_a_kind_page_opens_a_focused_form_of_its_first_kind() {
    use hs_core::connections as c;
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    for (page, kind) in [
        (Page::Containers, c::CONTAINER_KINDS[0]),
        (Page::Queue, c::QUEUE_KINDS[0]),
        (Page::Automation, c::AUTOMATION_KINDS[0]),
        (Page::Tracker, c::TRACKER_KINDS[0]),
    ] {
        let mut state = SettingsState {
            page,
            focus_form: true,
            ..Default::default()
        };
        state.open_kind_draft(kind);
        let mut h = harness(&boot.services, state);
        h.run();
        let st = &h.state().state;
        let (draft, _) = st.conn_draft.as_ref().expect("a form is open");
        assert_eq!(draft.kind, kind, "{page:?}");
        assert!(!draft.fields.is_empty(), "{page:?} has the kind's defaults");
        assert!(!st.focus_form, "{page:?} form took the focus");
        assert!(
            h.ctx.memory(|m| m.focused().is_some()),
            "{page:?} Name has it"
        );
    }
}

/// On Containers, Queue, Automation and Tracker the Kind field lists that
/// page's kinds only; Connections still offers every kind (CR-0044).
#[test]
fn a_kind_page_form_offers_only_its_own_kinds() {
    use crate::settings_ui::kind_family;
    use hs_core::connections as c;
    assert_eq!(kind_family("podman"), (c::CONTAINER_KINDS, true));
    assert_eq!(kind_family("kafka"), (c::QUEUE_KINDS, true));
    assert_eq!(kind_family("awx"), (c::AUTOMATION_KINDS, true));
    assert_eq!(kind_family("confluence"), (c::TRACKER_KINDS, true));
    assert_eq!(kind_family("db"), (c::KINDS, false));
    assert_eq!(kind_family("ssh"), (c::KINDS, false));
}

/// Manage Projects, Manage Repositories and Git Credentials scroll their
/// section into view and leave no form open (CR-0044).
#[test]
fn a_manage_jump_lands_on_its_section() {
    use crate::settings_ui::FocusSection;
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    for (page, which) in [
        (Page::Editor, FocusSection::ProjectList),
        (Page::Git, FocusSection::GitRepos),
        (Page::Git, FocusSection::GitCredentials),
    ] {
        let state = SettingsState {
            page,
            focus_section: Some(which),
            ..Default::default()
        };
        let mut h = harness(&boot.services, state);
        h.run();
        assert!(
            h.state().state.focus_section.is_none(),
            "{which:?} was taken"
        );
    }
}

#[test]
fn saving_a_new_profile_closes_the_form_and_opens_it_in_its_activity() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let state = jump("redis");
    let id = state.conn_selected.clone().unwrap();
    let mut h = harness(&boot.services, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    let st = h.state();
    assert!(st.state.conn_draft.is_none(), "the form closed");
    assert!(st.state.conn_selected.is_none());
    assert!(boot.services.connections.read().by_id(&id).is_some());
    assert!(
        st.effects.iter().any(|e| matches!(
            e,
            SettingsEffect::OpenConnection { tool, id: opened } if tool == "redis" && *opened == id
        )),
        "Save asked to open the new profile in Redis"
    );
}

#[test]
fn saving_an_existing_profile_keeps_the_form_and_opens_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let c = ConnectionProfile {
        name: "cache".into(),
        kind: "redis".into(),
        ..Default::default()
    };
    boot.services.connections.write().upsert(c.clone()).unwrap();
    let state = SettingsState {
        page: Page::Connections,
        conn_selected: Some(c.id.clone()),
        conn_draft: Some((c, String::new())),
        ..Default::default()
    };
    let mut h = harness(&boot.services, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    let st = h.state();
    assert!(
        st.effects
            .iter()
            .any(|e| matches!(e, SettingsEffect::ConnectionsChanged)),
        "the edit was saved"
    );
    assert!(st.state.conn_draft.is_some(), "an edit stays on the form");
    assert!(
        !st.effects
            .iter()
            .any(|e| matches!(e, SettingsEffect::OpenConnection { .. }))
    );
}

#[test]
fn close_closes_the_connection_form() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let mut h = harness(&boot.services, jump("ssh"));
    h.run();
    h.get_by_label("Close").click();
    h.run();
    assert!(h.state().state.conn_draft.is_none());
    assert!(h.state().state.conn_selected.is_none());
}

/// An Elasticsearch form open on a draft with this credential, the typed
/// secret still plain text as it is until Save (FEAT-0167).
fn elastic_state(auth: &str, user: &str, secret: &str) -> SettingsState {
    let f = hs_core::elastic::ElasticFields {
        url: "http://127.0.0.1:9200".into(),
        credential: hs_core::service_auth::Credential {
            auth: auth.into(),
            user: user.into(),
            secret: secret.into(),
            header: String::new(),
        },
        ..Default::default()
    };
    let mut c = ConnectionProfile {
        name: format!("bench {auth}"),
        kind: "elasticsearch".into(),
        ..Default::default()
    };
    f.write_into(&mut c.fields);
    SettingsState {
        page: settings_ui::page_for_kind("elasticsearch"),
        conn_selected: Some(c.id.clone()),
        conn_draft: Some((c, String::new())),
        ..Default::default()
    }
}

pub(crate) fn files_under(dir: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap().flatten() {
        let p = e.path();
        if p.is_dir() {
            out.extend(files_under(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// The kind has a form of its own on Settings → Connections, and it shows
/// only the chosen credential kind's fields: an API key has no header
/// row, and no credential asks for nothing (docs/tools/elk.md §3).
#[test]
fn the_elasticsearch_form_shows_only_the_chosen_credentials_fields() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    assert!(settings_ui::page_for_kind("elasticsearch") == Page::Connections);
    let shown = |state: SettingsState, label: &str| {
        let mut h = harness(&boot.services, state);
        h.run();
        h.query_all_by_label(label).next().is_some()
    };
    for label in [
        "URL",
        "Verify TLS",
        "CA File",
        "Kibana URL",
        "Default Index Pattern",
    ] {
        assert!(shown(elastic_state("none", "", ""), label), "{label}");
    }
    // Its own form, not the raw field box a kind without one falls back to.
    assert!(!shown(
        elastic_state("none", "", ""),
        "Kind-Specific Fields (TOML)"
    ));
    assert!(!shown(elastic_state("none", "", ""), "Username"));
    assert!(shown(elastic_state("password", "elastic", ""), "Username"));
    assert!(shown(elastic_state("password", "elastic", ""), "Password"));
    assert!(!shown(elastic_state("token", "", ""), "Username"));
    assert!(shown(elastic_state("api-key", "", ""), "API Key"));
    assert!(!shown(elastic_state("api-key", "", ""), "Header"));
    // Test Connection is offered, and so is Use Saved Credential.
    assert!(crate::conn_test::testable("elasticsearch"));
    assert!(crate::credentials::accepts("elasticsearch"));
}

/// Security: a password and an API key typed into the form are moved into
/// the vault by Save, the profile keeps a reference, and the typed text is
/// nowhere in the data folder afterwards.
#[test]
fn a_saved_elasticsearch_secret_is_in_the_vault_and_nowhere_else() {
    use hs_core::elastic::ElasticFields;
    use secrecy::ExposeSecret;
    for (auth, user, typed) in [
        ("password", "elastic", "es-pw-4b7e91d0"),
        ("api-key", "", "ZXMta2V5LWMyMGQ1NWFh"),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let boot = boot(dir.path());
        let s = &boot.services;
        s.secrets
            .initialize(&secrecy::SecretString::from("master".to_string()))
            .unwrap();
        let state = elastic_state(auth, user, typed);
        let id = state.conn_selected.clone().unwrap();
        let mut h = harness(s, state);
        h.run();
        h.get_by_label("Save").click();
        h.run();
        let saved = s.connections.read().by_id(&id).cloned().expect("saved");
        // A new profile's save opens it where the kind opens: the NoSQL
        // activity, in its Search tab (FEAT-0169).
        assert!(
            h.state().effects.iter().any(|e| matches!(
                e,
                SettingsEffect::OpenConnection { tool, id: opened }
                    if tool == "nosql" && *opened == id
            )),
            "{auth}: Save asked to open the new profile in NoSQL"
        );
        let f = ElasticFields::from_table(&saved.fields);
        let reference = hs_core::secrets::SecretRef::parse(&f.credential.secret)
            .unwrap_or_else(|| panic!("{auth}: the profile keeps a reference"));
        assert_eq!(s.secrets.get(&reference).unwrap().expose_secret(), typed);
        // Settings → Security lists it, with the reference and no value.
        let row = crate::credentials::row(&saved).expect("listed");
        assert_eq!(row.user, user);
        assert_eq!(row.password, crate::credentials::Password::Vault(reference));
        s.secrets.lock();
        let files = files_under(dir.path());
        // The profile's own file is among them, under its kind's folder.
        assert!(files.iter().any(|p| {
            p.extension().is_some_and(|e| e == "toml")
                && p.parent().is_some_and(|d| d.ends_with("elasticsearch"))
        }));
        for file in files {
            let bytes = std::fs::read(&file).unwrap();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(typed),
                "{auth}: {} holds the typed secret",
                file.display()
            );
        }
    }
}

/// A locked vault refuses the save: nothing is written, the typed value
/// stays on the form, and it never reaches the profile's file.
#[test]
fn a_locked_vault_refuses_to_save_an_elasticsearch_secret() {
    let typed = "es-pw-locked-77aa";
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    s.secrets.lock();
    let state = elastic_state("password", "elastic", typed);
    let id = state.conn_selected.clone().unwrap();
    let mut h = harness(s, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    assert!(s.connections.read().by_id(&id).is_none(), "nothing saved");
    let st = h.state();
    assert!(
        st.effects.iter().any(|e| matches!(
            e,
            SettingsEffect::Toast(hs_core::tool::ToastLevel::Warning, _)
        )),
        "the refusal is said"
    );
    let (draft, _) = st.state.conn_draft.as_ref().expect("the form stays open");
    assert_eq!(
        hs_core::elastic::ElasticFields::from_table(&draft.fields)
            .credential
            .secret,
        typed,
        "the typed value is not dropped"
    );
    for file in files_under(dir.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(typed),
            "{} holds the typed secret",
            file.display()
        );
    }
}

/// A sign-in typed into the cluster's address, or Kibana's, would be
/// written to the profile in plain text and shown as its host: the form
/// says so under the field, the save is refused with the reason, and
/// nothing of it reaches the data folder.
#[test]
fn an_elasticsearch_address_with_a_sign_in_is_not_saved() {
    let password = "changeme-91c3";
    for in_kibana in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let boot = boot(dir.path());
        let s = &boot.services;
        s.secrets
            .initialize(&secrecy::SecretString::from("master".to_string()))
            .unwrap();
        let mut state = elastic_state("none", "", "");
        let id = state.conn_selected.clone().unwrap();
        {
            let (draft, _) = state.conn_draft.as_mut().unwrap();
            let mut f = hs_core::elastic::ElasticFields::from_table(&draft.fields);
            if in_kibana {
                f.kibana_url = format!("https://elastic:{password}@kibana.example.com");
            } else {
                f.url = format!("https://elastic:{password}@127.0.0.1:9200");
            }
            f.write_into(&mut draft.fields);
        }
        let mut h = harness(s, state);
        h.run();
        let sentence = s.t("conn-elastic-url-sign-in");
        assert!(sentence.starts_with("Put the sign-in in the Credential fields"));
        assert!(
            h.query_all_by_label_contains(&sentence).next().is_some(),
            "the form says why under the field (Kibana: {in_kibana})"
        );
        h.get_by_label("Save").click();
        h.run();
        assert!(s.connections.read().by_id(&id).is_none(), "nothing saved");
        let st = h.state();
        assert!(
            st.effects.iter().any(|e| matches!(
                e,
                SettingsEffect::Toast(hs_core::tool::ToastLevel::Warning, why) if *why == sentence
            )),
            "the refusal is said"
        );
        assert!(st.state.conn_draft.is_some(), "the form stays open");
        s.secrets.lock();
        for file in files_under(dir.path()) {
            let bytes = std::fs::read(&file).unwrap();
            assert!(
                !String::from_utf8_lossy(&bytes).contains(password),
                "{} holds the address's password",
                file.display()
            );
        }
    }
}

/// A Cassandra form open on a draft, the typed password still plain text
/// as it is until Save (FEAT-0172).
fn cassandra_state(tls: bool, password: &str) -> SettingsState {
    let f = tool_nosql::profile::NoSqlFields {
        kind: "cassandra".into(),
        host: "127.0.0.1".into(),
        port: 9042,
        user: "dev".into(),
        password: password.into(),
        database: "shop".into(),
        datacenter: "dc1".into(),
        tls,
        ..Default::default()
    };
    let mut c = ConnectionProfile {
        name: "bench cassandra".into(),
        kind: "cassandra".into(),
        ..Default::default()
    };
    f.write_into(&mut c.fields);
    SettingsState {
        page: settings_ui::page_for_kind("cassandra"),
        conn_selected: Some(c.id.clone()),
        conn_draft: Some((c, String::new())),
        ..Default::default()
    }
}

/// The kind has the NoSQL form with only what this store needs: contact
/// points, a keyspace and a datacenter, no URL to paste and no SSH tunnel;
/// Verify TLS and CA File only while TLS is on (docs/tools/nosql.md,
/// Cassandra).
#[test]
fn the_cassandra_form_shows_only_its_own_fields() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    assert!(settings_ui::page_for_kind("cassandra") == Page::Connections);
    let shown = |state: SettingsState, label: &str| {
        let mut h = harness(&boot.services, state);
        h.run();
        h.query_all_by_label(label).next().is_some()
    };
    for label in [
        "Contact Points",
        "Port",
        "Keyspace",
        "Datacenter",
        "User",
        "Password",
        "TLS",
    ] {
        assert!(shown(cassandra_state(false, ""), label), "{label}");
    }
    for label in [
        "Paste a URL",
        "SSH Tunnel",
        "Host",
        "Database",
        "Verify TLS",
        "CA File",
        "Kind-Specific Fields (TOML)",
    ] {
        assert!(!shown(cassandra_state(false, ""), label), "{label}");
    }
    assert!(shown(cassandra_state(true, ""), "Verify TLS"));
    assert!(shown(cassandra_state(true, ""), "CA File"));
    // Test Connection is offered, and so is Use Saved Credential.
    assert!(crate::conn_test::testable("cassandra"));
    assert!(crate::credentials::accepts("cassandra"));
}

/// Security: a Cassandra password typed into the form is moved into the
/// vault by Save, the profile keeps a reference, Settings → Security
/// lists it, and the typed text is nowhere in the data folder afterwards.
#[test]
fn a_saved_cassandra_password_is_in_the_vault_and_nowhere_else() {
    use secrecy::ExposeSecret;
    let typed = "cass-pw-5d02b7e9";
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    let state = cassandra_state(false, typed);
    let id = state.conn_selected.clone().unwrap();
    let mut h = harness(s, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    let saved = s.connections.read().by_id(&id).cloned().expect("saved");
    // A new profile's save opens it in the NoSQL activity.
    assert!(
        h.state().effects.iter().any(|e| matches!(
            e,
            SettingsEffect::OpenConnection { tool, id: opened }
                if tool == "nosql" && *opened == id
        )),
        "Save asked to open the new profile in NoSQL"
    );
    let f = tool_nosql::profile::NoSqlFields::from_table("cassandra", &saved.fields);
    assert_eq!(f.datacenter, "dc1", "the form's own fields are kept");
    let reference = hs_core::secrets::SecretRef::parse(&f.password).expect("a reference");
    assert_eq!(s.secrets.get(&reference).unwrap().expose_secret(), typed);
    let row = crate::credentials::row(&saved).expect("listed");
    assert_eq!(row.user, "dev");
    assert_eq!(row.password, crate::credentials::Password::Vault(reference));
    s.secrets.lock();
    let files = files_under(dir.path());
    assert!(files.iter().any(|p| {
        p.extension().is_some_and(|e| e == "toml")
            && p.parent().is_some_and(|d| d.ends_with("cassandra"))
    }));
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(typed),
            "{} holds the typed password",
            file.display()
        );
    }
}

/// DynamoDB's form (FEAT-0215) has a region and keys and nothing of a
/// server's; the secret key and the session token typed into it are moved to
/// the vault by Save, and are nowhere in the data folder afterwards.
#[test]
fn a_saved_dynamodb_key_is_in_the_vault_and_nowhere_else() {
    use secrecy::ExposeSecret;
    let typed = ["dynamo-key-81c4", "dynamo-token-93f7"];
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    let f = tool_nosql::profile::NoSqlFields {
        kind: "dynamodb".into(),
        region: "eu-west-1".into(),
        user: "AKIATEST".into(),
        password: typed[0].into(),
        session_token: typed[1].into(),
        ..Default::default()
    };
    let mut c = ConnectionProfile {
        name: "aws".into(),
        kind: "dynamodb".into(),
        ..Default::default()
    };
    f.write_into(&mut c.fields);
    let id = c.id.clone();
    let mut h = harness(
        s,
        SettingsState {
            page: settings_ui::page_for_kind("dynamodb"),
            conn_selected: Some(id.clone()),
            conn_draft: Some((c, String::new())),
            ..Default::default()
        },
    );
    h.run();
    for label in [
        "Region",
        "Endpoint",
        "Access Key",
        "Secret Key",
        "Session Token",
    ] {
        assert!(h.query_all_by_label(label).next().is_some(), "{label}");
    }
    for label in ["Host", "Port", "SSH Tunnel", "Kind-Specific Fields (TOML)"] {
        assert!(h.query_all_by_label(label).next().is_none(), "{label}");
    }
    h.get_by_label("Save").click();
    h.run();
    let saved = s.connections.read().by_id(&id).cloned().expect("saved");
    let f = tool_nosql::profile::NoSqlFields::from_table("dynamodb", &saved.fields);
    assert_eq!(
        (f.region.as_str(), f.user.as_str()),
        ("eu-west-1", "AKIATEST")
    );
    for (kept, typed) in [&f.password, &f.session_token].into_iter().zip(typed) {
        let r = hs_core::secrets::SecretRef::parse(kept).expect("a reference");
        assert_eq!(s.secrets.get(&r).unwrap().expose_secret(), typed);
    }
    assert!(crate::conn_test::testable("dynamodb"));
    s.secrets.lock();
    for file in files_under(dir.path()) {
        let bytes = std::fs::read(&file).unwrap();
        let text = String::from_utf8_lossy(&bytes);
        assert!(
            !typed.iter().any(|t| text.contains(t)),
            "{} holds a typed secret",
            file.display()
        );
    }
}

/// Address Translation (FEAT-0175): the table under Server with its
/// Add button; a row that does not parse is said under it and Save is
/// refused until it does; Add a Translation fills a row from the
/// advertised address to the first contact point.
#[test]
fn a_cassandra_translation_row_that_does_not_parse_blocks_save() {
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let mut state = cassandra_state(false, "");
    let id = state.conn_selected.clone().unwrap();
    {
        let (draft, _) = state.conn_draft.as_mut().unwrap();
        let mut f = tool_nosql::profile::NoSqlFields::from_table("cassandra", &draft.fields);
        f.translations.push(tool_nosql::profile::Translation {
            advertised: "cass-1".into(),
            reachable: "localhost".into(),
        });
        f.write_into(&mut draft.fields);
    }
    let mut h = harness(s, state);
    h.run();
    for label in ["Address Translation", "Add Translation"] {
        assert!(h.query_all_by_label(label).next().is_some(), "{label}");
    }
    assert!(
        h.query_all_by_label_contains("Row 1: the advertised address is an IP address")
            .next()
            .is_some(),
        "the row's problem is said under the table"
    );
    h.get_by_label("Save").click();
    h.run();
    assert!(s.connections.read().by_id(&id).is_none(), "nothing saved");
    assert!(h.state().effects.iter().any(|e| matches!(
        e,
        SettingsEffect::Toast(hs_core::tool::ToastLevel::Warning, _)
    )));
    // Add a Translation: from the advertised address to the first contact
    // point, in the draft until the user saves.
    let mut draft = h.state().state.conn_draft.clone().unwrap().0;
    settings_ui::add_translation_to_draft(&mut draft, "172.19.0.9:9042");
    let f = tool_nosql::profile::NoSqlFields::from_table("cassandra", &draft.fields);
    let added = f.translations.last().unwrap();
    assert_eq!(added.advertised, "172.19.0.9:9042");
    assert_eq!(added.reachable, "127.0.0.1:9042");
}

/// Test Connection tries the form's Address Translation rows, not the
/// saved profile's: Add a Translation edits the draft, and the stale TOML
/// text beside it must not win (FEAT-0175 fix round).
#[test]
fn test_connection_uses_the_forms_translation_rows() {
    let state = cassandra_state(false, "");
    let (mut draft, _) = state.conn_draft.clone().unwrap();
    // What was saved: a row to a closed port, as the text beside the form.
    let mut saved = tool_nosql::profile::NoSqlFields::from_table("cassandra", &draft.fields);
    saved.translations = vec![tool_nosql::profile::Translation {
        advertised: "127.0.0.1:9042".into(),
        reachable: "127.0.0.1:1".into(),
    }];
    saved.write_into(&mut draft.fields);
    let saved_text = toml::to_string_pretty(&draft.fields).unwrap();
    // On the form: Add a Translation replaced it.
    settings_ui::add_translation_to_draft(&mut draft, "127.0.0.1:9042");
    let probe = settings_ui::test_profile(&draft, &saved_text);
    let f = tool_nosql::profile::NoSqlFields::from_table("cassandra", &probe.fields);
    assert_eq!(f.translations.len(), 1);
    assert_eq!(f.translations[0].reachable, "127.0.0.1:9042");
}

/// CR-0038: the database form states what Oracle and Db2 need on this
/// machine, in the bundled locale, whether or not the driver is installed.
#[test]
fn the_odbc_engines_say_which_client_they_need() {
    let i = hs_core::i18n::I18n::load("en");
    let oracle = i.t("conn-db-odbc-need-oracle");
    let db2 = i.t("conn-db-odbc-need-db2");
    assert!(oracle.contains("Instant Client"), "{oracle}");
    assert!(db2.contains("ODBC and CLI"), "{db2}");
    assert_ne!(oracle, "conn-db-odbc-need-oracle");
}

fn mailpit_state(auth: &str, user: &str, secret: &str) -> SettingsState {
    let f = tool_email::profile::EmailFields {
        url: "http://127.0.0.1:8025".into(),
        credential: hs_core::service_auth::Credential {
            auth: auth.into(),
            user: user.into(),
            secret: secret.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut c = ConnectionProfile {
        name: "bench mailpit".into(),
        kind: "mailpit".into(),
        ..Default::default()
    };
    f.write_into(&mut c.fields);
    SettingsState {
        page: settings_ui::page_for_kind("mailpit"),
        conn_selected: Some(c.id.clone()),
        conn_draft: Some((c, String::new())),
        ..Default::default()
    }
}

/// Settings → Email (FEAT-0148): a Mailpit profile is on its own page,
/// its form shows only the chosen credential's fields - None by default -
/// with TLS, and Add opens an empty Mailpit form.
#[test]
fn the_mailpit_form_shows_only_the_chosen_credentials_fields() {
    use hs_core::connections as c;
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    assert!(settings_ui::page_for_kind("mailpit") == Page::Email);
    assert_eq!(settings_ui::kind_family("mailpit"), (c::EMAIL_KINDS, true));
    let fresh = settings_ui::new_kind_draft("mailpit");
    let f = tool_email::profile::EmailFields::from_table("mailpit", &fresh.fields);
    assert_eq!(f.credential.auth, "none", "no credential by default");
    assert_eq!(f.url, "http://127.0.0.1:8025");
    let shown = |state: SettingsState, label: &str| {
        let mut h = harness(&boot.services, state);
        h.run();
        h.query_all_by_label(label).next().is_some()
    };
    for label in ["URL", "Credential", "Verify TLS", "CA File"] {
        assert!(shown(mailpit_state("none", "", ""), label), "{label}");
    }
    assert!(!shown(
        mailpit_state("none", "", ""),
        "Kind-Specific Fields (TOML)"
    ));
    assert!(!shown(mailpit_state("none", "", ""), "Username"));
    assert!(!shown(mailpit_state("none", "", ""), "Password"));
    assert!(shown(mailpit_state("password", "dev", ""), "Username"));
    assert!(shown(mailpit_state("password", "dev", ""), "Password"));
    assert!(shown(mailpit_state("token", "", ""), "Token"));
    assert!(!shown(mailpit_state("token", "", ""), "Username"));
    assert!(shown(mailpit_state("api-key", "", ""), "Header"));
    assert!(shown(mailpit_state("api-key", "", ""), "Key"));
    // Test Connection is offered, and so is Use Saved Credential.
    assert!(crate::conn_test::testable("mailpit"));
    assert!(crate::credentials::accepts("mailpit"));
    // Add on the Email page lands on an empty Mailpit form.
    let mut state = SettingsState {
        page: Page::Email,
        focus_form: true,
        ..Default::default()
    };
    state.open_kind_draft(c::EMAIL_KINDS[0]);
    let mut h = harness(&boot.services, state);
    h.run();
    let (draft, _) = h.state().state.conn_draft.clone().expect("a form is open");
    assert_eq!(draft.kind, "mailpit");
}

/// Security: a Mailpit password typed into the form is moved into the
/// vault by Save, the profile keeps a reference, and the typed text is
/// nowhere in the data folder afterwards.
#[test]
fn a_saved_mailpit_password_is_in_the_vault_and_nowhere_else() {
    use secrecy::ExposeSecret;
    let typed = "mailpit-pw-7c41e0d2";
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    let state = mailpit_state("password", "dev", typed);
    let id = state.conn_selected.clone().unwrap();
    let mut h = harness(s, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    let saved = s.connections.read().by_id(&id).cloned().expect("saved");
    assert!(
        h.state().effects.iter().any(|e| matches!(
            e,
            SettingsEffect::OpenConnection { tool, id: opened }
                if tool == "email" && *opened == id
        )),
        "Save asked to open the new profile in Email"
    );
    let f = tool_email::profile::EmailFields::from_table("mailpit", &saved.fields);
    assert_eq!(f.credential.user, "dev");
    let reference = hs_core::secrets::SecretRef::parse(&f.credential.secret).expect("a reference");
    assert_eq!(s.secrets.get(&reference).unwrap().expose_secret(), typed);
    s.secrets.lock();
    let files = files_under(dir.path());
    assert!(files.iter().any(|p| {
        p.extension().is_some_and(|e| e == "toml")
            && p.parent().is_some_and(|d| d.ends_with("mailpit"))
    }));
    for file in files {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(typed),
            "{} holds the typed password",
            file.display()
        );
    }
}

fn hop_state(user: &str, secret: &str) -> SettingsState {
    let f = tool_etl::server::profile::HopFields {
        credential: hs_core::service_auth::Credential {
            auth: "password".into(),
            user: user.into(),
            secret: secret.into(),
            ..Default::default()
        },
        ..Default::default()
    };
    let mut c = ConnectionProfile {
        name: "bench hop".into(),
        kind: "hop-server".into(),
        ..Default::default()
    };
    f.write_into(&mut c.fields);
    SettingsState {
        page: settings_ui::page_for_kind("hop-server"),
        conn_selected: Some(c.id.clone()),
        conn_draft: Some((c, String::new())),
        ..Default::default()
    }
}

/// Settings → ETL (FEAT-0142): a Hop Server is a kind of the ETL page,
/// alone in its family, and a new one signs in by password at the
/// product's own address.
#[test]
fn a_hop_server_is_a_kind_of_the_etl_page() {
    use hs_core::connections as c;
    assert!(settings_ui::page_for_kind("hop-server") == Page::Etl);
    assert_eq!(settings_ui::kind_family("hop-server"), (c::ETL_KINDS, true));
    let fresh = settings_ui::new_kind_draft("hop-server");
    let f = tool_etl::server::profile::HopFields::from_table(&fresh.fields);
    assert_eq!(f.credential.auth, "password");
    assert_eq!(f.url, "http://127.0.0.1:8182");
}

/// Security: a Hop Server password typed into the form is moved into the
/// vault by Save, the profile keeps a reference, and the typed text is
/// nowhere in the data folder afterwards. (Seen in the running app,
/// 2026-12-08: the save had no branch for the kind and wrote it as typed.)
#[test]
fn a_saved_hop_server_password_is_in_the_vault_and_nowhere_else() {
    use secrecy::ExposeSecret;
    let typed = "hop-pw-51c9a7e3";
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    let state = hop_state("cluster", typed);
    let id = state.conn_selected.clone().unwrap();
    let mut h = harness(s, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    let saved = s.connections.read().by_id(&id).cloned().expect("saved");
    let f = tool_etl::server::profile::HopFields::from_table(&saved.fields);
    assert_eq!(f.credential.user, "cluster");
    let reference = hs_core::secrets::SecretRef::parse(&f.credential.secret).expect("a reference");
    assert_eq!(s.secrets.get(&reference).unwrap().expose_secret(), typed);
    s.secrets.lock();
    for file in files_under(dir.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(typed),
            "{} holds the typed password",
            file.display()
        );
    }
}

/// A sign-in typed into a Hop Server's URL would be written to the
/// profile as it is: the save is refused with the reason and nothing of
/// it reaches the data folder (FEAT-0142's review).
#[test]
fn a_hop_server_url_with_a_sign_in_is_not_saved() {
    let password = "hop-url-pw-7d21";
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    let mut state = hop_state("", "");
    let id = state.conn_selected.clone().unwrap();
    {
        let (draft, _) = state.conn_draft.as_mut().unwrap();
        let mut f = tool_etl::server::profile::HopFields::from_table(&draft.fields);
        f.url = format!("http://cluster:{password}@127.0.0.1:8182");
        f.write_into(&mut draft.fields);
    }
    let mut h = harness(s, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    assert!(s.connections.read().by_id(&id).is_none(), "nothing saved");
    let sentence = s.t("conn-elastic-url-sign-in");
    assert!(
        h.state().effects.iter().any(|e| matches!(
            e,
            SettingsEffect::Toast(hs_core::tool::ToastLevel::Warning, why) if *why == sentence
        )),
        "the refusal says why"
    );
    for file in files_under(dir.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(password),
            "{} holds the typed password",
            file.display()
        );
    }
}

/// A Hop Server asked for while a project's tab is in front opens in a
/// tab of its own: the shell offers a connection to any tab that holds
/// none, and a project's tab holds none (FEAT-0142's review).
#[test]
fn a_hop_projects_tab_does_not_become_a_servers() {
    use hs_core::tool::{Action, OpenRequest, ToolContext, ToolFactory};
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    let profile = ConnectionProfile {
        name: "bench hop".into(),
        kind: "hop-server".into(),
        ..Default::default()
    };
    let id = profile.id.clone();
    s.connections.write().upsert(profile).unwrap();
    let mut tool = tool_etl::EtlFactory.create(s, Some(serde_json::json!({ "project_id": "p1" })));
    let mut actions = Vec::new();
    let mut cx = ToolContext {
        services: s,
        tab_id: 1,
        env_id: None,
        actions: &mut actions,
        is_home: false,
    };
    assert!(tool.open(OpenRequest::Connection { id: id.clone() }, &mut cx));
    assert!(tool.current_connection().is_none(), "still a project's tab");
    assert_eq!(tool.current_uri(), Some(tool_etl::project_uri("p1")));
    assert!(
        actions.iter().any(|a| matches!(
            a,
            Action::OpenToolNewTab { factory_id, request: Some(OpenRequest::Connection { id: asked }) }
                if factory_id == "etl" && *asked == id
        )),
        "the server is asked for in a new tab"
    );
}

/// A locked vault refuses the save: nothing of a Hop Server is written.
#[test]
fn a_locked_vault_refuses_to_save_a_hop_server_password() {
    let typed = "hop-pw-51c9a7e3";
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    s.secrets.lock();
    let state = hop_state("cluster", typed);
    let id = state.conn_selected.clone().unwrap();
    let mut h = harness(s, state);
    h.run();
    h.get_by_label("Save").click();
    h.run();
    assert!(s.connections.read().by_id(&id).is_none(), "nothing saved");
    for file in files_under(dir.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(typed),
            "{} holds the typed password",
            file.display()
        );
    }
}

/// Test Connection tries the Mailpit form's fields, not the TOML text
/// beside it (BUG-0104's rule for a kind with a form of its own).
#[test]
fn test_connection_uses_the_mailpit_forms_fields() {
    let state = mailpit_state("none", "", "");
    let (mut draft, _) = state.conn_draft.clone().unwrap();
    let saved_text = toml::to_string_pretty(&draft.fields).unwrap();
    let mut f = tool_email::profile::EmailFields::from_table("mailpit", &draft.fields);
    f.url = "http://127.0.0.1:18025".into();
    f.write_into(&mut draft.fields);
    let probe = settings_ui::test_profile(&draft, &saved_text);
    let f = tool_email::profile::EmailFields::from_table("mailpit", &probe.fields);
    assert_eq!(f.url, "http://127.0.0.1:18025");
}

/// FEAT-0151: MailCatcher and MailHog are kinds of Settings → Email, with
/// their products' own default addresses, Test Connection and Use Saved
/// Credential, and open in the Email activity.
#[test]
fn mailcatcher_and_mailhog_are_email_kinds() {
    use hs_core::connections as c;
    for (kind, url) in [
        ("mailcatcher", "http://127.0.0.1:1080"),
        ("mailhog", "http://127.0.0.1:8025"),
    ] {
        assert!(settings_ui::page_for_kind(kind) == Page::Email, "{kind}");
        assert_eq!(settings_ui::kind_family(kind), (c::EMAIL_KINDS, true));
        let draft = settings_ui::new_kind_draft(kind);
        let f = tool_email::profile::EmailFields::from_table(kind, &draft.fields);
        assert_eq!(f.url, url, "{kind}");
        assert_eq!(f.credential.auth, "none");
        assert!(crate::conn_test::testable(kind), "{kind}");
        assert!(crate::credentials::accepts(kind), "{kind}");
        assert_eq!(crate::launcher::tool_for_kind(kind), Some("email"));
    }
}

/// FEAT-0152: smtp4dev and Inbucket are kinds of Settings → Email; only
/// Inbucket's form has Mailboxes (it cannot list them), and what is typed
/// there is kept as names.
#[test]
fn inbucket_names_its_mailboxes_and_smtp4dev_does_not() {
    use hs_core::connections as c;
    for (kind, url) in [
        ("smtp4dev", "http://127.0.0.1:5000"),
        ("inbucket", "http://127.0.0.1:9000"),
    ] {
        assert!(settings_ui::page_for_kind(kind) == Page::Email, "{kind}");
        assert_eq!(settings_ui::kind_family(kind), (c::EMAIL_KINDS, true));
        let f = tool_email::profile::EmailFields::from_table(
            kind,
            &settings_ui::new_kind_draft(kind).fields,
        );
        assert_eq!(f.url, url, "{kind}");
        assert!(crate::conn_test::testable(kind), "{kind}");
        assert_eq!(crate::launcher::tool_for_kind(kind), Some("email"));
    }
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let state = |kind: &str| {
        let mut st = mailpit_state("none", "", "");
        if let Some((draft, _)) = st.conn_draft.as_mut() {
            draft.kind = kind.into();
        }
        st
    };
    let shown = |kind: &str| {
        let mut h = harness(&boot.services, state(kind));
        h.run();
        h.query_all_by_label("Mailboxes").next().is_some()
    };
    assert!(shown("inbucket"));
    assert!(!shown("smtp4dev"));
    assert!(!shown("mailpit"));
    let mut t = toml::Table::new();
    tool_email::profile::EmailFields {
        mailboxes: vec!["ada".into(), "barbara".into()],
        ..Default::default()
    }
    .write_into(&mut t);
    assert_eq!(
        tool_email::profile::EmailFields::from_table("inbucket", &t).mailboxes,
        ["ada", "barbara"]
    );
}

/// FEAT-0125: reusing a saved credential copies its secret into a vault
/// entry of its own with the same value, leaves the source's entry as it
/// was, and writes the value nowhere in the data folder.
#[test]
fn a_reused_credential_is_a_new_vault_entry_with_the_same_value() {
    use crate::credentials::Password;
    use secrecy::ExposeSecret;
    let dir = tempfile::tempdir().unwrap();
    let boot = boot(dir.path());
    let s = &boot.services;
    s.secrets
        .initialize(&secrecy::SecretString::from("master".to_string()))
        .unwrap();
    let typed = "reuse-pw-9c41e7aa";
    let source = s
        .secrets
        .create(
            "Bench Redis: password",
            &secrecy::SecretString::from(typed.to_string()),
        )
        .unwrap();
    let mut saved = ConnectionProfile {
        name: "Bench Redis".into(),
        kind: "redis".into(),
        ..Default::default()
    };
    assert!(crate::credentials::apply(
        &mut saved,
        "",
        "admin",
        &source.to_string_ref()
    ));
    let from = crate::credentials::row(&saved).expect("the source is listed");

    let mut draft = ConnectionProfile {
        name: "Second Redis".into(),
        kind: "redis".into(),
        ..Default::default()
    };
    let mut effects = Vec::new();
    settings_ui::reuse_credential(s, &mut draft, &from, &mut effects);
    let row = crate::credentials::row(&draft).expect("the draft is listed");
    assert_eq!(row.user, "admin");
    let Password::Vault(copy) = row.password else {
        panic!("the draft keeps a vault reference: {:?}", row.password);
    };
    assert_ne!(copy, source, "the copy is an entry of its own");
    assert_eq!(s.secrets.get(&copy).unwrap().expose_secret(), typed);
    assert_eq!(s.secrets.get(&source).unwrap().expose_secret(), typed);
    assert_eq!(s.secrets.list().unwrap().len(), 2);
    // Deleting the copy leaves the source's secret where it was.
    s.secrets.delete(&copy).unwrap();
    assert_eq!(s.secrets.get(&source).unwrap().expose_secret(), typed);

    // A locked vault copies nothing and says so.
    s.secrets.lock();
    let mut locked = ConnectionProfile {
        name: "Third Redis".into(),
        kind: "redis".into(),
        ..Default::default()
    };
    effects.clear();
    settings_ui::reuse_credential(s, &mut locked, &from, &mut effects);
    assert!(
        crate::credentials::row(&locked).is_none_or(|r| r.password == Password::None),
        "nothing is written while the vault is locked"
    );
    let unlock_first = s.t("settings-vault-unlock-first");
    assert!(
        effects.iter().any(|e| matches!(
            e,
            settings_ui::SettingsEffect::Toast(hs_core::tool::ToastLevel::Warning, text)
                if *text == unlock_first
        )),
        "the refusal is said in a toast"
    );
    for file in files_under(dir.path()) {
        let bytes = std::fs::read(&file).unwrap();
        assert!(
            !String::from_utf8_lossy(&bytes).contains(typed),
            "{} holds the secret",
            file.display()
        );
    }
}
