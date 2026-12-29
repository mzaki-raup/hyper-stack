//! The tab's session, owned by one task on the tokio runtime. The UI sends
//! [`Cmd`]s through a bounded channel and reads [`Shared`] at frame start;
//! nothing here ever runs on the UI thread (ADR-013).
//!
//! A read (the tree, a page, a count, the indexes) can be cancelled: the
//! UI bumps the [`Cancel`] it holds, and the read in flight is dropped -
//! the driver stops waiting for it - and says so. Dropping the tab drops
//! that handle, which cancels whatever is still reading. A write is never
//! cancelled half way.

use std::collections::HashMap;
use std::sync::Arc;

use parking_lot::Mutex;
use tokio::sync::{mpsc, watch};

use crate::indexes::IndexSpec;
use crate::store::{
    BulkSummary, Catalog, ContainerInfo, ContainerRef, DocStore, Document, Error, FindSummary,
    IndexInfo, PutMode, Query, Scope, StoreKind,
};

#[derive(Debug, Clone, PartialEq)]
pub enum Status {
    Connecting,
    Ready { kind: StoreKind, version: String },
    Failed(String),
}

#[derive(Debug, Clone, Default, PartialEq)]
pub enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

impl<T> Load<T> {
    pub fn ready(&self) -> Option<&T> {
        match self {
            Load::Ready(v) => Some(v),
            _ => None,
        }
    }
}

/// A server's plan: read into a tree where its shape is known, and as text.
pub struct Explained {
    pub plan: Option<crate::plan::Plan>,
    pub json: String,
}

pub enum Cmd {
    /// The user agreed to a scan; the read it held up is sent again after.
    AgreeToScan {
        container: ContainerRef,
    },
    /// What only a CouchDB session is asked.
    Couch(crate::couch_run::CouchCmd),
    Databases,
    Containers {
        database: String,
    },
    Find {
        container: ContainerRef,
        query: Query,
    },
    Count {
        container: ContainerRef,
        filter: String,
    },
    Save {
        container: ContainerRef,
        doc: Document,
        mode: PutMode,
    },
    Delete {
        container: ContainerRef,
        doc: Document,
    },
    DeleteMany {
        container: ContainerRef,
        filter: String,
        dry_run: bool,
    },
    Indexes {
        container: ContainerRef,
    },
    CreateIndex {
        container: ContainerRef,
        spec: IndexSpec,
    },
    /// `name` is for the message; `handle` is what is dropped.
    DropIndex {
        container: ContainerRef,
        name: String,
        handle: String,
    },
    Aggregate {
        container: ContainerRef,
        pipeline: String,
        limit: i64,
    },
    Explain {
        container: ContainerRef,
        query: Query,
    },
    /// The statement that would save a document (a store that reviews its
    /// writes): an insert when `original` is `None`. It lands in
    /// [`Shared::review`]; nothing is written.
    Plan {
        container: ContainerRef,
        original: Option<Document>,
        edited: Document,
    },
    /// The statement that would delete a document, for the review.
    PlanDelete {
        container: ContainerRef,
        doc: Document,
    },
    /// Run the statement the review showed, as it was shown.
    RunReviewed {
        container: ContainerRef,
        statement: String,
        what: WriteKind,
    },
    /// The console: one statement, a page at a time. Only a `read` can be
    /// cancelled; a write or a schema change is never dropped half way.
    Console {
        statement: String,
        limit: i64,
        page: Option<Vec<u8>>,
        read: bool,
    },
    /// The schema, for the console's completion.
    Catalog,
}

/// The console's own results, apart from Find's (a sub-tab keeps its own
/// state).
#[derive(Debug, Clone, Default)]
pub struct Console {
    pub running: bool,
    pub docs: Arc<Vec<Document>>,
    pub summary: Option<FindSummary>,
    pub error: Option<String>,
    /// Bumped when a run ends, so the grid resets and History records it.
    pub run_id: u64,
    /// The last run: its statement, its row count, whether it ran.
    pub last: Option<(String, usize, bool)>,
}

