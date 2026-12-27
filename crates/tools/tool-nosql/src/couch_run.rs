//! What only a CouchDB session is asked: design documents, views and
//! replications (FEAT-0213, FEAT-0214). Beside [`crate::runner`], which
//! hands these over, so the trait every store has does not grow by them.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use serde_json::Value;
use tokio::sync::watch;

use crate::couch::{CouchStore, encode_id};
use crate::runner::{Load, Shared, cancellable, is_cancel};
use crate::store::{Error, Result};
use crate::views::{Design, ViewPage, ViewQuery};

/// A view: its database, its design document, its name.
#[derive(Debug, Clone, Default, PartialEq, Eq, Hash)]
pub struct ViewRef {
    pub db: String,
    pub design: String,
    pub view: String,
}

#[derive(Debug, Clone)]
pub enum CouchCmd {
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
}

pub async fn serve(
    cmd: CouchCmd,
    store: &mut CouchStore,
    shared: &Arc<Mutex<Shared>>,
    cancel: &mut watch::Receiver<u64>,
) {
    match cmd {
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

impl CouchStore {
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
