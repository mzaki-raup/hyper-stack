//! The Search tab's model (docs/tools/elk.md §6): an `elasticsearch`
//! connection's session - the client, what it read and the search on
//! screen - and the pure functions that turn the cluster's answers into
//! the rows the tab draws. Nothing here draws, and nothing here writes to
//! the cluster: every request is a `GET`, or a search body sent to
//! `_search`.
//!
//! Every read runs on the runtime and lands in [`Slots`] under its lock.
//! A tab that moved on - closed, reconnected - stops its session, and a
//! read that answers after that is dropped, not written.

use std::sync::Arc;

use hs_core::elastic::kibana::{
    Dashboards, DiscoverTime, Kibana, KibanaConfig, Saved, SavedKind, data_view_for,
};
use hs_core::elastic::{
    Alias, DataStream, Elastic, ElasticConfig, Health, Hit, Index, Info, Product,
};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::flatten;
use crate::runner::Load;

/// How many hits the body a new tab starts with asks for.
pub const DEFAULT_SIZE: u32 = 50;

/// How many hits a search body that names no `size` gets: the server's
/// own default.
const SERVER_SIZE: usize = 10;

/// The most `from` + `size` a search may ask for: the server's default
/// `index.max_result_window`. Paging without a sort stops there.
pub const MAX_RESULT_WINDOW: usize = 10_000;

/// The body a new tab starts with.
pub fn default_body() -> String {
    flatten::pretty(&json!({ "query": { "match_all": {} }, "size": DEFAULT_SIZE }))
}

/// Which of the tab's views is in front.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Sub {
    #[default]
    Overview,
    Search,
    Mappings,
    Aliases,
    Lifecycle,
}

/// How the hits are shown.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HitView {
    #[default]
    Table,
    Tree,
    Json,
    Aggregations,
}

/// What the workspace restores of a Search tab. Never a secret, and never
/// a hit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct SearchState {
    pub view: Sub,
    /// The index, alias, data stream or pattern the views are about.
    pub target: String,
    /// The Query DSL body in the editor.
    pub body: String,
    /// The quick bar's Lucene line.
    pub quick: String,
    /// How many hits the quick bar's body asks for.
    pub size: u32,
    pub hits: HitView,
    pub show_hidden: bool,
    /// The browse column's filter.
    pub filter: String,
}

impl Default for SearchState {
    fn default() -> Self {
        SearchState {
            view: Sub::default(),
            target: String::new(),
            body: default_body(),
            quick: String::new(),
            size: DEFAULT_SIZE,
            hits: HitView::default(),
            show_hidden: false,
            filter: String::new(),
        }
    }
}

/// The most hits a search holds, however it pages: Load More stops here
/// (by `search_after` as by `from`). Every page held is kept in memory and
/// laid out in the table, the tree and the JSON view.
pub const MAX_HELD_HITS: usize = 10_000;

/// What a search answered: every page loaded so far.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Answer {
    /// What was searched.
    pub index: String,
    /// The first page's body, as it was sent.
    pub body: Value,
    /// The pages, each shared: a next page is pushed beside them, and
    /// what is held is never copied (review of 2026-12-04).
    pub pages: Vec<Arc<[Hit]>>,
    pub total: u64,
    /// The server stopped counting: there are at least `total`.
    pub total_is_lower_bound: bool,
    /// The last page's time.
    pub took_ms: u64,
    /// The first page's aggregations; `Null` when the body asked for none.
    pub aggregations: Arc<Value>,
    pub shards: u64,
    pub failed_shards: u64,
    pub shard_failure: Option<String>,
    pub timed_out: bool,
    /// How many hits the last page brought.
    pub last_page: usize,
}

impl Answer {
    /// How many hits are held.
    pub fn len(&self) -> usize {
        self.pages.iter().map(|p| p.len()).sum()
    }

    pub fn is_empty(&self) -> bool {
        self.pages.iter().all(|p| p.is_empty())
    }

    /// Every hit held, in order.
    pub fn hits(&self) -> impl Iterator<Item = &Hit> {
        self.pages.iter().flat_map(|p| p.iter())
    }

    /// The `i`th hit held.
    pub fn hit(&self, mut i: usize) -> Option<&Hit> {
        for page in &self.pages {
            if i < page.len() {
                return page.get(i);
            }
            i -= page.len();
        }
        None
    }

    pub fn last_hit(&self) -> Option<&Hit> {
        self.pages.iter().rev().find_map(|p| p.last())
    }

    /// [`MAX_HELD_HITS`] are held: Load More reads no further.
    pub fn at_cap(&self) -> bool {
        self.len() >= MAX_HELD_HITS
    }

    /// Whether the server may hold another page that may be read: the
    /// last one was full, the total - where the server counted to it - is
    /// not reached, and fewer than [`MAX_HELD_HITS`] are held.
    pub fn has_more(&self) -> bool {
        let size = body_size(&self.body);
        !self.at_cap()
            && size > 0
            && self.last_page >= size
            && (self.total_is_lower_bound || self.total == 0 || (self.len() as u64) < self.total)
    }
}

/// Where the search on screen stands.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub enum RunState {
    #[default]
    Idle,
    Running,
    Done,
    /// The server's refusal, or the transport's, as a sentence.
    Failed(String),
}

/// What the session has read. The tab copies out of it at frame start.
#[derive(Debug, Default)]
pub struct Slots {
    pub info: Load<Info>,
    pub health: Load<Health>,
    pub indices: Load<Vec<Index>>,
    pub aliases: Load<Vec<Alias>>,
    pub streams: Load<Vec<DataStream>>,
    /// The mapping of the target it was asked for. Shared, so the tab
    /// can tell a new one from the one it already laid out.
    pub mapping: (String, Load<Arc<Value>>),
    /// The lifecycle of the target it was asked for; `None` on a server
    /// that manages none.
    pub lifecycle: (String, Load<Option<Value>>),
    /// The search on screen: its number, its state and its answer.
    pub run_no: u64,
    pub run: RunState,
    pub answer: Option<Arc<Answer>>,
    /// Kibana's saved objects (docs/tools/elk.md §7): `Idle` while the
    /// connection names no usable Kibana URL.
    pub saved: Load<Arc<Saved>>,
    /// Bumped by every write, so the tab looks again only when something
    /// changed.
    pub version: u64,
    /// Bumped by a write to the cluster's lists (info, health, indices,
    /// aliases, data streams), to the search on screen, and to the saved
    /// objects: the tab rebuilds each part only when its own input
    /// changed, not on every write.
    pub cluster_version: u64,
    pub answer_version: u64,
    pub saved_version: u64,
    /// The cluster's read and the saved objects' read on their way: an
    /// answer to an earlier one - Refresh pressed twice - is dropped.
    pub cluster_gen: u64,
    pub saved_gen: u64,
}

/// Kibana beside the cluster, as the connection names it
/// (docs/tools/elk.md §7).
#[derive(Debug, Clone, Default)]
pub enum KibanaSetup {
    /// The connection names no Kibana URL.
    #[default]
    NoUrl,
    /// It names one that cannot be used (a variable the environment does
    /// not define, a sign-in in it), in words.
    Unusable(String),
    /// Kibana as the cluster's credential and TLS settings reach it.
    Ready(KibanaConfig),
}

/// A failed read as the tab shows it.
fn loaded<T>(r: Result<T, String>) -> Load<T> {
    match r {
        Ok(v) => Load::Ready(v),
        Err(e) => Load::Failed(hs_core::fmt::sentence(&e)),
    }
}

/// One connection's client and what it read.
pub struct Session {
    config: ElasticConfig,
    /// Built by the first read, on the runtime: building it opens the
    /// profile's CA file.
    client: tokio::sync::OnceCell<Arc<Elastic>>,
    slots: Mutex<Slots>,
    /// Set when the tab moved on. Every read races it, and every write
    /// reads it again under the slots' lock.
    stop: tokio::sync::watch::Sender<bool>,
    /// Kibana beside the cluster; set by the tab once it is resolved.
    kibana: Mutex<KibanaSetup>,
}

impl Session {
    pub fn new(config: ElasticConfig) -> Arc<Session> {
        Arc::new(Session {
            config,
            client: tokio::sync::OnceCell::new(),
            slots: Mutex::new(Slots::default()),
            stop: tokio::sync::watch::Sender::new(false),
            kibana: Mutex::new(KibanaSetup::NoUrl),
        })
    }

    /// The cluster's resolved profile.
    pub fn config(&self) -> &ElasticConfig {
        &self.config
    }

    /// Kibana beside the cluster, as the connection names it.
    pub fn set_kibana(&self, setup: KibanaSetup) {
        *self.kibana.lock() = setup;
        // The tab lays its button out again; a read still on its way was
        // for the Kibana before.
        self.put(|s| {
            s.saved = Load::Idle;
            s.saved_gen += 1;
            s.saved_version += 1;
        });
    }

    pub fn kibana(&self) -> KibanaSetup {
        self.kibana.lock().clone()
    }

    /// Whether Kibana's saved objects are to be asked for: the connection
    /// names a usable Kibana. Marks them as on their way when they are,
    /// and gives the read its number; the tab then spawns
    /// [`Session::load_saved`] with it.
    pub fn saved_loading(&self) -> Option<u64> {
        if !matches!(*self.kibana.lock(), KibanaSetup::Ready(_)) {
            return None;
        }
        let mut wanted = None;
        self.put(|s| {
            s.saved = Load::Loading;
            s.saved_gen += 1;
            s.saved_version += 1;
            wanted = Some(s.saved_gen);
        });
        wanted
    }