/// What a reviewed statement does, for its review's words and its toast.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WriteKind {
    Insert,
    Update,
    Delete,
}

/// A read that would scan a large table, waiting for the user's word.
pub struct ScanAsk {
    pub container: ContainerRef,
    pub bytes: u64,
    pub again: Cmd,
}

/// A statement waiting for the user's look before it runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Review {
    pub container: ContainerRef,
    pub statement: String,
    pub what: WriteKind,
}

/// The UI's side of a read's cancel: [`Cancel::cancel`] drops the read in
/// flight. Dropping it cancels too.
pub struct Cancel(watch::Sender<u64>);

impl Cancel {
    pub fn cancel(&self) {
        self.0.send_modify(|n| *n = n.wrapping_add(1));
    }
}

/// What the UI reads each frame.
#[derive(Default)]
pub struct Shared {
    pub status: Option<Status>,
    pub databases: Load<Vec<String>>,
    /// Containers per database, filled as the tree opens.
    pub containers: HashMap<String, Load<Vec<ContainerInfo>>>,
    pub docs: Arc<Vec<Document>>,
    pub summary: Option<FindSummary>,
    pub finding: bool,
    /// An exact count the user asked for.
    pub count: Option<u64>,
    pub indexes: Load<Vec<IndexInfo>>,
    /// The container `indexes` is of: a list is never shown, or dropped
    /// from, under another one.
    pub indexes_of: Option<ContainerRef>,
    /// An index is being created; its dialog waits for one of the next two.
    pub index_busy: bool,
    pub index_made: bool,
    pub index_error: Option<String>,
    /// The plan of the last Explain, read off the UI thread, and the
    /// container it was asked of.
    pub explain: Load<Arc<Explained>>,
    pub explain_of: Option<ContainerRef>,
    /// A bulk delete's count, waiting for the dialog.
    pub bulk: Option<BulkSummary>,
    /// A count is being read (it can be a full scan).
    pub counting: bool,
    /// Why the last Find failed, for the pane's error state.
    pub find_error: Option<String>,
    pub scan_ask: Option<ScanAsk>,
    /// A planned write, waiting for its review.
    pub review: Option<Review>,
    /// Bumped after a reviewed write ran, so the tab reads its page again
    /// and says which write it was ([`Shared::last_write`]).
    pub written: u64,
    pub last_write: Option<WriteKind>,
    /// An import has ended with something written; true when into a
    /// container the tree may not have yet.
    pub imported: Option<bool>,
    /// A copy that stopped short, its form ready to go on (FEAT-0212).
    pub(crate) copy_left: Option<crate::copy_ui::CopyForm>,
    /// A save whose edit changed nothing: a note, not a failure.
    pub nothing_changed: bool,
    pub couch: crate::couch_run::CouchShared,
    pub console: Console,
    pub catalog: Option<Catalog>,
    /// (ok, text) drained as toasts.
    pub messages: Vec<(bool, String)>,
    /// Bumped when `docs` is replaced, so the view resets its selection.
    pub run_id: u64,
    pub busy: bool,
    /// The tab's guard as it is now, set on every frame: a write that waited
    /// in the queue is asked about again when its turn comes (BUG-0212).
    pub read_only: bool,
}

impl Shared {
    fn say(&mut self, ok: bool, text: impl Into<String>) {
        self.messages.push((ok, text.into()));
    }

    /// A sentence for the toast: "Could not save: …", never the bare
    /// verb as a prefix ("save: …"), which reads as code (BUG-0152).
    fn fail(&mut self, what: &str, e: &Error) {
        self.say(false, format!("Could not {what}: {e}"));
    }
}

