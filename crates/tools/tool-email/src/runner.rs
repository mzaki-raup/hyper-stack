//! A tab's session (`docs/tools/email.md` §7): one task on the tokio
//! runtime builds the provider, reads the server's facts, then serves the
//! tab's requests one at a time. The tab sends [`Cmd`]s through a bounded
//! channel and reads [`Shared`] at frame start; nothing here runs on the
//! UI thread and nothing calls `block_on`.
//!
//! What is read lives in memory only and goes with the tab (§6). Log
//! lines name a count, never a subject, a recipient or the search text.

use std::sync::Arc;

use hs_core::runtime::AppRuntime;
use parking_lot::Mutex;
use tokio::sync::mpsc;

use crate::profile::ConnectConfig;
use crate::provider::{self, Caps, ListQuery, Listing, MailError, Product, ServerInfo};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Status {
    Connecting,
    Ready,
    Failed(MailError),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cmd {
    /// A page of the list, searched as the query says.
    List(ListQuery),
    /// The facts and the page on screen, again. Several waiting are one.
    Refresh,
}

/// What the session task writes and the tab reads.
#[derive(Debug)]
pub struct Shared {
    pub status: Status,
    pub info: ServerInfo,
    pub caps: Caps,
    /// The newest answer to a list, with the query it answers; the tab
    /// takes it once.
    pub listing: Option<(ListQuery, Result<Listing, MailError>)>,
    /// A list is being read.
    pub busy: bool,
}

/// One tab's connection. Dropping it ends the task.
pub struct Session {
    shared: Arc<Mutex<Shared>>,
    tx: mpsc::Sender<Cmd>,
    task: tokio::task::JoinHandle<()>,
}

impl Session {
    /// Start connecting; the status is `Connecting` until the facts are
    /// read. The HTTP client (and its CA file) is built inside the task.
    pub fn spawn(runtime: &AppRuntime, cfg: ConnectConfig) -> Session {
        let caps = Product::of_kind(&cfg.kind)
            .map(Product::caps)
            .unwrap_or(Product::Mailpit.caps());
        let shared = Arc::new(Mutex::new(Shared {
            status: Status::Connecting,
            info: ServerInfo::default(),
            caps,
            listing: None,
            busy: false,
        }));
        let (tx, mut rx) = mpsc::channel::<Cmd>(8);
        let sh = shared.clone();
        let waker = runtime.waker();
        let task = runtime.spawn(async move {
            let started = async {
                let p = provider::open(&cfg)?;
                let info = p.info().await?;
                Ok::<_, MailError>((p, info))
            }
            .await;
            let p = match started {
                Ok((p, info)) => {
                    let mut g = sh.lock();
                    g.info = info;
                    g.caps = p.caps();
                    g.status = Status::Ready;
                    p
                }
                Err(e) => {
                    sh.lock().status = Status::Failed(e);
                    waker.request_repaint();
                    return;
                }
            };
            waker.request_repaint();
            let mut last: Option<ListQuery> = None;
            let mut pending = None;
            while let Some(cmd) =
                hs_core::runtime::next_coalesced(&mut rx, &mut pending, &Cmd::Refresh).await
            {
                let q = match cmd {
                    Cmd::List(q) => q,
                    Cmd::Refresh => {
                        if let Ok(info) = p.info().await {
                            sh.lock().info = info;
                        }
                        match last.clone() {
                            Some(q) => q,
                            None => continue,
                        }
                    }
                };
                sh.lock().busy = true;
                waker.request_repaint();
                let r = p.list(&q).await;
                match &r {
                    Ok(l) => tracing::debug!(
                        "email: listed {} of {} messages",
                        l.messages.len(),
                        l.matched
                    ),
                    Err(_) => tracing::debug!("email: a list failed"),
                }
                {
                    let mut g = sh.lock();
                    g.busy = false;
                    g.listing = Some((q.clone(), r));
                }
                last = Some(q);
                waker.request_repaint();
            }
        });
        Session { shared, tx, task }
    }

    pub fn status(&self) -> Status {
        self.shared.lock().status.clone()
    }

    pub fn info(&self) -> ServerInfo {
        self.shared.lock().info.clone()
    }

    pub fn caps(&self) -> Caps {
        self.shared.lock().caps
    }

    pub fn busy(&self) -> bool {
        self.shared.lock().busy
    }

    /// The newest list answer, once.
    pub fn take_listing(&self) -> Option<(ListQuery, Result<Listing, MailError>)> {
        self.shared.lock().listing.take()
    }

    /// Queue a request. A full queue refuses it: the caller asks again.
    pub fn send(&self, cmd: Cmd) -> bool {
        self.tx.try_send(cmd).is_ok()
    }
}

impl Drop for Session {
    fn drop(&mut self) {
        self.task.abort();
    }
}
