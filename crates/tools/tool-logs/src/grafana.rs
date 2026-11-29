//! The Grafana side of the Logs activity (docs/tools/logs.md §21): the
//! saved `grafana` connection resolved into hs_core::grafana's client, and
//! a data frame's time as epoch milliseconds. One place, because the Add
//! Source form lists the data sources and the reader queries them.

use chrono::DateTime;
use hs_core::Services;
use hs_core::grafana as gf;
use hs_core::service_auth::{AuthError, Credential};

/// The client for a saved `grafana` profile. The vault is read here, on
/// the calling thread, so a locked vault is a sentence rather than a task
/// that never answers.
pub fn client(services: &Services, conn_id: &str) -> Result<gf::Grafana, String> {
    let Some(profile) = services.connections.read().by_id(conn_id).cloned() else {
        return Err(services.t("logs-no-profile"));
    };
    let bi = profile
        .fields
        .get("bi")
        .and_then(toml::Value::as_table)
        .cloned()
        .unwrap_or_default();
    let field = |k: &str| {
        bi.get(k)
            .and_then(toml::Value::as_str)
            .unwrap_or("")
            .to_string()
    };
    let credential = Credential::from_table(&bi);
    let tls_verify = bi
        .get("tls_verify")
        .and_then(toml::Value::as_bool)
        .unwrap_or(true);
    let envs = services.environments.read().clone();
    let env_id = profile.environment.clone();
    let lookup = move |v: &str| envs.substitute(v, env_id.as_deref(), &[]);
    let cfg = gf::GrafanaConfig::resolve(
        &field("url"),
        &field("org"),
        &credential,
        tls_verify,
        &field("ca_file"),
        services.secrets.as_ref(),
        &lookup,
    )
    .map_err(|e| match e {
        AuthError::VaultLocked => services.t("logs-vault-locked"),
        other => other.to_string(),
    })?;
    gf::Grafana::new(cfg)
}

/// A frame's time as epoch milliseconds: RFC 3339, epoch milliseconds, or
/// epoch nanoseconds when the number is large enough to be nothing else.
pub fn time_of(v: &serde_json::Value) -> i64 {
    match v {
        serde_json::Value::String(t) => DateTime::parse_from_rfc3339(t)
            .map(|d| d.timestamp_millis())
            .unwrap_or(0),
        serde_json::Value::Number(n) => {
            let v = n.as_i64().unwrap_or(0);
            if v > 1_000_000_000_000_000 {
                v / 1_000_000
            } else if v > 100_000_000_000 {
                v
            } else if v > 0 {
                v * 1000
            } else {
                0
            }
        }
        _ => 0,
    }
}

use std::collections::HashSet;

use crate::parse::{self, Record};