/// Connect and serve commands until the channel closes. The [`Cancel`]
/// cancels the read in flight.
pub fn spawn(
    runtime: &hs_core::runtime::AppRuntime,
    open: impl std::future::Future<Output = Result<Box<dyn DocStore>, String>> + Send + 'static,
    shared: Arc<Mutex<Shared>>,
    audit: hs_core::audit::Scope,
) -> (mpsc::Sender<Cmd>, Cancel) {
    let (tx, mut rx) = mpsc::channel::<Cmd>(16);
    let (cancel_tx, cancel_rx) = watch::channel(0_u64);
    let waker = runtime.waker();
    shared.lock().status = Some(Status::Connecting);
    runtime.spawn(async move {
        let mut store = match open.await {
            Ok(s) => s,
            Err(e) => {
                shared.lock().status = Some(Status::Failed(e));
                waker.request_repaint();
                return;
            }
        };
        {
            let mut sh = shared.lock();
            sh.status = Some(Status::Ready {
                kind: store.kind(),
                version: store.version().to_string(),
            });
            sh.databases = Load::Loading;
        }
        waker.request_repaint();
        load_databases(store.as_mut(), &shared).await;
        waker.request_repaint();
        while let Some(cmd) = rx.recv().await {
            let mut cancel = cancel_rx.clone();
            cancel.mark_unchanged();
            if refused(&cmd, &shared, &audit) {
                waker.request_repaint();
                continue;
            }
            serve(cmd, store.as_mut(), &shared, &mut cancel, &audit).await;
            shared.lock().busy = false;
            waker.request_repaint();
        }
    });
    (tx, Cancel(cancel_tx))
}

/// The databases, sorted - except a store that orders its own (Cassandra
/// puts the user's keyspaces before the `system*` ones).
async fn load_databases(store: &mut dyn DocStore, shared: &Arc<Mutex<Shared>>) {
    shared.lock().databases = Load::Loading;
    match store.databases().await {
        Ok(mut dbs) => {
            if store.kind() != StoreKind::Cassandra {
                dbs.sort();
            }
            shared.lock().databases = Load::Ready(dbs);
        }
        Err(e) => shared.lock().databases = Load::Failed(e.to_string()),
    }
}

/// What a cancelled read says. It is no failure: a page or a count that
/// was cancelled shows no error, and a tree or Indexes pane that was
/// cancelled words it through Fluent.
pub const CANCELLED: &str = "cancelled";

pub(crate) fn is_cancel(e: &Error) -> bool {
    e.message == CANCELLED
}

/// Run `read`, or stop waiting for it when the tab cancels (or is gone).
/// The cancel is checked first, so a read whose answer is already there
/// still loses to a cancel that came before it (GOTCHAS: `select!` picks
/// at random among ready branches).
pub(crate) async fn cancellable<T>(
    cancel: &mut watch::Receiver<u64>,
    read: impl std::future::Future<Output = Result<T, Error>>,
) -> Result<T, Error> {
    tokio::select! {
        biased;
        _ = cancel.changed() => Err(Error::msg(CANCELLED)),
        r = read => r,
    }
}

/// A write as the audit log keeps it: the document's id and field names,
/// never a value.
pub(crate) struct Write {
    pub verb: &'static str,
    pub target: String,
    pub detail: String,
}

/// What `cmd` writes; `None` for a read, and for a statement, which is
/// recorded as one.
pub(crate) fn written(cmd: &Cmd) -> Option<Write> {
    let one = |verb, c: &ContainerRef, id: &str, detail: String| {
        let target = if id.is_empty() {
            c.display()
        } else {
            format!("{}/{id}", c.display())
        };
        Some(Write {
            verb,
            target,
            detail,
        })
    };
    let names = |d: &Document| {
        d.json
            .as_object()
            .map(|m| m.keys().cloned().collect::<Vec<_>>().join(", "))
            .unwrap_or_default()
    };
    match cmd {
        Cmd::Save {
            container,
            doc,
            mode,
        } => {
            let verb = if *mode == PutMode::Insert {
                "insert"
            } else {
                "update"
            };
            one(verb, container, &doc.id, names(doc))
        }
        Cmd::Plan {
            container,
            original,
            edited,
        } => {
            let verb = if original.is_some() {
                "update"
            } else {
                "insert"
            };
            one(verb, container, &edited.id, names(edited))
        }
        Cmd::Delete { container, doc } | Cmd::PlanDelete { container, doc } => {
            one("delete", container, &doc.id, String::new())
        }
        Cmd::DeleteMany {
            container,
            filter,
            dry_run: false,
        } => one(
            "delete many",
            container,
            "",
            hs_core::audit::field_names(filter),
        ),
        Cmd::CreateIndex { container, .. } => one("create index", container, "", String::new()),
        Cmd::DropIndex {
            container, name, ..
        } => one("drop index", container, name, String::new()),
        Cmd::Couch(c) => c.written(),
        _ => None,
    }
}