    /// Kibana's dashboards, saved searches and data views. A Kibana that
    /// refuses fails this read alone: the cluster's reads are their own.
    /// Dropped when a later read was asked for meanwhile.
    pub async fn load_saved(&self, generation: u64) {
        let KibanaSetup::Ready(cfg) = self.kibana() else {
            return;
        };
        let read = async { Kibana::new(cfg)?.saved_objects().await };
        if let Some(r) = self.or_stop(read).await {
            self.put(|s| {
                if s.saved_gen == generation {
                    s.saved = loaded(r.map(Arc::new));
                    s.saved_version += 1;
                }
            });
        }
    }

    /// The tab moved on: reads still on their way are dropped.
    pub fn stop(&self) {
        // Under the lock, so no write is half-way past its own check.
        let _slots = self.slots.lock();
        self.stop.send_replace(true);
    }

    pub fn stopped(&self) -> bool {
        *self.stop.borrow()
    }

    /// Look at what was read.
    pub fn read<R>(&self, f: impl FnOnce(&Slots) -> R) -> R {
        f(&self.slots.lock())
    }

    /// Write what a read brought, unless the tab moved on meanwhile.
    fn put(&self, f: impl FnOnce(&mut Slots)) {
        let mut slots = self.slots.lock();
        if self.stopped() {
            return;
        }
        f(&mut slots);
        slots.version += 1;
    }

    /// A read, given up as soon as the tab moves on: `None` then, and the
    /// request is dropped with its connection.
    async fn or_stop<T>(&self, read: impl Future<Output = T>) -> Option<T> {
        let mut stopped = self.stop.subscribe();
        tokio::select! {
            // The stop first: a read that is ready too is still dropped.
            biased;
            _ = async { let _ = stopped.wait_for(|s| *s).await; } => None,
            r = read => Some(r),
        }
    }

    async fn client(&self) -> Result<Arc<Elastic>, String> {
        self.client
            .get_or_try_init(|| async { Elastic::new(self.config.clone()).map(Arc::new) })
            .await
            .cloned()
    }

    /// Show the cluster's reads as on their way, and give them their
    /// number. Called by the tab before it spawns
    /// [`Session::load_cluster`] with that number, so the first frame
    /// already shows the loading state.
    pub fn cluster_loading(&self) -> u64 {
        let mut generation = 0;
        self.put(|s| {
            s.info = Load::Loading;
            s.health = Load::Loading;
            s.indices = Load::Loading;
            s.aliases = Load::Loading;
            s.streams = Load::Loading;
            s.cluster_gen += 1;
            s.cluster_version += 1;
            generation = s.cluster_gen;
        });
        generation
    }

    /// Write one of the cluster's reads, unless a later read of the
    /// cluster was asked for meanwhile (Refresh pressed twice).
    fn put_cluster(&self, generation: u64, f: impl FnOnce(&mut Slots)) {
        self.put(|s| {
            if s.cluster_gen == generation {
                f(s);
                s.cluster_version += 1;
            }
        });
    }

    /// What the cluster is and what it holds: `GET /`, its health, its
    /// indices, aliases and data streams. Each lands as it answers, while
    /// `generation` is still the cluster's latest read.
    pub async fn load_cluster(&self, generation: u64) {
        let client = match self.or_stop(self.client()).await {
            None => return,
            Some(Ok(c)) => c,
            Some(Err(e)) => {
                let e = hs_core::fmt::sentence(&e);
                self.put_cluster(generation, |s| {
                    s.info = Load::Failed(e.clone());
                    s.health = Load::Failed(e.clone());
                    s.indices = Load::Failed(e.clone());
                    s.aliases = Load::Failed(e.clone());
                    s.streams = Load::Failed(e);
                });
                return;
            }
        };
        tokio::join!(
            async {
                if let Some(r) = self.or_stop(client.info()).await {
                    self.put_cluster(generation, |s| s.info = loaded(r));
                }
            },
            async {
                if let Some(r) = self.or_stop(client.health()).await {
                    self.put_cluster(generation, |s| s.health = loaded(r));
                }
            },
            async {
                if let Some(r) = self.or_stop(client.indices()).await {
                    self.put_cluster(generation, |s| s.indices = loaded(r));
                }
            },
            async {
                if let Some(r) = self.or_stop(client.aliases()).await {
                    self.put_cluster(generation, |s| s.aliases = loaded(r));
                }
            },
            async {
                if let Some(r) = self.or_stop(client.data_streams()).await {
                    self.put_cluster(generation, |s| s.streams = loaded(r));
                }
            },
        );
    }

    /// Whether the mapping of `target` has to be asked for; marks it as on
    /// its way when it does. The tab then spawns [`Session::load_mapping`].
    pub fn want_mapping(&self, target: &str) -> bool {
        let mut slots = self.slots.lock();
        if self.stopped() || (slots.mapping.0 == target && slots.mapping.1 != Load::Idle) {
            return false;
        }
        slots.mapping = (target.to_string(), Load::Loading);
        slots.version += 1;
        true
    }

    /// `GET /<target>/_mapping`, kept only while the tab is still on that
    /// target.
    pub async fn load_mapping(&self, target: String) {
        let read = async { self.client().await?.mapping(&target).await };
        if let Some(r) = self.or_stop(read).await {
            self.put(|s| {
                if s.mapping.0 == target {
                    s.mapping.1 = loaded(r.map(Arc::new));
                }
            });
        }
    }

    /// As [`Session::want_mapping`], for the lifecycle.
    pub fn want_lifecycle(&self, target: &str) -> bool {
        let mut slots = self.slots.lock();
        if self.stopped() || (slots.lifecycle.0 == target && slots.lifecycle.1 != Load::Idle) {
            return false;
        }
        slots.lifecycle = (target.to_string(), Load::Loading);
        slots.version += 1;
        true
    }

    /// What manages the target's lifecycle, as the server explains it.
    pub async fn load_lifecycle(&self, target: String) {
        let read = async { self.client().await?.lifecycle(&target).await };
        if let Some(r) = self.or_stop(read).await {
            self.put(|s| {
                if s.lifecycle.0 == target {
                    s.lifecycle.1 = loaded(r);
                }
            });
        }
    }

    /// Forget the mapping and the lifecycle, so the views ask again.
    pub fn forget_target(&self) {
        self.put(|s| {
            s.mapping = (String::new(), Load::Idle);
            s.lifecycle = (String::new(), Load::Idle);
        });
    }

    /// A search is about to run: its number. A new search drops the
    /// answer on screen; a next page keeps it.
    pub fn begin_run(&self, next_page: bool) -> u64 {
        let mut slots = self.slots.lock();
        slots.run_no += 1;
        slots.run = RunState::Running;
        if !next_page {
            slots.answer = None;
        }
        slots.version += 1;
        slots.answer_version += 1;
        slots.run_no
    }

    /// The search on screen was given up: whatever it answers is dropped,
    /// and the hits already shown stay.
    pub fn end_run(&self) {
        let mut slots = self.slots.lock();
        slots.run_no += 1;
        slots.run = match slots.answer {
            Some(_) => RunState::Done,
            None => RunState::Idle,
        };
        slots.version += 1;
        slots.answer_version += 1;
    }

    /// The search numbered `no` was given up - its job cancelled from the
    /// tab or from the Jobs panel: it stops being the one running, if it
    /// still is. A later search that took its place is left alone.
    pub fn end_run_of(&self, no: u64) {
        let mut slots = self.slots.lock();
        if slots.run_no != no || slots.run != RunState::Running {
            return;
        }
        slots.run = match slots.answer {
            Some(_) => RunState::Done,
            None => RunState::Idle,
        };
        slots.version += 1;
        slots.answer_version += 1;
    }

    /// One page: `body` sent to `<index>/_search` and nowhere else,
    /// whatever it says, so it cannot write. `next_page` adds the hits to
    /// the answer on screen; otherwise they replace it. The error is the
    /// refusal, for the job that ran it.
    ///
    /// A next page is pushed beside the pages held, which are shared: the
    /// lock is held for a push, never for a copy of what is held.
    pub async fn run(
        &self,
        no: u64,
        index: String,
        body: Value,
        next_page: bool,
    ) -> Result<(), String> {
        let read = async { self.client().await?.search(&index, &body).await };
        let Some(r) = self.or_stop(read).await else {
            // The tab was closed: nothing failed, there is just nobody
            // left to show the answer to.
            return Ok(());
        };
        let outcome = r.as_ref().map(|_| ()).map_err(Clone::clone);
        // Everything that can be made outside the lock is made here.
        let r = r.map(|mut page| {
            let hits: Arc<[Hit]> = std::mem::take(&mut page.hits).into();
            let aggregations = Arc::new(std::mem::take(&mut page.aggregations));
            (page, hits, aggregations)
        });
        self.put(|s| {
            if s.run_no != no {
                return;
            }
            match r {
                Ok((page, hits, aggregations)) => {
                    let mut answer = match (&s.answer, next_page) {
                        // A clone of the pages' handles, not of the hits.
                        (Some(held), true) => Answer::clone(held),
                        _ => Answer {
                            index,
                            body,
                            aggregations,
                            ..Default::default()
                        },
                    };
                    answer.last_page = hits.len();
                    answer.pages.push(hits);
                    answer.total = page.total;
                    answer.total_is_lower_bound = page.total_is_lower_bound;
                    answer.took_ms = page.took_ms;
                    answer.shards = page.shards;
                    answer.failed_shards = page.failed_shards;
                    answer.shard_failure = page.shard_failure;
                    answer.timed_out = page.timed_out;
                    s.answer = Some(Arc::new(answer));
                    s.run = RunState::Done;
                }
                Err(e) => s.run = RunState::Failed(hs_core::fmt::sentence(&e)),
            }
            s.answer_version += 1;
        });
        outcome
    }
}

