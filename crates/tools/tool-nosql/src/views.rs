//! CouchDB's design documents and their views (FEAT-0213, nosql.md,
//! *CouchDB views*): what the server lists, a view's query as the address
//! asks it, its answer as rows, and an edit of a design document that
//! leaves everything else in it as it was. No I/O here.

use serde_json::{Map, Value};

use crate::store::{Error, Result};

/// One view of a design document.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct View {
    pub name: String,
    pub map: String,
    /// A function's text, or one of the server's own (`_sum`, `_count`,
    /// `_stats`, `_approx_count_distinct`). Empty: the view has none.
    pub reduce: String,
}

/// A design document, whole, so a save gives back what it does not edit.
#[derive(Debug, Clone, PartialEq)]
pub struct Design {
    /// Without `_design/`.
    pub name: String,
    pub rev: String,
    pub views: Vec<View>,
    /// Written in the server's JavaScript, the only language edited here.
    pub javascript: bool,
    pub json: Value,
}

/// The rows of `_design_docs?include_docs=true`.
pub fn designs(answer: &Value) -> Vec<Design> {
    let rows = answer.get("rows").and_then(Value::as_array);
    rows.into_iter()
        .flatten()
        .filter_map(|r| design(r.get("doc")?))
        .collect()
}

fn design(doc: &Value) -> Option<Design> {
    let name = doc.get("_id")?.as_str()?.strip_prefix("_design/")?;
    let text = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    let mut views: Vec<View> = doc
        .get("views")
        .and_then(Value::as_object)
        .into_iter()
        .flatten()
        // `lib` holds shared code, and a Mango index's map is an object:
        // neither is a view to ask.
        .filter_map(|(name, v)| {
            Some(View {
                name: name.clone(),
                map: text(v, "map")?,
                reduce: text(v, "reduce").unwrap_or_default(),
            })
        })
        .collect();
    views.sort_by(|a, b| a.name.cmp(&b.name));
    Some(Design {
        name: name.to_string(),
        rev: text(doc, "_rev").unwrap_or_default(),
        views,
        javascript: text(doc, "language").is_none_or(|l| l == "javascript"),
        json: doc.clone(),
    })
}

/// What a view is asked. The keys are JSON, as CouchDB compares them.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ViewQuery {
    pub key: String,
    pub start: String,
    pub end: String,
    pub reduce: bool,
    /// One row per key, when reducing.
    pub group: bool,
    pub descending: bool,
    pub limit: i64,
    pub skip: i64,
}

/// The parameters of a view's address, not yet encoded. One row more than
/// the page is asked for, which says whether there is a next one.
/// `has_reduce` is false for a view without one: the server refuses to be
/// told to reduce it.
pub fn params(q: &ViewQuery, has_reduce: bool) -> Result<Vec<(&'static str, String)>> {
    let mut out = Vec::new();
    for (name, label, text) in [
        ("key", "Key", &q.key),
        ("start_key", "Start Key", &q.start),
        ("end_key", "End Key", &q.end),
    ] {
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        let v: Value = serde_json::from_str(text).map_err(|_| {
            Error::msg(format!(
                "{label} is not JSON. Text needs quotes: \"{}\"",
                text.replace(['"', '\''], "")
            ))
        })?;
        out.push((name, v.to_string()));
    }
    if has_reduce {
        out.push(("reduce", q.reduce.to_string()));
        if q.reduce && q.group {
            out.push(("group", "true".into()));
        }
    }
    if q.descending {
        out.push(("descending", "true".into()));
    }
    out.push(("limit", (q.limit.max(1) + 1).to_string()));
    if q.skip > 0 {
        out.push(("skip", q.skip.to_string()));
    }
    Ok(out)
}