/// Refuse a write while the tab is read-only, and say so where its answer
/// would have been. A statement is refused by the store that takes it.
fn refused(cmd: &Cmd, shared: &Arc<Mutex<Shared>>, audit: &hs_core::audit::Scope) -> bool {
    use crate::couch_run::CouchCmd;
    const WHY: &str = "this connection is read-only";
    let mut sh = shared.lock();
    let Some(w) = written(cmd).filter(|_| sh.read_only) else {
        return false;
    };
    audit.refused(w.verb, &w.target, &w.detail, WHY);
    sh.busy = false;
    match cmd {
        Cmd::CreateIndex { .. } => sh.index_error = Some(WHY.into()),
        Cmd::Couch(CouchCmd::Replicate(_)) => sh.couch.start_error = Some(WHY.into()),
        Cmd::Couch(CouchCmd::SaveDesign { .. }) => sh.couch.save_error = Some(WHY.into()),
        _ => sh.fail(w.verb, &Error::msg(WHY)),
    }
    true
}

/// A command's write, waiting for its answer.
pub(crate) struct Noted<'a> {
    audit: &'a hs_core::audit::Scope,
    what: Option<Write>,
}

impl Noted<'_> {
    pub fn done<T>(&self, r: &std::result::Result<T, Error>) {
        if let Some(w) = &self.what {
            self.audit.done(w.verb, &w.target, &w.detail, r);
        }
    }
}

