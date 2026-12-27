//! Export as a Job (docs/tools/nosql.md §10): on a session of its own, a batch
//! at a time, so it holds neither the tab nor the collection.

use std::path::Path;

use hs_core::jobs::{JobHandle, Progress};

use crate::export::{Format, Writer};
use crate::store::{ContainerRef, DocStore, Query};

/// Documents read or written at a time.
pub const BATCH: usize = 500;

/// How an export ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub done: u64,
    /// Stopped by the user before the end.
    pub stopped: bool,
}

/// Write everything `q` matches to `path`. Stopped part-way, the file is a
/// whole one with what was read; failed, there is no file.
pub async fn export(
    store: &mut dyn DocStore,
    c: &ContainerRef,
    q: &Query,
    (path, format): (&Path, Format),
    total: Option<u64>,
    h: &JobHandle,
) -> Result<Outcome, String> {
    let token = h.cancel_token();
    let mut out = Writer::create(path, format).map_err(|e| e.to_string())?;
    let mut from = None;
    let mut stopped = false;
    loop {
        let batch = tokio::select! {
            biased;
            _ = token.cancelled() => {
                stopped = true;
                break;
            }
            b = store.read_batch(c, q, from.take(), BATCH) => b,
        };
        // The disk is not the runtime's to wait for.
        let r = tokio::task::spawn_blocking(move || {
            let wrote = batch.map_err(|e| e.to_string()).and_then(|(docs, next)| {
                docs.iter()
                    .try_for_each(|d| out.add(&d.json))
                    .map(|()| next)
                    .map_err(|e| e.to_string())
            });
            (out, wrote)
        })
        .await
        .map_err(|e| e.to_string())?;
        out = r.0;
        match r.1 {
            Ok(next) => from = next,
            Err(e) => {
                out.discard();
                return Err(e);
            }
        }
        progress(h, out.written(), total);
        if from.is_none() {
            break;
        }
    }
    // CSV is laid out here, once every column is known.
    let done = tokio::task::spawn_blocking(move || out.finish())
        .await
        .map_err(|e| e.to_string())?
        .map_err(|e| e.to_string())?;
    Ok(Outcome { done, stopped })
}

fn progress(h: &JobHandle, done: u64, total: Option<u64>) {
    // An estimate can be short; a bar past its end says nothing.
    match total.filter(|t| *t > 0 && *t >= done) {
        Some(t) => h.set_progress(Progress::Fraction(done as f32 / t as f32)),
        None => h.set_progress(Progress::Indeterminate),
    }
    h.set_message(done.to_string());
}
