//! What only a CouchDB session is asked: design documents, views and
//! replications (FEAT-0213, FEAT-0214). Beside [`crate::runner`], which
//! hands these over, so the trait every store has does not grow by them.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::watch;

use crate::couch::{CouchStore, encode_id};
use crate::replication::Replication;
use crate::runner::{Load, Noted, Shared, Write, cancellable, is_cancel};
use crate::store::{Error, Result};
use crate::views::{Design, ViewPage, ViewQuery};

/// A view: its database, its design document, its name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ViewRef {
    pub db: String,
    pub design: String,
    pub view: String,
}

/// A new replication's document. It holds passwords, so it prints nothing.
#[derive(Clone)]
pub struct NewReplication(pub Value);

impl std::fmt::Debug for NewReplication {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("NewReplication(…)")
    }
}

#[derive(Debug, Clone)]
pub enum CouchCmd {
    /// What the server's scheduler says of every replication.
    Replications,
    Replicate(NewReplication),
    /// Delete a replication's document, which stops it.
    StopReplication {
        doc_id: String,
    },
    Designs {
        db: String,
    },
    Query {
        view: ViewRef,
        query: ViewQuery,
        has_reduce: bool,
    },
    /// The document a row came from.
    Doc {
        db: String,
        id: String,
    },
    /// Write a design document, or take it away when `doc` is `None`.
    SaveDesign {
        db: String,
        design: String,
        rev: String,
        doc: Option<Value>,
    },
}

impl CouchCmd {
    /// What this writes, for the audit log. A replication's document holds
    /// passwords: only its id is named.
    pub(crate) fn written(&self) -> Option<Write> {
        let (verb, target) = match self {
            CouchCmd::Replicate(doc) => (
                "start replication",
                doc.0["_id"].as_str().unwrap_or_default().to_string(),
            ),
            CouchCmd::StopReplication { doc_id } => ("stop replication", doc_id.clone()),
            CouchCmd::SaveDesign {
                db, design, doc, ..
            } => (
                if doc.is_some() {
                    "save design"
                } else {
                    "delete design"
                },
                format!("{db}/_design/{design}"),
            ),
            _ => return None,
        };
        Some(Write {
            verb,
            target,
            detail: String::new(),
        })
    }
}

/// What the tabs read each frame.
#[derive(Default)]
pub struct CouchShared {
    /// Design documents per database.
    pub designs: HashMap<String, Load<Vec<Design>>>,
    pub page: Load<Arc<ViewPage>>,
    pub page_of: Option<ViewRef>,
    /// Bumped with every answer, so the table drops its selection.
    pub page_run: u64,
    pub doc: Load<Value>,
    /// A design document is being written; its dialog waits for one of the
    /// next two.
    pub saving: bool,
    pub saved: bool,
    pub save_error: Option<String>,
    pub replications: Load<Vec<Replication>>,
    /// Bumped with every list read.
    pub replications_run: u64,
    /// A replication is being started; its dialog waits for one of the
    /// next two.
    pub starting: bool,
    pub started: bool,
    pub start_error: Option<String>,
    /// Why one could not be cancelled, or that it was.
    pub stopped: Option<std::result::Result<(), String>>,
}

