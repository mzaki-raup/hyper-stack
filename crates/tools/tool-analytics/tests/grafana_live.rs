//! The Grafana provider against a real Grafana, skipped unless HS_GRAFANA
//! names one (docs/tools/analytics.md §4.12). Everything here reads.
//!
//! - HS_GRAFANA=<url>|<user>|<password> signs in with HTTP Basic
//! - HS_GRAFANA_TOKEN=<url>|<service-account token> the same by a token
//!
//! The bench's Grafana 11.3 (profile bi; seed/seed-grafana.sh) provisions
//! the dashboard "HyperStack Overview" (a time series, a stat, a gauge, a
//! bar gauge, a bar chart, a table, a pie, a heatmap and a logs panel over
//! Loki), the TestData and Loki data sources, and log lines for the apps
//! orders, payments and shipping in levels info, warn and error.

use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_analytics::profile::GrafanaConfig;
use tool_analytics::provider::grafana::Grafana;
use tool_analytics::provider::{BiProvider, Content, Kind, Support};

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

fn provider(url: &str, auth: Auth) -> Grafana {
    Grafana::new(GrafanaConfig {
        url: url.into(),
        auth,
        org_id: String::new(),
        tls: Tls::default(),
        timeout: Duration::from_secs(60),
    })
    .expect("client")
}

fn parts(var: &str, n: usize) -> Option<Vec<String>> {
    let v = std::env::var(var).ok()?;
    let p: Vec<String> = v.splitn(n, '|').map(str::to_string).collect();
    (p.len() == n).then_some(p)
}

fn tile<'a>(
    d: &'a tool_analytics::provider::Dashboard,
    name: &str,
) -> &'a tool_analytics::provider::DashCard {
    d.cards
        .iter()
        .find(|c| matches!(&c.content, Content::Card { card, .. } if card.name == name))
        .unwrap_or_else(|| panic!("the tile {name}"))
}

/// Sign in, the tree, the dashboard's tiles, its variables and range, and
/// Explore on Loki.
async fn walk(p: &Grafana) {
    let info = p.connect().await.expect("connect");
    assert_eq!(info.product, "Grafana");
    assert!(!info.version_text.is_empty(), "the version");
    assert!(!info.signed_in_as.is_empty(), "who signed in");
    assert_eq!(info.support, Support::Supported);
    let caps = p.capabilities();
    assert!(caps.browse && caps.explore);
    assert!(!caps.native_sql);

    let root = p.children("root").await.expect("root");
    // The bench seed keeps the dashboard in a folder, so the tree has to
    // be walked through it, not read off the root (bench/seed).
    let folder = root
        .iter()
        .find(|n| n.name == "HyperStack Demo" && n.kind == Kind::Folder)
        .unwrap_or_else(|| panic!("the demo folder: {root:?}"));
    assert!(
        root.iter()
            .any(|n| n.name == "Data Sources" && n.kind == Kind::Folder)
    );
    let inside = p
        .children(&folder.id)
        .await
        .expect("the folder's dashboards");
    let node = inside
        .iter()
        .find(|n| n.name == "HyperStack Overview")
        .unwrap_or_else(|| panic!("the dashboard: {inside:?}"));
    assert_eq!(node.kind, Kind::Dashboard);
    assert!(p.item_url(Kind::Dashboard, &node.id).contains("/d/"));

    let d = p.dashboard(&node.id).await.expect("dashboard");
    assert_eq!(d.name, "HyperStack Overview");
    assert_eq!(d.params[0].id, "time");
    assert_eq!(d.params[0].default, "Last 1 hour");
    assert!(d.params.iter().any(|x| x.id == "series"));
    assert!(d.cards.len() >= 8, "the nine panels: {}", d.cards.len());
    assert!(
        d.cards
            .iter()
            .any(|c| matches!(&c.content, Content::Link { .. })),
        "the heatmap opens in the browser"
    );

    // A bar chart from the TestData CSV: five days, two series.
    let bar = tile(&d, "Orders by day");
    let t = p
        .run_dashcard(
            &d,
            bar,
            &[(d.params[0].id.clone(), "Last 1 hour".into())],
            100,
        )
        .await
        .expect("bar chart");
    assert_eq!(t.rows.len(), 5, "Mon to Fri");
    assert_eq!(t.columns[0].title, "day");
    assert_eq!(t.rows[0][1].as_i64(), Some(120));

    // The logs panel over Loki: the app variable substituted in its expr.
    let logs = tile(&d, "Logs ($app)");
    let t = p
        .run_dashcard(
            &d,
            logs,
            &[
                (d.params[0].id.clone(), "Last 30 days".into()),
                ("app".into(), "orders".into()),
            ],
            200,
        )
        .await
        .expect("logs panel");
    assert!(!t.rows.is_empty(), "the seeded lines");
    assert_eq!(
        t.columns
            .iter()
            .map(|c| c.title.as_str())
            .collect::<Vec<_>>(),
        ["Time", "Level", "Line"]
    );
    assert!(
        t.rows.iter().any(|r| {
            r[1].as_str()
                .is_some_and(|l| ["info", "warn", "error"].contains(&l))
        }),
        "the level label reached the table"
    );
    assert!(
        t.rows.iter().any(|r| {
            r[2].as_str()
                .is_some_and(|l| l.to_lowercase().contains("order"))
        }),
        "an orders line"
    );

    // The time range's choices and a custom variable's.
    let ranges = p.filter_values(&d.id, "time").await.expect("ranges");
    assert_eq!(ranges.len(), 7);
    let series = p.filter_values(&d.id, "series").await.expect("series");
    assert!(series.contains(&"orders".to_string()), "{series:?}");

    // Explore against the Loki data source.
    let sources = p.children("datasources").await.expect("data sources");
    let loki = sources.iter().find(|n| n.name == "Loki").expect("Loki");
    assert_eq!(loki.kind, Kind::DataSource);
    let now = chrono::Utc::now().timestamp_millis();
    let e = p
        .explore(
            &loki.id,
            "{app=~\".+\"}",
            now - 24 * 60 * 60 * 1000,
            now,
            50,
        )
        .await
        .expect("explore");
    assert!(!e.rows.is_empty(), "Explore found the lines");
    p.disconnect().await;
}

#[test]
fn a_password_walks_the_server() {
    let Some(v) = parts("HS_GRAFANA", 3) else {
        return;
    };
    runtime().block_on(async {
        let auth = Auth::Password {
            user: v[1].clone(),
            password: v[2].clone(),
        };
        walk(&provider(&v[0], auth)).await;
    });
}

#[test]
fn a_service_account_token_walks_the_server() {
    let Some(v) = parts("HS_GRAFANA_TOKEN", 2) else {
        return;
    };
    runtime().block_on(async {
        let auth = Auth::Token {
            user: String::new(),
            token: v[1].clone(),
        };
        walk(&provider(&v[0], auth)).await;
    });
}

#[test]
fn a_wrong_password_is_said_in_words() {
    let Some(v) = parts("HS_GRAFANA", 3) else {
        return;
    };
    runtime().block_on(async {
        let e = provider(
            &v[0],
            Auth::Password {
                user: v[1].clone(),
                password: "not-the-password".into(),
            },
        )
        .connect()
        .await
        .expect_err("refused");
        assert!(e.contains("Grafana refused the sign-in"), "{e}");
    });
}
