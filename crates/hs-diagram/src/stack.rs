//! An architecture diagram of what runs together: a Compose file's
//! services, or whatever else can say its parts and what links them
//! (docs/tools/graphics.md, FEAT-0259).
//!
//! Only names, images, ports, networks and dependencies are read. A
//! service's `environment`, `command`, labels and secrets are never looked
//! at, so no value of theirs can end up in a picture.

use std::collections::HashMap;

use serde_norway::Value;

use crate::model::{DiagramDoc, DiagramKind, Edge, Group, Node, NodeKind};
use crate::validate::{MAX_EDGES, MAX_GROUPS};

/// The most parts drawn; a picture of more tells nobody anything.
pub const MAX_PARTS: usize = 200;
/// A Compose file larger than this is not one.
const MAX_YAML: usize = 4 * 1024 * 1024;
/// The longest line of a box.
const MAX_LINE: usize = 60;
/// Boxes side by side in a frame before the next row, at the least: a
/// frame of many gets about as many across as down.
const PER_ROW: usize = 5;
const GAP: f32 = 48.0;
/// Between two frames: each is drawn 18 px wider than its boxes, with its
/// name above.
const FRAME_GAP: f32 = 84.0;

/// One box.
#[derive(Debug, Clone, Default)]
pub struct Part {
    /// What a [`Link`] calls it; unique among the parts.
    pub key: String,
    pub name: String,
    pub kind: NodeKind,
    /// The lines under its name.
    pub lines: Vec<String>,
    /// The frame it stands in.
    pub frame: Option<String>,
}