pub(crate) async fn serve(
    cmd: CouchCmd,
    store: &mut CouchStore,
    shared: &Arc<Mutex<Shared>>,
    cancel: &mut watch::Receiver<u64>,
    noted: &Noted<'_>,
) {
    match cmd {
        CouchCmd::Replications => {
            let r = cancellable(cancel, store.replications()).await;
            put_replications(shared, r);
        }
        CouchCmd::Replicate(doc) => {
            shared.lock().couch.starting = true;
            let r = store.replicate(&doc.0).await;
            noted.done(&r);
            let list = store.replications().await;
            {
                let mut sh = shared.lock();
                sh.couch.starting = false;
                match r {
                    Ok(()) => sh.couch.started = true,
                    Err(e) => sh.couch.start_error = Some(e.to_string()),
                }
            }
            put_replications(shared, list);
        }
        CouchCmd::StopReplication { doc_id } => {
            let r = store.stop_replication(&doc_id).await;
            noted.done(&r);
            let list = store.replications().await;
            shared.lock().couch.stopped = Some(r.map_err(|e| e.to_string()));
            put_replications(shared, list);
        }
        CouchCmd::Designs { db } => {
            shared
                .lock()
                .couch
                .designs
                .insert(db.clone(), Load::Loading);
            let load = match cancellable(cancel, store.designs(&db)).await {
                Ok(d) => Load::Ready(d),
                Err(e) => Load::Failed(e.to_string()),
            };
            shared.lock().couch.designs.insert(db, load);
        }
        CouchCmd::Query {
            view,
            query,
            has_reduce,
        } => {
            {
                let mut sh = shared.lock();
                sh.couch.page = Load::Loading;
                sh.couch.page_of = Some(view.clone());
            }
            let r = cancellable(cancel, store.view(&view, &query, has_reduce)).await;
            let mut sh = shared.lock();
            // Another view may have been picked meanwhile.
            if sh.couch.page_of.as_ref() == Some(&view) {
                sh.couch.page_run += 1;
                sh.couch.page = match r {
                    Ok(p) => Load::Ready(Arc::new(p)),
                    Err(e) if is_cancel(&e) => Load::Failed(crate::runner::CANCELLED.into()),
                    Err(e) => Load::Failed(e.to_string()),
                };
            }
        }
        CouchCmd::Doc { db, id } => {
            shared.lock().couch.doc = Load::Loading;
            let load = match cancellable(cancel, store.document(&db, &id)).await {
                Ok(d) => Load::Ready(d),
                Err(e) => Load::Failed(e.to_string()),
            };
            shared.lock().couch.doc = load;
        }
        CouchCmd::SaveDesign {
            db,
            design,
            rev,
            doc,
        } => {
            shared.lock().couch.saving = true;
            let r = store.save_design(&db, &design, &rev, doc.as_ref()).await;
            let read = store.designs(&db).await;
            let mut sh = shared.lock();
            sh.couch.saving = false;
            match r {
                Ok(()) => sh.couch.saved = true,
                Err(e) => sh.couch.save_error = Some(e.to_string()),
            }
            // Read again either way: a conflict means that it has changed.
            if let Ok(d) = read {
                sh.couch.designs.insert(db, Load::Ready(d));
            }
        }
    }
}

fn put_replications(shared: &Arc<Mutex<Shared>>, r: Result<Vec<Replication>>) {
    let mut sh = shared.lock();
    sh.couch.replications_run += 1;
    sh.couch.replications = match r {
        Ok(list) => Load::Ready(list),
        Err(e) => Load::Failed(e.to_string()),
    };
}

impl CouchStore {
    pub async fn replications(&self) -> Result<Vec<Replication>> {
        let answer = self.get("/_scheduler/docs?limit=1000").await?;
        Ok(crate::replication::rows(&answer))
    }

    pub async fn replicate(&self, doc: &Value) -> Result<()> {
        self.post("/_replicator", doc).await.map(|_| ())
    }

    pub async fn stop_replication(&self, doc_id: &str) -> Result<()> {
        let path = format!("/_replicator/{}", encode_id(doc_id));
        // Its revision moves as the server writes its state into it.
        let doc = self.get(&path).await?;
        let rev = encode_id(doc["_rev"].as_str().unwrap_or_default());
        let req = self.request(reqwest::Method::DELETE, &format!("{path}?rev={rev}"));
        self.send(req).await.map(|_| ())
    }

    pub async fn designs(&self, db: &str) -> Result<Vec<Design>> {
        let path = format!("/{}/_design_docs?include_docs=true", encode_id(db));
        Ok(crate::views::designs(&self.get(&path).await?))
    }

    pub async fn view(&self, v: &ViewRef, q: &ViewQuery, has_reduce: bool) -> Result<ViewPage> {
        let params: Vec<String> = crate::views::params(q, has_reduce)?
            .iter()
            .map(|(k, v)| format!("{k}={}", encode_id(v)))
            .collect();
        let path = format!(
            "/{}/_design/{}/_view/{}?{}",
            encode_id(&v.db),
            encode_id(&v.design),
            encode_id(&v.view),
            params.join("&")
        );
        Ok(crate::views::page(&self.get(&path).await?, q.limit))
    }

    pub async fn document(&self, db: &str, id: &str) -> Result<Value> {
        self.get(&format!("/{}/{}", encode_id(db), encode_id(id)))
            .await
    }

    /// Write a design document, or delete the revision `rev` of it. A newer
    /// one on the server is a conflict, and stays.
    pub async fn save_design(
        &self,
        db: &str,
        design: &str,
        rev: &str,
        doc: Option<&Value>,
    ) -> Result<()> {
        let path = format!("/{}/_design/{}", encode_id(db), encode_id(design));
        let req = match doc {
            Some(d) => self.request(reqwest::Method::PUT, &path).json(d),
            None => self.request(
                reqwest::Method::DELETE,
                &format!("{path}?rev={}", encode_id(rev)),
            ),
        };
        self.send(req)
            .await
            .map(|_| ())
            .map_err(|e| match e.code.as_deref() {
                Some("conflict") => Error::msg(
                    "the design document has changed on the server since it was read. \
                     Copy what you typed, and open Edit View again for the newer one.",
                ),
                // Its message says as much.
                Some("compilation_error") => Error::msg(e.message),
                _ => e,
            })
    }
}