/// The records of a set of frames: each row's line, its time (epoch
/// milliseconds), its labels as fields and the level the labels name (else
/// the line's own). A row already in the set is dropped, so the overlap the
/// follow asks for costs nothing; the newest time read moves forward.
pub fn records_of(
    frames: &[gf::Frame],
    seen: &mut HashSet<(i64, String)>,
    newest: &mut i64,
) -> Vec<Record> {
    let mut out = Vec::new();
    for frame in frames {
        let time = frame.field(gf::FieldKind::Time);
        let labels_field = frame
            .fields
            .iter()
            .position(|f| f.name == "labels")
            .or_else(|| {
                frame
                    .fields
                    .iter()
                    .position(|f| f.kind == gf::FieldKind::Other)
            });
        let line_field = frame
            .fields
            .iter()
            .position(|f| f.name == "Line")
            .or_else(|| {
                frame
                    .fields
                    .iter()
                    .position(|f| f.kind == gf::FieldKind::Text)
            });
        for row in 0..frame.rows() {
            let Some(line) = line_field
                .and_then(|c| frame.cell(c, row))
                .and_then(serde_json::Value::as_str)
            else {
                continue;
            };
            let at = time
                .and_then(|c| frame.cell(c, row))
                .map(time_of)
                .unwrap_or(0);
            if !seen.insert((at, line.to_string())) {
                continue;
            }
            *newest = (*newest).max(at);
            let mut labels: Vec<(String, String)> = Vec::new();
            if let Some(v) = labels_field.and_then(|c| frame.cell(c, row)) {
                for (k, v) in gf::labels(Some(v)) {
                    labels.push((k, v));
                }
            }
            let level = labels
                .iter()
                .find(|(k, _)| k == "level" || k == "detected_level")
                .and_then(|(_, v)| parse::Level::parse(v));
            let mut rec = parse::parse(crate::parse::Format::Auto, 0, line);
            rec.ts = (at > 0)
                .then(|| DateTime::<chrono::Utc>::from_timestamp_millis(at))
                .flatten();
            if level.is_some() {
                rec.level = level;
            }
            for (k, v) in labels {
                rec.fields.push((k, v));
            }
            out.push(rec);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A Loki frame gives RFC 3339; a Prometheus frame epoch milliseconds;
    /// tsNs is nanoseconds. All three land on the same millisecond.
    #[test]
    fn a_frame_time_is_read_in_every_shape_grafana_uses() {
        let rfc = serde_json::json!("2026-11-28T10:00:00Z");
        let ms = serde_json::json!(1_795_860_000_000i64);
        assert_eq!(time_of(&rfc), 1_795_860_000_000);
        assert_eq!(time_of(&ms), 1_795_860_000_000);
        assert_eq!(
            time_of(&serde_json::json!(1_795_860_000_000_000_000i64)),
            1_795_860_000_000
        );
        assert_eq!(time_of(&serde_json::json!(null)), 0);
        assert_eq!(time_of(&serde_json::json!("not a time")), 0);
    }

    fn loki_frame() -> gf::Frame {
        gf::parse_frame(&serde_json::json!({
            "schema": { "fields": [
                { "name": "labels", "type": "other" },
                { "name": "Time", "type": "time" },
                { "name": "Line", "type": "string" }
            ]},
            "data": { "values": [
                [{ "app": "orders", "level": "warn", "env": "bench" }],
                ["2026-11-28T10:00:00Z"],
                ["WARN stock low for sku 12"]
            ]}
        }))
        .expect("a frame")
    }

    /// A Loki row becomes a record: its line, its time, its labels as
    /// fields and the level the labels name.
    #[test]
    fn a_frame_row_becomes_a_record_with_its_labels_and_level() {
        let (mut seen, mut newest) = (HashSet::new(), 0);
        let recs = records_of(&[loki_frame()], &mut seen, &mut newest);
        assert_eq!(recs.len(), 1);
        let r = &recs[0];
        assert_eq!(r.raw, "WARN stock low for sku 12");
        assert_eq!(r.level, Some(parse::Level::Warn));
        assert_eq!(r.field("app"), Some("orders"));
        assert_eq!(r.field("level"), Some("warn"));
        assert_eq!(r.ts.map(|t| t.timestamp_millis()), Some(1_795_860_000_000));
        assert_eq!(newest, 1_795_860_000_000);
    }

    /// Follow asks for an overlap; the same row read twice is one record.
    #[test]
    fn a_row_read_twice_is_dropped_by_time_and_line() {
        let (mut seen, mut newest) = (HashSet::new(), 0);
        let first = records_of(&[loki_frame()], &mut seen, &mut newest);
        let again = records_of(&[loki_frame()], &mut seen, &mut newest);
        assert_eq!(first.len(), 1);
        assert!(again.is_empty(), "the overlap is dropped");
        // A new line in the same millisecond is not.
        let mut second = loki_frame();
        second.values[2] = vec![serde_json::json!("WARN another line")];
        assert_eq!(records_of(&[second], &mut seen, &mut newest).len(), 1);
    }

    /// No level label: the line's own word is the level, as for any log.
    #[test]
    fn without_a_level_label_the_line_itself_says_it() {
        let f = gf::parse_frame(&serde_json::json!({
            "schema": { "fields": [
                { "name": "Time", "type": "time" },
                { "name": "Line", "type": "string" }
            ]},
            "data": { "values": [
                ["2026-11-28T10:00:00Z"],
                ["ERROR order 12 failed"]
            ]}
        }))
        .expect("a frame");
        let (mut seen, mut newest) = (HashSet::new(), 0);
        let recs = records_of(&[f], &mut seen, &mut newest);
        assert_eq!(recs[0].level, Some(parse::Level::Error));
        assert!(recs[0].fields.is_empty());
    }

    /// A query error is a sentence the tab shows; Grafana puts it in the
    /// result with the status still 200.
    #[test]
    fn a_query_error_is_the_sentence_the_tab_shows() {
        let reply = serde_json::json!({ "results": { "A": {
            "status": 400, "error": "parse error at line 1, col 5: syntax error"
        }}});
        let e = gf::frames(&reply).unwrap_err();
        assert!(e.contains("parse error"), "{e}");
    }
}
