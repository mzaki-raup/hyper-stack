//! A query plan as a tree (docs/tools/nosql.md, *Explain*): MongoDB's
//! `explain("executionStats")` and CouchDB's `_explain` both become a
//! [`Plan`] - what the server read, by which index, and the steps it took -
//! so the pane draws one tree for either.

use serde_json::Value;

use crate::store::StoreKind;

/// How the server finds the documents.
#[derive(Debug, Clone, PartialEq)]
pub enum Access {
    /// By these indexes, in the order the plan names them.
    Index(Vec<String>),
    /// Every document is read, by at least one part of the plan.
    FullScan,
    /// The plan says neither (a collection that is not there).
    Unknown,
}

/// One step of the plan, over the steps that feed it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Node {
    /// The server's own word: `COLLSCAN`, `IXSCAN`, `_all_docs`.
    pub stage: String,
    /// What the step works on, where it has a name: an index.
    pub on: String,
    /// The figures the server counted at this step.
    pub returned: Option<u64>,
    pub docs: Option<u64>,
    pub keys: Option<u64>,
    pub ms: Option<u64>,
    /// Smaller facts, in the server's words: filter, key pattern, bounds.
    pub detail: Vec<(String, String)>,
    pub children: Vec<Node>,
}

/// An index the server looked at and left, with its reasons.
#[derive(Debug, Clone, PartialEq)]
pub struct Unused {
    pub name: String,
    pub reasons: Vec<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    pub access: Access,
    pub returned: Option<u64>,
    pub docs: Option<u64>,
    pub keys: Option<u64>,
    pub ms: Option<u64>,
    pub root: Node,
    pub unused: Vec<Unused>,
}

/// The plan in a server's reply; `None` for a shape this does not know, so
/// the pane shows the JSON alone.
pub fn read(kind: StoreKind, v: &Value) -> Option<Plan> {
    match kind {
        StoreKind::Mongo => mongo(v),
        StoreKind::Couch => couch(v),
        _ => None,
    }
}

fn mongo(v: &Value) -> Option<Plan> {
    let stats = v.get("executionStats");
    let winning = v.pointer("/queryPlanner/winningPlan")?;
    // The slot-based engine reports its own low-level stages; the plan in
    // the words everyone knows is beside them, without figures.
    let slots = winning.get("queryPlan");
    let ran = stats.and_then(|s| s.get("executionStages"));
    let root = match (slots, ran) {
        (Some(plan), _) => mongo_node(plan),
        (None, Some(ran)) if ran.get("stage").is_some() => mongo_node(ran),
        _ => mongo_node(winning),
    };
    let figure = |name: &str| stats.and_then(|s| s.get(name)).and_then(Value::as_u64);
    Some(Plan {
        access: mongo_access(&root),
        returned: figure("nReturned"),
        docs: figure("totalDocsExamined"),
        keys: figure("totalKeysExamined"),
        ms: figure("executionTimeMillis"),
        root,
        unused: Vec::new(),
    })
}

fn mongo_node(v: &Value) -> Node {
    let text = |k: &str| v.get(k).and_then(Value::as_str).unwrap_or_default();
    let count = |k: &str| v.get(k).and_then(Value::as_u64);
    let mut children: Vec<Node> = ["inputStage", "outerStage", "innerStage"]
        .iter()
        .filter_map(|k| v.get(*k))
        .map(mongo_node)
        .collect();
    if let Some(list) = v.get("inputStages").and_then(Value::as_array) {
        children.extend(list.iter().map(mongo_node));
    }
    // A sharded cluster: one plan a shard, under the shard's name.
    if let Some(shards) = v.get("shards").and_then(Value::as_array) {
        children.extend(shards.iter().map(|s| {
            let plan = s.get("executionStages").or_else(|| s.get("winningPlan"));
            Node {
                stage: "SHARD".into(),
                on: s
                    .get("shardName")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .into(),
                children: plan
                    .map(|p| mongo_node(p.get("queryPlan").unwrap_or(p)))
                    .into_iter()
                    .collect(),
                ..Default::default()
            }
        }));
    }
    let detail = [
        "filter",
        "keyPattern",
        "indexBounds",
        "sortPattern",
        "transformBy",
        "limitAmount",
        "skipAmount",
        "usedDisk",
    ]
    .iter()
    .filter_map(|k| v.get(*k).map(|x| (k.to_string(), x.to_string())))
    .collect();
    let stage = text("stage").to_string();
    let on = match text("indexName") {
        // `_id` looked up directly, by the index every collection has.
        "" if stage == "IDHACK" => "_id_",
        name => name,
    }
    .to_string();
    Node {
        on,
        returned: count("nReturned"),
        docs: count("docsExamined"),
        keys: count("keysExamined"),
        ms: count("executionTimeMillisEstimate"),
        detail,
        children,
        stage,
    }
}

