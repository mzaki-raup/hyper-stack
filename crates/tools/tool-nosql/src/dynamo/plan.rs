//! What a filter becomes (nosql.md, *DynamoDB*): a Query on the table or on
//! an index when a partition key is given, else a Scan. No I/O here.

use serde_json::{Map, Value, json};

use super::value::{is_mark, typed};
use crate::store::{Error, Result};

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Key {
    pub hash: String,
    pub range: Option<String>,
}

impl Key {
    fn has(&self, name: &str) -> bool {
        self.hash == name || self.range.as_deref() == Some(name)
    }

    pub fn names(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.hash.as_str()).chain(self.range.as_deref())
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub key: Key,
    pub global: bool,
    /// ALL, KEYS_ONLY or INCLUDE.
    pub projection: String,
    /// What it holds beside the keys, when it is INCLUDE.
    pub holds: Vec<String>,
}

impl Index {
    /// Whether every attribute the filter names is in the index. One that is
    /// not reads there as missing, and its items would be left out unsaid.
    fn covers(&self, t: &Table, conds: &[Cond]) -> bool {
        self.projection == "ALL"
            || conds.iter().all(|c| {
                let top = c.name.split('.').next().unwrap_or(c.name);
                self.key.has(top) || t.key.has(top) || self.holds.iter().any(|h| h == top)
            })
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub key: Key,
    pub indexes: Vec<Index>,
    pub bytes: u64,
}

fn key_schema(v: &Value) -> Key {
    let of = |kind: &str| {
        v["KeySchema"]
            .as_array()?
            .iter()
            .find(|k| k["KeyType"] == kind)?["AttributeName"]
            .as_str()
            .map(str::to_string)
    };
    Key {
        hash: of("HASH").unwrap_or_default(),
        range: of("RANGE"),
    }
}

/// `DescribeTable`'s answer.
pub fn table(answer: &Value) -> Table {
    let t = &answer["Table"];
    let list = |k: &str, global: bool| -> Vec<Index> {
        t[k].as_array()
            .into_iter()
            .flatten()
            .map(|i| Index {
                name: i["IndexName"].as_str().unwrap_or_default().into(),
                key: key_schema(i),
                global,
                projection: i["Projection"]["ProjectionType"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                holds: i["Projection"]["NonKeyAttributes"]
                    .as_array()
                    .into_iter()
                    .flatten()
                    .filter_map(|a| a.as_str().map(str::to_string))
                    .collect(),
            })
            .collect()
    };
    let mut indexes = list("LocalSecondaryIndexes", false);
    indexes.extend(list("GlobalSecondaryIndexes", true));
    Table {
        name: t["TableName"].as_str().unwrap_or_default().into(),
        key: key_schema(t),
        indexes,
        bytes: t["TableSizeBytes"].as_u64().unwrap_or(0),
    }
}

/// One condition of the filter: an attribute, an operator, its value.
struct Cond<'a> {
    name: &'a str,
    op: &'a str,
    value: &'a Value,
}

const OPS: &[&str] = &[
    "$eq",
    "$ne",
    "$lt",
    "$lte",
    "$gt",
    "$gte",
    "$between",
    "$begins",
    "$contains",
    "$exists",
    "$in",
];
/// Those a sort key takes in a Query.
const KEY_OPS: &[&str] = &["$eq", "$lt", "$lte", "$gt", "$gte", "$between", "$begins"];

fn conditions(filter: &Map<String, Value>) -> Result<Vec<Cond<'_>>> {
    let mut out = Vec::new();
    for (name, value) in filter {
        let ops = value.as_object().filter(|o| {
            o.keys().any(|k| k.starts_with('$')) && !(o.len() == 1 && o.keys().all(|k| is_mark(k)))
        });
        let Some(ops) = ops else {
            out.push(Cond {
                name,
                op: "$eq",
                value,
            });
            continue;
        };
        for (op, value) in ops {
            if !OPS.contains(&op.as_str()) {
                return Err(Error::msg(format!(
                    "{op} is not an operator here; use one of {}",
                    OPS.join(", ")
                )));
            }
            out.push(Cond { name, op, value });
        }
    }
    Ok(out)
}

/// The expressions' placeholders.
#[derive(Default)]
pub struct Names {
    names: Map<String, Value>,
    values: Map<String, Value>,
}

impl Names {
    /// `address.city` is a path; an attribute whose own name has a dot
    /// cannot be asked for.
    pub fn name(&mut self, path: &str) -> String {
        path.split('.')
            .map(|part| {
                if let Some((k, _)) = self.names.iter().find(|(_, v)| *v == part) {
                    return k.clone();
                }
                let k = format!("#n{}", self.names.len());
                self.names.insert(k.clone(), part.into());
                k
            })
            .collect::<Vec<_>>()
            .join(".")
    }