/// Run one page of a search as a Job (`nosql` in the Jobs panel): the
/// session's run numbered by [`Session::begin_run`], raced against the
/// job's cancel token. A cancel - from the tab's Cancel or from the Jobs
/// panel - drops the request and ends that run, so the tab does not stay
/// in Running; `cancelled` is the job's detail then.
pub fn spawn_search(
    jobs: &hs_core::jobs::Jobs,
    title: String,
    cancelled: String,
    session: Arc<Session>,
    index: String,
    body: Value,
    next_page: bool,
) -> hs_core::jobs::JobId {
    let no = session.begin_run(next_page);
    jobs.spawn(title, "nosql", move |h| async move {
        let token = h.cancel_token();
        tokio::select! {
            // Dropping the search drops its request with it.
            _ = token.cancelled() => {
                session.end_run_of(no);
                Err(cancelled)
            }
            r = session.run(no, index, body, next_page) => r,
        }
    })
    .id()
}

/// Whether `new` is `old` with more pages - Load More's answer - rather
/// than another search: it shares `old`'s pages, the first one the very
/// same. The same body run again is another search, and is laid out anew.
pub fn continues(old: &Answer, new: &Answer) -> bool {
    match (old.pages.first(), new.pages.first()) {
        (Some(a), Some(b)) => Arc::ptr_eq(a, b) && new.pages.len() >= old.pages.len(),
        _ => false,
    }
}

/// Why the editor's text is not a search body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BodyError {
    /// Not JSON, with the parser's reason.
    NotJson(String),
    /// JSON, but not an object.
    NotObject,
}

/// The editor's text as a search body. Nothing is the empty body, which
/// the server reads as "everything, ten at a time".
pub fn parse_body(text: &str) -> Result<Value, BodyError> {
    if text.trim().is_empty() {
        return Ok(json!({}));
    }
    match serde_json::from_str::<Value>(text) {
        Ok(v @ Value::Object(_)) => Ok(v),
        Ok(_) => Err(BodyError::NotObject),
        Err(e) => Err(BodyError::NotJson(e.to_string())),
    }
}

/// The body the quick bar writes for its line: a Lucene query string as
/// `query_string`, nothing as `match_all`, a Query DSL clause as it is -
/// the same reading as the Logs source's query
/// (`hs_core::elastic::user_query`). The error is why a line that starts
/// with `{` is not JSON.
pub fn quick_body(line: &str, size: u32) -> Result<String, String> {
    let query = hs_core::elastic::user_query(line)?;
    Ok(flatten::pretty(&json!({ "query": query, "size": size })))
}

/// How many hits a body asks for a page.
pub fn body_size(body: &Value) -> usize {
    body.get("size")
        .and_then(Value::as_u64)
        .map_or(SERVER_SIZE, |n| n as usize)
}

/// Whether a body sorts its hits, so the next page can go on from the
/// last hit's sort values.
fn sorted(body: &Value) -> bool {
    match body.get("sort") {
        None | Some(Value::Null) => false,
        Some(Value::Array(a)) => !a.is_empty(),
        Some(Value::Object(o)) => !o.is_empty(),
        Some(_) => true,
    }
}

/// Why there is no next page to ask for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoNext {
    /// Paging by `from` reached the result window: only a sorted search
    /// goes further.
    Window,
    /// [`MAX_HELD_HITS`] are held: nothing more is read, however it pages.
    Held,
}

/// The body of the page after the `held` hits already loaded: the first
/// page's body going on from the last hit's sort values (`search_after`)
/// when it sorts, and from `from` when it does not - which the server
/// bounds at its result window. The aggregations are not asked for
/// again; the first page's are on screen. The page asks for no more than
/// [`MAX_HELD_HITS`] leaves room for.
pub fn next_body(body: &Value, held: usize, last_sort: &[Value]) -> Result<Value, NoNext> {
    let room = MAX_HELD_HITS.saturating_sub(held);
    if room == 0 {
        return Err(NoNext::Held);
    }
    let size = body_size(body).min(room);
    let mut next: Map<String, Value> = body.as_object().cloned().unwrap_or_default();
    next.remove("aggs");
    next.remove("aggregations");
    if size < body_size(body) {
        next.insert("size".into(), json!(size));
    }
    if sorted(body) && !last_sort.is_empty() {
        next.remove("from");
        next.insert("search_after".into(), Value::Array(last_sort.to_vec()));
    } else {
        let from = body.get("from").and_then(Value::as_u64).unwrap_or(0) as usize + held;
        if from + size > MAX_RESULT_WINDOW {
            return Err(NoNext::Window);
        }
        next.insert("from".into(), json!(from));
    }
    Ok(Value::Object(next))
}

/// A count with its thousands apart: `49,135`.
pub fn grouped(n: u64) -> String {
    let digits = n.to_string();
    let mut out = String::with_capacity(digits.len() + digits.len() / 3);
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

/// A health or a status as a table shows it: `green` as `Green`.
pub fn capitalised(word: &str) -> String {
    hs_core::fmt::sentence(word)
}

/// Whether `name` holds the browse column's filter, whatever the case.
fn holds(name: &str, filter: &str) -> bool {
    let filter = filter.trim();
    filter.is_empty() || name.to_lowercase().contains(&filter.to_lowercase())
}

/// The indices the browse column and the Overview list: by name, the
/// hidden ones (a name that starts with a dot) only when asked for, and
/// only those whose name holds the filter.
pub fn shown_indices<'a>(indices: &'a [Index], show_hidden: bool, filter: &str) -> Vec<&'a Index> {
    indices
        .iter()
        .filter(|i| (show_hidden || !i.hidden()) && holds(&i.name, filter))
        .collect()
}

/// The alias names the browse column lists: each once, by name, hidden
/// ones as the indices are.
pub fn shown_aliases(aliases: &[Alias], show_hidden: bool, filter: &str) -> Vec<String> {
    let mut names: Vec<String> = aliases
        .iter()
        .map(|a| a.alias.clone())
        .filter(|n| (show_hidden || !n.starts_with('.')) && holds(n, filter))
        .collect();
    names.sort();
    names.dedup();
    names
}

/// The data streams the browse column lists.
pub fn shown_streams<'a>(
    streams: &'a [DataStream],
    show_hidden: bool,
    filter: &str,
) -> Vec<&'a DataStream> {
    streams
        .iter()
        .filter(|d| (show_hidden || !d.name.starts_with('.')) && holds(&d.name, filter))
        .collect()
}

/// How many columns [`index_row`] fills.
pub const INDEX_COLUMNS: usize = 8;

/// One index as the Overview's row: Health, Status, Name, Documents,
/// Deleted, Size in bytes, Primaries, Replicas. A closed index has no
/// health and no figures the server knows, so those cells are empty
/// rather than zero. `words` is how the reader's language says Open and
/// Closed: the server writes `open` and `close`.
pub fn index_row(i: &Index, words: (&str, &str)) -> Vec<String> {
    let open = i.status != "close";
    let figure = |n: u64| if open { grouped(n) } else { String::new() };
    let status = match i.status.as_str() {
        "open" => words.0.to_string(),
        "close" => words.1.to_string(),
        other => capitalised(other),
    };
    vec![
        capitalised(&i.health),
        status,
        i.name.clone(),
        figure(i.docs),
        figure(i.deleted),
        figure(i.size_bytes),
        i.primaries.to_string(),
        i.replicas.to_string(),
    ]
}

/// One field of a mapping.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct FieldRow {
    /// The index whose mapping it is.
    pub index: String,
    /// The dotted path: `items.sku`, and `name.keyword` for a multi-field.
    pub path: String,
    /// The field's type; `object` where the mapping names none.
    pub ty: String,
    pub analyzer: String,
    /// The options that were set: `format: yyyy-MM-dd, ignore_above: 256`.
    pub options: String,
}

/// The keys of a field's definition that are not options: what it is,
/// and what it holds.
const NOT_OPTIONS: [&str; 4] = ["type", "analyzer", "properties", "fields"];

fn walk_fields(index: &str, prefix: &str, properties: &Value, out: &mut Vec<FieldRow>) {
    let Some(map) = properties.as_object() else {
        return;
    };
    for (name, def) in map {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let text = |k: &str| def.get(k).and_then(Value::as_str).unwrap_or("").to_string();
        let options: Vec<String> = def
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(k, _)| !NOT_OPTIONS.contains(&k.as_str()))
            .map(|(k, v)| match v {
                Value::String(s) => format!("{k}: {s}"),
                other => format!("{k}: {other}"),
            })
            .collect();
        let ty = text("type");
        out.push(FieldRow {
            index: index.to_string(),
            path: path.clone(),
            ty: if ty.is_empty() { "object".into() } else { ty },
            analyzer: text("analyzer"),
            options: options.join(", "),
        });
        if let Some(children) = def.get("properties") {
            walk_fields(index, &path, children, out);
        }
        // A multi-field is the same value indexed another way; it is
        // addressed as a child of the field.
        if let Some(multi) = def.get("fields") {
            walk_fields(index, &path, multi, out);
        }
    }
}

/// The fields of a `_mapping` answer - every index it holds, by name -
/// each object's and nested field's children and each field's
/// multi-fields under it, by path.
pub fn field_rows(mapping: &Value) -> Vec<FieldRow> {
    let mut out = Vec::new();
    for (index, body) in mapping.as_object().into_iter().flatten() {
        if let Some(properties) = body.pointer("/mappings/properties") {
            walk_fields(index, "", properties, &mut out);
        }
    }
    out
}

