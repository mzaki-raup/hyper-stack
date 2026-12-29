//! The builds a server started, for the incident timeline (docs/04,
//! FEAT-0235).

use hs_core::Services;
use hs_core::connections::{ConnectionProfile, is_automation_kind};
use hs_core::i18n::I18n;
use hs_core::search::Jump;
use hs_core::timeline::{
    Found, Goto, Mark, Place, Read, Source, Weight, Window, at_ms, connections,
};
use hs_core::tool::OpenRequest;

use crate::driver::{self, Job, Run, RunState};
use crate::profile::{AutomationFields, ConnectConfig};

/// Jobs whose runs are asked for, each being a request of its own.
const JOBS: usize = 40;

pub struct Builds;

impl Source for Builds {
    fn id(&self) -> &str {
        "automation"
    }

    fn label_key(&self) -> &str {
        "timeline-builds"
    }

    fn places(&self, s: &Services, w: Window) -> Vec<Place> {
        connections(s, is_automation_kind)
            .into_iter()
            .map(|c| Place {
                name: c.name.clone(),
                signs_in: true,
                read: config(s, &c).map(|cfg| {
                    let i18n = s.i18n.clone();
                    let read: Read = Box::pin(async move { builds(&cfg, &c, w, &i18n).await });
                    read
                }),
            })
            .collect()
    }
}

/// Read-only, whatever the connection allows.
fn config(s: &Services, c: &ConnectionProfile) -> Result<ConnectConfig, String> {
    let envs = s.environments.read().clone();
    let own = c.environment.clone();
    let lookup = move |v: &str| envs.substitute(v, own.as_deref(), &[]);
    AutomationFields::from_table(&c.kind, &c.fields)
        .resolve(&c.kind, true, s.secrets.as_ref(), &lookup)
        .map_err(|e| e.to_string())
}

async fn builds(
    cfg: &ConnectConfig,
    c: &ConnectionProfile,
    w: Window,
    i18n: &I18n,
) -> Result<Found, String> {
    let mut server = driver::connect(cfg).await?;
    // A job whose last run was before the window has none in it.
    let mut jobs: Vec<Job> = server.jobs().await?.jobs;
    let started = |r: &Run| r.started_ms.and_then(at_ms);
    jobs.retain(|j| {
        let last = j.last.as_ref().and_then(started);
        last.is_none_or(|t| t >= w.from)
    });
    jobs.sort_by_key(|j| std::cmp::Reverse(j.last.as_ref().and_then(|r| r.started_ms)));
    let mut whole = jobs.len() <= JOBS;
    let mut marks = Vec::new();
    for job in jobs.iter().take(JOBS) {
        let runs = server.runs(job).await?;
        // A full page whose oldest run is inside the window has more.
        let oldest = runs.iter().filter_map(started).min();
        whole &= runs.len() < driver::MAX_RUNS || oldest.is_none_or(|t| t < w.from);
        marks.extend(runs.iter().filter_map(|r| {
            let at = started(r).filter(|t| w.holds(*t))?;
            Some(mark(c, job, r, at, i18n))
        }));
    }
    Ok(Found { marks, whole })
}

fn mark(
    c: &ConnectionProfile,
    job: &Job,
    r: &Run,
    at: chrono::DateTime<chrono::Utc>,
    i18n: &I18n,
) -> Mark {
    let state = i18n.t(r.state.key());
    let took = r.duration_ms.map(|ms| format!("{} s", ms / 1000));
    let detail = [
        c.name.as_str(),
        &r.reference,
        &r.who,
        took.as_deref().unwrap_or(""),
    ];
    Mark {
        at,
        weight: match r.state {
            RunState::Failure => Weight::Error,
            RunState::Unstable | RunState::Cancelled => Weight::Warning,
            _ => Weight::Info,
        },
        title: format!("{} {} {state}", job.name, r.number),
        detail: detail
            .into_iter()
            .filter(|t| !t.is_empty())
            .collect::<Vec<_>>()
            .join(" · "),
        goto: Goto::Tool(Jump {
            tool: "automation".into(),
            request: OpenRequest::Connection { id: c.id.clone() },
        }),
    }
}
