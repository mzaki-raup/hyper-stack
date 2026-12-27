//! Export and import as Jobs (docs/tools/nosql.md §10): each on a session of
//! its own, a batch at a time, so neither holds the tab nor the collection.

use std::path::{Path, PathBuf};

use hs_core::jobs::{JobHandle, Progress};
use serde_json::Value;

use crate::export::{Format, Writer};
use crate::import::{BadRow, Column};
use crate::store::{ContainerRef, DocStore, Query, WriteMode};

/// Documents read or written at a time.
pub const BATCH: usize = 500;

/// Bad rows kept with their reasons; the rest are counted.
const MAX_BAD: usize = 20;

/// How an export or an import ended.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Outcome {
    pub done: u64,
    /// Stopped by the user before the end.
    pub stopped: bool,
    /// Rows an import left out, and the first of them.
    pub failed: u64,
    pub bad: Vec<BadRow>,
}

impl Outcome {
    pub(crate) fn fail(&mut self, row: BadRow) {
        self.failed += 1;
        if self.bad.len() < MAX_BAD {
            self.bad.push(row);
        }
    }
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
    Ok(Outcome {
        done,
        stopped,
        ..Default::default()
    })
}

fn progress(h: &JobHandle, done: u64, total: Option<u64>) {
    // An estimate can be short; a bar past its end says nothing.
    match total.filter(|t| *t > 0 && *t >= done) {
        Some(t) => h.set_progress(Progress::Fraction(done as f32 / t as f32)),
        None => h.set_progress(Progress::Indeterminate),
    }
    h.set_message(done.to_string());
}

/// What an import does with the file.
#[derive(Debug, Clone)]
pub struct Import {
    pub path: PathBuf,
    /// CSV: each column's type.
    pub columns: Vec<Column>,
    pub mode: WriteMode,
    pub batch: usize,
    /// Go on past a bad row, or stop at the first.
    pub skip_bad: bool,
    /// Read and check the file, and write nothing.
    pub dry_run: bool,
}

