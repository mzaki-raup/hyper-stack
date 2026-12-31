//! Which images run, by workload, for Compare Environments (docs/04,
//! FEAT-0233).

use std::collections::{BTreeMap, BTreeSet};

use hs_container::model::Container;
use hs_container::profile::ContainerFields;
use hs_core::Services;
use hs_core::compare::{Comparer, Item, Read, Reading};
use hs_core::connections::{ConnectionProfile, is_container_kind};

const SWARM_SERVICE: &str = "com.docker.swarm.service.name";

pub struct Images;

impl Comparer for Images {
    fn id(&self) -> &str {
        "containers"
    }

    fn handles(&self, kind: &str) -> bool {
        is_container_kind(kind)
    }

    fn read(&self, s: &Services, c: &ConnectionProfile) -> Result<Read, String> {
        let fields = ContainerFields::from_table(&c.fields);
        if c.kind == "k8s" {
            return Ok(Box::pin(async move {
                let client = hs_container::k8s::connect(&fields)
                    .await
                    .map_err(|e| e.to_string())?;
                let list = hs_container::k8s::workloads(&client, &fields.namespace)
                    .await
                    .map_err(|e| e.to_string())?;
                // One namespace is named after its environment more often
                // than not, so it is left out when it is the only one.
                let all = fields.namespace.is_empty();
                Ok(items(list.into_iter().map(|w| {
                    let name = if all {
                        format!("{}/{}/{}", w.namespace, w.kind, w.name)
                    } else {
                        format!("{}/{}", w.kind, w.name)
                    };
                    (name, w.images)
                })))
            }));
        }
        let engine = hs_container::Engine::new(&c.kind, fields);
        let handle = s.runtime.handle();
        Ok(Box::pin(async move {
            let list = handle
                .spawn_blocking(move || hs_container::run::containers(&engine))
                .await
                .map_err(|e| e.to_string())?
                .map_err(|e| e.to_string())?;
            Ok(items(
                list.into_iter().map(|c| (workload(&c), vec![c.image])),
            ))
        }))
    }
}

/// What a container is one of: its Compose or Swarm service, whose
/// containers have a number of their own, else itself.
fn workload(c: &Container) -> String {
    c.compose_service()
        .or_else(|| c.label(SWARM_SERVICE))
        .unwrap_or(&c.name)
        .to_string()
}

fn items(list: impl Iterator<Item = (String, Vec<String>)>) -> Reading {
    let mut by_name: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for (name, images) in list {
        by_name.entry(name).or_default().extend(images);
    }
    Reading {
        items: by_name
            .into_iter()
            .map(|(name, images)| Item {
                name,
                facts: vec![(
                    "container-col-image",
                    images.into_iter().collect::<Vec<_>>().join(", "),
                )],
            })
            .collect(),
        whole: true,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_services_containers_are_one_workload() {
        let of = |name: &str, image: &str, label: Option<(&str, &str)>| Container {
            name: name.into(),
            image: image.into(),
            labels: label
                .into_iter()
                .map(|(k, v)| (k.to_string(), v.to_string()))
                .collect(),
            ..Default::default()
        };
        let compose = Some(("com.docker.compose.service", "web"));
        let list = [
            of("shop-web-1", "web:2", compose),
            of("shop-web-2", "web:1", compose),
            of("shop_api.1.x7", "api:1", Some((SWARM_SERVICE, "shop_api"))),
            of("alone", "tool:1", None),
        ];
        let r = items(list.iter().map(|c| (workload(c), vec![c.image.clone()])));
        let got: Vec<_> = r
            .items
            .iter()
            .map(|i| (i.name.as_str(), i.facts[0].1.as_str()))
            .collect();
        assert_eq!(
            got,
            [
                ("alone", "tool:1"),
                ("shop_api", "api:1"),
                ("web", "web:1, web:2")
            ]
        );
    }
}