/// A hit as the JSON view and the column beside the list show it.
pub fn hit_json(hit: &Hit) -> Value {
    let mut out = Map::new();
    out.insert("_index".into(), json!(hit.index));
    out.insert("_id".into(), json!(hit.id));
    out.insert("_score".into(), json!(hit.score));
    out.insert("_source".into(), hit.source.clone());
    if !hit.sort.is_empty() {
        out.insert("sort".into(), Value::Array(hit.sort.clone()));
    }
    Value::Object(out)
}

/// The hits as a table, built a page at a time: a next page adds its
/// rows (and any column it brings) to those held, and never lays the held
/// ones out again (review of 2026-12-04).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HitTable {
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    /// The hits come from more than one index, so `_index` is a column.
    several: bool,
    /// The first hit's index, while there has been only one.
    first_index: Option<String>,
    /// The `_source` paths, in the order they were first seen.
    source_columns: Vec<String>,
}

impl HitTable {
    /// Add a page's hits. `true` when a column went in before others -
    /// `_index`, once a second index shows up - so a sort the table holds
    /// by column number no longer points where it did.
    pub fn push(&mut self, hits: &[Hit]) -> bool {
        let mut shifted = false;
        if self.first_index.is_none()
            && let Some(first) = hits.first()
        {
            self.first_index = Some(first.index.clone());
        }
        if !self.several
            && let Some(first) = &self.first_index
            && hits.iter().any(|h| &h.index != first)
        {
            // Every row held so far came from the first index.
            self.several = true;
            shifted = !self.rows.is_empty();
            for row in &mut self.rows {
                row.insert(2, first.clone());
            }
        }
        let flats: Vec<Vec<(String, String)>> =
            hits.iter().map(|h| flatten::flatten(&h.source)).collect();
        let before = self.source_columns.len();
        for flat in &flats {
            for (path, _) in flat {
                // A `_source` cannot hold `_id`; one that does is the hit's
                // own id.
                if path != "_id" && !self.source_columns.contains(path) {
                    self.source_columns.push(path.clone());
                }
            }
        }
        let added = self.source_columns.len() - before;
        if added > 0 {
            for row in &mut self.rows {
                row.extend(std::iter::repeat_n(String::new(), added));
            }
        }
        self.columns = vec!["_id".to_string(), "_score".to_string()];
        if self.several {
            self.columns.push("_index".into());
        }
        self.columns.extend(self.source_columns.iter().cloned());
        self.rows.reserve(hits.len());
        for (hit, flat) in hits.iter().zip(&flats) {
            let mut row = Vec::with_capacity(self.columns.len());
            row.push(hit.id.clone());
            row.push(hit.score.map(|s| json!(s).to_string()).unwrap_or_default());
            if self.several {
                row.push(hit.index.clone());
            }
            row.extend(self.source_columns.iter().map(|c| {
                flat.iter()
                    .find(|(p, _)| p == c)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            }));
            self.rows.push(row);
        }
        shifted
    }
}

/// The hits as a table: `_id` and `_score` first, `_index` after them
/// when the hits come from more than one index, then each hit's `_source`
/// flattened to dotted paths as the document stores' results are.
pub fn hit_table(hits: &[Hit]) -> HitTable {
    let mut table = HitTable::default();
    table.push(hits);
    table
}

/// One line of an indented tree: the Tree view of the hits, and the
/// Aggregations view. Laid out once per answer and drawn a screenful at a
/// time, so ten thousand hits cost what fifty do.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OutlineRow {
    pub depth: usize,
    pub key: String,
    /// The value beside the key; empty on a line that only opens a level.
    pub value: String,
    /// The hit this line stands for, on a hit's own line.
    pub hit: Option<usize>,
}

/// How many items of one array the outline lays out; the rest are
/// counted on a line of their own.
pub const OUTLINE_ITEMS: usize = 200;

fn outline_into(depth: usize, key: String, value: &Value, out: &mut Vec<OutlineRow>) {
    let open = |key: String, out: &mut Vec<OutlineRow>| {
        out.push(OutlineRow {
            depth,
            key,
            ..Default::default()
        })
    };
    match value {
        Value::Object(map) if !map.is_empty() => {
            open(key, out);
            for (k, v) in map {
                outline_into(depth + 1, k.clone(), v, out);
            }
        }
        Value::Array(items) if !items.is_empty() => {
            open(format!("{key} [{}]", items.len()), out);
            for (i, v) in items.iter().take(OUTLINE_ITEMS).enumerate() {
                outline_into(depth + 1, i.to_string(), v, out);
            }
            if items.len() > OUTLINE_ITEMS {
                out.push(OutlineRow {
                    depth: depth + 1,
                    key: "…".into(),
                    value: format!("+{}", items.len() - OUTLINE_ITEMS),
                    hit: None,
                });
            }
        }
        Value::String(s) => out.push(OutlineRow {
            depth,
            key,
            value: s.clone(),
            hit: None,
        }),
        other => out.push(OutlineRow {
            depth,
            key,
            value: other.to_string(),
            hit: None,
        }),
    }
}

/// A JSON value as an indented tree: an answer's aggregations.
pub fn outline_of(value: &Value) -> Vec<OutlineRow> {
    let mut out = Vec::new();
    for (k, v) in value.as_object().into_iter().flatten() {
        outline_into(0, k.clone(), v, &mut out);
    }
    out
}

/// The hits as an indented tree: each hit's id on a line of its own, its
/// index beside it, and its `_source` under it by dotted path.
pub fn hits_outline(hits: &[Hit]) -> Vec<OutlineRow> {
    let mut out = Vec::new();
    push_hits_outline(&mut out, hits, 0);
    out
}

/// Add a page's hits to the tree, the first of them the `offset`th hit
/// held: a next page is laid out alone.
pub fn push_hits_outline(out: &mut Vec<OutlineRow>, hits: &[Hit], offset: usize) {
    for (i, hit) in hits.iter().enumerate() {
        let i = offset + i;
        out.push(OutlineRow {
            depth: 0,
            key: if hit.id.is_empty() {
                format!("#{}", i + 1)
            } else {
                hit.id.clone()
            },
            value: hit.index.clone(),
            hit: Some(i),
        });
        out.extend(
            flatten::flatten(&hit.source)
                .into_iter()
                .map(|(key, value)| OutlineRow {
                    depth: 1,
                    key,
                    value,
                    hit: None,
                }),
        );
    }
}

/// Whether an index name is one a target names: the name itself, or a
/// pattern with `*`, or one of a comma-separated list of either.
pub fn target_matches(target: &str, name: &str) -> bool {
    fn glob(pattern: &str, name: &str) -> bool {
        let mut parts = pattern.split('*');
        let first = parts.next().unwrap_or("");
        let Some(mut rest) = name.strip_prefix(first) else {
            return false;
        };
        let mut parts: Vec<&str> = parts.collect();
        let Some(last) = parts.pop() else {
            // No `*` at all: the whole name.
            return rest.is_empty();
        };
        for part in parts {
            match rest.find(part) {
                Some(at) => rest = &rest[at + part.len()..],
                None => return false,
            }
        }
        rest.ends_with(last)
    }
    target
        .split(',')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .any(|p| glob(p, name))
}

/// The aliases that are about a target: those of the indices it names,
/// and the alias of that very name.
pub fn aliases_of<'a>(aliases: &'a [Alias], target: &str) -> Vec<&'a Alias> {
    aliases
        .iter()
        .filter(|a| target_matches(target, &a.index) || target_matches(target, &a.alias))
        .collect()
}

/// How many columns [`alias_row`] fills.
pub const ALIAS_COLUMNS: usize = 6;

/// One alias as its table's row: Alias, Index, Filter, Index Routing,
/// Search Routing, Write Index. `yes` and `no` are the words for the two
/// flags, in the reader's language.
pub fn alias_row(a: &Alias, yes: &str, no: &str) -> Vec<String> {
    let flag = |on: bool| if on { yes } else { no }.to_string();
    vec![
        a.alias.clone(),
        a.index.clone(),
        flag(a.filtered),
        a.routing_index.clone(),
        a.routing_search.clone(),
        flag(a.is_write_index),
    ]
}

/// What manages one index's lifecycle.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LifecycleRow {
    pub index: String,
    pub managed: bool,
    pub policy: String,
    pub phase: String,
    pub action: String,
    pub step: String,
    pub age: String,
    /// The step that failed and why; empty when none did.
    pub error: String,
}

/// An object's text under a key, or nothing.
fn text_at(v: &Value, key: &str) -> String {
    v.get(key).and_then(Value::as_str).unwrap_or("").to_string()
}

/// The text at a JSON pointer, or nothing.
fn text_under(v: &Value, pointer: &str) -> String {
    v.pointer(pointer)
        .and_then(Value::as_str)
        .unwrap_or("")
        .to_string()
}

/// The rows of a lifecycle explanation, by index: Elasticsearch's
/// `_ilm/explain` (`indices.<name>`), or OpenSearch's
/// `_plugins/_ism/explain` (one key an index beside
/// `total_managed_indices`).
pub fn lifecycle_rows(product: Product, explained: &Value) -> Vec<LifecycleRow> {
    match product {
        Product::Elasticsearch => explained
            .get("indices")
            .and_then(Value::as_object)
            .into_iter()
            .flatten()
            .map(|(name, i)| {
                let failed = text_at(i, "failed_step");
                let why = i
                    .get("step_info")
                    .map(|info| {
                        let reason = text_at(info, "reason");
                        if reason.is_empty() {
                            text_at(info, "message")
                        } else {
                            reason
                        }
                    })
                    .unwrap_or_default();
                LifecycleRow {
                    index: name.clone(),
                    managed: i.get("managed").and_then(Value::as_bool).unwrap_or(false),
                    policy: text_at(i, "policy"),
                    phase: text_at(i, "phase"),
                    action: text_at(i, "action"),
                    step: text_at(i, "step"),
                    age: text_at(i, "age"),
                    error: match (failed.is_empty(), why.is_empty()) {
                        (true, _) => String::new(),
                        (false, true) => failed,
                        (false, false) => format!("{failed}: {why}"),
                    },
                }
            })
            .collect(),
        Product::OpenSearch => explained
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, i)| i.is_object())
            .map(|(name, i)| {
                let policy = text_at(i, "policy_id");
                let failed = i
                    .pointer("/action/failed")
                    .and_then(Value::as_bool)
                    .unwrap_or(false);
                LifecycleRow {
                    index: name.clone(),
                    managed: !policy.is_empty(),
                    policy,
                    phase: text_under(i, "/state/name"),
                    action: text_under(i, "/action/name"),
                    step: text_under(i, "/step/name"),
                    age: String::new(),
                    error: if failed {
                        text_under(i, "/info/message")
                    } else {
                        String::new()
                    },
                }
            })
            .collect(),
    }
}