async fn serve(
    cmd: Cmd,
    store: &mut dyn DocStore,
    shared: &Arc<Mutex<Shared>>,
    cancel: &mut watch::Receiver<u64>,
    audit: &hs_core::audit::Scope,
) {
    let noted = Noted {
        audit,
        what: written(&cmd),
    };
    let large = |e: &Error| e.code.as_deref() == Some(crate::dynamo::LARGE_SCAN);
    match cmd {
        Cmd::AgreeToScan { container } => store.agree_to_scan(&container),
        Cmd::Databases => load_databases(store, shared).await,
        Cmd::Couch(cmd) => {
            if let Some(couch) = store.as_couch() {
                crate::couch_run::serve(cmd, couch, shared, cancel, &noted).await;
            }
        }
        Cmd::Containers { database } => {
            shared
                .lock()
                .containers
                .insert(database.clone(), Load::Loading);
            let scope = Scope {
                database: database.clone(),
            };
            let r = cancellable(cancel, store.containers(&scope)).await;
            let load = match r {
                Ok(c) => Load::Ready(c),
                Err(e) => Load::Failed(e.to_string()),
            };
            shared.lock().containers.insert(database, load);
        }
        Cmd::Find { container, query } => {
            shared.lock().finding = true;
            let r = cancellable(cancel, store.find(&container, &query)).await;
            let mut sh = shared.lock();
            sh.finding = false;
            sh.count = None;
            sh.run_id += 1;
            match r {
                Ok((docs, summary)) => {
                    sh.docs = Arc::new(docs);
                    sh.summary = Some(summary);
                    sh.find_error = None;
                }
                // A cancelled read leaves the page that was there.
                Err(e) if is_cancel(&e) => {}
                Err(e) if large(&e) => {
                    sh.scan_ask = Some(ScanAsk {
                        bytes: store.scan_bytes(&container),
                        again: Cmd::Find {
                            container: container.clone(),
                            query,
                        },
                        container,
                    });
                }
                // Said in the pane, as its error state, not as a toast.
                Err(e) => {
                    sh.docs = Default::default();
                    sh.summary = None;
                    sh.find_error = Some(e.to_string());
                }
            }
        }
        Cmd::Count { container, filter } => {
            shared.lock().counting = true;
            let r = cancellable(cancel, store.count(&container, &filter)).await;
            let mut sh = shared.lock();
            sh.counting = false;
            match r {
                Ok(n) => sh.count = Some(n),
                Err(e) if is_cancel(&e) => {}
                Err(e) if large(&e) => {
                    sh.scan_ask = Some(ScanAsk {
                        bytes: store.scan_bytes(&container),
                        again: Cmd::Count {
                            container: container.clone(),
                            filter,
                        },
                        container,
                    });
                }
                Err(e) => sh.fail("count", &e),
            }
        }
        Cmd::Save {
            container,
            doc,
            mode,
        } => {
            let inserting = mode == PutMode::Insert;
            let r = store.put(&container, &doc, mode).await;
            noted.done(&r);
            match r {
                Ok(saved) => {
                    let mut sh = shared.lock();
                    sh.say(
                        true,
                        if inserting {
                            format!("{} inserted", saved.id)
                        } else {
                            format!("{} saved", saved.id)
                        },
                    );
                    // Keep the list in step with what was written.
                    let docs = Arc::make_mut(&mut sh.docs);
                    if let Some(slot) = docs.iter_mut().find(|d| d.id == saved.id) {
                        *slot = saved;
                    } else {
                        docs.insert(0, saved);
                    }
                }
                Err(e) => shared.lock().fail("save", &e),
            }
        }
        Cmd::Delete { container, doc } => {
            let r = store.delete(&container, &doc).await;
            noted.done(&r);
            match r {
                Ok(()) => {
                    let mut sh = shared.lock();
                    Arc::make_mut(&mut sh.docs).retain(|d| d.id != doc.id);
                    sh.say(true, format!("{} deleted", doc.id));
                }
                Err(e) => shared.lock().fail("delete", &e),
            }
        }
        Cmd::DeleteMany {
            container,
            filter,
            dry_run,
        } => {
            let r = store.delete_many(&container, &filter, dry_run).await;
            noted.done(&r);
            match r {
                Ok(summary) => {
                    let mut sh = shared.lock();
                    if !summary.dry_run {
                        sh.say(true, format!("{} deleted", summary.changed));
                    }
                    sh.bulk = Some(summary);
                }
                Err(e) => shared.lock().fail("delete", &e),
            }
        }
        Cmd::Indexes { container } => {
            {
                let mut sh = shared.lock();
                sh.indexes = Load::Loading;
                sh.indexes_of = Some(container.clone());
            }
            let load = match cancellable(cancel, store.indexes(&container)).await {
                Ok(i) => Load::Ready(i),
                Err(e) => Load::Failed(e.to_string()),
            };
            // Another container's list may have been asked for meanwhile.
            let mut sh = shared.lock();
            if sh.indexes_of.as_ref() == Some(&container) {
                sh.indexes = load;
            }
        }
        Cmd::CreateIndex { container, spec } => {
            shared.lock().index_busy = true;
            let r = store.create_index(&container, &spec).await;
            noted.done(&r);
            let mut sh = shared.lock();
            sh.index_busy = false;
            match r {
                Ok(()) => {
                    sh.index_made = true;
                    // Read again by the tab.
                    sh.indexes = Load::Idle;
                }
                Err(e) => sh.index_error = Some(e.to_string()),
            }
        }
        Cmd::DropIndex {
            container,
            name,
            handle,
        } => {
            let r = store.drop_index(&container, &handle).await;
            noted.done(&r);
            let mut sh = shared.lock();
            match r {
                Ok(()) => {
                    sh.say(true, format!("{name} dropped"));
                    sh.indexes = Load::Idle;
                }
                Err(e) => sh.fail("drop the index", &e),
            }
        }
        Cmd::Aggregate {
            container,
            pipeline,
            limit,
        } => {
            shared.lock().finding = true;
            let r = cancellable(cancel, store.aggregate(&container, &pipeline, limit)).await;
            let mut sh = shared.lock();
            sh.finding = false;
            sh.run_id += 1;
            match r {
                Ok(docs) => {
                    sh.summary = Some(FindSummary {
                        returned: docs.len(),
                        elapsed: std::time::Duration::ZERO,
                        more: false,
                        ..Default::default()
                    });
                    sh.docs = Arc::new(docs);
                }
                Err(e) if is_cancel(&e) => {}
                Err(e) => {
                    sh.docs = Default::default();
                    sh.fail("aggregate", &e);
                }
            }
        }
        Cmd::Explain { container, query } => {
            {
                let mut sh = shared.lock();
                sh.explain = Load::Loading;
                sh.explain_of = Some(container.clone());
            }
            let load = match cancellable(cancel, store.explain(&container, &query)).await {
                Ok(v) => Load::Ready(Arc::new(Explained {
                    plan: crate::plan::read(store.kind(), &v),
                    json: crate::flatten::pretty(&v),
                })),
                Err(e) if is_cancel(&e) => Load::Idle,
                Err(e) => Load::Failed(e.to_string()),
            };
            // Another container may have been opened meanwhile.
            let mut sh = shared.lock();
            if sh.explain_of.as_ref() == Some(&container) {
                sh.explain = load;
            }
        }
        Cmd::Plan {
            container,
            original,
            edited,
        } => {
            let what = if original.is_some() {
                WriteKind::Update
            } else {
                WriteKind::Insert
            };
            match store.plan_put(&container, original.as_ref(), &edited).await {
                Ok(statement) => {
                    shared.lock().review = Some(Review {
                        container,
                        statement,
                        what,
                    })
                }
                Err(e) if e.message == crate::cassandra::cql::NOTHING_CHANGED => {
                    shared.lock().nothing_changed = true
                }
                Err(e) => shared.lock().fail("save", &e),
            }
        }
        Cmd::PlanDelete { container, doc } => match store.plan_delete(&container, &doc).await {
            Ok(statement) => {
                shared.lock().review = Some(Review {
                    container,
                    statement,
                    what: WriteKind::Delete,
                })
            }
            Err(e) => shared.lock().fail("delete", &e),
        },
        Cmd::Console {
            statement,
            limit,
            page,
            read,
        } => {
            shared.lock().console.running = true;
            let run = store.run_statement(&statement, limit, page);
            let r = if read {
                cancellable(cancel, run).await
            } else {
                run.await
            };
            if !read {
                let c = crate::cassandra::console::classify(&statement);
                audit.statement(&statement, true, &c.target.unwrap_or_default(), &r);
            }
            let mut sh = shared.lock();
            let c = &mut sh.console;
            c.running = false;
            c.run_id += 1;
            match r {
                Ok((docs, summary)) => {
                    c.last = Some((statement, docs.len(), true));
                    c.docs = Arc::new(docs);
                    c.summary = Some(summary);
                    c.error = None;
                }
                Err(e) if is_cancel(&e) => {}
                Err(e) => {
                    c.last = Some((statement, 0, false));
                    c.docs = Default::default();
                    c.summary = None;
                    c.error = Some(e.to_string());
                }
            }
        }
        Cmd::Catalog => {
            if let Ok(c) = store.catalog().await {
                shared.lock().catalog = Some(c);
            }
        }
        Cmd::RunReviewed {
            container,
            statement,
            what,
        } => {
            let r = store.run_reviewed(&container, &statement).await;
            audit.statement(&statement, true, &container.display(), &r);
            match r {
                Ok(()) => {
                    let mut sh = shared.lock();
                    sh.last_write = Some(what);
                    sh.written += 1;
                }
                Err(e) => shared.lock().fail(
                    if what == WriteKind::Delete {
                        "delete"
                    } else {
                        "save"
                    },
                    &e,
                ),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_load_only_yields_what_is_ready() {
        let l: Load<Vec<String>> = Load::Loading;
        assert!(l.ready().is_none());
        let l = Load::Ready(vec!["shop".to_string()]);
        assert_eq!(l.ready().map(|v| v.len()), Some(1));
        let l: Load<Vec<String>> = Load::Failed("nope".into());
        assert!(l.ready().is_none());
    }

    /// A read waits for its answer unless the tab cancels it, and a cancel
    /// that came first wins even over an answer that is already there.
    #[test]
    fn a_cancel_stops_waiting_for_a_read() {
        let rt = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap();
        rt.block_on(async {
            let (tx, rx) = watch::channel(0_u64);
            let cancel = Cancel(tx);
            let mut r = rx.clone();
            r.mark_unchanged();
            let ok = cancellable(&mut r, async { Ok::<_, Error>(7) }).await;
            assert_eq!(ok, Ok(7));
            // A read that never answers is cut off by the cancel.
            let mut r = rx.clone();
            r.mark_unchanged();
            let waiting = cancellable(&mut r, std::future::pending::<Result<u8, Error>>());
            cancel.cancel();
            assert_eq!(waiting.await, Err(Error::msg(CANCELLED)));
            // Cancelled before a ready answer: the cancel wins.
            let mut r = rx.clone();
            r.mark_unchanged();
            cancel.cancel();
            assert_eq!(
                cancellable(&mut r, async { Ok::<_, Error>(1) }).await,
                Err(Error::msg(CANCELLED))
            );
            // The tab gone (its handle dropped) cancels too.
            let mut r = rx.clone();
            r.mark_unchanged();
            drop(cancel);
            assert!(
                cancellable(&mut r, std::future::pending::<Result<u8, Error>>())
                    .await
                    .is_err()
            );
        });
    }

    /// BUG-0212: a write that reaches the session while the tab is
    /// read-only is not sent, and says so; a read and a dry run are.
    #[test]
    fn a_queued_write_is_refused_once_the_tab_is_read_only() {
        let dir = tempfile::tempdir().expect("a folder");
        let audit = hs_core::audit::Audit::new(dir.path().into(), Default::default())
            .scope(Default::default());
        let shared = Arc::new(Mutex::new(Shared::default()));
        let delete = |dry_run| Cmd::DeleteMany {
            container: ContainerRef::new("shop", "orders"),
            filter: "{}".into(),
            dry_run,
        };
        assert!(!refused(&delete(false), &shared, &audit));
        shared.lock().read_only = true;
        assert!(refused(&delete(false), &shared, &audit));
        assert!(shared.lock().messages[0].1.contains("read-only"));
        assert!(!refused(&delete(true), &shared, &audit));
        assert!(!refused(&Cmd::Databases, &shared, &audit));
    }

    #[test]
    fn messages_carry_whether_they_went_well() {
        let mut sh = Shared::default();
        sh.say(true, "saved");
        sh.fail("find", &Error::msg("broken"));
        assert_eq!(sh.messages[0], (true, "saved".to_string()));
        assert_eq!(
            sh.messages[1],
            (false, "Could not find: broken".to_string())
        );
    }

    #[test]
    fn a_write_is_named_for_the_audit_log_and_a_read_is_not() {
        let container = ContainerRef::new("shop", "orders");
        let doc = Document {
            json: serde_json::json!({"_id": "o1", "note": "hunter22"}),
            id: "o1".into(),
            rev: None,
        };
        let many = |dry_run| {
            written(&Cmd::DeleteMany {
                container: container.clone(),
                filter: r#"{"note": "hunter22"}"#.into(),
                dry_run,
            })
        };
        assert!(written(&Cmd::Databases).is_none());
        assert!(many(true).is_none(), "a dry run deletes nothing");
        let saved = written(&Cmd::Save {
            container: container.clone(),
            doc,
            mode: PutMode::Insert,
        })
        .expect("a write");
        assert_eq!(
            (saved.verb, saved.target.as_str(), saved.detail.as_str()),
            ("insert", "shop.orders/o1", "_id, note")
        );
        assert_eq!(many(false).expect("a write").detail, "note");
    }
}