    pub fn value(&mut self, v: &Value) -> Result<String> {
        let k = format!(":v{}", self.values.len());
        self.values.insert(k.clone(), typed(v)?);
        Ok(k)
    }

    pub fn put_into(self, body: &mut Map<String, Value>) {
        if !self.names.is_empty() {
            body.insert("ExpressionAttributeNames".into(), self.names.into());
        }
        if !self.values.is_empty() {
            body.insert("ExpressionAttributeValues".into(), self.values.into());
        }
    }

    fn condition(&mut self, c: &Cond) -> Result<String> {
        let n = self.name(c.name);
        let list = |what: &str| {
            c.value
                .as_array()
                .ok_or_else(|| Error::msg(format!("{} takes {what}", c.op)))
        };
        Ok(match c.op {
            "$between" => match list("a list of two")?.as_slice() {
                [a, b] => format!("{n} BETWEEN {} AND {}", self.value(a)?, self.value(b)?),
                _ => return Err(Error::msg("$between takes a list of two")),
            },
            "$in" => {
                let list = list("a list")?;
                if list.is_empty() || list.len() > 100 {
                    return Err(Error::msg("$in takes a list of 1 to 100"));
                }
                let all = list
                    .iter()
                    .map(|v| self.value(v))
                    .collect::<Result<Vec<_>>>()?;
                format!("{n} IN ({})", all.join(", "))
            }
            "$exists" => match c.value.as_bool() {
                Some(true) => format!("attribute_exists({n})"),
                Some(false) => format!("attribute_not_exists({n})"),
                None => return Err(Error::msg("$exists takes true or false")),
            },
            "$begins" => format!("begins_with({n}, {})", self.value(c.value)?),
            "$contains" => format!("contains({n}, {})", self.value(c.value)?),
            op => {
                let sign = match op {
                    "$ne" => "<>",
                    "$lt" => "<",
                    "$lte" => "<=",
                    "$gt" => ">",
                    "$gte" => ">=",
                    _ => "=",
                };
                format!("{n} {sign} {}", self.value(c.value)?)
            }
        })
    }
}

/// The request a filter becomes.
#[derive(Debug, Clone, PartialEq)]
pub struct Plan {
    /// `Query` or `Scan`.
    pub action: &'static str,
    pub index: Option<String>,
    /// The index holds a part of each item only: the whole ones are read by
    /// their keys afterwards.
    pub partial: bool,
    pub body: Map<String, Value>,
}

/// How far a key serves the filter: 0 not, 1 its partition, 2 its sort too.
fn serves(key: &Key, conds: &[Cond]) -> u8 {
    let of = |name: &str| conds.iter().filter(|c| c.name == name).collect::<Vec<_>>();
    if !matches!(of(&key.hash).as_slice(), [c] if c.op == "$eq") {
        return 0;
    }
    let sort = key.range.as_deref().map(of).unwrap_or_default();
    1 + u8::from(!sort.is_empty())
}

pub fn plan(t: &Table, filter: &Map<String, Value>, sort: &Map<String, Value>) -> Result<Plan> {
    let conds = conditions(filter)?;
    // The table before an index that serves no better.
    let mut best: (u8, Option<&Index>) = (serves(&t.key, &conds), None);
    for i in t.indexes.iter().filter(|i| i.covers(t, &conds)) {
        let s = serves(&i.key, &conds);
        if s > best.0 {
            best = (s, Some(i));
        }
    }
    let mut body = Map::new();
    body.insert("TableName".into(), t.name.clone().into());
    body.insert("ReturnConsumedCapacity".into(), "TOTAL".into());
    let mut names = Names::default();
    let query = best.0 > 0;
    let index = best.1;
    let key = index.map_or(&t.key, |i| &i.key);
    let (mut on_key, mut rest) = (Vec::new(), Vec::new());
    for c in &conds {
        if query && key.has(c.name) {
            let twice = conds.iter().filter(|o| o.name == c.name).count() > 1;
            if twice || !KEY_OPS.contains(&c.op) {
                return Err(Error::msg(format!(
                    "a Query takes one condition on the sort key {}: {}",
                    c.name,
                    KEY_OPS.join(", ")
                )));
            }
            on_key.push(names.condition(c)?);
        } else {
            rest.push(names.condition(c)?);
        }
    }
    if query {
        body.insert("KeyConditionExpression".into(), on_key.join(" AND ").into());
    }
    if !rest.is_empty() {
        body.insert("FilterExpression".into(), rest.join(" AND ").into());
    }
    names.put_into(&mut body);
    if let Some(i) = index {
        body.insert("IndexName".into(), i.name.clone().into());
    }
    match (sort.iter().next(), key.range.as_deref()) {
        (None, _) => {}
        (Some((name, way)), Some(range)) if query && sort.len() == 1 && name == range => {
            let forward = match way.as_i64() {
                Some(1) => true,
                Some(-1) => false,
                _ => return Err(Error::msg("a sort is 1 or -1")),
            };
            body.insert("ScanIndexForward".into(), json!(forward));
        }
        (Some(_), Some(range)) if query => {
            return Err(Error::msg(format!(
                "DynamoDB sorts by the sort key alone, here {range}"
            )));
        }
        _ => {
            return Err(Error::msg(
                "DynamoDB sorts only when a partition key with a sort key is given",
            ));
        }
    }
    let whole = |i: &Index| i.projection == "ALL";
    let partial = index.is_some_and(|i| i.global && !whole(i));
    if index.is_some_and(|i| !i.global && !whole(i)) {
        // A local index fetches the rest itself.
        body.insert("Select".into(), "ALL_ATTRIBUTES".into());
    }
    Ok(Plan {
        action: if query { "Query" } else { "Scan" },
        index: index.map(|i| i.name.clone()),
        partial,
        body,
    })
}

