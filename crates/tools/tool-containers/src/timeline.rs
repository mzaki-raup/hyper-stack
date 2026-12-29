//! What pods and containers went through, for the incident timeline
//! (docs/04, FEAT-0235).

use hs_container::k8s::{self, EventRow};
use hs_container::model::ContainerEvent;
use hs_container::profile::ContainerFields;
use hs_core::Services;
use hs_core::connections::is_container_kind;
use hs_core::search::Jump;
use hs_core::timeline::{
    Found, Goto, Mark, Place, Read, Source, Weight, Window, at_ms, connections, now,
};
use hs_core::tool::OpenRequest;

pub struct Events;

impl Source for Events {
    fn id(&self) -> &str {
        "containers"
    }

    fn label_key(&self) -> &str {
        "timeline-containers"
    }

    fn places(&self, s: &Services, w: Window) -> Vec<Place> {
        connections(s, is_container_kind)
            .into_iter()
            .map(|c| {
                let fields = ContainerFields::from_table(&c.fields);
                let goto = Goto::Tool(Jump {
                    tool: "containers".into(),
                    request: OpenRequest::Connection { id: c.id.clone() },
                });
                let name = c.name.clone();
                let read: Read = if c.kind == "k8s" {
                    Box::pin(async move {
                        let client = k8s::connect(&fields).await.map_err(|e| e.to_string())?;
                        let list = k8s::events(&client, &fields.namespace)
                            .await
                            .map_err(|e| e.to_string())?;
                        Ok(found(list.iter().filter_map(|e| pod(e, &name, &goto))))
                    })
                } else {
                    let engine = hs_container::Engine::new(&c.kind, fields);
                    let handle = s.runtime.handle();
                    Box::pin(async move {
                        // An engine waits for a `--until` still to come.
                        let to = w.to.min(now()).timestamp();
                        let from = w.from.timestamp().min(to);
                        let list = handle
                            .spawn_blocking(move || {
                                hs_container::run::container_events(&engine, from, to)
                            })
                            .await
                            .map_err(|e| e.to_string())?
                            .map_err(|e| e.to_string())?;
                        Ok(found(
                            list.iter().filter_map(|e| container(e, &name, &goto)),
                        ))
                    })
                };
                Place {
                    name: c.name,
                    signs_in: true,
                    read: Ok(read),
                }
            })
            .collect()
    }
}

fn found(marks: impl Iterator<Item = Mark>) -> Found {
    Found {
        marks: marks.collect(),
        whole: true,
    }
}

fn pod(e: &EventRow, server: &str, goto: &Goto) -> Option<Mark> {
    let times = if e.count > 1 {
        format!(" ×{}", e.count)
    } else {
        String::new()
    };
    Some(Mark {
        at: at_ms(e.at? * 1000)?,
        weight: if e.warning {
            Weight::Warning
        } else {
            Weight::Info
        },
        title: format!("{} {}{times}", e.object, e.reason),
        detail: format!("{server} · {}", e.message),
        goto: goto.clone(),
    })
}

/// Starts and ends; a health check or an exec is not something that
/// happened to a container.
fn container(e: &ContainerEvent, server: &str, goto: &Goto) -> Option<Mark> {
    let failed = e.exit_code.is_some_and(|c| c != 0);
    let weight = match e.action.as_str() {
        "oom" => Weight::Error,
        "die" if failed => Weight::Error,
        "restart" => Weight::Warning,
        "die" | "start" => Weight::Info,
        _ => return None,
    };
    let code = e
        .exit_code
        .map(|c| format!(" (exit {c})"))
        .unwrap_or_default();
    Some(Mark {
        at: at_ms(e.at_ms)?,
        weight,
        title: format!("{} {}{code}", e.name, e.action),
        detail: format!("{server} · {}", e.image),
        goto: goto.clone(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_containers_end_weighs_what_its_exit_code_says() {
        let of = |action: &str, exit_code| {
            let e = ContainerEvent {
                at_ms: 1_766_999_000_000,
                action: action.into(),
                name: "web".into(),
                exit_code,
                ..Default::default()
            };
            container(&e, "dev", &Goto::AuditLog).map(|m| (m.title, m.weight))
        };
        let is = |title: &str, w| Some((title.to_string(), w));
        assert_eq!(
            of("die", Some(137)),
            is("web die (exit 137)", Weight::Error)
        );
        assert_eq!(of("die", Some(0)), is("web die (exit 0)", Weight::Info));
        assert_eq!(of("oom", None), is("web oom", Weight::Error));
        assert_eq!(of("start", None), is("web start", Weight::Info));
        assert_eq!(of("exec_start: ls", None), None);
        assert_eq!(of("health_status: healthy", None), None);
    }
}
