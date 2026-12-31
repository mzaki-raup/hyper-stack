//! A Compose project or a namespace as a diagram, opened in Graphics
//! (docs/tools/graphics.md, FEAT-0259).

use hs_container::k8s::{self, Wiring};
use hs_container::{ContainerFields, Engine};
use hs_diagram::NodeKind;
use hs_diagram::stack::{self, Drawn, Link, Part};

/// What a worker leaves: the diagram, and the kinds the account may not
/// list.
pub type Result = std::result::Result<(Drawn, Vec<&'static str>), String>;
pub type Pending = std::sync::Arc<parking_lot::Mutex<Option<Result>>>;

/// The project's files as `compose config` renders them. The text holds the
/// environment with its values: it is read here and dropped.
pub fn project(engine: &Engine, name: &str, files: &[String]) -> Result {
    let inv = hs_container::compose::whole_config(engine, name, files);
    let text = hs_container::run::output(&inv, &engine.env()).map_err(|e| e.to_string())?;
    Ok((stack::compose(&text, name)?, Vec::new()))
}

pub async fn namespace(fields: &ContainerFields, ns: &str) -> Result {
    let client = k8s::connect(fields).await.map_err(|e| e.to_string())?;
    let w = k8s::wiring(&client, ns).await.map_err(|e| e.to_string())?;
    Ok((wiring(ns, &w), w.refused))
}

/// Ingresses over the services they send to, over the workloads those pick.
fn wiring(ns: &str, w: &Wiring) -> Drawn {
    let mut parts = Vec::new();
    let mut links = Vec::new();
    for i in &w.ingresses {
        let key = format!("ingress/{}", i.name);
        let mut lines = vec!["Ingress".to_string()];
        lines.extend(i.hosts.iter().cloned());
        for (path, to) in &i.paths {
            links.push(Link {
                from: key.clone(),
                to: format!("service/{to}"),
                label: path.clone(),
            });
        }
        parts.push(Part {
            key,
            name: i.name.clone(),
            kind: NodeKind::Frontend,
            lines,
            frame: None,
        });
    }
    for s in &w.services {
        let key = format!("service/{}", s.name);
        for to in w.workloads.iter().filter(|x| s.picks(x)) {
            links.push(Link {
                from: key.clone(),
                to: format!("{}/{}", to.kind, to.name),
                label: String::new(),
            });
        }
        parts.push(Part {
            key,
            name: s.name.clone(),
            kind: NodeKind::RoundedRectangle,
            lines: vec!["Service".into(), s.ports.clone()],
            frame: None,
        });
    }
    for x in &w.workloads {
        let mut lines = vec![x.kind.to_string()];
        lines.extend(x.images.iter().map(|i| stack::image_name(i)));
        parts.push(Part {
            key: format!("{}/{}", x.kind, x.name),
            name: x.name.clone(),
            kind: stack::kind_of(x.images.last().map_or("", String::as_str)),
            lines,
            frame: None,
        });
    }
    for p in &mut parts {
        p.lines.retain(|l| !l.is_empty());
    }
    stack::draw(ns, parts, &links)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_container::k8s::{WiredIngress, WiredService, WiredWorkload};

    fn labels(of: &[(&str, &str)]) -> std::collections::BTreeMap<String, String> {
        of.iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect()
    }

    #[test]
    fn an_ingress_leads_to_its_service_and_that_to_its_workload() {
        let w = Wiring {
            workloads: vec![
                WiredWorkload {
                    kind: "Deployment",
                    name: "web".into(),
                    images: vec!["nginx:1.27@sha256:00".into()],
                    labels: labels(&[("app", "web"), ("tier", "front")]),
                },
                WiredWorkload {
                    kind: "StatefulSet",
                    name: "db".into(),
                    images: vec!["postgres:16".into()],
                    labels: labels(&[("app", "db")]),
                },
            ],
            services: vec![
                WiredService {
                    name: "web".into(),
                    ports: "80/TCP".into(),
                    selector: labels(&[("app", "web")]),
                },
                // One without a selector sends to nothing we can name.
                WiredService {
                    name: "outside".into(),
                    ..Default::default()
                },
            ],
            ingresses: vec![WiredIngress {
                name: "shop".into(),
                hosts: vec!["shop.example".into()],
                paths: vec![("/".into(), "web".into()), ("/x".into(), "gone".into())],
            }],
            refused: Vec::new(),
        };
        let d = wiring("shop", &w);
        let said: Vec<_> = d.doc.nodes.iter().map(|n| n.label.as_str()).collect();
        assert_eq!(
            said,
            [
                "shop\nIngress\nshop.example",
                "web\nService\n80/TCP",
                "outside\nService",
                "web\nDeployment\nnginx:1.27",
                "db\nStatefulSet\npostgres:16",
            ]
        );
        let arrows: Vec<_> = (d.doc.edges.iter())
            .map(|e| (e.from.as_str(), e.to.as_str(), e.label.as_str()))
            .collect();
        assert_eq!(arrows, [("n1", "n2", "/"), ("n2", "n4", "")]);
        assert_eq!(d.doc.nodes[4].kind, NodeKind::Database);
        // Each stands under the one that sends to it.
        assert!(d.doc.nodes[0].y < d.doc.nodes[1].y && d.doc.nodes[1].y < d.doc.nodes[3].y);
    }
}
