//! Restart steps of a runbook (docs/tools/scratchpad.md §7): a container
//! by name, or a cluster's workload as `Deployment/web`.

use hs_container::profile::ContainerFields;
use hs_core::Services;
use hs_core::connections::{ConnectionProfile, is_cluster_kind, is_container_kind};
use hs_core::runbook::{Answer, Ready, Runner, Step};

use crate::{cluster, docker};

pub struct Restart;

impl Runner for Restart {
    fn langs(&self) -> &'static [&'static str] {
        &["restart"]
    }

    fn handles(&self, kind: &str) -> bool {
        is_container_kind(kind)
    }

    fn ready(
        &self,
        s: &Services,
        step: &Step,
        on: Option<&ConnectionProfile>,
    ) -> Result<Ready, String> {
        let c = on.ok_or_else(|| s.t("container-assistant-no-host"))?;
        let envs = s.environments.read();
        let what = envs
            .substitute(step.code.trim(), c.environment.as_deref(), &[])
            .map_err(|m| {
                s.i18n
                    .t_args("runbook-missing-vars", &[("names", &m.join(", "))])
            })?;
        drop(envs);
        let fields = ContainerFields::from_table(&c.fields);
        let target = match is_cluster_kind(&c.kind) {
            true => workload(&what, &fields.namespace),
            false => plain(&what).then(|| cluster::Target {
                kind: String::new(),
                namespace: String::new(),
                name: what.clone(),
            }),
        }
        .ok_or_else(|| s.i18n.t_args("runbook-restart-what", &[("name", &what)]))?;
        let audit = s.audit_scope("containers", &c.id);
        if let Some(refusal) = docker::guard(s, c) {
            let why = docker::refusal_text(s, &refusal);
            audit.refused("restart", &what, "", &why);
            return Err(why);
        }
        let engine = hs_container::Engine::new(&c.kind, fields.clone());
        let handle = s.runtime.handle().clone();
        let done = s.i18n.t_args("runbook-restarted", &[("name", &what)]);
        Ok(Ready {
            ask: Some(format!("restart {what}")),
            // The engine's own command, which ends by itself.
            stops: false,
            run: Box::new(move |_| {
                Box::pin(async move {
                    let did = if target.kind.is_empty() {
                        handle
                            .spawn_blocking(move || {
                                hs_container::run::act(
                                    &engine,
                                    hs_container::Verb::Restart,
                                    &target.name,
                                )
                            })
                            .await
                            .map_err(|e| e.to_string())
                            .and_then(|r| r.map_err(|e| e.to_string()))
                    } else {
                        cluster::act(&fields, &target, cluster::Verb::Restart)
                            .await
                            .map(|_| ())
                    };
                    audit.through("restart", &what, "", did)?;
                    Ok(Answer {
                        summary: done,
                        ..Default::default()
                    })
                })
            }),
        })
    }
}

/// A name an engine gives: never one its command could take as an option.
fn plain(name: &str) -> bool {
    name.starts_with(|c: char| c.is_ascii_alphanumeric())
        && name
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '-'))
}

/// `Kind/name`, or `namespace/Kind/name`; without one it is the
/// connection's own.
fn workload(what: &str, namespace: &str) -> Option<cluster::Target> {
    let parts: Vec<&str> = what.split('/').collect();
    let (ns, kind, name) = match parts[..] {
        [kind, name] => (namespace, kind, name),
        [ns, kind, name] => (ns, kind, name),
        _ => return None,
    };
    let good = plain(ns) && plain(name) && cluster::Verb::Restart.applies_to(kind);
    good.then(|| cluster::Target {
        kind: kind.into(),
        namespace: ns.into(),
        name: name.into(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_name_is_restarted() {
        assert!(plain("shop-web-1"));
        for bad in ["", "-f", "--help", "a b", "a;b", "a\nb", "$(x)", "../x"] {
            assert!(!plain(bad), "{bad}");
        }
        let w = |t: &str, ns: &str| workload(t, ns).map(|t| (t.namespace, t.kind, t.name));
        let of = |a: &str, b: &str, c: &str| Some((a.into(), b.into(), c.into()));
        assert_eq!(w("Deployment/web", "shop"), of("shop", "Deployment", "web"));
        assert_eq!(
            w("blue/StatefulSet/db", ""),
            of("blue", "StatefulSet", "db")
        );
        // Every namespace is not one, and a node or a pod has no restart.
        assert_eq!(w("Deployment/web", ""), None);
        assert_eq!(w("Pod/web", "shop"), None);
        assert_eq!(w("web", "shop"), None);
    }
}