/// The `UpdateItem` that turns `read` into `edited`: what changed and nothing
/// else, on condition that it still is as it was read. `None` when nothing
/// did.
pub fn update(
    t: &Table,
    read: &Map<String, Value>,
    edited: &Map<String, Value>,
) -> Result<Option<Map<String, Value>>> {
    for k in t.key.names() {
        if read.get(k) != edited.get(k) {
            return Err(Error::msg(format!(
                "{k} is part of the key: another one is another item, so save it as a new one"
            )));
        }
    }
    // An attribute's name is whole here, dots and all.
    let mut names = Names::default();
    let whole = |names: &mut Names, k: &str| {
        let p = format!("#n{}", names.names.len());
        names.names.insert(p.clone(), k.into());
        p
    };
    let (mut set, mut remove, mut still) = (Vec::new(), Vec::new(), Vec::new());
    for (k, v) in edited {
        let was = read.get(k);
        if was == Some(v) {
            continue;
        }
        let n = whole(&mut names, k);
        set.push(format!("{n} = {}", names.value(v)?));
        still.push(match was {
            Some(was) => format!("{n} = {}", names.value(was)?),
            None => format!("attribute_not_exists({n})"),
        });
    }
    for (k, was) in read {
        if !edited.contains_key(k) {
            let n = whole(&mut names, k);
            still.push(format!("{n} = {}", names.value(was)?));
            remove.push(n);
        }
    }
    if still.is_empty() {
        return Ok(None);
    }
    let n = whole(&mut names, &t.key.hash);
    still.push(format!("attribute_exists({n})"));
    let mut how = Vec::new();
    if !set.is_empty() {
        how.push(format!("SET {}", set.join(", ")));
    }
    if !remove.is_empty() {
        how.push(format!("REMOVE {}", remove.join(", ")));
    }
    let mut body = Map::new();
    body.insert("TableName".into(), t.name.clone().into());
    body.insert("Key".into(), key_of(t, read)?.into());
    body.insert("UpdateExpression".into(), how.join(" ").into());
    body.insert("ConditionExpression".into(), still.join(" AND ").into());
    names.put_into(&mut body);
    Ok(Some(body))
}