/// An arrow, from the one that needs to the one that is needed.
#[derive(Debug, Clone, Default)]
pub struct Link {
    pub from: String,
    pub to: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Drawn {
    pub doc: DiagramDoc,
    /// Parts past [`MAX_PARTS`], which are not in it.
    pub left_out: usize,
}

/// The kind of box an image is drawn as, by the product's name in it.
pub fn kind_of(image: &str) -> NodeKind {
    // The last part, without its tag or digest: `ghcr.io/x/postgres:16`.
    let name = image.split('@').next().unwrap_or_default();
    let name = name.rsplit('/').next().unwrap_or_default();
    let name = name.split(':').next().unwrap_or_default().to_lowercase();
    let has = |of: &[&str]| of.iter().any(|w| name.contains(w));
    if has(&["exporter"]) {
        NodeKind::Backend
    } else if has(&[
        "postgres",
        "mysql",
        "mariadb",
        "mongo",
        "mssql",
        "oracle",
        "cassandra",
        "scylla",
        "couchdb",
        "clickhouse",
        "db2",
        "dynamodb",
        "elasticsearch",
        "opensearch",
    ]) {
        NodeKind::Database
    } else if has(&[
        "redis",
        "valkey",
        "memcached",
        "minio",
        "qdrant",
        "registry",
    ]) {
        NodeKind::Store
    } else if has(&[
        "rabbitmq",
        "kafka",
        "redpanda",
        "nats",
        "mosquitto",
        "activemq",
        "pulsar",
    ]) {
        NodeKind::Queue
    } else if has(&["nginx", "traefik", "caddy", "haproxy", "envoy", "httpd"]) {
        NodeKind::Frontend
    } else {
        NodeKind::Backend
    }
}

/// An image without its digest.
pub fn image_name(image: &str) -> String {
    image.split('@').next().unwrap_or_default().to_string()
}

fn cut(line: &str) -> String {
    match line.char_indices().nth(MAX_LINE) {
        Some((at, _)) => format!("{}…", &line[..at]),
        None => line.to_string(),
    }
}

/// The parts laid out: a frame beside the next, and in each the boxes that
/// need others above the ones they need.
pub fn draw(title: &str, mut parts: Vec<Part>, links: &[Link]) -> Drawn {
    let left_out = parts.len().saturating_sub(MAX_PARTS);
    parts.truncate(MAX_PARTS);
    let mut doc = DiagramDoc::new(DiagramKind::Architecture, title);
    doc.auto_layout = false;

    let at: HashMap<&str, usize> = parts
        .iter()
        .enumerate()
        .map(|(i, p)| (p.key.as_str(), i))
        .collect();
    let mut seen = std::collections::HashSet::new();
    let links: Vec<(usize, usize, &str)> = links
        .iter()
        .filter_map(|l| {
            let (from, to) = (*at.get(l.from.as_str())?, *at.get(l.to.as_str())?);
            (from != to && seen.insert((from, to))).then_some((from, to, l.label.as_str()))
        })
        .take(MAX_EDGES)
        .collect();

    // How far down each stands. A circle of dependencies stops at the last
    // round rather than going on.
    let mut depth = vec![0usize; parts.len()];
    for _ in 0..parts.len() {
        let mut moved = false;
        for (from, to, _) in &links {
            if depth[*to] <= depth[*from] && depth[*from] + 1 < parts.len() {
                depth[*to] = depth[*from] + 1;
                moved = true;
            }
        }
        if !moved {
            break;
        }
    }

    for (i, p) in parts.iter().enumerate() {
        let mut label = cut(&p.name);
        for line in &p.lines {
            label.push('\n');
            label.push_str(&cut(line));
        }
        let mut node = Node {
            id: format!("n{}", i + 1),
            label,
            kind: p.kind,
            ..Node::default()
        };
        let size = crate::layout::node_size(&node, &crate::text::approx_measure);
        (node.w, node.h) = (size.w, size.h);
        doc.nodes.push(node);
    }

    // The frames in the order they are first named, the parts with none last.
    let mut frames: Vec<Option<&str>> = Vec::new();
    for p in &parts {
        if p.frame.is_some() && !frames.contains(&p.frame.as_deref()) {
            frames.push(p.frame.as_deref());
        }
    }
    frames.push(None);
    let across = (frames.len() as f32).sqrt().ceil() as usize;
    let (mut x, mut y, mut tallest) = (0.0f32, 0.0f32, 0.0f32);
    for (f, frame) in frames.iter().enumerate() {
        if f > 0 && f % across == 0 {
            (x, y, tallest) = (0.0, y + tallest + FRAME_GAP, 0.0);
        }
        let mut inside: Vec<usize> = (0..parts.len())
            .filter(|i| parts[*i].frame.as_deref() == *frame)
            .collect();
        if inside.is_empty() {
            continue;
        }
        inside.sort_by_key(|i| depth[*i]);
        let per_row = PER_ROW.max((inside.len() as f32).sqrt().ceil() as usize);
        let (mut wide, mut down) = (0.0f32, 0.0f32);
        for level in inside.chunk_by(|a, b| depth[*a] == depth[*b]) {
            for row in level.chunks(per_row) {
                let (mut right, mut high) = (0.0f32, 0.0f32);
                for i in row {
                    let n = &mut doc.nodes[*i];
                    (n.x, n.y) = (x + right, y + down);
                    right += n.w + GAP;
                    high = high.max(n.h);
                }
                wide = wide.max(right - GAP);
                down += high + GAP;
            }
        }
        x += wide + FRAME_GAP;
        tallest = tallest.max(down - GAP);
        if let Some(name) = frame
            && doc.groups.len() < MAX_GROUPS
        {
            doc.groups.push(Group {
                id: format!("g{}", f + 1),
                label: cut(name),
                nodes: inside.iter().map(|i| doc.nodes[*i].id.clone()).collect(),
                style: Default::default(),
                label_placement: Default::default(),
                label_align: Default::default(),
            });
        }
    }

    for (i, (from, to, label)) in links.iter().enumerate() {
        doc.edges.push(Edge {
            id: format!("e{}", i + 1),
            from: doc.nodes[*from].id.clone(),
            to: doc.nodes[*to].id.clone(),
            label: cut(label),
            ..Edge::default()
        });
    }
    Drawn { doc, left_out }
}

/// `${NAME:-8080}` as its default and `${NAME}` as `?`: a file read on its
/// own does not say what its variables hold.
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find("${") {
        out.push_str(&rest[..at]);
        let Some(end) = rest[at..].find('}') else {
            break;
        };
        let inside = &rest[at + 2..at + end];
        match inside.split_once(":-").or_else(|| inside.split_once('-')) {
            Some((_, default)) if !default.contains('$') => out.push_str(default),
            _ => out.push('?'),
        }
        rest = &rest[at + end + 1..];
    }
    out + rest
}