/// How many columns [`lifecycle_row`] fills.
pub const LIFECYCLE_COLUMNS: usize = 8;

/// One index's lifecycle as its table's row: Index, Managed, Policy,
/// Phase, Action, Step, Age, Error.
pub fn lifecycle_row(r: &LifecycleRow, yes: &str, no: &str) -> Vec<String> {
    vec![
        r.index.clone(),
        if r.managed { yes } else { no }.to_string(),
        r.policy.clone(),
        r.phase.clone(),
        r.action.clone(),
        r.step.clone(),
        r.age.clone(),
        r.error.clone(),
    ]
}

/// What the AI Assistant is told about the tab: the product, the target,
/// the mapping's field names and the body on screen. Never a hit.
pub fn assistant_context(
    connection: &str,
    product: &str,
    target: &str,
    fields: &[String],
    body: &str,
) -> String {
    format!(
        "Connection: {connection}\nServer: {product}\nIndex: {}\nFields: {}\n\nSearch body \
         (Query DSL):\n{body}",
        if target.is_empty() { "(none)" } else { target },
        if fields.is_empty() {
            "(not read yet)".to_string()
        } else {
            fields.join(", ")
        },
    )
}

/// One saved object of Kibana as the browse column lists it: its kind,
/// its name, and the address it opens at - or why it has none.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SavedRow {
    pub kind: SavedKind,
    pub title: String,
    pub url: Result<String, String>,
}

/// The saved objects the browse column lists: dashboards, saved searches
/// and data views, in that order and each by name, those whose name holds
/// the filter.
pub fn saved_rows(saved: &Saved, base: &str, filter: &str) -> Vec<SavedRow> {
    saved
        .objects
        .iter()
        .filter(|o| holds(&o.title, filter))
        .map(|o| SavedRow {
            kind: o.kind,
            title: o.title.clone(),
            url: hs_core::elastic::kibana::saved_object_url(base, o),
        })
        .collect()
}

/// What Open in Kibana's button says, and whether it acts: the Fluent key
/// of its tooltip and that key's arguments. It waits for Kibana's data
/// views, so the click only builds an address; a Kibana that refused
/// still opens Discover, on its default data view.
pub fn kibana_button(
    setup: &KibanaSetup,
    saved: &Load<Arc<Saved>>,
    target: &str,
) -> (bool, &'static str, Vec<(&'static str, String)>) {
    match setup {
        KibanaSetup::NoUrl => return (false, "nosql-kibana-no-url", Vec::new()),
        KibanaSetup::Unusable(why) => {
            return (false, "nosql-kibana-unusable", vec![("error", why.clone())]);
        }
        KibanaSetup::Ready(_) => {}
    }
    if target.trim().is_empty() {
        return (false, "nosql-search-pick-target", Vec::new());
    }
    match saved {
        Load::Idle | Load::Loading => (false, "nosql-kibana-reading", Vec::new()),
        // Kibana was not reached: Discover still opens, and it signs in
        // in the Browser; the reason is inside the tooltip's sentence.
        Load::Failed(e) => (
            true,
            "nosql-kibana-tip-unread",
            vec![("error", hs_core::fmt::in_sentence(e))],
        ),
        Load::Ready(saved) if saved.product == Dashboards::OpenSearch => {
            (false, "nosql-kibana-osd", Vec::new())
        }
        Load::Ready(saved) => match data_view_for(&saved.views, target) {
            Some(view) => (true, "nosql-kibana-tip", vec![("view", view.title.clone())]),
            None if saved.views_full => (
                true,
                "nosql-kibana-tip-many",
                vec![("pattern", target.trim().to_string())],
            ),
            None => (
                true,
                "nosql-kibana-tip-default",
                vec![("pattern", target.trim().to_string())],
            ),
        },
    }
}

/// Discover's address for the Search view: the target's data view, the
/// query of the body in the editor - what Run sends - and all time, since
/// the search on screen is bounded by no time range.
pub fn discover_address(
    base: &str,
    saved: Option<&Saved>,
    target: &str,
    body: &Value,
) -> Result<String, String> {
    let query = body.get("query").map(Value::to_string).unwrap_or_default();
    let objects = saved.map(|s| s.views.as_slice()).unwrap_or_default();
    hs_core::elastic::kibana::discover_for(
        base,
        objects,
        target.trim(),
        &query,
        DiscoverTime::Since(0),
    )
    .map(|(url, _)| url)
}

#[cfg(test)]
mod tests {
    use super::*;
    use hs_core::elastic::{parse_aliases, parse_indices, parse_page};

