use super::*;
use crate::guarded::tests_support::{Fake, Known};
use crate::provider::{ClientRoles, RoleMappings};

fn role(id: &str, composite: bool) -> Role {
    Role {
        id: id.into(),
        name: id.to_uppercase(),
        composite,
        client_role: id.starts_with("c-"),
        container_id: "client-1".into(),
        ..Default::default()
    }
}

fn group(id: &str, path: &str, parent: Option<&str>) -> Group {
    Group {
        id: id.into(),
        path: path.into(),
        parent_id: parent.map(String::from),
        ..Default::default()
    }
}

fn realm_roles(roles: &[Role]) -> RoleMappings {
    RoleMappings {
        realm: roles.to_vec(),
        ..Default::default()
    }
}

/// Ana is in `/staff/ops`. `lead` is assigned to her and to `/staff`;
/// `lead` holds `writer`, which holds the client role `c-read` and, in a
/// circle, `lead`. `/staff/ops` has `c-read` itself.
fn realm() -> Known {
    let ops = group("ops", "/staff/ops", Some("staff"));
    Known {
        // As a server before 23 lists it: without its parent.
        member_of: vec![group("ops", "/staff/ops", None)],
        groups: vec![ops, group("staff", "/staff", None)],
        mappings: [
            ("ana".to_string(), realm_roles(&[role("lead", true)])),
            ("staff".to_string(), realm_roles(&[role("lead", true)])),
            (
                "ops".to_string(),
                RoleMappings {
                    clients: vec![ClientRoles {
                        id: "client-1".into(),
                        client: "shop-api".into(),
                        roles: vec![role("c-read", false)],
                    }],
                    ..Default::default()
                },
            ),
        ]
        .into(),
        parts: [
            ("lead".to_string(), vec![role("writer", true)]),
            (
                "writer".to_string(),
                vec![role("c-read", false), role("lead", true)],
            ),
        ]
        .into(),
        refuses: Vec::new(),
    }
}

async fn grants(known: Known) -> (Grants, Vec<&'static str>) {
    let fake = Fake {
        known,
        ..Default::default()
    };
    let g = read(&fake, "shop", "ana", &|| false).await.unwrap();
    let hits = fake.hits.lock().clone();
    (g, hits)
}

fn told(g: &Grants, id: &str) -> Vec<String> {
    paths(g, id)
        .0
        .iter()
        .map(|p| {
            let from = match &p.source {
                Source::User => "user".to_string(),
                Source::Group { path, member } => format!("{path} {member}"),
            };
            let roles: Vec<_> = p.roles.iter().map(|r| g.name(r)).collect();
            format!("{from}: {}", roles.join(" > "))
        })
        .collect()
}

#[tokio::test]
async fn every_way_is_told_the_shortest_first() {
    let (g, hits) = grants(realm()).await;
    assert_eq!(
        told(&g, "c-read"),
        [
            "/staff/ops true: shop-api: C-READ",
            "user: LEAD > WRITER > shop-api: C-READ",
            "/staff false: LEAD > WRITER > shop-api: C-READ",
        ]
    );
    assert_eq!(told(&g, "lead"), ["user: LEAD", "/staff false: LEAD"]);
    assert!(told(&g, "nobody-has-this").is_empty());
    assert!(!g.cut && g.refused == 0);
    // Each composite is read once, however many ways lead through it.
    assert_eq!(hits.iter().filter(|h| **h == "role_composites").count(), 2);
}

#[tokio::test]
async fn what_the_account_may_not_read_is_said_and_the_rest_still_told() {
    let mut known = realm();
    known.refuses = vec!["staff"];
    let (g, _) = grants(known).await;
    assert_eq!(g.refused, 1);
    assert_eq!(told(&g, "lead"), ["user: LEAD"]);
}

#[tokio::test]
async fn a_failure_and_a_cancel_end_the_reading() {
    let broken = Fake {
        fail: true,
        ..Default::default()
    };
    assert!(read(&broken, "shop", "ana", &|| false).await.is_err());
    let fake = Fake {
        known: realm(),
        ..Default::default()
    };
    assert!(read(&fake, "shop", "ana", &|| true).await.is_err());
    assert!(fake.hits.lock().is_empty());
}

#[tokio::test]
async fn a_realm_of_endless_composites_is_cut_and_says_so() {
    let mut known = realm();
    for i in 0..MOST_READS + 50 {
        known
            .parts
            .insert(format!("r{i}"), vec![role(&format!("r{}", i + 1), true)]);
    }
    known
        .mappings
        .insert("ana".into(), realm_roles(&[role("r0", true)]));
    let (g, hits) = grants(known).await;
    assert!(g.cut);
    assert!(hits.len() <= MOST_READS, "{}", hits.len());
}

#[test]
fn composites_that_hold_each_other_many_times_do_not_hang() {
    // Twelve layers of four roles, each holding all of the next layer.
    let id = |l: usize, n: usize| format!("{l}-{n}");
    let mut g = Grants {
        sources: vec![(Source::User, id(0, 0))],
        ..Default::default()
    };
    for l in 0..12 {
        for n in 0..4 {
            g.parts
                .insert(id(l, n), (0..4).map(|m| id(l + 1, m)).collect());
        }
    }
    let started = std::time::Instant::now();
    let (found, more) = paths(&g, &id(3, 0));
    assert_eq!((found.len(), more), (16, false));
    let (_, more) = paths(&g, &id(12, 0));
    assert!(more);
    assert!(started.elapsed().as_secs() < 5);
}