/// The item's key, typed.
pub fn key_of(t: &Table, item: &Map<String, Value>) -> Result<Map<String, Value>> {
    t.key
        .names()
        .map(|k| {
            let v = item.get(k).ok_or_else(|| {
                Error::msg(format!("the item has no {k}, which is part of its key"))
            })?;
            Ok((k.to_string(), typed(v)?))
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn orders() -> Table {
        table(&json!({"Table": {
            "TableName": "orders", "TableSizeBytes": 2048,
            "KeySchema": [{"AttributeName": "customer", "KeyType": "HASH"},
                          {"AttributeName": "day", "KeyType": "RANGE"}],
            "LocalSecondaryIndexes": [{"IndexName": "by_total",
                "KeySchema": [{"AttributeName": "customer", "KeyType": "HASH"},
                              {"AttributeName": "total", "KeyType": "RANGE"}],
                "Projection": {"ProjectionType": "KEYS_ONLY"}}],
            "GlobalSecondaryIndexes": [{"IndexName": "by_status",
                "KeySchema": [{"AttributeName": "status", "KeyType": "HASH"}],
                "Projection": {"ProjectionType": "KEYS_ONLY"}}]
        }}))
    }

    fn ask(filter: Value, sort: Value) -> Result<Plan> {
        plan(
            &orders(),
            filter.as_object().unwrap(),
            sort.as_object().unwrap(),
        )
    }

    #[test]
    fn a_key_in_the_filter_makes_a_query() {
        let p = ask(
            json!({"customer": "c1", "day": {"$begins": "2026-"}, "status": "open"}),
            json!({"day": -1}),
        )
        .unwrap();
        assert_eq!((p.action, p.index), ("Query", None));
        assert_eq!(
            p.body["KeyConditionExpression"],
            "#n0 = :v0 AND begins_with(#n1, :v1)"
        );
        assert_eq!(p.body["FilterExpression"], "#n2 = :v2");
        assert_eq!(p.body["ExpressionAttributeNames"]["#n1"], "day");
        assert_eq!(p.body["ScanIndexForward"], false);
    }

    #[test]
    fn an_index_is_used_when_it_serves_better() {
        let p = ask(json!({"customer": "c1", "total": {"$gt": 10}}), json!({})).unwrap();
        assert_eq!(p.index.as_deref(), Some("by_total"));
        assert_eq!(
            (p.partial, &p.body["Select"]),
            (false, &json!("ALL_ATTRIBUTES"))
        );
        // A global one that holds the keys alone: the items are read after.
        let p = ask(json!({"status": "open"}), json!({})).unwrap();
        assert_eq!((p.index.as_deref(), p.partial), (Some("by_status"), true));
        assert_eq!(
            ask(json!({"customer": "c1"}), json!({})).unwrap().index,
            None
        );
    }

    /// `total` is not in `by_status`: read there, it would match nothing.
    #[test]
    fn an_index_without_what_the_filter_names_is_not_used() {
        let p = ask(json!({"status": "open", "total": {"$gt": 5}}), json!({})).unwrap();
        assert_eq!((p.action, p.index), ("Scan", None));
        let p = ask(json!({"status": "open", "day": "d"}), json!({})).unwrap();
        assert_eq!(p.index.as_deref(), Some("by_status"));
        let p = ask(
            json!({"customer": "c1", "total": 5, "note": "x"}),
            json!({}),
        )
        .unwrap();
        assert_eq!((p.action, p.index), ("Query", None));
    }

    #[test]
    fn anything_else_is_a_scan() {
        for f in [
            json!({}),
            json!({"day": "2026-01-01"}),
            json!({"customer": {"$ne": "c1"}}),
            json!({"total": {"$gte": 1, "$lt": 5}}),
        ] {
            assert_eq!(ask(f.clone(), json!({})).unwrap().action, "Scan", "{f}");
        }
        let p = ask(json!({"address.city": {"$exists": false}, "status": {"$in": ["a", "b"]}, "tags": {"$ss": ["x"]}}), json!({})).unwrap();
        assert_eq!(
            p.body["FilterExpression"],
            "attribute_not_exists(#n0.#n1) AND #n2 IN (:v0, :v1) AND #n3 = :v2"
        );
    }

    #[test]
    fn what_dynamo_cannot_do_is_said() {
        for (f, s) in [
            (
                json!({"customer": "c1", "day": {"$gte": "a", "$lt": "b"}}),
                json!({}),
            ),
            (json!({"customer": "c1", "day": {"$ne": "a"}}), json!({})),
            (json!({"total": {"$regex": "x"}}), json!({})),
            (json!({"customer": "c1"}), json!({"total": 1})),
            (json!({}), json!({"day": 1})),
            (
                json!({"customer": "c1", "day": {"$between": ["a"]}}),
                json!({}),
            ),
        ] {
            assert!(ask(f.clone(), s).is_err(), "{f}");
        }
    }

    #[test]
    fn a_save_sends_what_changed_and_what_it_was() {
        let read = json!({"customer": "c1", "day": "d", "status": "open", "old": 1, "a.b": 1});
        let edited = json!({"customer": "c1", "day": "d", "status": "paid", "new": 2, "a.b": 1});
        let (r, e) = (read.as_object().unwrap(), edited.as_object().unwrap());
        let b = update(&orders(), r, e).unwrap().unwrap();
        assert_eq!(b["UpdateExpression"], "SET #n0 = :v0, #n1 = :v2 REMOVE #n2");
        assert_eq!(
            b["ConditionExpression"],
            "#n0 = :v1 AND attribute_not_exists(#n1) AND #n2 = :v3 AND attribute_exists(#n3)"
        );
        assert_eq!(
            b["Key"],
            json!({"customer": {"S": "c1"}, "day": {"S": "d"}})
        );
        assert_eq!(update(&orders(), r, r).unwrap(), None);
        let other = json!({"customer": "c2", "day": "d"});
        assert!(update(&orders(), r, other.as_object().unwrap()).is_err());
    }
}