/// One row of a view's answer.
#[derive(Debug, Clone, PartialEq)]
pub struct ViewRow {
    /// The document it came from; a reduced row has none.
    pub id: Option<String>,
    pub key: Value,
    pub value: Value,
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct ViewPage {
    pub rows: Vec<ViewRow>,
    /// Every row of the view; a reduced answer does not say.
    pub total: Option<u64>,
    pub more: bool,
}

pub fn page(answer: &Value, limit: i64) -> ViewPage {
    let rows = answer.get("rows").and_then(Value::as_array);
    let rows = rows.map(Vec::as_slice).unwrap_or_default();
    let limit = limit.max(1) as usize;
    ViewPage {
        more: rows.len() > limit,
        rows: rows
            .iter()
            .take(limit)
            .map(|r| ViewRow {
                id: r.get("id").and_then(Value::as_str).map(str::to_string),
                key: r.get("key").cloned().unwrap_or(Value::Null),
                value: r.get("value").cloned().unwrap_or(Value::Null),
            })
            .collect(),
        total: answer.get("total_rows").and_then(Value::as_u64),
    }
}

/// The design document with `view` written into it, in place of the one
/// called `was` (`None` for a new view). A new document when `design` is
/// `None`. Everything else in it stays, and in its order.
pub fn with_view(
    design: Option<&Design>,
    name: &str,
    was: Option<&str>,
    view: &View,
) -> Result<Value> {
    let mut doc = design.map_or_else(
        || serde_json::json!({ "_id": format!("_design/{name}"), "language": "javascript" }),
        |d| d.json.clone(),
    );
    let views = views_of(&mut doc)?;
    if was != Some(view.name.as_str()) && views.contains_key(&view.name) {
        return Err(Error::msg(format!(
            "{name} has a view called {} already",
            view.name
        )));
    }
    // What the view holds beside its two functions (its options) stays.
    let mut body = was
        .and_then(|w| views.shift_remove(w))
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default();
    body.insert("map".into(), view.map.clone().into());
    if view.reduce.trim().is_empty() {
        body.shift_remove("reduce");
    } else {
        body.insert("reduce".into(), view.reduce.trim().into());
    }
    views.insert(view.name.clone(), Value::Object(body));
    Ok(doc)
}

/// The design document without `view`; `None` when it held nothing else, so
/// that the document itself goes.
pub fn without_view(design: &Design, view: &str) -> Result<Option<Value>> {
    let mut doc = design.json.clone();
    let views = views_of(&mut doc)?;
    views.shift_remove(view);
    let empty = views.is_empty();
    let others = doc.as_object().is_some_and(|o| {
        o.keys()
            .any(|k| !matches!(k.as_str(), "_id" | "_rev" | "language" | "views"))
    });
    Ok((!empty || others).then_some(doc))
}

fn views_of(doc: &mut Value) -> Result<&mut Map<String, Value>> {
    doc.as_object_mut()
        .map(|o| {
            o.entry("views")
                .or_insert_with(|| Value::Object(Map::new()))
        })
        .and_then(Value::as_object_mut)
        .ok_or_else(|| Error::msg("this design document's views are not an object"))
}

/// Whether a design document or a view may be called this: it is part of an
/// address, and a leading underscore is the server's own.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('_')
        && name
            .chars()
            .all(|c| c.is_alphanumeric() || matches!(c, '-' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    /// CouchDB 3.5's own answer, 2026-12-27.
    fn listing() -> Value {
        json!({"total_rows": 1, "offset": 0, "rows": [
            {"id": "_design/orders", "key": "_design/orders",
             "value": {"rev": "1-d75d"},
             "doc": {"_id": "_design/orders", "_rev": "1-d75d", "language": "javascript",
                "views": {
                    "by_status": {"map": "function (doc) { emit(doc.status, doc.total); }",
                                  "reduce": "_sum", "options": {"local_seq": true}},
                    "by_day": {"map": "function (doc) { emit(doc.day); }"},
                    "lib": {"x": "exports.a=1"}},
                "validate_doc_update": "function(){}"}},
            {"id": "_design/idx", "doc": {"_id": "_design/idx", "_rev": "1-a", "language": "query",
                "views": {"byname": {"map": {"fields": {"name": "asc"}}, "reduce": "_count"}}}}
        ]})
    }

    #[test]
    fn a_listing_becomes_designs_and_their_views() {
        let all = designs(&listing());
        assert_eq!(all.len(), 2);
        let names: Vec<_> = all[0].views.iter().map(|v| v.name.as_str()).collect();
        assert_eq!(names, ["by_day", "by_status"], "shared code is no view");
        assert_eq!(all[0].views[1].reduce, "_sum");
        assert!(all[0].javascript);
        // A Mango index is listed, with nothing to ask or edit.
        assert!(!all[1].javascript && all[1].views.is_empty());
    }

    #[test]
    fn each_option_is_in_the_address_as_the_server_reads_it() {
        let q = ViewQuery {
            start: r#"["a", 1]"#.into(),
            end: r#"["a", {}]"#.into(),
            reduce: true,
            group: true,
            descending: true,
            limit: 50,
            skip: 100,
            ..Default::default()
        };
        assert_eq!(
            params(&q, true).unwrap(),
            [
                ("start_key", r#"["a",1]"#.to_string()),
                ("end_key", r#"["a",{}]"#.into()),
                ("reduce", "true".into()),
                ("group", "true".into()),
                ("descending", "true".into()),
                ("limit", "51".into()),
                ("skip", "100".into()),
            ]
        );
        // The server refuses group on a view that does not reduce.
        let plain = params(&q, false).unwrap();
        assert!(plain.iter().all(|(k, _)| *k != "group" && *k != "reduce"));
        let not_reduced = params(&ViewQuery { reduce: false, ..q }, true).unwrap();
        assert!(not_reduced.contains(&("reduce", "false".into())));
        assert!(not_reduced.iter().all(|(k, _)| *k != "group"));
    }

    #[test]
    fn a_key_without_its_quotes_says_so() {
        let q = ViewQuery {
            key: "open".into(),
            limit: 10,
            ..Default::default()
        };
        let e = params(&q, false).unwrap_err().to_string();
        assert!(
            e.contains("Key is not JSON") && e.contains("\"open\""),
            "{e}"
        );
    }

    #[test]
    fn a_page_drops_the_row_that_only_says_there_is_more() {
        let a = json!({"total_rows": 3, "offset": 0, "rows": [
            {"id": "d1", "key": "open", "value": 1}, {"id": "d2", "key": "open", "value": 2}]});
        let p = page(&a, 1);
        assert_eq!((p.rows.len(), p.more, p.total), (1, true, Some(3)));
        assert_eq!(p.rows[0].id.as_deref(), Some("d1"));
        let reduced = page(&json!({"rows": [{"key": null, "value": 6}]}), 50);
        assert_eq!((reduced.more, reduced.total), (false, None));
        assert_eq!(reduced.rows[0].id, None);
    }

    #[test]
    fn an_edit_leaves_the_rest_of_the_document() {
        let d = &designs(&listing())[0];
        let view = View {
            name: "by_state".into(),
            map: "function (doc) { emit(doc.state); }".into(),
            reduce: String::new(),
        };
        let doc = with_view(Some(d), "orders", Some("by_status"), &view).unwrap();
        assert_eq!(
            doc["_rev"], "1-d75d",
            "a newer one on the server is refused"
        );
        assert_eq!(doc["validate_doc_update"], "function(){}");
        assert_eq!(doc["views"]["lib"]["x"], "exports.a=1");
        assert!(doc["views"].get("by_status").is_none());
        assert_eq!(doc["views"]["by_state"]["options"]["local_seq"], true);
        assert!(doc["views"]["by_state"].get("reduce").is_none());
        // Never over another view.
        let onto = View {
            name: "by_day".into(),
            ..view.clone()
        };
        assert!(with_view(Some(d), "orders", Some("by_status"), &onto).is_err());
        assert!(with_view(Some(d), "orders", None, &onto).is_err());
        let new = with_view(None, "fresh", None, &view).unwrap();
        assert_eq!(new["_id"], "_design/fresh");
        assert!(new.get("_rev").is_none());
    }

    #[test]
    fn the_last_view_takes_its_document_only_when_nothing_else_is_in_it() {
        let d = &designs(&listing())[0];
        assert!(without_view(d, "by_day").unwrap().is_some());
        let bare = design(
            &json!({"_id": "_design/a", "_rev": "1-a", "language": "javascript",
            "views": {"v": {"map": "m"}}}),
        )
        .unwrap();
        assert_eq!(without_view(&bare, "v").unwrap(), None);
        let guard = design(&json!({"_id": "_design/a", "_rev": "1-a",
            "views": {"v": {"map": "m"}}, "validate_doc_update": "f"}))
        .unwrap();
        assert!(without_view(&guard, "v").unwrap().is_some());
    }

    #[test]
    fn a_name_is_part_of_an_address() {
        assert!(name_ok("by_status") && name_ok("größe"));
        for bad in ["", "_all", "a/b", "a b", "a?b"] {
            assert!(!name_ok(bad), "{bad}");
        }
    }
}
