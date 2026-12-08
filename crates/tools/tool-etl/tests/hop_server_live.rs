//! The Hop Server client against a real server, skipped unless HS_HOP
//! names one (docs/tools/etl.md §4.9).
//!
//! - HS_HOP=http://<user>:<password>@<host>:8182
//!
//! The bench's Hop Server 2.20 (profile etl; seed/seed-hop.sh) holds the
//! project `samples`, so the files run here are read from the server's own
//! copy: `transforms/add-constants.hpl` ends at once, and
//! `transforms/delay-row-basic.hpl` runs long enough to be stopped.

use std::time::Duration;

use hs_core::service_auth::Auth;
use hs_core::service_http::Tls;
use tool_etl::server::client::{Client, Failure, RunRequest, run_name, server_path};
use tool_etl::server::model::{Kind, State, new_run};
use tool_etl::server::profile::ConnectConfig;

fn runtime() -> tokio::runtime::Runtime {
    tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("runtime")
}

/// `http://user:password@host:port` taken apart; the password may hold
/// an `@`, so the host starts after the last one.
fn config(wrong_password: bool) -> Option<ConnectConfig> {
    let v = std::env::var("HS_HOP").ok()?;
    let (scheme, rest) = v.split_once("://")?;
    let (login, host) = rest.rsplit_once('@')?;
    let (user, password) = login.split_once(':')?;
    let password = if wrong_password {
        "not-the-password".to_string()
    } else {
        password.to_string()
    };
    Some(ConnectConfig {
        url: format!("{scheme}://{host}"),
        auth: Auth::Password {
            user: user.to_string(),
            password,
        },
        tls: Tls::default(),
    })
}

fn request(file: &str) -> RunRequest {
    RunRequest {
        kind: Kind::Pipeline,
        file: file.to_string(),
        run_config: "local".to_string(),
        level: "Basic".to_string(),
        params: Vec::new(),
    }
}

async fn ids(client: &Client) -> Vec<String> {
    let status = client.status().await.expect("the status page");
    status.runs.into_iter().map(|r| r.id).collect()
}

#[test]
fn the_server_answers_runs_a_pipeline_and_gives_its_log() {
    let Some(cfg) = config(false) else {
        eprintln!("HS_HOP is not set; skipped");
        return;
    };
    runtime().block_on(async {
        let client = Client::new(&cfg).expect("client");
        let tested = client.test().await.expect("test connection");
        assert_eq!(tested.status, "Online");
        assert!(tested.json_api, "2.20 answers under /hop/api/v1");
        let configs = client.run_configurations(Kind::Pipeline).await;
        assert!(configs.iter().any(|c| c == "local"), "{configs:?}");

        let before = ids(&client).await;
        let run = request("transforms/add-constants.hpl");
        assert_eq!(
            server_path(&run.file),
            "${PROJECT_HOME}/transforms/add-constants.hpl"
        );
        let answer = client.exec(&run).await.expect("the run's answer");
        assert!(answer.ok, "{}", answer.message);

        let status = client.status().await.expect("the status page");
        let name = run_name(&run.file);
        let found = new_run(&before, &status.runs, Kind::Pipeline, Some(&name))
            .expect("the run just made is listed");
        assert_eq!(found.name, "add-constants");
        assert_eq!(found.state, State::Finished);

        let detail = client
            .run_detail(Kind::Pipeline, &found.name, &found.id, 0)
            .await
            .expect("the run's page");
        assert!(!detail.parts.is_empty(), "its transforms");
        assert!(!detail.log.is_empty(), "its log");
        assert!(detail.next_line > 0);
        // `from` is exclusive: asking from the last line gives nothing new.
        let again = client
            .run_detail(Kind::Pipeline, &found.name, &found.id, detail.next_line)
            .await
            .expect("the run's page again");
        assert!(again.log.is_empty(), "{:?}", again.log);
    });
}

#[test]
fn a_running_pipeline_is_stopped() {
    let Some(cfg) = config(false) else {
        eprintln!("HS_HOP is not set; skipped");
        return;
    };
    runtime().block_on(async {
        let client = Client::new(&cfg).expect("client");
        let before = ids(&client).await;
        let run = request("transforms/delay-row-basic.hpl");
        let name = run_name(&run.file);
        // The call answers only when the run has ended, so it goes beside
        // the stop, as the session's job sends it.
        let slow = Client::new(&cfg).expect("client");
        let sent = run.clone();
        let exec = tokio::spawn(async move { slow.exec(&sent).await });

        let mut found = None;
        for _ in 0..30 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let status = client.status().await.expect("the status page");
            if let Some(r) = new_run(&before, &status.runs, Kind::Pipeline, Some(&name)) {
                found = Some(r.clone());
                break;
            }
        }
        let found = found.expect("the run appears while it runs");
        assert!(!found.state.ended(), "still running: {}", found.status);

        let stopped = client
            .stop(Kind::Pipeline, &found.name, &found.id)
            .await
            .expect("the stop's answer");
        assert!(stopped.ok, "{}", stopped.message);

        let mut state = found.state;
        for _ in 0..60 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let status = client.status().await.expect("the status page");
            state = status
                .runs
                .iter()
                .find(|r| r.id == found.id)
                .map(|r| r.state)
                .expect("the run stays listed");
            if state.ended() {
                break;
            }
        }
        assert!(state.ended(), "the run ended after the stop: {state:?}");
        let _ = exec.await;
    });
}

#[test]
fn a_wrong_password_and_a_missing_file_are_told_apart() {
    let Some(cfg) = config(false) else {
        eprintln!("HS_HOP is not set; skipped");
        return;
    };
    runtime().block_on(async {
        let wrong = Client::new(&config(true).expect("HS_HOP")).expect("client");
        assert_eq!(wrong.status().await.err(), Some(Failure::Unauthorised));

        let client = Client::new(&cfg).expect("client");
        let answer = client
            .exec(&request("transforms/no-such-file.hpl"))
            .await
            .expect("a failed run is an answer");
        assert!(!answer.ok);
        assert!(!answer.message.is_empty());
        assert!(!answer.message.contains(" at org."), "{}", answer.message);
    });
}
