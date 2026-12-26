//! Reading a sample of a collection for the Schema tab (docs/tools/nosql.md
//! §9), as a Job on a session of its own, so the tab stays free meanwhile.

use std::sync::Arc;

use hs_core::jobs::{JobHandle, JobId, Jobs, Progress};
use parking_lot::Mutex;

use crate::runner::Load;
use crate::schema::Schema;
use crate::store::{ContainerRef, DocStore, Opening, Query, Result};

/// Documents asked for at a time.
const BATCH: usize = 200;

/// What a sample said, laid out once for the table.
pub struct Sampled {
    pub schema: Schema,
    /// Field, types, present, example: the table's rows.
    pub rows: Vec<Vec<String>>,
}

impl From<Schema> for Sampled {
    fn from(schema: Schema) -> Self {
        let rows = schema
            .fields()
            .into_iter()
            .map(|f| {
                let (types, present) = (f.types_text(), f.present_text());
                vec![f.path, types, present, f.example]
            })
            .collect();
        Self { schema, rows }
    }
}

/// The shape of `size` documents: a random sample where the store can take
/// one and it is wanted, else the first ones. `seen` hears how many are in.
pub async fn read(
    store: &mut dyn DocStore,
    c: &ContainerRef,
    size: usize,
    random: bool,
    mut seen: impl FnMut(u64) + Send,
) -> Result<Schema> {
    let mut schema = Schema::default();
    if random && store.kind().samples_at_random() {
        let stage = format!(r#"[{{"$sample": {{"size": {size}}}}}]"#);
        for d in store.aggregate(c, &stage, size as i64).await? {
            schema.add(&d.json);
        }
        seen(schema.docs);
        return Ok(schema);
    }
    let mut from = None;
    loop {
        let want = BATCH.min(size - schema.docs as usize);
        let (docs, next) = store.read_batch(c, &Query::default(), from, want).await?;
        for d in &docs {
            schema.add(&d.json);
        }
        seen(schema.docs);
        from = next;
        if from.is_none() || schema.docs as usize >= size {
            return Ok(schema);
        }
    }
}

/// [`read`] as a Job; the answer goes to `to`.
pub fn spawn(
    jobs: &Jobs,
    title: String,
    cancelled: String,
    open: Opening,
    (c, size, random): (ContainerRef, usize, bool),
    to: Arc<Mutex<Load<Arc<Sampled>>>>,
) -> JobId {
    *to.lock() = Load::Loading;
    jobs.spawn(title, "nosql", move |h: JobHandle| async move {
        let token = h.cancel_token();
        let work = async {
            let mut store = open.await?;
            read(store.as_mut(), &c, size, random, |n| {
                h.set_progress(Progress::Fraction(n as f32 / size as f32));
            })
            .await
            .map_err(|e| e.to_string())
        };
        // Dropping the work drops its session with it.
        let r = tokio::select! {
            _ = token.cancelled() => Err(cancelled),
            r = work => r,
        };
        let (load, end) = match r {
            Ok(schema) => (Load::Ready(Arc::new(schema.into())), Ok(())),
            Err(e) => (Load::Failed(e.clone()), Err(e)),
        };
        *to.lock() = load;
        end
    })
    .id()
}