    /// The bench's three seeded indices and one of the server's own, as
    /// `_cat/indices?format=json&bytes=b` gave them, with a closed one
    /// written beside them: the server gives a closed index no figures.
    const INDICES: &str = r#"[
        {"health":"green","status":"open","index":"hs-logs","uuid":"dT-ChXlDTliTGHEGozNVCA","pri":"1","rep":"0","docs.count":"360","docs.deleted":"0","store.size":"49135","pri.store.size":"49135"},
        {"health":"yellow","status":"open","index":"hs-orders","uuid":"u2","pri":"1","rep":"1","docs.count":"185","docs.deleted":"3","store.size":"14839","pri.store.size":"14839"},
        {"health":"green","status":"open","index":"hs-products","uuid":"u3","pri":"1","rep":"0","docs.count":"24","docs.deleted":"0","store.size":"9584","pri.store.size":"9584"},
        {"health":"green","status":"open","index":".kibana_8.15.3_001","uuid":"u4","pri":"1","rep":"0","docs.count":"107","docs.deleted":"0","store.size":"1064695","pri.store.size":"1064695"},
        {"health":null,"status":"close","index":"archive-2025","uuid":"u5","pri":"1","rep":"1","docs.count":null,"docs.deleted":null,"store.size":null,"pri.store.size":null}
    ]"#;

    fn indices() -> Vec<Index> {
        parse_indices(&serde_json::from_str(INDICES).unwrap())
    }

    #[test]
    fn indices_become_the_overviews_rows() {
        let all = indices();
        let shown = shown_indices(&all, false, "");
        let names: Vec<&str> = shown.iter().map(|i| i.name.as_str()).collect();
        assert_eq!(
            names,
            ["archive-2025", "hs-logs", "hs-orders", "hs-products"],
            "by name, the server's own left out"
        );
        let logs = index_row(shown[1], ("Open", "Closed"));
        assert_eq!(logs.len(), INDEX_COLUMNS);
        assert_eq!(
            logs,
            ["Green", "Open", "hs-logs", "360", "0", "49,135", "1", "0"],
            "the size in bytes, its thousands apart"
        );
        assert_eq!(
            index_row(shown[2], ("Open", "Closed")),
            [
                "Yellow",
                "Open",
                "hs-orders",
                "185",
                "3",
                "14,839",
                "1",
                "1"
            ]
        );
        // A closed index has no health and no figures: empty, not zero.
        assert_eq!(
            index_row(shown[0], ("Open", "Closed")),
            ["", "Closed", "archive-2025", "", "", "", "1", "1"],
            "the reader's word, not the server's `close`"
        );
        // The figures sort as numbers in the table, separators and all.
        assert_eq!(hs_ui::table::numeric_cell("1,064,695"), 1_064_695.0);
        assert_eq!(grouped(0), "0");
        assert_eq!(grouped(999), "999");
        assert_eq!(grouped(1_000), "1,000");
        assert_eq!(grouped(1_234_567), "1,234,567");
    }

    #[test]
    fn the_browse_column_filters_and_hides() {
        let all = indices();
        let names = |show_hidden: bool, filter: &str| -> Vec<String> {
            shown_indices(&all, show_hidden, filter)
                .iter()
                .map(|i| i.name.clone())
                .collect()
        };
        assert_eq!(names(false, "").len(), 4);
        assert_eq!(
            names(true, "").len(),
            5,
            "Show Hidden brings the server's own"
        );
        assert_eq!(
            names(true, "").first().map(String::as_str),
            Some(".kibana_8.15.3_001")
        );
        assert_eq!(names(false, " ORD "), ["hs-orders"], "any case, trimmed");
        assert_eq!(names(false, "kibana"), Vec::<String>::new());
        assert_eq!(names(true, "kibana"), [".kibana_8.15.3_001"]);

        let aliases = parse_aliases(&json!([
            { "alias": "orders", "index": "hs-orders", "filter": "-",
              "routing.index": "-", "routing.search": "-", "is_write_index": "true" },
            { "alias": "orders", "index": "hs-orders-old", "filter": "*",
              "routing.index": "1", "routing.search": "1,2", "is_write_index": "false" },
            { "alias": ".kibana", "index": ".kibana_8.15.3_001", "filter": "-",
              "routing.index": "-", "routing.search": "-", "is_write_index": "-" }
        ]));
        assert_eq!(shown_aliases(&aliases, false, ""), ["orders"], "each once");
        assert_eq!(shown_aliases(&aliases, true, ""), [".kibana", "orders"]);
        assert!(shown_aliases(&aliases, false, "logs").is_empty());

        let streams = vec![
            DataStream {
                name: "logs-web".into(),
                health: "green".into(),
                backing: 2,
            },
            DataStream {
                name: ".logs-deprecation".into(),
                health: "green".into(),
                backing: 1,
            },
        ];
        assert_eq!(shown_streams(&streams, false, "").len(), 1);
        assert_eq!(shown_streams(&streams, true, "web").len(), 1);

        // The aliases of a target: its indices', and the alias of its name.
        let of = |target: &str| -> Vec<(String, String)> {
            aliases_of(&aliases, target)
                .iter()
                .map(|a| (a.alias.clone(), a.index.clone()))
                .collect()
        };
        assert_eq!(
            of("hs-orders"),
            [("orders".to_string(), "hs-orders".to_string())]
        );
        assert_eq!(of("hs-*").len(), 2);
        assert_eq!(of("orders").len(), 2, "the alias by its own name");
        assert!(of("hs-logs").is_empty());
        let row = alias_row(&aliases[2], "Yes", "No");
        assert_eq!(row.len(), ALIAS_COLUMNS);
        assert_eq!(row, ["orders", "hs-orders-old", "Yes", "1", "1,2", "No"]);
    }

    #[test]
    fn a_target_names_an_index_a_pattern_or_a_list() {
        assert!(target_matches("hs-logs", "hs-logs"));
        assert!(!target_matches("hs-logs", "hs-logs-2"));
        assert!(target_matches("hs-*", "hs-logs"));
        assert!(target_matches("*", "anything"));
        assert!(target_matches("*-logs", "hs-logs"));
        assert!(target_matches("hs-*-2026.*", "hs-web-2026.11.01"));
        assert!(!target_matches("hs-*-2026.*", "hs-web-2025.11.01"));
        assert!(target_matches("a, hs-l*", "hs-logs"));
        assert!(!target_matches("", "hs-logs"));
        assert!(!target_matches("logs", "hs-logs"));
    }

    /// The bench's `hs-orders` mapping (a nested field), and a mapping
    /// with a multi-field, an analyser, an object and a second index.
    #[test]
    fn a_mapping_becomes_its_fields() {
        let orders: Value = serde_json::from_str(
            r#"{"hs-orders":{"mappings":{"properties":{"created":{"type":"date","format":"yyyy-MM-dd"},"customer":{"type":"keyword"},"items":{"type":"nested","properties":{"qty":{"type":"integer"},"sku":{"type":"keyword"}}},"order_id":{"type":"integer"},"status":{"type":"keyword"},"total":{"type":"double"}}}}}"#,
        )
        .unwrap();
        let rows = field_rows(&orders);
        let brief: Vec<(&str, &str, &str)> = rows
            .iter()
            .map(|r| (r.path.as_str(), r.ty.as_str(), r.options.as_str()))
            .collect();
        assert_eq!(
            brief,
            [
                ("created", "date", "format: yyyy-MM-dd"),
                ("customer", "keyword", ""),
                ("items", "nested", ""),
                ("items.qty", "integer", ""),
                ("items.sku", "keyword", ""),
                ("order_id", "integer", ""),
                ("status", "keyword", ""),
                ("total", "double", ""),
            ]
        );
        assert!(rows.iter().all(|r| r.index == "hs-orders"));

        let two = json!({
            "articles": { "mappings": { "properties": {
                "title": { "type": "text", "analyzer": "english",
                    "fields": { "keyword": { "type": "keyword", "ignore_above": 256 } } },
                "author": { "properties": { "name": { "type": "text" } } },
                "body": { "type": "text", "index": false, "store": true }
            } } },
            "empty": { "mappings": {} }
        });
        let rows = field_rows(&two);
        let find = |path: &str| rows.iter().find(|r| r.path == path).expect(path);
        assert_eq!(rows.len(), 5);
        assert_eq!(find("title").analyzer, "english");
        assert_eq!(
            find("title").options,
            "",
            "its multi-field is a row, not an option"
        );
        assert_eq!(
            (
                find("title.keyword").ty.as_str(),
                find("title.keyword").options.as_str()
            ),
            ("keyword", "ignore_above: 256")
        );
        assert_eq!(find("author").ty, "object", "no type named: an object");
        assert_eq!(find("author.name").ty, "text");
        assert_eq!(find("body").options, "index: false, store: true");
        assert!(field_rows(&json!(null)).is_empty());
    }

    #[test]
    fn the_quick_bar_writes_a_body() {
        let body = |line: &str| -> Value {
            serde_json::from_str(&quick_body(line, 25).expect("a body")).expect("JSON")
        };
        assert_eq!(
            body("status:paid AND total:>50"),
            json!({ "query": { "query_string": { "query": "status:paid AND total:>50" } },
                    "size": 25 })
        );
        assert_eq!(
            body("  "),
            json!({ "query": { "match_all": {} }, "size": 25 })
        );
        // A clause, and a body pasted whole: its query, with the bar's size.
        assert_eq!(
            body(r#"{"term": {"status": "paid"}}"#),
            json!({ "query": { "term": { "status": "paid" } }, "size": 25 })
        );
        assert_eq!(
            body(r#"{"size": 500, "query": {"match": {"customer": "Linus"}}}"#),
            json!({ "query": { "match": { "customer": "Linus" } }, "size": 25 })
        );
        assert!(quick_body(r#"{"term": "#, 25).is_err());
        // The body a new tab starts with is the spec's.
        assert_eq!(
            parse_body(&default_body()),
            Ok(json!({ "query": { "match_all": {} }, "size": 50 }))
        );
        assert_eq!(SearchState::default().body, default_body());
    }

    #[test]
    fn the_editors_text_is_a_body_or_a_reason() {
        assert_eq!(parse_body("  "), Ok(json!({})));
        assert_eq!(parse_body(r#"{"size": 1}"#), Ok(json!({ "size": 1 })));
        assert_eq!(parse_body("[1]"), Err(BodyError::NotObject));
        assert!(matches!(
            parse_body("{\"size\": "),
            Err(BodyError::NotJson(_))
        ));
        assert_eq!(body_size(&json!({ "size": 3 })), 3);
        assert_eq!(body_size(&json!({})), 10, "the server's own default");
    }

    #[test]
    fn the_next_page_goes_on_by_search_after_or_by_from() {
        // With a sort: from the last hit's sort values, and no `from`.
        let sorted = json!({ "query": { "match_all": {} }, "size": 2, "from": 4,
            "sort": [{ "order_id": "asc" }], "aggs": { "by_status": {} } });
        assert_eq!(
            next_body(&sorted, 2, &[json!(1001)]),
            Ok(json!({ "query": { "match_all": {} }, "size": 2,
                "sort": [{ "order_id": "asc" }], "search_after": [1001] })),
            "and the aggregations are not asked for again"
        );
        // Without one: by `from`, on from what is held.
        let plain = json!({ "query": { "match_all": {} }, "size": 2 });
        assert_eq!(
            next_body(&plain, 2, &[]),
            Ok(json!({ "query": { "match_all": {} }, "size": 2, "from": 2 }))
        );
        assert_eq!(
            next_body(&json!({ "size": 2, "from": 10 }), 4, &[]),
            Ok(json!({ "size": 2, "from": 14 })),
            "a body that starts further in goes on from there"
        );
        // An empty sort is no sort; and no size is the server's ten.
        assert_eq!(
            next_body(&json!({ "sort": [] }), 10, &[]),
            Ok(json!({ "sort": [], "from": 10 }))
        );
        // The result window bounds `from`: 10,000 is the last hit.
        assert_eq!(
            next_body(&json!({ "size": 50 }), 9_950, &[]),
            Ok(json!({ "size": 50, "from": 9_950 }))
        );
        // From the first hit, MAX_HELD_HITS cuts the last page first; a
        // body that starts further in meets the window.
        assert_eq!(
            next_body(&json!({ "size": 50 }), 9_951, &[]),
            Ok(json!({ "size": 49, "from": 9_951 }))
        );
        assert_eq!(
            next_body(&json!({ "size": 50, "from": 100 }), 9_851, &[]),
            Err(NoNext::Window)
        );
        // A sorted search has no result window, only the hits a search
        // holds (MAX_HELD_HITS).
        let sorted = json!({ "size": 50, "sort": ["_doc"] });
        assert!(next_body(&sorted, 9_000, &[json!(7)]).is_ok());
        assert_eq!(next_body(&sorted, 20_000, &[json!(7)]), Err(NoNext::Held));
    }

    /// The bench's answer to a search of `hs-orders` with an aggregation.
    const AGGS: &str = r#"{"took":1,"timed_out":false,"_shards":{"total":1,"successful":1,"skipped":0,"failed":0},"hits":{"total":{"value":60,"relation":"eq"},"max_score":1.0,"hits":[{"_index":"hs-orders","_id":"o-0000","_score":1.0,"_source":{"order_id": 1000, "customer": "Linus", "items": [{"sku": "HS-1003", "qty": 2}], "total": 75.19, "status": "paid", "created": "2026-11-01"}},{"_index":"hs-orders","_id":"o-0001","_score":1.0,"_source":{"order_id": 1001, "customer": "Barbara", "items": [{"sku": "HS-1003", "qty": 3}], "total": 57.77, "status": "paid", "created": "2026-11-01"}}]},"aggregations":{"by_status":{"doc_count_error_upper_bound":0,"sum_other_doc_count":0,"buckets":[{"key":"paid","doc_count":33},{"key":"shipped","doc_count":15},{"key":"pending","doc_count":7},{"key":"cancelled","doc_count":5}]}}}"#;

    #[test]
    fn hits_become_a_table_with_the_id_and_the_score_first() {
        let page = parse_page(&serde_json::from_str(AGGS).unwrap());
        let table = hit_table(&page.hits);
        assert_eq!(
            table.columns,
            [
                "_id", "_score", "created", "customer", "items", "order_id", "status", "total"
            ]
        );
        assert_eq!(
            table.rows[0],
            [
                "o-0000",
                "1.0",
                "2026-11-01",
                "Linus",
                "[1 item]",
                "1000",
                "paid",
                "75.19"
            ]
        );
        assert_eq!(table.rows.len(), 2);

        // Hits of several indices say which, and a missing field is empty.
        let mut hits = page.hits.clone();
        hits.push(Hit {
            index: "hs-products".into(),
            id: "p-1".into(),
            score: None,
            source: json!({ "name": "Lamp", "price": { "amount": 12.5 } }),
            sort: vec![json!(3)],
        });
        let table = hit_table(&hits);
        assert_eq!(&table.columns[..3], ["_id", "_score", "_index"]);
        assert!(table.columns.contains(&"price.amount".to_string()));
        let lamp = &table.rows[2];
        assert_eq!(&lamp[..3], ["p-1", "", "hs-products"]);
        assert_eq!(lamp.len(), table.columns.len());
        assert!(lamp.contains(&"12.5".to_string()));
        assert_eq!(
            hit_json(&hits[2]),
            json!({ "_index": "hs-products", "_id": "p-1", "_score": null,
                "_source": { "name": "Lamp", "price": { "amount": 12.5 } }, "sort": [3] })
        );
        assert!(hit_json(&hits[0]).get("sort").is_none());
        let empty = hit_table(&[]);
        assert_eq!(
            (empty.columns, empty.rows),
            (vec!["_id".to_string(), "_score".to_string()], Vec::new())
        );
    }

    #[test]
    fn aggregations_and_hits_are_laid_out_as_an_indented_tree() {
        let page = parse_page(&serde_json::from_str(AGGS).unwrap());
        let rows = outline_of(&page.aggregations);
        let line = |r: &OutlineRow| format!("{}{} = {}", "  ".repeat(r.depth), r.key, r.value);
        let lines: Vec<String> = rows.iter().map(line).collect();
        assert_eq!(
            &lines[..7],
            [
                "by_status = ",
                "  buckets [4] = ",
                "    0 = ",
                "      doc_count = 33",
                "      key = paid",
                "    1 = ",
                "      doc_count = 15",
            ]
        );
        assert!(lines.contains(&"  sum_other_doc_count = 0".to_string()));
        assert!(
            outline_of(&Value::Null).is_empty(),
            "no aggregations asked for"
        );

        // A long array is counted past what is laid out.
        let long = json!({ "buckets": (0..OUTLINE_ITEMS + 5).collect::<Vec<usize>>() });
        let rows = outline_of(&long);
        assert_eq!(rows.len(), 1 + OUTLINE_ITEMS + 1);
        assert_eq!(rows.last().map(|r| r.value.as_str()), Some("+5"));

        let rows = hits_outline(&page.hits);
        assert_eq!(rows[0].key, "o-0000");
        assert_eq!(
            (rows[0].value.as_str(), rows[0].hit),
            ("hs-orders", Some(0))
        );
        assert_eq!(line(&rows[1]), "  created = 2026-11-01");
        assert!(
            rows.iter()
                .any(|r| r.key == "items" && r.value == "[1 item]")
        );
        let heads: Vec<Option<usize>> = rows
            .iter()
            .filter(|r| r.depth == 0)
            .map(|r| r.hit)
            .collect();
        assert_eq!(heads, [Some(0), Some(1)]);
    }

    #[test]
    fn an_answer_knows_whether_there_is_more() {
        let answer = |held: usize, last: usize, total: u64, lower: bool| Answer {
            body: json!({ "size": 2 }),
            pages: vec![vec![Hit::default(); held].into()],
            last_page: last,
            total,
            total_is_lower_bound: lower,
            ..Default::default()
        };
        assert!(answer(2, 2, 60, false).has_more());
        assert!(!answer(60, 2, 60, false).has_more(), "the total is reached");
        assert!(
            !answer(3, 1, 60, false).has_more(),
            "a short page is the last"
        );
        assert!(
            answer(4, 2, 10_000, true).has_more(),
            "a lower bound is no end"
        );
        // MAX_HELD_HITS are held: no more is read, however it pages.
        let full = answer(MAX_HELD_HITS, 2, 50_000, true);
        assert!(full.at_cap() && !full.has_more());
        assert!(
            answer(2, 2, 0, false).has_more(),
            "a total the body turned off"
        );
        assert!(!answer(0, 0, 0, false).has_more());
    }

    /// The bench's `_ilm/explain` (nothing managed there), a managed
    /// index and a failed step from Elasticsearch's reference, and
    /// OpenSearch's ISM explanation from its own.
    #[test]
    fn a_lifecycle_explanation_becomes_rows() {
        let bench: Value = serde_json::from_str(
            r#"{"indices":{"hs-logs":{"index":"hs-logs","managed":false},"hs-orders":{"index":"hs-orders","managed":false}}}"#,
        )
        .unwrap();
        let rows = lifecycle_rows(Product::Elasticsearch, &bench);
        assert_eq!(rows.len(), 2);
        assert_eq!(
            lifecycle_row(&rows[0], "Yes", "No"),
            ["hs-logs", "No", "", "", "", "", "", ""]
        );
        assert_eq!(
            lifecycle_row(&rows[0], "Yes", "No").len(),
            LIFECYCLE_COLUMNS
        );

        let managed = json!({ "indices": {
            "logs-000002": { "index": "logs-000002", "managed": true, "policy": "logs-30d",
                "age": "3.2d", "phase": "hot", "action": "rollover",
                "step": "check-rollover-ready" },
            "logs-000001": { "index": "logs-000001", "managed": true, "policy": "logs-30d",
                "age": "33d", "phase": "warm", "action": "shrink", "step": "ERROR",
                "failed_step": "shrink",
                "step_info": { "type": "illegal_argument_exception",
                    "reason": "the number of target shards [4] must be less than [2]" } }
        } });
        let rows = lifecycle_rows(Product::Elasticsearch, &managed);
        assert_eq!(
            lifecycle_row(&rows[1], "Yes", "No"),
            [
                "logs-000002",
                "Yes",
                "logs-30d",
                "hot",
                "rollover",
                "check-rollover-ready",
                "3.2d",
                ""
            ]
        );
        assert_eq!(
            rows[0].error,
            "shrink: the number of target shards [4] must be less than [2]"
        );

        let ism = json!({
            "logs-a": { "index.plugins.index_state_management.policy_id": "hot-warm",
                "index": "logs-a", "policy_id": "hot-warm",
                "state": { "name": "warm" }, "action": { "name": "force_merge", "failed": true },
                "step": { "name": "attempt_call_force_merge" },
                "info": { "message": "Failed to start force merge" } },
            "logs-b": { "index.plugins.index_state_management.policy_id": null,
                "index": "logs-b", "policy_id": null },
            "total_managed_indices": 1
        });
        let rows = lifecycle_rows(Product::OpenSearch, &ism);
        assert_eq!(rows.len(), 2, "the count beside them is not an index");
        assert_eq!(
            lifecycle_row(&rows[0], "Yes", "No"),
            [
                "logs-a",
                "Yes",
                "hot-warm",
                "warm",
                "force_merge",
                "attempt_call_force_merge",
                "",
                "Failed to start force merge"
            ]
        );
        assert!(!rows[1].managed);
        assert!(lifecycle_rows(Product::Elasticsearch, &json!(null)).is_empty());
    }

    #[test]
    fn the_assistant_is_told_the_index_the_fields_and_the_body_never_a_hit() {
        let said = assistant_context(
            "Bench",
            "Elasticsearch 8.15.3",
            "hs-orders",
            &["customer".into(), "items.sku".into()],
            r#"{"size": 1}"#,
        );
        assert!(said.contains("Index: hs-orders"));
        assert!(said.contains("Fields: customer, items.sku"));
        assert!(said.contains(r#"{"size": 1}"#));
        assert!(said.contains("Elasticsearch 8.15.3"));
        let nothing = assistant_context("Bench", "", "", &[], "");
        assert!(nothing.contains("Index: (none)") && nothing.contains("(not read yet)"));
    }

    /// The bench Kibana's data view, with a dashboard and a saved search
    /// written from the API's reference beside it.
    fn kibana_saved() -> Saved {
        let objects = hs_core::elastic::kibana::parse_saved_objects(&json!({ "saved_objects": [
            { "type": "index-pattern", "id": "eb7f55dc-945e-4fe3-8405-82687953be34",
              "attributes": { "title": "hs-logs", "name": "HyperStack logs" } },
            { "type": "dashboard", "id": "d-1", "attributes": { "title": "Orders Overview" } },
            { "type": "search", "id": "s-1", "attributes": { "title": "Payment errors" } }
        ] }));
        Saved {
            product: Dashboards::Kibana,
            views: objects
                .iter()
                .filter(|o| o.kind == SavedKind::DataView)
                .cloned()
                .collect(),
            objects,
            total: 3,
            views_full: false,
        }
    }

    fn ready_kibana() -> KibanaSetup {
        KibanaSetup::Ready(KibanaConfig {
            url: "http://127.0.0.1:5601".into(),
            auth: hs_core::service_auth::Auth::None,
            tls: hs_core::service_http::Tls::default(),
            timeout: std::time::Duration::from_secs(5),
        })
    }

    /// Open in Kibana is drawn disabled with its reason while it cannot
    /// act; a Kibana that refused still opens Discover (elk.md §7).
    #[test]
    fn open_in_kibana_says_why_it_cannot_act() {
        let found = Load::Ready(Arc::new(kibana_saved()));
        let key = |setup: &KibanaSetup, saved: &Load<Arc<Saved>>, target: &str| {
            let (can, key, args) = kibana_button(setup, saved, target);
            (
                can,
                key,
                args.into_iter().map(|(_, v)| v).collect::<Vec<_>>(),
            )
        };
        assert_eq!(
            key(&KibanaSetup::NoUrl, &found, "hs-logs"),
            (false, "nosql-kibana-no-url", vec![])
        );
        assert_eq!(
            key(
                &KibanaSetup::Unusable("KIBANA is not defined".into()),
                &found,
                "hs-logs"
            ),
            (
                false,
                "nosql-kibana-unusable",
                vec!["KIBANA is not defined".into()]
            )
        );
        let ready = ready_kibana();
        assert_eq!(
            key(&ready, &found, " "),
            (false, "nosql-search-pick-target", vec![])
        );
        assert_eq!(
            key(&ready, &Load::Loading, "hs-logs"),
            (false, "nosql-kibana-reading", vec![])
        );
        let osd = Load::Ready(Arc::new(Saved {
            product: Dashboards::OpenSearch,
            ..Default::default()
        }));
        assert_eq!(
            key(&ready, &osd, "hs-logs"),
            (false, "nosql-kibana-osd", vec![])
        );
        assert_eq!(
            key(&ready, &found, "hs-logs"),
            (true, "nosql-kibana-tip", vec!["HyperStack logs".into()])
        );
        assert_eq!(
            key(&ready, &found, "hs-orders"),
            (true, "nosql-kibana-tip-default", vec!["hs-orders".into()])
        );
        assert_eq!(
            key(
                &ready,
                &Load::Failed("Kibana refused this connection's credential (401)".into()),
                "hs-logs"
            ),
            (
                true,
                "nosql-kibana-tip-unread",
                vec!["Kibana refused this connection's credential (401)".into()]
            )
        );
    }

    /// The browse column's rows: by kind then name, filtered as the
    /// indices are, each with the address it opens at.
    #[test]
    fn saved_objects_are_rows_that_open_in_the_browser() {
        let rows = saved_rows(&kibana_saved(), "http://127.0.0.1:5601/s/team", "");
        let brief: Vec<(SavedKind, &str, &str)> = rows
            .iter()
            .map(|r| (r.kind, r.title.as_str(), r.url.as_deref().unwrap_or("")))
            .collect();
        assert_eq!(
            brief,
            [
                (
                    SavedKind::Dashboard,
                    "Orders Overview",
                    "http://127.0.0.1:5601/s/team/app/dashboards#/view/d-1"
                ),
                (
                    SavedKind::Search,
                    "Payment errors",
                    "http://127.0.0.1:5601/s/team/app/discover#/view/s-1"
                ),
                (
                    SavedKind::DataView,
                    "HyperStack logs",
                    "http://127.0.0.1:5601/s/team/app/discover#/?_a=(dataSource:(dataViewId:'eb7f55dc-945e-4fe3-8405-82687953be34',type:dataView),index:'eb7f55dc-945e-4fe3-8405-82687953be34')"
                ),
            ]
        );
        let filtered = saved_rows(&kibana_saved(), "http://k:5601", "ORDERS");
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].title, "Orders Overview");
    }

    /// Discover for the Search view: the target's data view, the body's
    /// query - Lucene into the bar, Query DSL as a filter - over all time.
    #[test]
    fn discover_carries_the_bodys_query_over_all_time() {
        let saved = kibana_saved();
        let lucene = discover_address(
            "http://127.0.0.1:5601",
            Some(&saved),
            "hs-logs",
            &json!({ "query": { "query_string": { "query": "level:ERROR" } }, "size": 50 }),
        )
        .unwrap();
        assert!(
            lucene.contains("dataViewId:'eb7f55dc-945e-4fe3-8405-82687953be34'"),
            "{lucene}"
        );
        assert!(
            lucene.contains("query:(language:lucene,query:'level:ERROR')"),
            "{lucene}"
        );
        assert!(
            lucene.contains("_g=(time:(from:'1970-01-01T00:00:00.000Z',to:now))"),
            "{lucene}"
        );
        let dsl = discover_address(
            "http://127.0.0.1:5601",
            Some(&saved),
            "hs-orders",
            &json!({ "query": { "term": { "status": "paid" } } }),
        )
        .unwrap();
        assert!(!dsl.contains("dataViewId"), "{dsl}");
        assert!(dsl.contains("filters:!("), "{dsl}");
        // No body query, and no Kibana answer to look a data view up in.
        let all = discover_address("http://k:5601", None, "hs-logs", &json!({})).unwrap();
        assert_eq!(
            all,
            "http://k:5601/app/discover#/?_g=(time:(from:'1970-01-01T00:00:00.000Z',to:now))"
        );
    }

    /// Hits of two pages from two indices, the second bringing a field
    /// the first had not.
    fn two_pages() -> (Vec<Hit>, Vec<Hit>) {
        let hit = |index: &str, id: &str, source: Value| Hit {
            index: index.into(),
            id: id.into(),
            score: Some(1.0),
            source,
            sort: Vec::new(),
        };
        (
            vec![
                hit(
                    "hs-orders",
                    "o-1",
                    json!({ "status": "paid", "total": 75.19 }),
                ),
                hit("hs-orders", "o-2", json!({ "status": "pending" })),
            ],
            vec![
                hit("hs-logs", "l-1", json!({ "level": "ERROR", "status": "x" })),
                hit("hs-orders", "o-3", json!({ "items": { "sku": "HS-1" } })),
            ],
        )
    }

    /// A next page is laid out alone, and the table it makes is the one
    /// a layout of every hit at once makes: a column it brings is added
    /// to the rows held, and `_index` goes in once a second index shows.
    #[test]
    fn a_page_at_a_time_makes_the_table_all_the_hits_make() {
        let (first, second) = two_pages();
        let mut table = HitTable::default();
        assert!(!table.push(&first), "one index: no `_index` column");
        assert_eq!(table.columns, ["_id", "_score", "status", "total"]);
        assert!(table.push(&second), "`_index` went in before the fields");
        let all: Vec<Hit> = first.iter().chain(&second).cloned().collect();
        assert_eq!(table, hit_table(&all));
        assert_eq!(
            table.columns,
            [
                "_id",
                "_score",
                "_index",
                "status",
                "total",
                "level",
                "items.sku"
            ]
        );
        assert_eq!(table.rows[0][2], "hs-orders", "a held row gained its index");
        assert_eq!(table.rows[1][6], "", "and the new columns, empty");
        // The tree is the same, page by page.
        let mut tree = Vec::new();
        push_hits_outline(&mut tree, &first, 0);
        push_hits_outline(&mut tree, &second, first.len());
        assert_eq!(tree, hits_outline(&all));
    }

    /// No more than MAX_HELD_HITS are asked for, however the search
    /// pages: the next page is cut to the room left, and none is asked
    /// for at the cap.
    #[test]
    fn the_next_page_stops_at_the_hits_a_search_holds() {
        let sorted = json!({ "size": 500, "sort": [{ "@timestamp": "desc" }] });
        let next = next_body(&sorted, MAX_HELD_HITS - 200, &[json!(1)]).unwrap();
        assert_eq!(next["size"], json!(200));
        assert_eq!(
            next_body(&sorted, MAX_HELD_HITS, &[json!(1)]),
            Err(NoNext::Held)
        );
        let plain = json!({ "size": 500 });
        assert_eq!(next_body(&plain, MAX_HELD_HITS, &[]), Err(NoNext::Held));
        // Below the cap a page keeps its own size.
        let next = next_body(&sorted, 500, &[json!(1)]).unwrap();
        assert!(next.get("size") == Some(&json!(500)));
    }

    /// Load More's answer continues the search on screen by sharing its
    /// pages; the same body run again is another search.
    #[test]
    fn a_next_page_continues_and_a_second_run_does_not() {
        let (first, second) = two_pages();
        let page: Arc<[Hit]> = first.into();
        let old = Answer {
            pages: vec![page.clone()],
            ..Default::default()
        };
        let more = Answer {
            pages: vec![page.clone(), second.clone().into()],
            ..Default::default()
        };
        assert!(continues(&old, &more));
        let again = Answer {
            pages: vec![page.to_vec().into()],
            ..Default::default()
        };
        assert!(!continues(&old, &again), "equal hits, another search");
        assert!(!continues(&old, &Answer::default()));
        assert_eq!(more.len(), 4);
        assert_eq!(more.hit(2).map(|h| h.id.as_str()), Some("l-1"));
        assert_eq!(more.last_hit().map(|h| h.id.as_str()), Some("o-3"));
        assert_eq!(more.hits().count(), 4);
    }

    /// An index the server hides by `index.hidden`, whatever its name,
    /// is out of the column and the Overview unless Show Hidden is on.
    #[test]
    fn an_index_the_server_hides_is_out_of_the_column() {
        let index = |name: &str, hidden: bool| Index {
            name: name.into(),
            status: "open".into(),
            hidden_setting: hidden,
            ..Default::default()
        };
        let all = [
            index("hs-logs", false),
            index("top_queries-2026.12.04", true),
            index(".kibana_1", false),
        ];
        let names = |show: bool| -> Vec<String> {
            shown_indices(&all, show, "")
                .iter()
                .map(|i| i.name.clone())
                .collect()
        };
        assert_eq!(names(false), ["hs-logs"]);
        assert_eq!(names(true).len(), 3);
    }
}