fn text_of(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(plain(s)),
        Value::Number(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The names in a list of them, or the keys of a map: Compose takes either
/// for `networks` and `depends_on`.
fn names(v: Option<&Value>) -> Vec<String> {
    match v {
        Some(Value::Sequence(list)) => list.iter().filter_map(text_of).collect(),
        Some(Value::Mapping(map)) => map.keys().filter_map(text_of).collect(),
        _ => Vec::new(),
    }
}

/// A port of a service: `8080 → 80`, or `80` when it is not published.
fn port(v: &Value) -> Option<String> {
    let (published, target) = match v {
        Value::Mapping(m) => (
            m.get("published").and_then(text_of),
            text_of(m.get("target")?)?,
        ),
        v => {
            let text = text_of(v)?;
            let mut parts = text.rsplitn(3, ':').map(str::to_string);
            let target = parts.next()?;
            (parts.next(), target)
        }
    };
    // What is not the shape of a port is not drawn.
    let port = |t: &str| {
        !t.is_empty()
            && t.chars()
                .all(|c| c.is_ascii_alphanumeric() || "?-/".contains(c))
    };
    if !port(&target) {
        return None;
    }
    Some(match published.filter(|p| port(p)) {
        Some(p) => format!("{p} → {target}"),
        None => target,
    })
}

/// The diagram of a Compose file: a box for each service with its image and
/// ports, a frame for each network, an arrow for each `depends_on`.
///
/// A service on several networks stands in the frame of the first and names
/// the others.
pub fn compose(text: &str, name: &str) -> Result<Drawn, String> {
    if text.len() > MAX_YAML {
        return Err("the file is larger than a Compose file can be".into());
    }
    let mut file: Value = serde_norway::from_str(text).map_err(|e| e.to_string())?;
    // `<<: *base`, which Compose files are fond of.
    file.apply_merge().map_err(|e| e.to_string())?;
    let services = file
        .get("services")
        .and_then(Value::as_mapping)
        .filter(|m| !m.is_empty())
        .ok_or("the file has no services")?;
    let title = file.get("name").and_then(text_of);
    let mut parts = Vec::with_capacity(services.len());
    let mut links = Vec::new();
    for (key, service) in services {
        let Some(key) = text_of(key) else { continue };
        let image = service.get("image").and_then(text_of);
        let mut lines = Vec::new();
        match &image {
            Some(i) => lines.push(image_name(i)),
            None if service.get("build").is_some() => lines.push("build".into()),
            None => {}
        }
        let ports = service.get("ports").and_then(Value::as_sequence);
        let ports: Vec<String> = ports.into_iter().flatten().filter_map(port).collect();
        if !ports.is_empty() {
            lines.push(ports.join(", "));
        }
        let mut on = match service.get("network_mode").and_then(text_of) {
            Some(mode) => vec![mode],
            None => names(service.get("networks")),
        }
        .into_iter();
        let frame = on.next().unwrap_or_else(|| "default".into());
        let others: Vec<String> = on.collect();
        if !others.is_empty() {
            lines.push(format!("+ {}", others.join(", ")));
        }
        for needs in names(service.get("depends_on")) {
            links.push(Link {
                from: key.clone(),
                to: needs,
                label: String::new(),
            });
        }
        parts.push(Part {
            kind: kind_of(image.as_deref().unwrap_or(&key)),
            name: key.clone(),
            key,
            lines,
            frame: Some(frame),
        });
    }
    Ok(draw(title.as_deref().unwrap_or(name), parts, &links))
}

#[cfg(test)]
mod tests {
    use super::*;

    const SHOP: &str = r#"
name: shop
x-base: &base
  networks: [back]
  environment:
    SHARED: sharedvalue
services:
  web:
    image: nginx:1.27@sha256:0123456789abcdef
    ports: ["127.0.0.1:${WEB_PORT:-8080}:80", "443:443/tcp"]
    networks: [front, back]
    depends_on: [api]
  api:
    <<: *base
    build: .
    command: ["--token", "tok-in-command"]
    ports:
      - target: 9000
        published: "${API_PORT}"
    depends_on:
      db: {condition: service_healthy}
  db:
    <<: *base
    image: postgres:16
    environment:
      POSTGRES_PASSWORD: hunter2
    labels: ["note=label-value"]
networks: {front: {}, back: {}}
"#;

    fn label(d: &Drawn, name: &str) -> String {
        let n = d.doc.nodes.iter();
        n.map(|n| n.label.clone())
            .find(|l| l.lines().next() == Some(name))
            .unwrap()
    }

    #[test]
    fn a_compose_file_with_networks() {
        let d = compose(SHOP, "docker-compose").unwrap();
        assert_eq!((d.doc.title.as_str(), d.left_out), ("shop", 0));
        assert_eq!(
            label(&d, "web"),
            "web\nnginx:1.27\n8080 → 80, 443 → 443/tcp\n+ back"
        );
        assert_eq!(label(&d, "api"), "api\nbuild\n? → 9000");
        assert_eq!(label(&d, "db"), "db\npostgres:16");
        let frames: Vec<_> = (d.doc.groups.iter())
            .map(|g| (g.label.as_str(), g.nodes.len()))
            .collect();
        assert_eq!(frames, [("front", 1), ("back", 2)]);
        let arrows: Vec<_> = (d.doc.edges.iter())
            .map(|e| (e.from.as_str(), e.to.as_str()))
            .collect();
        assert_eq!(arrows, [("n1", "n2"), ("n2", "n3")]);
        assert_eq!(d.doc.nodes[2].kind, NodeKind::Database);
        assert!(crate::validate::is_valid(&crate::validate::validate(
            &d.doc
        )));
    }

    #[test]
    fn no_value_of_the_environment_is_drawn() {
        let json = crate::io::to_json(&compose(SHOP, "x").unwrap().doc);
        for value in [
            "hunter2",
            "sharedvalue",
            "tok-in-command",
            "label-value",
            "PASSWORD",
        ] {
            assert!(!json.contains(value), "{value}");
        }
    }

    #[test]
    fn no_box_lies_on_another_and_a_circle_ends() {
        let part = |i: usize| Part {
            key: format!("s{i}"),
            name: format!("service-{i}"),
            frame: (i % 3 != 0).then(|| format!("net{}", i % 3)),
            ..Default::default()
        };
        let link = |a: usize, b: usize| Link {
            from: format!("s{a}"),
            to: format!("s{b}"),
            ..Default::default()
        };
        let links = [link(1, 2), link(2, 1), link(4, 1), link(5, 99), link(7, 7)];
        let d = draw("many", (0..30).map(part).collect(), &links);
        assert_eq!(d.doc.edges.len(), 3);
        for (i, a) in d.doc.nodes.iter().enumerate() {
            for b in &d.doc.nodes[i + 1..] {
                let apart =
                    a.x + a.w <= b.x || b.x + b.w <= a.x || a.y + a.h <= b.y || b.y + b.h <= a.y;
                assert!(apart, "{} and {}", a.label, b.label);
            }
        }
        let d = draw("more", (0..MAX_PARTS + 5).map(part).collect(), &[]);
        assert_eq!((d.doc.nodes.len(), d.left_out), (MAX_PARTS, 5));
    }

    #[test]
    fn what_is_no_compose_file_says_so() {
        assert!(compose("a: 1", "x").unwrap_err().contains("services"));
        assert!(compose("services: {}", "x").is_err());
        assert!(compose("services: [", "x").is_err());
        assert!(compose("just text", "x").is_err());
    }
}