/// Write the file's documents into `c`. What was written stays when it is
/// stopped or fails.
pub async fn import(
    store: &mut dyn DocStore,
    c: &ContainerRef,
    ask: &Import,
    h: &JobHandle,
) -> Result<Outcome, String> {
    let token = h.cancel_token();
    let mut rows = crate::import::open(&ask.path, &ask.columns)?;
    let mut out = Outcome::default();
    let mut row = 0;
    loop {
        let want = ask.batch.max(1);
        let (back, batch) = tokio::task::spawn_blocking(move || {
            let batch: Vec<_> = rows.by_ref().take(want).collect();
            (rows, batch)
        })
        .await
        .map_err(|e| e.to_string())?;
        rows = back;
        if batch.is_empty() {
            return Ok(out);
        }
        let mut docs: Vec<(u64, Value)> = Vec::with_capacity(batch.len());
        let mut stop = false;
        let mut left_out = Vec::new();
        for r in batch {
            row += 1;
            match r.and_then(|d| match ask.mode.check(&d) {
                Ok(()) => Ok(d),
                Err(why) => Err(BadRow { row, why }),
            }) {
                Ok(d) => docs.push((row, d)),
                Err(bad) => {
                    left_out.push(bad);
                    if !ask.skip_bad {
                        stop = true;
                        break;
                    }
                }
            }
        }
        // The rows before a bad one are still written, as they would have
        // been had they been in the batch before.
        if ask.dry_run {
            out.done += docs.len() as u64;
        } else if !docs.is_empty() {
            let (numbers, docs): (Vec<u64>, Vec<Value>) = docs.into_iter().unzip();
            // A batch on its way is not cut: what it wrote would not be known.
            let refused = store
                .write_batch(c, docs, &ask.mode)
                .await
                .map_err(|e| e.to_string())?;
            out.done += (numbers.len() - refused.len()) as u64;
            stop |= !refused.is_empty() && !ask.skip_bad;
            for (i, why) in refused {
                left_out.push(BadRow {
                    row: numbers[i],
                    why,
                });
            }
        }
        // As the file has them, whoever found them bad.
        left_out.sort_by_key(|b| b.row);
        for bad in left_out {
            out.fail(bad);
        }
        progress(h, out.done, None);
        if stop {
            return Ok(out);
        }
        if token.is_cancelled() {
            out.stopped = true;
            return Ok(out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::{
        BulkSummary, ContainerInfo, Document, FindSummary, IndexInfo, PutMode, Scope, StoreKind,
    };

    type Res<T> = crate::store::Result<T>;

    /// A store that makes its documents as they are asked for.
    struct Made {
        total: u64,
        /// The file an export is writing, to see that it grows.
        part: PathBuf,
        /// Cancel once this many were read.
        cancel_at: Option<(u64, JobHandle)>,
        /// Documents read and not yet in the file, at the most.
        behind: u64,
    }

    #[async_trait::async_trait]
    impl DocStore for Made {
        fn kind(&self) -> StoreKind {
            StoreKind::Mongo
        }
        fn version(&self) -> &str {
            ""
        }
        async fn databases(&mut self) -> Res<Vec<String>> {
            unreachable!()
        }
        async fn containers(&mut self, _: &Scope) -> Res<Vec<ContainerInfo>> {
            unreachable!()
        }
        async fn find(&mut self, _: &ContainerRef, _: &Query) -> Res<(Vec<Document>, FindSummary)> {
            unreachable!()
        }
        async fn read_batch(
            &mut self,
            _: &ContainerRef,
            _: &Query,
            from: Option<Value>,
            size: usize,
        ) -> Res<(Vec<Document>, Option<Value>)> {
            let at = from.and_then(|v| v.as_u64()).unwrap_or(0);
            // Every document is the same length, so the file says how many
            // of those already given out are in it.
            let on_disk = std::fs::metadata(&self.part).map_or(0, |m| m.len());
            self.behind = self.behind.max(at.saturating_sub(on_disk / DOC_BYTES));
            let to = self.total.min(at + size as u64);
            if let Some((n, job)) = &self.cancel_at
                && to >= *n
            {
                job.cancel_token().cancel();
            }
            let docs = (at..to)
                .map(|i| Document::new(doc(i), i.to_string(), None))
                .collect();
            Ok((docs, (to < self.total).then(|| to.into())))
        }
        async fn count(&mut self, _: &ContainerRef, _: &str) -> Res<u64> {
            unreachable!()
        }
        async fn put(&mut self, _: &ContainerRef, _: &Document, _: PutMode) -> Res<Document> {
            unreachable!()
        }
        async fn delete(&mut self, _: &ContainerRef, _: &Document) -> Res<()> {
            unreachable!()
        }
        async fn delete_many(&mut self, _: &ContainerRef, _: &str, _: bool) -> Res<BulkSummary> {
            unreachable!()
        }
        async fn indexes(&mut self, _: &ContainerRef) -> Res<Vec<IndexInfo>> {
            unreachable!()
        }
    }

    fn doc(i: u64) -> Value {
        serde_json::json!({"_id": format!("{i:08}"), "text": "x".repeat(80)})
    }

    /// One line of [`doc`]s in a JSON Lines file.
    const DOC_BYTES: u64 = 109;

    /// Export `total` made documents, cancelled at `cancel_at`; how it
    /// ended, how far the file was behind, and the file.
    fn exported(total: u64, cancel_at: Option<u64>, format: Format) -> (Outcome, u64, String) {
        let dir = tempfile::tempdir().expect("a folder");
        let path = dir.path().join("out.json");
        let part = crate::export::beside(&path, "part");
        let rt =
            hs_core::runtime::AppRuntime::new(std::sync::Arc::new(hs_core::runtime::NoopWaker))
                .expect("runtime");
        let (tx, rx) = std::sync::mpsc::channel();
        let to = path.clone();
        hs_core::jobs::Jobs::new(rt.clone()).spawn("test", "nosql", move |h| async move {
            let mut store = Made {
                total,
                part,
                cancel_at: cancel_at.map(|n| (n, h.clone())),
                behind: 0,
            };
            let c = ContainerRef::new("shop", "made");
            let q = Query::default();
            let out = export(&mut store, &c, &q, (&to, format), None, &h).await;
            let _ = tx.send((out, store.behind));
            Ok(())
        });
        let (out, behind) = rx
            .recv_timeout(std::time::Duration::from_secs(120))
            .expect("the job");
        let out = out.expect("exported");
        let text = std::fs::read_to_string(&path).expect("the file");
        let left = std::fs::read_dir(dir.path()).expect("the folder").count();
        assert_eq!(left, 1, "nothing beside the file");
        (out, behind, text)
    }

    #[test]
    fn a_large_export_is_on_the_disk_as_it_is_read() {
        let line = serde_json::to_string(&doc(1)).expect("json");
        assert_eq!(line.len() as u64 + 1, DOC_BYTES);
        let (out, behind, text) = exported(100_000, None, Format::JsonLines);
        assert_eq!((out.done, out.stopped), (100_000, false));
        assert_eq!(text.lines().count(), 100_000);
        // What is not in the file yet is the write buffer's, not a batch.
        assert!(behind < BATCH as u64, "{behind} documents held");
    }

    #[test]
    fn a_cancelled_export_leaves_a_whole_file() {
        for format in [Format::Json, Format::Csv] {
            let (out, _, text) = exported(10_000, Some(1_500), format);
            assert!(out.stopped);
            assert!((1..10_000).contains(&out.done), "{}", out.done);
            let n = match format {
                Format::Csv => csv::Reader::from_reader(text.as_bytes())
                    .into_records()
                    .collect::<Result<Vec<_>, _>>()
                    .expect("whole rows")
                    .len(),
                _ => serde_json::from_str::<Vec<Value>>(&text)
                    .expect("a whole array")
                    .len(),
            };
            assert_eq!(n as u64, out.done);
        }
    }
}
