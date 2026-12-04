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
use crate::provider::{
    self, Caps, ListQuery, Listing, MailError, MailProvider, Message, Product, ServerInfo,
};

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
    /// One message and its headers, by the list's id.
    Message(String),
    /// A message's source, when the Raw tab asks.
    Raw(String),
    /// One part's bytes for its preview: the message's id and the part's.
    Part(String, String),
}

/// A message and its headers, as one answer.
pub type Read = (Message, Vec<(String, String)>);

/// An answer for one message (or one part), keyed, so a late answer for a
/// message the user has since left is not shown under the one on screen.
pub type For<K, T> = Option<(K, Result<T, MailError>)>;

/// What the session task writes and the tab reads.
pub struct Shared {
    pub status: Status,
    pub info: ServerInfo,
    pub caps: Caps,
    /// The newest answer to a list, with the query it answers; the tab
    /// takes it once.
    pub listing: Option<(ListQuery, Result<Listing, MailError>)>,
    /// A list is being read.
    pub busy: bool,
    pub message: For<String, Read>,
    pub raw: For<String, Vec<u8>>,
    pub part: For<(String, String), Vec<u8>>,
    /// The provider, once connected: a download runs as a Job of its own
    /// beside the session's queue.
    pub provider: Option<Arc<dyn MailProvider>>,
    /// The mailboxes to pick from (§4.2), read once when connected.
    pub mailboxes: Vec<String>,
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
            message: None,
            raw: None,
            part: None,
            provider: None,
            mailboxes: Vec::new(),
        }));
        let (tx, mut rx) = mpsc::channel::<Cmd>(8);
        let sh = shared.clone();
        let waker = runtime.waker();
        let task = runtime.spawn(async move {
            let started = async {
                let p = provider::open(&cfg)?;
                let info = p.info().await?;
                // A server whose mailboxes cannot be listed still lists
                // its first: the picker is then typed.
                let boxes = p.mailboxes().await.unwrap_or_default();
                Ok::<_, MailError>((p, info, boxes))
            }
            .await;
            let p = match started {
                Ok((p, info, boxes)) => {
                    let mut g = sh.lock();
                    g.info = info;
                    g.mailboxes = boxes;
                    g.caps = p.caps();
                    g.status = Status::Ready;
                    g.provider = Some(p.clone());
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
                    // A message's id, never its subject, in a log line (§6).
                    Cmd::Message(id) => {
                        let r = match p.message(&id).await {
                            Ok(m) => p.headers(&id).await.map(|h| (m, h)),
                            Err(e) => Err(e),
                        };
                        tracing::debug!("email: read message {id}: {}", r.is_ok());
                        sh.lock().message = Some((id, r));
                        waker.request_repaint();
                        continue;
                    }
                    Cmd::Raw(id) => {
                        let r = p.raw(&id).await;
                        sh.lock().raw = Some((id, r));
                        waker.request_repaint();
                        continue;
                    }
                    Cmd::Part(id, part) => {
                        let r = p.part(&id, &part).await;
                        sh.lock().part = Some(((id, part), r));
                        waker.request_repaint();
                        continue;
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

    /// The newest message answer, once.
    pub fn take_message(&self) -> For<String, Read> {
        self.shared.lock().message.take()
    }

    pub fn take_raw(&self) -> For<String, Vec<u8>> {
        self.shared.lock().raw.take()
    }

    pub fn take_part(&self) -> For<(String, String), Vec<u8>> {
        self.shared.lock().part.take()
    }

    /// The mailboxes to pick from.
    pub fn mailboxes(&self) -> Vec<String> {
        self.shared.lock().mailboxes.clone()
    }

    /// The provider, once connected.
    pub fn provider(&self) -> Option<Arc<dyn MailProvider>> {
        self.shared.lock().provider.clone()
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
