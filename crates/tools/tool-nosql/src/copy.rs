//! A collection copied to another place (docs/tools/nosql.md §10): read in
//! `_id` order, changed field by field, and written a batch at a time, so a
//! copy that stopped can go on after the last `_id` that was written.

use hs_core::jobs::{JobHandle, Progress};
use serde_json::{Map, Value};

use crate::import::BadRow;
use crate::store::{ContainerRef, DocStore, StoreKind, WriteMode};
use crate::transfer::{BATCH, Outcome};

/// What a mask leaves of a value.
const MASK: &str = "***";

/// What becomes of a field on its way.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum Change {
    #[default]
    Drop,
    /// Text becomes `***`, a number 0, a yes or no is no; what holds more
    /// values keeps its shape with each of them masked.
    Mask,
    Rename(String),
}

/// A field by its dotted path - of the documents in an array too - and
/// what becomes of it.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldChange {
    pub path: String,
    pub change: Change,
}

/// Change `doc` as asked. An error is a rename onto a field that is there.
pub fn apply(doc: &mut Value, changes: &[FieldChange]) -> Result<(), String> {
    changes
        .iter()
        .try_for_each(|c| walk(doc, &c.path, &c.change))
}

fn walk(v: &mut Value, path: &str, change: &Change) -> Result<(), String> {
    let o = match v {
        Value::Array(list) => return list.iter_mut().try_for_each(|v| walk(v, path, change)),
        Value::Object(o) => o,
        _ => return Ok(()),
    };
    if let Some((first, rest)) = path.split_once('.') {
        return o.get_mut(first).map_or(Ok(()), |v| walk(v, rest, change));
    }
    if !o.contains_key(path) {
        return Ok(());
    }
    match change {
        Change::Drop => {
            o.shift_remove(path);
        }
        Change::Mask => mask(&mut o[path]),
        Change::Rename(to) if to == path => {}
        Change::Rename(to) => {
            if o.contains_key(to) {
                return Err(format!("{path} cannot be {to}: there is one already"));
            }
            // In its place, so the document reads as it did.
            *o = std::mem::take(o)
                .into_iter()
                .map(|(k, v)| (if k == path { to.clone() } else { k }, v))
                .collect::<Map<_, _>>();
        }
    }
    Ok(())
}

fn mask(v: &mut Value) {
    match v {
        Value::Null => {}
        Value::Bool(b) => *b = false,
        Value::Number(_) => *v = 0.into(),
        Value::String(_) => *v = MASK.into(),
        Value::Array(list) => list.iter_mut().for_each(mask),
        // A typed value (a date, a decimal) has no masked one of its type.
        Value::Object(o) if o.keys().any(|k| k.starts_with('$')) => *v = MASK.into(),
        Value::Object(o) => o.values_mut().for_each(mask),
    }
}

/// How a copy ended, and the last `_id` it wrote: where to go on from.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Copied {
    pub outcome: Outcome,
    pub last: Option<Value>,
    /// Why it stopped short of the end, when it was not asked to.
    pub error: Option<String>,
}

/// What a copy does.
#[derive(Debug, Clone)]
pub struct CopyAsk {
    pub from: ContainerRef,
    pub to: ContainerRef,
    pub to_kind: StoreKind,
    pub changes: Vec<FieldChange>,
    pub mode: WriteMode,
    /// Go on after this `_id`.
    pub after: Option<Value>,
    pub total: Option<u64>,
}

/// A document that was left out, told by its `_id`.
fn bad(row: u64, id: &str, why: &str) -> BadRow {
    BadRow {
        row,
        why: format!("{id}: {why}"),
    }
}

/// Copy every document. What was written stays, however it ends.
pub async fn copy(
    from: &mut dyn DocStore,
    to: &mut dyn DocStore,
    ask: &CopyAsk,
    h: &JobHandle,
) -> Copied {
    let token = h.cancel_token();
    let mut out = Copied {
        last: ask.after.clone(),
        ..Default::default()
    };
    let plain = from.kind() == StoreKind::Mongo && ask.to_kind != StoreKind::Mongo;
    let mut read = 0u64;
    loop {
        if token.is_cancelled() {
            out.outcome.stopped = true;
            return out;
        }
        let docs = match from.read_after(&ask.from, out.last.as_ref(), BATCH).await {
            Ok(docs) => docs,
            Err(e) => {
                out.error = Some(e.to_string());
                return out;
            }
        };
        // Not a short batch: a store leaves out what is not a document.
        let Some(last) = docs.last().map(|d| d.json["_id"].clone()) else {
            return out;
        };
        let (mut ids, mut batch) = (Vec::new(), Vec::with_capacity(docs.len()));
        for d in docs {
            read += 1;
            let mut v = d.json;
            if plain {
                v = crate::export::plain(&v);
            }
            if let Some(o) = v.as_object_mut() {
                // A revision is its own database's.
                o.shift_remove("_rev");
            }
            match apply(&mut v, &ask.changes) {
                Ok(()) => {
                    ids.push(d.id);
                    batch.push(v);
                }
                Err(why) => out.outcome.fail(bad(read, &d.id, &why)),
            }
        }
        if !batch.is_empty() {
            match to.write_batch(&ask.to, batch, &ask.mode).await {
                Ok(refused) => {
                    out.outcome.done += (ids.len() - refused.len()) as u64;
                    for (i, why) in refused {
                        out.outcome.fail(bad(read, &ids[i], &why));
                    }
                }
                Err(e) => {
                    out.error = Some(e.to_string());
                    return out;
                }
            }
        }
        out.last = Some(last);
        h.set_progress(match ask.total {
            Some(n) if n > 0 => Progress::Fraction((read as f32 / n as f32).min(1.0)),
            _ => Progress::Indeterminate,
        });
        h.set_message(read.to_string());
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn change(path: &str, change: Change) -> FieldChange {
        FieldChange {
            path: path.into(),
            change,
        }
    }

    #[test]
    fn fields_are_dropped_masked_and_renamed_at_any_depth() {
        let mut d = json!({
            "_id": 1, "ssn": "123", "name": "Ada",
            "card": {"no": "4111", "ok": true, "till": {"$date": "2026-12-27T00:00:00Z"}},
            "lines": [{"sku": "A", "price": 5}, {"sku": "B"}],
        });
        let all = [
            change("ssn", Change::Drop),
            change("card", Change::Mask),
            change("lines.price", Change::Mask),
            change("lines.sku", Change::Rename("code".into())),
            change("not.there", Change::Drop),
        ];
        apply(&mut d, &all).unwrap();
        assert_eq!(
            d,
            json!({
                "_id": 1, "name": "Ada",
                "card": {"no": "***", "ok": false, "till": "***"},
                "lines": [{"code": "A", "price": 0}, {"code": "B"}],
            })
        );
    }

    #[test]
    fn a_rename_never_writes_over_a_field() {
        let mut d = json!({"a": 1, "b": 2});
        let to_b = [change("a", Change::Rename("b".into()))];
        assert!(apply(&mut d, &to_b).is_err());
        assert_eq!(d, json!({"a": 1, "b": 2}));
    }
}