fn mongo_access(root: &Node) -> Access {
    let mut indexes = Vec::new();
    let mut scan = false;
    walk(root, &mut |n| {
        // A clustered collection's own order, read from end to end.
        scan |= n.stage == "COLLSCAN";
        if n.stage != "SHARD" && !n.on.is_empty() && !indexes.contains(&n.on) {
            indexes.push(n.on.clone());
        }
    });
    if scan {
        Access::FullScan
    } else if indexes.is_empty() {
        Access::Unknown
    } else {
        Access::Index(indexes)
    }
}

fn walk(n: &Node, f: &mut impl FnMut(&Node)) {
    f(n);
    for c in &n.children {
        walk(c, f);
    }
}

fn couch(v: &Value) -> Option<Plan> {
    let index = v.get("index")?;
    let name = index.get("name")?.as_str()?.to_string();
    let fact = |label: &str, at: &str| {
        v.pointer(at)
            .filter(|x| !x.is_null())
            .map(|x| (label.to_string(), x.to_string()))
    };
    let special = index.get("type").and_then(Value::as_str) == Some("special");
    // `_all_docs` is every document unless the selector gives `_id` a range.
    let ranged = v
        .pointer("/mrargs/start_key")
        .is_some_and(|k| !k.is_null() && k.as_array().is_none_or(|a| !a.is_empty()));
    let access = if special && !ranged {
        Access::FullScan
    } else {
        Access::Index(vec![name.clone()])
    };
    let read = Node {
        stage: if special { "_all_docs" } else { "index" }.into(),
        on: if special { String::new() } else { name },
        detail: [
            fact("fields", "/index/def/fields"),
            fact("start_key", "/mrargs/start_key"),
            fact("end_key", "/mrargs/end_key"),
            fact("covering", "/covering"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        ..Default::default()
    };
    let root = Node {
        stage: "selector".into(),
        detail: [
            fact("selector", "/selector"),
            fact("limit", "/limit"),
            fact("skip", "/skip"),
        ]
        .into_iter()
        .flatten()
        .collect(),
        children: vec![read],
        ..Default::default()
    };
    let unused = v
        .get("index_candidates")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|c| {
            Some(Unused {
                name: c.pointer("/index/name")?.as_str()?.to_string(),
                reasons: c
                    .pointer("/analysis/reasons")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                    .filter_map(|r| r.get("name")?.as_str().map(str::to_string))
                    .collect(),
            })
        })
        .collect();
    Some(Plan {
        access,
        returned: None,
        docs: None,
        keys: None,
        ms: None,
        root,
        unused,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Recorded from MongoDB 7.0 and CouchDB 3.5 on 2026-12-27.
    fn fixture(name: &str) -> Value {
        let text = match name {
            "scan" => include_str!("../tests/fixtures/plan-mongo-scan.json"),
            "index" => include_str!("../tests/fixtures/plan-mongo-index.json"),
            "or" => include_str!("../tests/fixtures/plan-mongo-or.json"),
            "couch-scan" => include_str!("../tests/fixtures/plan-couch-scan.json"),
            "couch-index" => include_str!("../tests/fixtures/plan-couch-index.json"),
            "couch-id" => include_str!("../tests/fixtures/plan-couch-id.json"),
            other => panic!("no fixture {other}"),
        };
        serde_json::from_str(text).expect("fixture")
    }

    #[test]
    fn a_mongo_scan_is_said_with_its_figures() {
        let p = read(StoreKind::Mongo, &fixture("scan")).expect("plan");
        assert_eq!(p.access, Access::FullScan);
        assert_eq!(
            (p.returned, p.docs, p.keys),
            (Some(5), Some(5), Some(0)),
            "{p:?}"
        );
        assert!(p.ms.is_some());
        assert_eq!(p.root.stage, "SORT");
        let scan = &p.root.children[0];
        assert_eq!((scan.stage.as_str(), scan.docs), ("COLLSCAN", Some(5)));
        assert!(
            scan.detail
                .iter()
                .any(|(k, v)| k == "filter" && v.contains("price"))
        );
    }

    #[test]
    fn a_mongo_index_is_named() {
        let p = read(StoreKind::Mongo, &fixture("index")).expect("plan");
        assert_eq!(p.access, Access::Index(vec!["sku_1".into()]));
        let fetch = &p.root.children[0];
        assert_eq!(fetch.stage, "FETCH");
        assert_eq!(fetch.children[0].on, "sku_1");
    }

    #[test]
    fn one_scanned_branch_makes_it_a_scan() {
        let p = read(StoreKind::Mongo, &fixture("or")).expect("plan");
        assert_eq!(p.access, Access::FullScan);
        // The same when an index serves the other branch.
        let both = serde_json::json!({"queryPlanner": {"winningPlan": {
            "stage": "SUBPLAN", "inputStages": [
                {"stage": "IXSCAN", "indexName": "a_1"}, {"stage": "COLLSCAN"}]}}});
        let p = read(StoreKind::Mongo, &both).expect("plan");
        assert_eq!(p.access, Access::FullScan);
        assert_eq!(p.root.children.len(), 2);
        assert_eq!(p.docs, None, "no figures were counted");
    }

    #[test]
    fn the_slot_engine_shards_and_id_lookups_are_read() {
        let slots = serde_json::json!({
            "queryPlanner": {"winningPlan": {"queryPlan": {"stage": "FETCH",
                "inputStage": {"stage": "IXSCAN", "indexName": "a_1"}}, "slotBasedPlan": {}}},
            "executionStats": {"nReturned": 2, "totalDocsExamined": 2,
                "executionStages": {"stage": "nlj"}}});
        let p = read(StoreKind::Mongo, &slots).expect("plan");
        assert_eq!(p.root.stage, "FETCH");
        assert_eq!(p.access, Access::Index(vec!["a_1".into()]));
        assert_eq!(p.docs, Some(2));

        let sharded = serde_json::json!({"queryPlanner": {"winningPlan": {
            "stage": "SHARD_MERGE", "shards": [
                {"shardName": "rs0", "winningPlan": {"stage": "COLLSCAN"}},
                {"shardName": "rs1", "winningPlan": {"stage": "EOF"}}]}}});
        let p = read(StoreKind::Mongo, &sharded).expect("plan");
        assert_eq!(p.access, Access::FullScan);
        assert_eq!(p.root.children[0].on, "rs0");

        let id = serde_json::json!({"queryPlanner": {"winningPlan": {"stage": "IDHACK"}}});
        let p = read(StoreKind::Mongo, &id).expect("plan");
        assert_eq!(p.access, Access::Index(vec!["_id_".into()]));

        let none = serde_json::json!({"queryPlanner": {"winningPlan": {"stage": "EOF"}}});
        let p = read(StoreKind::Mongo, &none).expect("plan");
        assert_eq!(p.access, Access::Unknown);
    }

    #[test]
    fn a_couch_plan_says_which_index_and_which_were_left() {
        let p = read(StoreKind::Couch, &fixture("couch-scan")).expect("plan");
        assert_eq!(p.access, Access::FullScan);
        assert_eq!(p.root.children[0].stage, "_all_docs");
        assert_eq!(p.unused.len(), 1);
        assert_eq!(p.unused[0].reasons, ["field_mismatch"]);

        let p = read(StoreKind::Couch, &fixture("couch-index")).expect("plan");
        assert_eq!(p.access, Access::Index(vec!["plan_status".into()]));
        assert_eq!(p.root.children[0].on, "plan_status");

        // `_all_docs` over a range of ids reads that range, not everything.
        let p = read(StoreKind::Couch, &fixture("couch-id")).expect("plan");
        assert_eq!(p.access, Access::Index(vec!["_all_docs".into()]));
    }

    #[test]
    fn a_reply_of_another_shape_is_no_plan() {
        assert_eq!(read(StoreKind::Mongo, &serde_json::json!({"ok": 1})), None);
        assert_eq!(read(StoreKind::Couch, &serde_json::json!({})), None);
        assert_eq!(read(StoreKind::Cassandra, &fixture("scan")), None);
    }
}
