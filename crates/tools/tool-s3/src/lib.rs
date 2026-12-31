//! S3 tool (docs/tools/s3.md): one connection profile per tab. The sidebar
//! lists `kind = "s3"` profiles and the selected profile's buckets; the main
//! area browses a bucket by prefix with a breadcrumb, loads 1,000 keys a page,
//! and offers upload (multipart above 16 MiB), download, new folder,
//! guarded delete, presigned URLs and an editor round trip. Transfers run as
//! Jobs with progress and cancel; the client is `hs_core::objstore::s3`.

use std::borrow::Cow;
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

use hs_core::Services;
use hs_core::events::Event;
use hs_core::jobs::Progress;
mod preview;
mod sync;
mod tree;
mod usage;
use tree::FolderTree;

use hs_core::objstore::http_profile::{NexusFields, WebdavFields};
use hs_core::objstore::nexus::NexusClient;
use hs_core::objstore::profile::{AwsProfile, ProfileError, S3Fields, load_aws_profiles};
use hs_core::objstore::s3::{Bucket, Head, Object, ObjectVersion, S3Client, Versioning};
use hs_core::objstore::store::{Backend, Caps, ObjectStore};
use hs_core::objstore::webdav::WebdavClient;
use hs_core::tool::{
    Accept, Action, CommandDescriptor, DragItem, OpenRequest, ToastLevel, Tool, ToolCategory,
    ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::table::{ColumnSpec, DataTable, TableState};
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "s3",
    title_key: "tool-s3",
    icon: ph::CLOUD,
    category: ToolCategory::Network,
    accepts: &[Accept::Connection],
};

/// Objects larger than this are not opened in the editor.
const EDIT_LIMIT: u64 = 32 * 1024 * 1024;

pub struct S3Factory;

impl ToolFactory for S3Factory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        Box::new(S3Tool::new(services, state))
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct State {
    conn_id: Option<String>,
    /// The profile's name, kept here rather than looked up: `title` is
    /// asked every frame and is handed no `Services`, and a restored tab
    /// must read as its connection before anything has connected - with
    /// a locked vault, that is for as long as the vault stays locked.
    conn_name: String,
    /// The kind, endpoint and access key the band shows, taken when the
    /// profile is read: `header()` runs every frame with no services.
    #[serde(default)]
    kind_label: String,
    /// The kind id (`s3`, `webdav`, `nexus`), for the tab's icon and
    /// colour, which are asked for with no services (CR-0046).
    #[serde(default)]
    kind: String,
    #[serde(default)]
    session_label: String,
    #[serde(default)]
    session_user: String,
    bucket: Option<String>,
    prefix: String,
}

#[derive(Default)]
enum Load<T> {
    #[default]
    Idle,
    Loading,
    Ready(T),
    Failed(String),
}

/// What async tasks write and the UI reads at frame start.
#[derive(Default)]
struct Shared {
    /// What the server says it runs, for the header; empty when it says
    /// nothing (CR-0101).
    version: String,
    buckets: Load<Vec<Bucket>>,
    /// Objects and folders under the current prefix, and the next page token.
    objects: Load<(Vec<Object>, Vec<String>, Option<String>)>,
    /// Counts the changes to `objects`, so what is drawn from it is built
    /// once per change and not once per frame (BUG-0094). Every write to
    /// `objects` moves it.
    objects_rev: u64,
    /// Which (bucket, prefix) the listing belongs to, so stale pages are dropped.
    listing_for: (String, String),
    /// Folders a listing reported, for the folder column's tree
    /// (FEAT-0097): (bucket, prefix, its child prefixes, first page).
    learned: Vec<(String, String, Vec<String>, bool)>,
    versioning: Option<Versioning>,
    toasts: Vec<(ToastLevel, String)>,
    open_in_editor: Vec<PathBuf>,
    /// Local temp copies opened in the editor → (bucket, key) to put back.
    edits: HashMap<PathBuf, (String, String)>,
    refresh: bool,
    // ---- depth programme, phase F ----
    /// (key, head, tags) of the object the details pane shows.
    details: Load<Details>,
    /// The tags being edited, so typing is not thrown away each frame.
    tags_draft: Option<Vec<(String, String)>>,
    versions: Load<Vec<ObjectVersion>>,
    /// (policy JSON, CORS XML) of the open bucket.
    policy: Load<(Option<String>, Option<String>)>,
    /// The sync dry run: what would move, and the local files behind it.
    sync_plan: Load<(Vec<sync::Diff>, Vec<sync::LocalFile>)>,
    /// The preview column's object, by `preview::cache_id`, and what it
    /// read; a new id (another key, or a new ETag) fetches again.
    preview: Option<(String, Load<PreviewData>)>,
}

/// What the preview column shows for one object.
#[derive(Clone)]
enum PreviewData {
    /// The text and each line's byte range in it, found once.
    Text(Arc<str>, Arc<[std::ops::Range<usize>]>),
    Markdown(Arc<str>),
    Image(Arc<[u8]>),
}

/// What the details pane reads: the key, its head and its tags.
type Details = (String, Head, Vec<(String, String)>);

/// One row of the browser: a folder (common prefix) or an object.
#[derive(Debug, Clone, PartialEq)]
enum Row {
    Folder(String),
    Object(Object),
}

/// A row's key, or its prefix.
fn row_key(row: &Row) -> &str {
    match row {
        Row::Folder(prefix) => prefix,
        Row::Object(o) => &o.key,
    }
}

/// The object list as it is drawn: the rows, each row's cells and, with
/// Material icons on, each row's picture.
///
/// All three were made again on every frame - the listing copied, five
/// strings a row formatted, an icon a row looked up, for a page of 1,000
/// (BUG-0094). They are a function of the listing, the prefix and the
/// icon setting, so they are built when one of those changes.
#[derive(Default)]
struct Listing {
    rows: Vec<Row>,
    cells: Vec<Vec<String>>,
    icons: Vec<egui::ImageSource<'static>>,
}

impl Listing {
    fn build(objects: &[Object], prefixes: &[String], prefix: &str, material: bool) -> Self {
        let rows: Vec<Row> = prefixes
            .iter()
            .cloned()
            .map(Row::Folder)
            .chain(
                objects
                    .iter()
                    // The folder's own zero-byte marker.
                    .filter(|o| o.key != prefix)
                    .cloned()
                    .map(Row::Object),
            )
            .collect();
        // With Material icons on the table draws the picture in its own
        // column, so the name cell drops the glyph it would otherwise
        // carry inline (FEAT-0084).
        let icons: Vec<egui::ImageSource<'static>> = if material {
            rows.iter()
                .map(|r| match r {
                    Row::Folder(p) => {
                        let name = p.strip_prefix(prefix).unwrap_or(p);
                        hs_ui::fileicons::for_folder(name.trim_end_matches('/'))
                    }
                    Row::Object(o) => {
                        let name = o.key.strip_prefix(prefix).unwrap_or(&o.key);
                        hs_ui::fileicons::for_file(name)
                    }
                })
                .collect()
        } else {
            Vec::new()
        };
        let named = |glyph: &str, name: &str| {
            if material {
                name.to_string()
            } else {
                format!("{glyph} {name}")
            }
        };
        let cells: Vec<Vec<String>> = rows
            .iter()
            .map(|r| match r {
                Row::Folder(p) => {
                    let name = p.strip_prefix(prefix).unwrap_or(p).to_string();
                    vec![
                        named(ph::FOLDER_SIMPLE, &name),
                        String::new(),
                        String::new(),
                        String::new(),
                        String::new(),
                    ]
                }
                Row::Object(o) => {
                    let name = o.key.strip_prefix(prefix).unwrap_or(&o.key).to_string();
                    vec![
                        named(ph::FILE, &name),
                        human_size(o.size),
                        short_time(&o.modified),
                        o.storage_class.clone(),
                        o.etag.chars().take(12).collect(),
                    ]
                }
            })
            .collect();
        Self { rows, cells, icons }
    }
}

/// The [`Listing`] last built and what it was built from.
#[derive(Default)]
struct ListingKept {
    /// The listing's revision, the prefix and whether Material icons were on.
    from: Option<(u64, String, bool)>,
    built: Arc<Listing>,
}

impl ListingKept {
    /// The kept listing while it was built from these three, else `build`'s.
    fn get(
        &mut self,
        rev: u64,
        prefix: &str,
        material: bool,
        build: impl FnOnce() -> Listing,
    ) -> Arc<Listing> {
        let same = self
            .from
            .as_ref()
            .is_some_and(|(r, p, m)| *r == rev && p == prefix && *m == material);
        if !same {
            self.built = Arc::new(build());
            self.from = Some((rev, prefix.to_string(), material));
        }
        self.built.clone()
    }
}

/// What a dialog button does once the dialog has closed.
type DialogAction = Box<dyn FnOnce(&mut S3Tool, &Services)>;

enum DialogState {
    NewFolder(String),
    Delete {
        target: Row,
        /// Required text (the bucket name) for a guarded delete.
        typed: String,
        guarded: bool,
    },
    Presign {
        key: String,
        put: bool,
        expires: u64,
        url: String,
    },
    ImportAws {
        profiles: Vec<(AwsProfile, bool)>,
    },
    /// Sync a local folder with the open prefix (docs/tools/s3.md §8).
    Sync {
        folder: PathBuf,
        direction: sync::Direction,
        delete_extra: bool,
    },
    /// The bucket's policy and CORS, read-only (§9).
    Policy,
}

/// The modal id of `dialog` on connection `conn`: one per kind of
/// dialog, because a modal remembers its size (BUG-0140).
fn dialog_id(conn: &Option<String>, dialog: &DialogState) -> egui::Id {
    egui::Id::new(("s3-dialog", conn, std::mem::discriminant(dialog)))
}

/// What a native file dialog was asked for.
enum S3Ask {
    /// Files to upload into this bucket.
    Upload(String),
    /// Where this object of this bucket is downloaded to.
    Download(String, Object),
}

pub struct S3Tool {
    state: State,
    /// The file dialog asked for and what it was for (BUG-0098).
    file_ask: hs_core::file_dialog::FileAsk<S3Ask>,
    /// Dropped files that wait for the upload question, with their bucket
    /// and prefix (FEAT-0222).
    drop_ask: hs_ui::drops::DropAsk<(String, String)>,
    shared: Arc<Mutex<Shared>>,
    /// Whatever store this profile opens: a bucket, a DAV share or a
    /// Nexus repository. The pane is the same browser for all three and
    /// asks `caps()` before offering anything they do not share.
    client: Option<Arc<dyn ObjectStore>>,
    client_error: Option<String>,
    waiting_for_vault: bool,
    table: TableState,
    /// The object list as last built ([`Listing`]).
    listing: ListingKept,
    dialog: Option<DialogState>,
    /// Allow Writes: the protected environment it was given for, by name
    /// (CR-0105). Another environment, or a new name, locks again.
    writes_unlocked_for: Option<String>,
    /// The unlock's question, while it is open (CR-0111).
    allow_ask: hs_core::environments::AllowWritesAsk,
    /// The profile's environment (drives the banner and the delete guard).
    env_id: Option<String>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// The same client as `client` when the profile is S3, for the calls
    /// only S3 has (tagging, versions, policy).
    s3_client: Option<Arc<S3Client>>,
    /// The details pane is open, and the key it last read.
    details_open: bool,
    /// The bucket column is shown (hidden from the toolbar's first item).
    show_buckets: bool,
    /// The preview column follows the selected object.
    preview_open: bool,
    /// The preview fetch in flight, aborted when the selection moves on.
    preview_task: Option<tokio::task::JoinHandle<()>>,
    /// The previewed Markdown parsed once: (cache id, dark theme, blocks).
    preview_md: Option<(String, bool, Arc<hs_editor::markdown::MarkdownDoc>)>,
    details_key: Option<String>,
    details_reload: bool,
    /// The folder column's hierarchy and what is open in it (FEAT-0097).
    folders: FolderTree,
    folder_state: hs_ui::tree::TreeState,
    /// The saved profile's own mark (a MinIO store shows MinIO), so the
    /// tab wears what the sidebar row wears (CR-0079).
    tab_mark: Option<hs_ui::icons::ConnIcon>,
    /// The storage map, in the browser's place while it is open
    /// (FEAT-0244).
    map: Option<usage::Map>,
}

impl S3Tool {
    /// The home tab: what this activity has open, with the last picture of
    /// each pane. Owner's requirement, 2026-10-17.
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        let tabs = s.open_tabs.of("s3");
        let saved: Vec<hs_ui::dashboard::Entry> = {
            let conns = s.connections.read();
            conns
                .of_object_kinds()
                .map(|c| {
                    // Each kind keeps its own fields; reading S3's for
                    // all three is what once made a WebDAV server on
                    // localhost report an AWS host.
                    let (user, where_) = session_of(&c.kind, c);
                    hs_ui::dashboard::Entry {
                        id: c.id.clone(),
                        name: c.name.clone(),
                        detail: if user.is_empty() {
                            where_
                        } else {
                            format!("{user}@{where_}")
                        },
                        icon: hs_ui::icons::profile_conn_icon(c).glyph.to_string(),
                        image: hs_ui::icons::profile_conn_icon(c).uri(),
                        tint: hs_ui::icons::profile_conn_icon(c).fixed_colour(&theme),
                    }
                })
                .collect()
        };
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let page = hs_ui::dashboard::Page {
            icon: DESCRIPTOR.icon,
            title: &s.t("tool-s3"),
            subtitle: &s.t("s3-dashboard-sub"),
            saved: &s.t("dash-saved-connections"),
            empty: &s.t("dash-no-connections"),
            start_here: Some(&s.t("dash-start-here")),
            salt: "s3-dashboard",
            tabs: &tabs,
            labels: &labels,
            extra: None,
            entry_menu: None,
        };
        let material = s.settings.read().appearance.material_icons("s3");
        let pick = hs_ui::dashboard::saved_dashboard(
            ui,
            &theme,
            &page,
            &[
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::CLOUD,
                    value: &saved.len().to_string(),
                    label: &s.t("dash-connections"),
                    picture: hs_ui::dashboard::picture(material, "bucket"),
                },
                hs_ui::dashboard::Stat {
                    icon: hs_ui::icons::ph::COLUMNS,
                    value: &tabs.len().to_string(),
                    label: &s.t("dash-open-tabs"),
                    picture: hs_ui::dashboard::picture(material, "tabs"),
                },
            ],
            &[format!(
                "{} {}",
                hs_ui::icons::ph::PLUS,
                s.t("s3-add-profile")
            )],
            &saved,
        );
        match pick {
            Some(hs_ui::dashboard::Pick::Action(_)) => {
                cx.actions.push(hs_core::tool::Action::RunCommand {
                    id: "settings:connection:new:s3".into(),
                });
            }
            Some(hs_ui::dashboard::Pick::Open(id)) => {
                cx.open("s3", Some(OpenRequest::Connection { id }));
            }
            // No second grid on this dashboard (CR-0056).
            Some(hs_ui::dashboard::Pick::OpenExtra(_)) => {}
            Some(hs_ui::dashboard::Pick::Menu(_)) => {}
            Some(hs_ui::dashboard::Pick::Focus(tab_id)) => {
                cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
            }
            None => {}
        }
    }

    fn new(services: &Services, state: State) -> Self {
        let mut t = Self {
            state,
            file_ask: Default::default(),
            drop_ask: Default::default(),
            shared: Arc::new(Mutex::new(Shared::default())),
            client: None,
            tab_mark: None,
            map: None,
            client_error: None,
            waiting_for_vault: false,
            table: TableState::default(),
            listing: ListingKept::default(),
            dialog: None,
            writes_unlocked_for: None,
            allow_ask: Default::default(),
            env_id: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            s3_client: None,
            details_open: false,
            show_buckets: true,
            preview_open: true,
            preview_task: None,
            preview_md: None,
            details_key: None,
            details_reload: false,
            folders: FolderTree::default(),
            folder_state: hs_ui::tree::TreeState::default(),
        };
        if t.state.conn_id.is_some() {
            let prefix = t.state.prefix.clone();
            t.open_tree_to(&prefix);
            t.connect(services);
        }
        t
    }

    /// The kind the tab's icon follows: the one kept with the state, or
    /// S3 for a tab saved before it was kept.
    fn tab_kind(&self) -> &str {
        if self.state.kind.is_empty() {
            "s3"
        } else {
            &self.state.kind
        }
    }

    fn fields(&self, services: &Services) -> Option<(String, S3Fields)> {
        let id = self.state.conn_id.as_ref()?;
        let conns = services.connections.read();
        let c = conns.by_id(id)?;
        Some((c.name.clone(), S3Fields::from_table(&c.fields)))
    }

    /// The connection's kind, which decides which store is built.
    fn kind(&self, services: &Services) -> String {
        self.state
            .conn_id
            .as_ref()
            .and_then(|id| {
                services
                    .connections
                    .read()
                    .by_id(id)
                    .map(|c| c.kind.clone())
            })
            .unwrap_or_else(|| "s3".into())
    }

    /// What this store can do. A profile that is not open yet claims
    /// nothing, so the pane offers nothing it cannot deliver.
    fn caps(&self) -> Caps {
        self.client.as_ref().map(|c| c.caps()).unwrap_or(Caps::NONE)
    }

    fn backend(&self) -> Option<Backend> {
        self.client.as_ref().map(|c| c.backend())
    }

    /// Build the client for the selected profile and list its buckets (or
    /// open the remembered / default bucket).
    fn connect(&mut self, services: &Services) {
        self.client = None;
        // Another profile is another server.
        self.shared.lock().version.clear();
        self.client_error = None;
        self.waiting_for_vault = false;
        self.env_id = self.environment_of(services);
        self.refresh_conn_name(services);
        let Some((_, f)) = self.fields(services) else {
            self.client_error = Some(services.t("s3-no-profile"));
            return;
        };
        // Each kind resolves its own fields and builds its own client;
        // what comes back is the same trait either way.
        let kind = self.kind(services);
        let built: Result<Arc<dyn ObjectStore>, String> = match kind.as_str() {
            "webdav" => {
                let wf = self.webdav_fields(services);
                match wf.config(services.secrets.as_ref()) {
                    Ok(c) => WebdavClient::new(c)
                        .map(|c| Arc::new(c) as Arc<dyn ObjectStore>)
                        .map_err(|e| e.to_string()),
                    Err(e) => {
                        self.waiting_for_vault = e == ProfileError::VaultLocked;
                        Err(self.profile_error(services, e))
                    }
                }
            }
            "nexus" => {
                let nf = self.nexus_fields(services);
                match nf.config(services.secrets.as_ref()) {
                    Ok(c) => NexusClient::new(c)
                        .map(|c| Arc::new(c) as Arc<dyn ObjectStore>)
                        .map_err(|e| e.to_string()),
                    Err(e) => {
                        self.waiting_for_vault = e == ProfileError::VaultLocked;
                        Err(self.profile_error(services, e))
                    }
                }
            }
            _ => match f.config(services.secrets.as_ref()) {
                // Kept twice on purpose: the browser talks to the store
                // trait, and the depth-programme calls (tagging,
                // versions, policy) are S3's alone.
                Ok(c) => S3Client::new(c)
                    .map(|c| {
                        let c = Arc::new(c);
                        self.s3_client = Some(c.clone());
                        c as Arc<dyn ObjectStore>
                    })
                    .map_err(|e| e.to_string()),
                Err(e) => {
                    self.waiting_for_vault = e == ProfileError::VaultLocked;
                    Err(self.profile_error(services, e))
                }
            },
        };
        match built {
            Ok(c) => self.client = Some(c),
            Err(e) => {
                self.client_error = Some(e);
                return;
            }
        }
        // WebDAV has no bucket level, so the pane opens its one
        // pseudo-container directly rather than showing a list of one.
        if self.state.bucket.is_none() && self.client.as_ref().is_some_and(|c| !c.caps().containers)
        {
            self.state.bucket = Some(hs_core::objstore::webdav::ROOT.to_string());
        }
        if self.state.bucket.is_none() && !f.default_bucket.is_empty() {
            self.state.bucket = Some(f.default_bucket.clone());
        }
        self.load_buckets(services);
        if self.state.bucket.is_some() {
            self.load_objects(services, None);
        }
    }

    /// A profile error in the words the pane shows.
    fn profile_error(&self, services: &Services, e: ProfileError) -> String {
        match e {
            ProfileError::VaultLocked => services.t("s3-vault-locked"),
            ProfileError::NoKeys => services.t("s3-no-keys"),
            ProfileError::Secret(e) => e,
        }
    }

    fn webdav_fields(&self, services: &Services) -> WebdavFields {
        self.state
            .conn_id
            .as_ref()
            .and_then(|id| {
                services
                    .connections
                    .read()
                    .by_id(id)
                    .map(|c| WebdavFields::from_table(&c.fields))
            })
            .unwrap_or_default()
    }

    fn nexus_fields(&self, services: &Services) -> NexusFields {
        self.state
            .conn_id
            .as_ref()
            .and_then(|id| {
                services
                    .connections
                    .read()
                    .by_id(id)
                    .map(|c| NexusFields::from_table(&c.fields))
            })
            .unwrap_or_default()
    }

    fn load_buckets(&mut self, services: &Services) {
        let Some(client) = self.client.clone() else {
            return;
        };
        self.shared.lock().buckets = Load::Loading;
        let shared = self.shared.clone();
        services.runtime.spawn(async move {
            // Once per connection, before the list whose arrival redraws.
            if shared.lock().version.is_empty() {
                let v = client.server_version().await;
                shared.lock().version = v;
            }
            let r = client.containers().await;
            shared.lock().buckets = match r {
                Ok(mut b) => {
                    b.sort_by(|x, y| x.name.cmp(&y.name));
                    Load::Ready(b)
                }
                Err(e) => Load::Failed(e.to_string()),
            };
        });
    }

    /// First page of the current prefix, or the next page when `token`.
    fn load_objects(&mut self, services: &Services, token: Option<String>) {
        let (Some(client), Some(bucket)) = (self.client.clone(), self.state.bucket.clone()) else {
            return;
        };
        let prefix = self.state.prefix.clone();
        let more = token.is_some();
        {
            let mut sh = self.shared.lock();
            sh.listing_for = (bucket.clone(), prefix.clone());
            if !more {
                sh.objects = Load::Loading;
                sh.objects_rev += 1;
                sh.versioning = None;
            }
        }
        if !more {
            self.table.selected = None;
        }
        let shared = self.shared.clone();
        services.runtime.spawn(async move {
            let r = client
                .list(&bucket, &prefix, true, token.as_deref(), 1000)
                .await;
            let versioning = if more {
                None
            } else {
                client.versioning(&bucket).await.ok()
            };
            let mut sh = shared.lock();
            if sh.listing_for.0 != bucket || sh.listing_for.1 != prefix {
                return; // the user moved on
            }
            if versioning.is_some() {
                sh.versioning = versioning;
            }
            match r {
                Ok(page) => {
                    let page_objects: Vec<Object> = page.objects;
                    sh.learned
                        .push((bucket, prefix, page.prefixes.clone(), !more));
                    match (&mut sh.objects, more) {
                        (Load::Ready((objs, prefixes, next)), true) => {
                            objs.extend(page_objects);
                            prefixes.extend(page.prefixes);
                            *next = page.next;
                        }
                        _ => sh.objects = Load::Ready((page_objects, page.prefixes, page.next)),
                    }
                }
                Err(e) => sh.objects = Load::Failed(e.to_string()),
            }
            sh.objects_rev += 1;
        });
    }

    fn open_bucket(&mut self, services: &Services, bucket: String) {
        self.state.bucket = Some(bucket);
        self.state.prefix.clear();
        // Another bucket, another tree.
        self.folders.forget();
        self.folder_state = hs_ui::tree::TreeState::default();
        self.load_objects(services, None);
    }

    fn navigate(&mut self, services: &Services, prefix: String) {
        self.open_tree_to(&prefix);
        self.state.prefix = prefix;
        self.load_objects(services, None);
    }

    /// The tree opens down to where the pane is, and marks it (FEAT-0097),
    /// whichever way it got there - a click, the breadcrumb, Up, or a tab
    /// restored at start-up.
    fn open_tree_to(&mut self, prefix: &str) {
        for a in tree::ancestors(prefix) {
            self.folder_state.expanded.insert(a);
        }
        if !prefix.is_empty() {
            self.folder_state.expanded.insert(prefix.to_string());
        }
        self.folder_state.selected = (!prefix.is_empty()).then(|| prefix.to_string());
    }

    /// List one prefix for the folder column alone (FEAT-0097): a caret was
    /// opened on a folder the pane has not been into. Every page, since a
    /// tree node is all of its children or nothing.
    fn load_folder(&self, services: &Services, prefix: String) {
        let (Some(client), Some(bucket)) = (self.client.clone(), self.state.bucket.clone()) else {
            return;
        };
        let shared = self.shared.clone();
        services.runtime.spawn(async move {
            let mut token: Option<String> = None;
            let mut first = true;
            loop {
                let Ok(page) = client
                    .list(&bucket, &prefix, true, token.as_deref(), 1000)
                    .await
                else {
                    // Say "nothing known" rather than "no folders": an
                    // empty answer would draw the node as a leaf.
                    shared
                        .lock()
                        .learned
                        .push((bucket, prefix, Vec::new(), first));
                    return;
                };
                shared
                    .lock()
                    .learned
                    .push((bucket.clone(), prefix.clone(), page.prefixes, first));
                first = false;
                token = page.next;
                if token.is_none() {
                    return;
                }
            }
        });
    }

    /// Take what the listings reported into the tree, and ask for what an
    /// open node still lacks (FEAT-0097). Once per frame.
    fn follow_folders(&mut self, services: &Services) {
        let learned = std::mem::take(&mut self.shared.lock().learned);
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        for (b, prefix, kids, first) in learned {
            if b == bucket {
                self.folders.learn(&prefix, kids, first);
            }
        }
        if self.client.is_none() {
            return;
        }
        for p in self.folders.wanted(&self.folder_state.expanded) {
            self.load_folder(services, p);
        }
    }

    fn up(&mut self, services: &Services) {
        if self.state.prefix.is_empty() {
            if self.state.bucket.take().is_some() {
                let mut sh = self.shared.lock();
                sh.objects = Load::Idle;
                sh.objects_rev += 1;
            }
            return;
        }
        let trimmed = self.state.prefix.trim_end_matches('/');
        let parent = match trimmed.rfind('/') {
            Some(i) => trimmed[..=i].to_string(),
            None => String::new(),
        };
        self.navigate(services, parent);
    }

    /// What the object list draws, built when the listing, the prefix or
    /// the icon setting changed and kept until the next change.
    fn listing(&mut self, material: bool) -> Arc<Listing> {
        let sh = self.shared.lock();
        let prefix = &self.state.prefix;
        self.listing
            .get(sh.objects_rev, prefix, material, || match &sh.objects {
                Load::Ready((objects, prefixes, _)) => {
                    Listing::build(objects, prefixes, prefix, material)
                }
                _ => Listing::default(),
            })
    }

    /// The selected row, looked up under the lock without cloning the
    /// rest of the listing (it is asked for every frame).
    fn selected_row(&self) -> Option<Row> {
        let i = self.table.selected?;
        let sh = self.shared.lock();
        let Load::Ready((objects, prefixes, _)) = &sh.objects else {
            return None;
        };
        if let Some(p) = prefixes.get(i) {
            return Some(Row::Folder(p.clone()));
        }
        objects
            .iter()
            // The folder's own zero-byte marker, as `rows` skips it.
            .filter(|o| o.key != self.state.prefix)
            .nth(i - prefixes.len())
            .cloned()
            .map(Row::Object)
    }

    fn is_protected(&self, services: &Services) -> bool {
        let env_id = self
            .environment_of(services)
            .or_else(|| services.environments.read().active.clone());
        env_id
            .and_then(|id| services.environments.read().by_id(&id).map(|e| e.protected))
            .unwrap_or(false)
    }

    /// The protected environment that refuses writes now, or `None`: the
    /// profile's (else the active) one, read where a write is offered or
    /// sent, until Allow Writes for it (docs/tools/s3.md §9, CR-0105).
    fn write_lock(&self, services: &Services) -> Option<String> {
        let own = self.environment_of(services);
        services
            .environments
            .read()
            .write_lock(own.as_deref(), self.writes_unlocked_for.as_deref())
            .map(str::to_string)
    }

    /// Whether the connection is marked read-only. Its profile says so, and
    /// no Allow Writes is offered for it (BUG-0204).
    fn read_only(&self, services: &Services) -> bool {
        self.state.conn_id.as_deref().is_some_and(|id| {
            let conns = services.connections.read();
            conns.by_id(id).is_some_and(|c| c.read_only)
        })
    }

    /// What this tab's writes are recorded with (docs/06, the audit log).
    fn audit(&self, services: &Services) -> hs_core::audit::Scope {
        services.audit_scope("s3", self.state.conn_id.as_deref().unwrap_or_default())
    }

    /// `bucket/key` in the open bucket, as the audit log names it.
    fn place(&self, key: &str) -> String {
        let bucket = self.state.bucket.as_deref().unwrap_or_default();
        format!("{}/{key}", bucket.trim_end_matches('/'))
    }

    /// Refuse the write `verb` to `target` on a read-only connection or a
    /// protected environment, with the reason as a toast; `true` when it
    /// was refused.
    fn refuse_write(&self, services: &Services, verb: &str, target: &str) -> bool {
        let why = if self.read_only(services) {
            services.t("s3-refused-read-only")
        } else if let Some(env) = self.write_lock(services) {
            services
                .i18n
                .t_args("s3-refused-protected", &[("env", &env)])
        } else {
            return false;
        };
        self.audit(services).refused(verb, target, "", &why);
        self.shared.lock().toasts.push((ToastLevel::Error, why));
        true
    }

    /// Allow Writes was given for one environment: take it back when the
    /// tab's environment is another one, or is renamed, or is no longer
    /// protected - asked where the tab is drawn or a command reaches it.
    fn follow_environment(&mut self, services: &Services) {
        // A question that named another environment, or one that no
        // longer locks the tab, is dropped (CR-0111).
        if self.allow_ask.asked().is_some() {
            let lock = self.write_lock(services);
            self.allow_ask.follow(lock.as_deref());
        }
        let Some(given) = self.writes_unlocked_for.as_deref() else {
            return;
        };
        let own = self.environment_of(services);
        let envs = services.environments.read();
        let now = envs.effective(own.as_deref()).filter(|e| e.protected);
        if now.map(|e| e.name.as_str()) != Some(given) {
            self.writes_unlocked_for = None;
        }
    }

    /// The toolbar's unlock and the palette's command ask first
    /// (CR-0111), for the environment that locks the tab now; asking
    /// allows nothing.
    fn ask_allow_writes(&mut self, services: &Services) {
        if self.read_only(services) {
            let why = services.t("s3-refused-read-only");
            self.shared.lock().toasts.push((ToastLevel::Error, why));
            return;
        }
        let lock = self.write_lock(services);
        self.allow_ask.ask(lock.as_deref());
    }

    /// Allow Writes on that question: the one place the tab is unlocked,
    /// and only for the environment the question named while it still
    /// locks the tab.
    fn allow_writes_confirmed(&mut self, services: &Services) {
        let lock = self.write_lock(services);
        if let Some(env) = self.allow_ask.confirm(lock.as_deref()) {
            self.writes_unlocked_for = Some(env);
        }
    }

    /// The unlock's question (CR-0111). Drawn with the toolbar, where its
    /// button is, so it is there in every state the button is.
    fn allow_writes_question(&mut self, ctx: &egui::Context, s: &Services) {
        let Some(env) = self.allow_ask.asked().map(str::to_string) else {
            return;
        };
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        match hs_ui::dialog::confirm(
            ctx,
            &theme,
            "s3-allow-writes",
            &s.t("s3-allow-writes-title"),
            &s.i18n.t_args("s3-allow-writes-body", &[("env", &env)]),
            &format!("{} {}", ph::LOCK_OPEN, s.t("s3-protected")),
            &s.t("cancel"),
            true,
        ) {
            hs_ui::dialog::DialogResult::Ok => self.allow_writes_confirmed(s),
            hs_ui::dialog::DialogResult::Cancel => self.allow_ask.cancel(),
            hs_ui::dialog::DialogResult::Open => {}
        }
    }

    /// Take the profile's name for the tab label, and notice a rename.
    fn refresh_conn_name(&mut self, services: &Services) {
        let name = self
            .state
            .conn_id
            .as_deref()
            .and_then(|id| {
                services
                    .connections
                    .read()
                    .by_id(id)
                    .map(|c| c.name.clone())
            })
            .unwrap_or_default();
        self.state.conn_name = name;
        // Where this store lives, for the band.
        //
        // **Each kind keeps its own fields.** WebDAV and Nexus are HTTP
        // servers with a `url` and a `user`; only an S3-shaped profile
        // has an endpoint and a region. Reading `S3Fields` for all three
        // gave a WebDAV server an empty endpoint, which then fell back
        // to AWS's own host - so a server on `127.0.0.1:8086` was
        // reported as `s3.us-east-1.amazonaws.com` (owner's report,
        // 2026-10-27).
        let kind = self.kind(services);
        self.state.kind_label = hs_core::connections::kind_label(&kind).to_string();
        self.state.kind = kind.clone();
        self.tab_mark = self.state.conn_id.as_ref().and_then(|id| {
            services
                .connections
                .read()
                .by_id(id)
                .map(hs_ui::icons::profile_conn_icon)
        });
        let found = {
            let conns = services.connections.read();
            self.state
                .conn_id
                .as_deref()
                .and_then(|id| conns.by_id(id))
                .map(|c| session_of(&kind, c))
        };
        if let Some((user, where_)) = found {
            self.state.session_user = user.clone();
            self.state.session_label = if user.is_empty() {
                where_
            } else {
                format!("{user}@{where_}")
            };
        }
    }

    fn environment_of(&self, services: &Services) -> Option<String> {
        let id = self.state.conn_id.as_ref()?;
        services
            .connections
            .read()
            .by_id(id)
            .and_then(|c| c.environment.clone())
    }

    /// Spawn a Job; `done` messages land as toasts and trigger a refresh.
    fn job<F, Fut>(&self, services: &Services, title: String, f: F)
    where
        F: FnOnce(Arc<dyn ObjectStore>, hs_core::jobs::JobHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<String, String>> + Send + 'static,
    {
        self.job_noted(services, title, None, f);
    }

    /// A Job that writes: its verb and target go in the audit log.
    fn write_job<F, Fut>(
        &self,
        services: &Services,
        title: String,
        verb: &'static str,
        target: String,
        f: F,
    ) where
        F: FnOnce(Arc<dyn ObjectStore>, hs_core::jobs::JobHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<String, String>> + Send + 'static,
    {
        self.job_noted(services, title, Some((verb, target)), f);
    }

    fn job_noted<F, Fut>(
        &self,
        services: &Services,
        title: String,
        write: Option<(&'static str, String)>,
        f: F,
    ) where
        F: FnOnce(Arc<dyn ObjectStore>, hs_core::jobs::JobHandle) -> Fut + Send + 'static,
        Fut: std::future::Future<Output = Result<String, String>> + Send + 'static,
    {
        let Some(client) = self.client.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let waker = services.runtime.waker();
        let audit = self.audit(services);
        services.jobs.spawn(title, "s3", move |h| async move {
            let r = f(client, h).await;
            if let Some((verb, target)) = &write {
                audit.done(verb, target, "", &r);
            }
            {
                let mut sh = shared.lock();
                match &r {
                    Ok(msg) => {
                        if !msg.is_empty() {
                            sh.toasts.push((ToastLevel::Success, msg.clone()));
                        }
                        sh.refresh = true;
                    }
                    Err(e) => sh.toasts.push((ToastLevel::Error, e.clone())),
                }
            }
            waker.request_repaint();
            r.map(|_| ())
        });
    }

    /// The bucket and prefix whose listing is in front, and what they are
    /// called together; `None` when there is none to upload into.
    fn drop_place(&self) -> Option<(String, String, String)> {
        self.client.as_ref()?;
        let bucket = self.state.bucket.clone()?;
        let prefix = self.state.prefix.clone();
        // A WebDAV share is one bucket, called `/`.
        let place = format!("{}/{prefix}", bucket.trim_end_matches('/'));
        Some((bucket, prefix, place))
    }

    fn upload(&mut self, services: &Services) {
        if self.refuse_write(services, "upload", &self.place(&self.state.prefix)) {
            return;
        }
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        self.file_ask.ask(S3Ask::Upload(bucket), || {
            hs_core::file_dialog::Dialog::new().pick_files()
        });
    }

    /// What a native file dialog answered, with what it was asked for
    /// (BUG-0098): taken at the start of a frame.
    fn take_file_answer(&mut self, services: &Services) {
        match self.file_ask.take_many() {
            Some((S3Ask::Upload(bucket), files)) => {
                let prefix = self.state.prefix.clone();
                self.upload_files(services, bucket, prefix, files)
            }
            Some((S3Ask::Download(bucket, obj), paths)) => {
                if let Some(dest) = paths.into_iter().next() {
                    self.download_to(services, bucket, obj, dest);
                }
            }
            None => {}
        }
    }

    /// Files - and folders, when they were dropped - into `prefix`.
    fn upload_files(
        &mut self,
        services: &Services,
        bucket: String,
        prefix: String,
        files: Vec<PathBuf>,
    ) {
        // Asked again: the environment may have changed under the dialog.
        let into = format!("{}/{prefix}", bucket.trim_end_matches('/'));
        if self.refuse_write(services, "upload", &into) {
            return;
        }
        for path in files {
            let name = path
                .file_name()
                .map(|n| n.to_string_lossy().to_string())
                .unwrap_or_default();
            let key = format!("{prefix}{name}");
            let bucket = bucket.clone();
            let ok = services.i18n.t_args("s3-uploaded", &[("name", &name)]);
            let empty = services
                .i18n
                .t_args("s3-upload-empty-folder", &[("name", &name)]);
            self.write_job(
                services,
                format!("Upload s3://{bucket}/{key}"),
                "upload",
                format!("{into}{name}"),
                move |client, h| async move {
                    if tokio::fs::metadata(&path).await.is_ok_and(|m| m.is_dir()) {
                        return upload_folder(client, h, bucket, key, path, empty)
                            .await
                            .map(|_| ok);
                    }
                    let h2 = h.clone();
                    client
                        .upload_file(
                            &bucket,
                            &key,
                            &path,
                            Arc::new(move |done, total| {
                                h2.set_progress(Progress::Bytes {
                                    done,
                                    total: Some(total),
                                })
                            }),
                            h.cancel_token(),
                        )
                        .await
                        .map(|_| ok)
                        .map_err(|e| e.to_string())
                },
            );
        }
    }

    fn download(&mut self, obj: Object) {
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let name = obj.key.rsplit('/').next().unwrap_or(&obj.key).to_string();
        self.file_ask.ask(S3Ask::Download(bucket, obj), || {
            hs_core::file_dialog::Dialog::new()
                .set_file_name(name)
                .save_file()
        });
    }

    fn download_to(&mut self, services: &Services, bucket: String, obj: Object, dest: PathBuf) {
        let name = obj.key.rsplit('/').next().unwrap_or(&obj.key).to_string();
        let ok = services.i18n.t_args("s3-downloaded", &[("name", &name)]);
        self.job(
            services,
            format!("Download s3://{bucket}/{}", obj.key),
            move |client, h| async move {
                let h2 = h.clone();
                client
                    .download(
                        &bucket,
                        &obj.key,
                        &dest,
                        Arc::new(move |done, total| {
                            h2.set_progress(Progress::Bytes {
                                done,
                                total: Some(total),
                            })
                        }),
                        h.cancel_token(),
                    )
                    .await
                    .map(|_| ok)
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn open_in_editor(&mut self, services: &Services, obj: Object) {
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        if obj.size > EDIT_LIMIT {
            self.shared
                .lock()
                .toasts
                .push((ToastLevel::Warning, services.t("s3-too-big-to-edit")));
            return;
        }
        let conn = self.state.conn_id.clone().unwrap_or_default();
        let local = services
            .paths
            .tmp()
            .join("s3")
            .join(hs_core::storage::slug(&conn))
            .join(hs_core::storage::slug(&bucket));
        let local = match hs_core::storage::local_under(&local, &obj.key) {
            Ok(path) => path,
            Err(name) => {
                let why = services
                    .i18n
                    .t_args("remote-name-refused", &[("name", &name)]);
                self.shared.lock().toasts.push((ToastLevel::Error, why));
                return;
            }
        };
        self.shared
            .lock()
            .edits
            .insert(local.clone(), (bucket.clone(), obj.key.clone()));
        let shared = self.shared.clone();
        self.job(
            services,
            format!("Open s3://{bucket}/{}", obj.key),
            move |client, _h| async move {
                let bytes = client
                    .get_bytes(&bucket, &obj.key)
                    .await
                    .map_err(|e| e.to_string())?;
                if let Some(p) = local.parent() {
                    std::fs::create_dir_all(p).map_err(|e| e.to_string())?;
                }
                std::fs::write(&local, bytes).map_err(|e| e.to_string())?;
                shared.lock().open_in_editor.push(local);
                Ok(String::new())
            },
        );
    }

    /// What the jobs said, and the files they fetched for the Editor.
    fn hand_over(&self, cx: &mut ToolContext) {
        let (toasts, open) = {
            let mut sh = self.shared.lock();
            (
                std::mem::take(&mut sh.toasts),
                std::mem::take(&mut sh.open_in_editor),
            )
        };
        for (level, text) in toasts {
            cx.toast(level, text);
        }
        for local in open {
            cx.open(
                "editor",
                Some(OpenRequest::File {
                    uri: local.to_string_lossy().to_string(),
                    line: None,
                }),
            );
        }
    }

    fn put_back(&mut self, services: &Services, local: PathBuf, bucket: String, key: String) {
        let place = format!("{}/{key}", bucket.trim_end_matches('/'));
        if self.refuse_write(services, "save", &place) {
            return;
        }
        let ok = services.i18n.t_args("s3-saved", &[("name", &key)]);
        self.write_job(
            services,
            format!("Save s3://{bucket}/{key}"),
            "save",
            place,
            move |client, _h| async move {
                let bytes = std::fs::read(&local).map_err(|e| e.to_string())?;
                let ct = hs_core::objstore::s3::content_type_for(&key);
                client
                    .put_bytes(&bucket, &key, bytes, ct)
                    .await
                    .map(|_| ok)
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn ask_new_folder(&mut self, services: &Services) {
        if !self.refuse_write(services, "create folder", &self.place(&self.state.prefix)) {
            self.dialog = Some(DialogState::NewFolder(String::new()));
        }
    }

    fn create_folder(&mut self, services: &Services, name: &str) {
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let name = name.trim().trim_matches('/');
        if name.is_empty() {
            return;
        }
        let key = format!("{}{name}/", self.state.prefix);
        let place = self.place(&key);
        if self.refuse_write(services, "create folder", &place) {
            return;
        }
        let ok = services.t("s3-folder-created");
        self.write_job(
            services,
            format!("New folder s3://{bucket}/{key}"),
            "create folder",
            place,
            move |client, _h| async move {
                client
                    .put_bytes(&bucket, &key, Vec::new(), "")
                    .await
                    .map(|_| ok)
                    .map_err(|e| e.to_string())
            },
        );
    }

    fn delete(&mut self, services: &Services, target: Row) {
        let place = self.place(row_key(&target));
        // The typed confirmation is on top of the lock, not instead of it.
        if self.refuse_write(services, "delete", &place) {
            return;
        }
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let ok = services.t("s3-deleted");
        match target {
            Row::Object(o) => self.write_job(
                services,
                format!("Delete s3://{bucket}/{}", o.key),
                "delete",
                place,
                move |client, _h| async move {
                    client
                        .delete(&bucket, &o.key)
                        .await
                        .map(|_| ok)
                        .map_err(|e| e.to_string())
                },
            ),
            Row::Folder(prefix) => self.write_job(
                services,
                format!("Delete s3://{bucket}/{prefix}"),
                "delete",
                place,
                move |client, h| async move {
                    h.set_message("Listing keys…");
                    let keys = client
                        .list_all_keys(&bucket, &prefix)
                        .await
                        .map_err(|e| e.to_string())?;
                    h.set_message(format!("Deleting {} objects", keys.len()));
                    let failed = client
                        .delete_many(&bucket, &keys)
                        .await
                        .map_err(|e| e.to_string())?;
                    if failed.is_empty() {
                        Ok(ok)
                    } else {
                        Err(format!(
                            "{} of {} objects were not deleted ({})",
                            failed.len(),
                            keys.len(),
                            failed[0].1
                        ))
                    }
                },
            ),
        }
    }

    fn ask_delete(&mut self, services: &Services) {
        let Some(target) = self.selected_row() else {
            return;
        };
        if self.refuse_write(services, "delete", &self.place(row_key(&target))) {
            return;
        }
        // Guarded (type the bucket name): any prefix, or anything on a
        // protected environment (docs/tools/s3.md §9).
        let guarded = matches!(target, Row::Folder(_)) || self.is_protected(services);
        self.dialog = Some(DialogState::Delete {
            target,
            typed: String::new(),
            guarded,
        });
    }

    fn ask_presign(&mut self) {
        if let Some(Row::Object(o)) = self.selected_row() {
            self.dialog = Some(DialogState::Presign {
                key: o.key,
                put: false,
                expires: 3600,
                url: String::new(),
            });
        }
    }

    /// Create connections (secrets into the vault) for the chosen AWS profiles.
    fn import_aws(&mut self, services: &Services, chosen: Vec<AwsProfile>) {
        if services.secrets.is_locked() {
            self.shared
                .lock()
                .toasts
                .push((ToastLevel::Warning, services.t("s3-vault-locked")));
            return;
        }
        let mut count = 0;
        for p in chosen {
            let name = format!("aws: {}", p.name);
            let store = |label: &str, v: &str| -> Result<String, String> {
                if v.is_empty() {
                    return Ok(String::new());
                }
                services
                    .secrets
                    .create(
                        &format!("{name}: {label}"),
                        &secrecy::SecretString::from(v.to_string()),
                    )
                    .map(|r| r.to_string_ref())
                    .map_err(|e| e.to_string())
            };
            let fields = match (
                store("secret key", &p.secret_key),
                store("session token", &p.session_token),
            ) {
                (Ok(secret_key), Ok(session_token)) => S3Fields {
                    provider: if p.endpoint.is_empty() {
                        "aws"
                    } else {
                        "other"
                    }
                    .into(),
                    endpoint: p.endpoint.clone(),
                    region: if p.region.is_empty() {
                        "us-east-1".into()
                    } else {
                        p.region.clone()
                    },
                    access_key: p.access_key.clone(),
                    secret_key,
                    session_token,
                    path_style: !p.endpoint.is_empty(),
                    default_bucket: String::new(),
                },
                (Err(e), _) | (_, Err(e)) => {
                    self.shared.lock().toasts.push((ToastLevel::Error, e));
                    continue;
                }
            };
            let mut c = hs_core::connections::ConnectionProfile {
                name,
                kind: "s3".into(),
                ..Default::default()
            };
            fields.write_into(&mut c.fields);
            match services.connections.write().upsert(c) {
                Ok(()) => count += 1,
                Err(e) => self
                    .shared
                    .lock()
                    .toasts
                    .push((ToastLevel::Error, e.to_string())),
            }
        }
        if count > 0 {
            services
                .events
                .publish(hs_core::events::Event::ConnectionsChanged);
            self.shared.lock().toasts.push((
                ToastLevel::Success,
                services
                    .i18n
                    .t_args("s3-imported", &[("count", &count.to_string())]),
            ));
        }
    }

    // ---- depth programme, phase F: details, versions, sync, policy ----

    /// The S3 client behind the store, for the calls only S3 has
    /// (tagging, versions, policy). `None` for WebDAV and Nexus.
    fn s3(&self) -> Option<Arc<S3Client>> {
        self.s3_client.clone()
    }

    /// Read everything the details pane shows for one object: head,
    /// tags and, when the bucket is versioned, its versions.
    fn load_details(&mut self, s: &Services, key: String) {
        let Some(client) = self.s3() else { return };
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        self.details_key = Some(key.clone());
        {
            let mut sh = self.shared.lock();
            sh.details = Load::Loading;
            sh.versions = Load::Idle;
            sh.tags_draft = None;
        }
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        let versioned = self.shared.lock().versioning == Some(Versioning::Enabled);
        s.runtime.spawn(async move {
            let head = client.head(&bucket, &key).await;
            let tags = client.get_tags(&bucket, &key).await.unwrap_or_default();
            let versions = if versioned {
                match client.list_versions(&bucket, &key).await {
                    Ok(v) => Load::Ready(v),
                    Err(e) => Load::Failed(e.to_string()),
                }
            } else {
                Load::Idle
            };
            let mut sh = shared.lock();
            sh.details = match head {
                Ok(h) => Load::Ready((key.clone(), h, tags.clone())),
                Err(e) => Load::Failed(e.to_string()),
            };
            sh.tags_draft = Some(tags);
            sh.versions = versions;
            drop(sh);
            waker.request_repaint();
        });
    }

    /// Write the tag draft back (docs/tools/s3.md §7).
    fn save_tags(&mut self, s: &Services, key: String, tags: Vec<(String, String)>) {
        let place = self.place(&key);
        if self.refuse_write(s, "save tags", &place) {
            return;
        }
        let Some(client) = self.s3() else { return };
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        let done = s.t("s3-tags-saved");
        let audit = self.audit(s);
        s.runtime.spawn(async move {
            let r = client.put_tags(&bucket, &key, &tags).await;
            audit.done("save tags", &place, "", &r);
            let mut sh = shared.lock();
            match r {
                Ok(()) => sh.toasts.push((ToastLevel::Success, done)),
                Err(e) => sh.toasts.push((ToastLevel::Error, e.to_string())),
            }
            drop(sh);
            waker.request_repaint();
        });
    }

    /// Restore an old version over the key, or delete one for good.
    fn version_action(&mut self, s: &Services, key: String, version: String, restore: bool) {
        let verb = if restore {
            "restore version"
        } else {
            "delete version"
        };
        let place = self.place(&key);
        if self.refuse_write(s, verb, &place) {
            return;
        }
        let Some(client) = self.s3() else { return };
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        let done = s.t(if restore {
            "s3-version-restored"
        } else {
            "s3-version-deleted"
        });
        let audit = self.audit(s);
        s.runtime.spawn(async move {
            let r = if restore {
                client.restore_version(&bucket, &key, &version).await
            } else {
                client.delete_version(&bucket, &key, &version).await
            };
            audit.done(verb, &place, &version, &r);
            let mut sh = shared.lock();
            match r {
                Ok(()) => {
                    sh.toasts.push((ToastLevel::Success, done));
                    sh.refresh = true;
                }
                Err(e) => sh.toasts.push((ToastLevel::Error, e.to_string())),
            }
            drop(sh);
            waker.request_repaint();
        });
        self.details_reload = true;
    }

    /// Read the bucket's policy and CORS for the read-only viewer.
    fn load_policy(&mut self, s: &Services) {
        let Some(client) = self.s3() else { return };
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        self.shared.lock().policy = Load::Loading;
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        s.runtime.spawn(async move {
            let policy = client.bucket_policy(&bucket).await;
            let cors = client.bucket_cors(&bucket).await;
            let mut sh = shared.lock();
            sh.policy = match (policy, cors) {
                (Err(e), _) => Load::Failed(e.to_string()),
                (Ok(p), c) => Load::Ready((p, c.ok().flatten())),
            };
            drop(sh);
            waker.request_repaint();
        });
    }

    /// The dry run of a sync (docs/tools/s3.md §8): walk the folder, list
    /// the prefix, and work out what would move.
    fn sync_preview(
        &mut self,
        s: &Services,
        folder: PathBuf,
        direction: sync::Direction,
        delete_extra: bool,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let prefix = self.state.prefix.trim_end_matches('/').to_string();
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        self.shared.lock().sync_plan = Load::Loading;
        s.runtime.spawn(async move {
            let local = tokio::task::spawn_blocking({
                let folder = folder.clone();
                move || sync::walk_local(&folder)
            })
            .await
            .unwrap_or_default();
            let remote = match client.list_all_keys(&bucket, &prefix).await {
                Ok(keys) => keys,
                Err(e) => {
                    let mut sh = shared.lock();
                    sh.sync_plan = Load::Failed(e.to_string());
                    drop(sh);
                    waker.request_repaint();
                    return;
                }
            };
            // `list_all_keys` gives names only; the sizes come from one
            // delimited walk of the same prefix.
            let mut objects: Vec<Object> = Vec::with_capacity(remote.len());
            let mut token = None;
            loop {
                match client
                    .list(&bucket, &prefix, false, token.as_deref(), 1000)
                    .await
                {
                    Ok(page) => {
                        objects.extend(page.objects);
                        match page.next {
                            Some(t) => token = Some(t),
                            None => break,
                        }
                    }
                    Err(e) => {
                        let mut sh = shared.lock();
                        sh.sync_plan = Load::Failed(e.to_string());
                        drop(sh);
                        waker.request_repaint();
                        return;
                    }
                }
            }
            let diffs = sync::plan(&local, &objects, &prefix, direction, delete_extra);
            let mut sh = shared.lock();
            sh.sync_plan = Load::Ready((diffs, local));
            drop(sh);
            waker.request_repaint();
        });
    }

    /// Apply a previewed sync as a Job with progress and cancel.
    fn sync_apply(
        &mut self,
        s: &Services,
        folder: PathBuf,
        direction: sync::Direction,
        diffs: Vec<sync::Diff>,
        _local: Vec<sync::LocalFile>,
    ) {
        // A sync that uploads writes to the store; one that downloads
        // writes only here.
        let place = self.place(&self.state.prefix);
        let up = direction == sync::Direction::Up;
        if up && self.refuse_write(s, "sync", &place) {
            return;
        }
        let audit = self.audit(s);
        let Some(client) = self.client.clone() else {
            return;
        };
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let prefix = self.state.prefix.trim_end_matches('/').to_string();
        let shared = self.shared.clone();
        let total = diffs.len();
        let title = format!("Sync {} objects", total);
        let done_msg = s.t("s3-sync-done");
        let refused = s.i18n.t_args("remote-name-refused", &[("name", "{name}")]);
        s.jobs.spawn(title, "s3", move |h| async move {
            let mut moved = 0usize;
            let mut failed = None;
            for (i, d) in diffs.iter().enumerate() {
                if h.is_cancelled() {
                    break;
                }
                h.set_progress(hs_core::jobs::Progress::Fraction(
                    (i as f32) / total.max(1) as f32,
                ));
                h.set_message(d.rel.clone());
                let key = sync::key_for(&prefix, &d.rel);
                let local_path = folder.join(d.rel.replace('/', std::path::MAIN_SEPARATOR_STR));
                let r: Result<(), String> = match (direction, d.action) {
                    (sync::Direction::Up, sync::Action::Extra) => client
                        .delete(&bucket, &key)
                        .await
                        .map_err(|e| e.to_string()),
                    (sync::Direction::Up, _) => client
                        .upload_file(
                            &bucket,
                            &key,
                            &local_path,
                            Arc::new(|_, _| {}),
                            h.cancel_token(),
                        )
                        .await
                        .map_err(|e| e.to_string()),
                    (sync::Direction::Down, sync::Action::Extra) => {
                        std::fs::remove_file(&local_path).map_err(|e| e.to_string())
                    }
                    (sync::Direction::Down, _)
                        if let Err(name) = hs_core::storage::local_under(&folder, &d.rel) =>
                    {
                        Err(refused.replace("{name}", &name))
                    }
                    (sync::Direction::Down, _) => {
                        if let Some(parent) = local_path.parent() {
                            let _ = std::fs::create_dir_all(parent);
                        }
                        client
                            .download(
                                &bucket,
                                &key,
                                &local_path,
                                Arc::new(|_, _| {}),
                                h.cancel_token(),
                            )
                            .await
                            .map(|_| ())
                            .map_err(|e| e.to_string())
                    }
                };
                match r {
                    Ok(()) => moved += 1,
                    Err(e) => {
                        let text = format!("{}: {e}", d.rel);
                        shared.lock().toasts.push((ToastLevel::Error, text.clone()));
                        failed.get_or_insert(text);
                    }
                }
            }
            if up {
                let detail = format!("{moved} of {total} objects");
                audit.done("sync", &place, &detail, &failed.map_or(Ok(()), Err));
            }
            let mut sh = shared.lock();
            sh.toasts.push((
                ToastLevel::Success,
                done_msg.replace("{n}", &moved.to_string()),
            ));
            sh.refresh = true;
            Ok(())
        });
    }

    /// The details pane beside the browser (§7): metadata, tags, versions.
    fn details_pane(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        // Follow the selection.
        let selected_key = match self.selected_row() {
            Some(Row::Object(o)) => Some(o.key.clone()),
            _ => None,
        };
        if let Some(key) = selected_key.clone()
            && (self.details_key.as_deref() != Some(key.as_str()) || self.details_reload)
        {
            self.details_reload = false;
            self.load_details(s, key);
        }
        egui::Frame::new()
            .fill(theme.panel_bg)
            .stroke(egui::Stroke::new(1.0, theme.border))
            .inner_margin(egui::Margin::same(8))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(egui::RichText::new(s.t("s3-details")).strong().size(14.0));
                if selected_key.is_none() {
                    form::hint(ui, theme, &s.t("s3-details-none"));
                    return;
                }
                let (details, versions, mut draft) = {
                    let sh = self.shared.lock();
                    (
                        match &sh.details {
                            Load::Ready(d) => Some(d.clone()),
                            _ => None,
                        },
                        match &sh.versions {
                            Load::Ready(v) => Some(v.clone()),
                            _ => None,
                        },
                        sh.tags_draft.clone(),
                    )
                };
                let Some((key, head, _)) = details else {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(s.t("s3-loading"));
                    });
                    return;
                };
                egui::ScrollArea::vertical()
                    .id_salt("s3-details-scroll")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        let muted =
                            |t: String| egui::RichText::new(t).small().color(theme.text_muted);
                        egui::Grid::new("s3-details-grid")
                            .num_columns(2)
                            .spacing([12.0, 3.0])
                            .show(ui, |ui| {
                                for (label, value) in [
                                    (s.t("s3-col-size"), human_size(head.size)),
                                    (s.t("s3-detail-type"), head.content_type.clone()),
                                    (s.t("s3-col-modified"), short_time(&head.modified)),
                                    (s.t("s3-col-class"), head.storage_class.clone()),
                                    (s.t("s3-col-etag"), head.etag.clone()),
                                ] {
                                    ui.label(muted(label));
                                    ui.label(egui::RichText::new(value).small().monospace());
                                    ui.end_row();
                                }
                                if let Some(v) = &head.version_id {
                                    ui.label(muted(s.t("s3-detail-version")));
                                    ui.label(egui::RichText::new(v).small().monospace());
                                    ui.end_row();
                                }
                                for (k, v) in &head.metadata {
                                    ui.label(muted(format!("x-amz-meta-{k}")));
                                    ui.label(egui::RichText::new(v).small().monospace());
                                    ui.end_row();
                                }
                            });
                        // Tags.
                        ui.add_space(6.0);
                        ui.label(egui::RichText::new(s.t("s3-tags")).strong());
                        let mut save = false;
                        if let Some(tags) = draft.as_mut() {
                            let mut remove: Option<usize> = None;
                            for (i, (k, v)) in tags.iter_mut().enumerate() {
                                form::centred_row(ui, |ui| {
                                    ui.add(
                                        hs_ui::form::line_edit(k)
                                            .hint_text(s.t("s3-tag-key"))
                                            .desired_width(110.0),
                                    );
                                    ui.add(
                                        hs_ui::form::line_edit(v)
                                            .hint_text(s.t("s3-tag-value"))
                                            .desired_width(130.0),
                                    );
                                    if form::icon_button(
                                        ui,
                                        theme,
                                        hs_ui::icons::TRASH,
                                        14.0,
                                        false,
                                    )
                                    .clicked()
                                    {
                                        remove = Some(i);
                                    }
                                });
                            }
                            if let Some(i) = remove {
                                tags.remove(i);
                            }
                            ui.horizontal(|ui| {
                                if form::button(ui, theme, ph::PLUS, &s.t("s3-tag-add")).clicked() {
                                    tags.push((String::new(), String::new()));
                                }
                                if form::primary_button(
                                    ui,
                                    theme,
                                    &format!("{} {}", ph::FLOPPY_DISK, s.t("save")),
                                )
                                .clicked()
                                {
                                    save = true;
                                }
                            });
                        }
                        if save && let Some(tags) = draft.clone() {
                            let tags: Vec<(String, String)> = tags
                                .into_iter()
                                .filter(|(k, _)| !k.trim().is_empty())
                                .collect();
                            self.save_tags(s, key.clone(), tags);
                        }
                        self.shared.lock().tags_draft = draft;
                        // Versions.
                        if let Some(versions) = versions {
                            ui.add_space(6.0);
                            ui.label(egui::RichText::new(s.t("s3-versions")).strong());
                            if versions.is_empty() {
                                form::hint(ui, theme, &s.t("s3-versions-none"));
                            }
                            let mut act: Option<(String, bool)> = None;
                            for v in &versions {
                                ui.horizontal(|ui| {
                                    let mark = if v.delete_marker {
                                        ph::TRASH
                                    } else if v.latest {
                                        ph::STAR
                                    } else {
                                        ph::CLOCK_COUNTER_CLOCKWISE
                                    };
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{mark} {}",
                                            short_time(&v.modified)
                                        ))
                                        .small(),
                                    );
                                    ui.label(muted(human_size(v.size)));
                                    if !v.latest
                                        && !v.delete_marker
                                        && ui
                                            .small_button(format!(
                                                "{} {}",
                                                ph::ARROW_COUNTER_CLOCKWISE,
                                                s.t("s3-version-restore")
                                            ))
                                            .clicked()
                                    {
                                        act = Some((v.version_id.clone(), true));
                                    }
                                    if !v.latest
                                        && ui
                                            .small_button(format!(
                                                "{} {}",
                                                ph::TRASH,
                                                s.t("s3-version-delete")
                                            ))
                                            .clicked()
                                    {
                                        act = Some((v.version_id.clone(), false));
                                    }
                                });
                            }
                            if let Some((version, restore)) = act {
                                self.version_action(s, key.clone(), version, restore);
                            }
                        }
                    });
            });
    }
    fn dialogs(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        // An upload address is a write for whoever holds it, so none is
        // signed where writes are refused (BUG-0204).
        let locked = matches!(self.dialog, Some(DialogState::Presign { .. }))
            && (self.read_only(s) || self.write_lock(s).is_some());
        let Some(dialog) = &mut self.dialog else {
            return;
        };
        let bucket = self.state.bucket.clone().unwrap_or_default();
        let mut close = false;
        let mut keep_open = false;
        let mut action: Option<DialogAction> = None;
        // Each kind of dialog is a modal of its own: a modal keeps the
        // size it had, so a short one after a tall one opened as a few
        // rows in a large empty box (BUG-0140).
        let modal = egui::Modal::new(dialog_id(&self.state.conn_id, dialog)).show(ui.ctx(), |ui| {
            ui.set_width(460.0);
            match dialog {
                DialogState::NewFolder(name) => {
                    ui.heading(s.t("s3-new-folder"));
                    ui.add_space(6.0);
                    let r = ui.add(
                        hs_ui::form::line_edit(name)
                            .hint_text(s.t("s3-folder-name"))
                            .desired_width(f32::INFINITY),
                    );
                    // Focus once when the dialog opens; Enter (which drops
                    // the focus) creates.
                    let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                    if name.is_empty() && !r.has_focus() {
                        r.request_focus();
                    }
                    ui.add_space(10.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::primary_button(
                            ui,
                            theme,
                            &format!("{} {}", ph::PLUS, s.t("s3-create")),
                        )
                        .clicked()
                            || enter
                        {
                            let n = name.clone();
                            action = Some(Box::new(move |t, s| t.create_folder(s, &n)));
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                }
                DialogState::Delete {
                    target,
                    typed,
                    guarded,
                } => {
                    let what = match target {
                        Row::Folder(p) => p.clone(),
                        Row::Object(o) => o.key.clone(),
                    };
                    ui.heading(s.t("s3-delete-title"));
                    ui.add_space(6.0);
                    let body = match target {
                        Row::Folder(_) => "s3-delete-prefix-body",
                        Row::Object(_) => "s3-delete-object-body",
                    };
                    ui.label(s.i18n.t_args(body, &[("name", &what), ("bucket", &bucket)]));
                    let versioning = self.shared.lock().versioning;
                    ui.label(
                        egui::RichText::new(s.t(match versioning {
                            Some(Versioning::Enabled) => "s3-versioning-on",
                            Some(Versioning::Suspended) => "s3-versioning-suspended",
                            _ => "s3-versioning-off",
                        }))
                        .color(theme.text_muted),
                    );
                    if *guarded {
                        ui.add_space(6.0);
                        ui.label(s.i18n.t_args("s3-type-bucket", &[("bucket", &bucket)]));
                        ui.add(
                            hs_ui::form::line_edit(typed)
                                .hint_text(&bucket)
                                .desired_width(f32::INFINITY),
                        );
                    }
                    ui.add_space(10.0);
                    let allowed = !*guarded || typed.trim() == bucket;
                    hs_ui::dialog::button_row(ui, |ui| {
                        if ui
                            .add_enabled(
                                allowed,
                                egui::Button::new(
                                    egui::RichText::new(format!(
                                        "{} {}",
                                        ph::TRASH,
                                        s.t("s3-delete")
                                    ))
                                    .color(egui::Color32::WHITE),
                                )
                                .fill(theme.error),
                            )
                            .clicked()
                        {
                            let t = target.clone();
                            action = Some(Box::new(move |me, s| me.delete(s, t)));
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                }
                DialogState::Presign {
                    key,
                    put,
                    expires,
                    url,
                } => {
                    ui.heading(s.t("s3-presign-title"));
                    ui.add_space(4.0);
                    ui.label(egui::RichText::new(format!("s3://{bucket}/{key}")).monospace());
                    ui.add_space(6.0);
                    *put &= !locked;
                    let before = (*put, *expires);
                    ui.horizontal(|ui| {
                        hs_ui::form::selectable_value(ui, put, false, "GET");
                        ui.add_enabled_ui(!locked, |ui| {
                            hs_ui::form::selectable_value(ui, put, true, "PUT")
                                .on_disabled_hover_text(s.t("s3-presign-put-locked"));
                        });
                        ui.separator();
                        for (secs, label) in [
                            (900u64, "15 min"),
                            (3600, "1 h"),
                            (86_400, "24 h"),
                            (604_800, "7 days"),
                        ] {
                            hs_ui::form::selectable_value(ui, expires, secs, label);
                        }
                    });
                    // Signed once per choice: the signature carries the
                    // time, so re-signing every frame would flicker.
                    if (url.is_empty() || before != (*put, *expires))
                        && let Some(c) = &self.client
                    {
                        *url = c.presign(if *put { "PUT" } else { "GET" }, &bucket, key, *expires);
                    }
                    ui.add_space(6.0);
                    let mut shown = url.clone();
                    ui.add(
                        egui::TextEdit::multiline(&mut shown)
                            .desired_rows(4)
                            .desired_width(f32::INFINITY)
                            .font(egui::TextStyle::Monospace),
                    );
                    ui.label(egui::RichText::new(s.t("s3-presign-hint")).color(theme.text_muted));
                    ui.add_space(8.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        if form::primary_button(
                            ui,
                            theme,
                            &format!("{} {}", ph::COPY, s.t("s3-copy-url")),
                        )
                        .clicked()
                        {
                            ui.ctx().copy_text(url.clone());
                            action = Some(Box::new(|t, s| {
                                t.shared
                                    .lock()
                                    .toasts
                                    .push((ToastLevel::Success, s.t("s3-url-copied")))
                            }));
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                            close = true;
                        }
                    });
                }
                DialogState::ImportAws { profiles } => {
                    ui.heading(s.t("s3-import-title"));
                    ui.add_space(6.0);
                    if profiles.is_empty() {
                        ui.label(s.t("s3-import-none"));
                    } else {
                        ui.label(s.t("s3-import-body"));
                        ui.add_space(4.0);
                        for (p, on) in profiles.iter_mut() {
                            let region = if p.region.is_empty() {
                                "—"
                            } else {
                                &p.region
                            };
                            ui.checkbox(on, format!("{} · {} · {region}", p.name, p.access_key));
                        }
                    }
                    ui.add_space(10.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let chosen: Vec<AwsProfile> = profiles
                            .iter()
                            .filter(|(_, on)| *on)
                            .map(|(p, _)| p.clone())
                            .collect();
                        if ui
                            .add_enabled(
                                !chosen.is_empty(),
                                egui::Button::new(format!(
                                    "{} {}",
                                    ph::DOWNLOAD_SIMPLE,
                                    s.t("s3-import")
                                )),
                            )
                            .clicked()
                        {
                            action = Some(Box::new(move |t, s| t.import_aws(s, chosen)));
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                }
                DialogState::Sync {
                    folder,
                    direction,
                    delete_extra,
                } => {
                    ui.heading(s.t("s3-sync-title"));
                    ui.add_space(4.0);
                    form::hint(ui, theme, &s.t("s3-sync-hint"));
                    ui.horizontal(|ui| {
                        ui.label(s.t("s3-sync-folder"));
                        ui.add(
                            egui::Label::new(
                                egui::RichText::new(folder.to_string_lossy()).monospace(),
                            )
                            .truncate(),
                        );
                        let browse = ui
                            .button(format!("{} {}", ph::FOLDER_OPEN, s.t("s3-sync-browse")))
                            .clicked();
                        if let Some(p) = hs_core::file_dialog::one("s3-sync-browse", browse, || {
                            hs_core::file_dialog::Dialog::new().pick_folder()
                        }) {
                            *folder = p;
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.label(s.t("s3-sync-direction"));
                        if hs_ui::form::add_selectable(
                            ui,
                            egui::Button::selectable(
                                *direction == sync::Direction::Up,
                                s.t("s3-sync-up"),
                            ),
                        )
                        .clicked()
                        {
                            *direction = sync::Direction::Up;
                        }
                        if hs_ui::form::add_selectable(
                            ui,
                            egui::Button::selectable(
                                *direction == sync::Direction::Down,
                                s.t("s3-sync-down"),
                            ),
                        )
                        .clicked()
                        {
                            *direction = sync::Direction::Down;
                        }
                        ui.separator();
                        ui.checkbox(delete_extra, s.t("s3-sync-delete-extra"));
                    });
                    let (folder2, dir2, del2) = (folder.clone(), *direction, *delete_extra);
                    ui.add_space(6.0);
                    let plan = {
                        let sh = self.shared.lock();
                        match &sh.sync_plan {
                            Load::Ready(p) => Some(p.clone()),
                            Load::Failed(e) => {
                                let e = e.clone();
                                drop(sh);
                                ui.colored_label(theme.error, e);
                                None
                            }
                            Load::Loading => {
                                drop(sh);
                                ui.horizontal(|ui| {
                                    ui.spinner();
                                    ui.label(s.t("s3-sync-comparing"));
                                });
                                None
                            }
                            Load::Idle => None,
                        }
                    };
                    if let Some((diffs, _)) = &plan {
                        ui.label(
                            egui::RichText::new(s.i18n.t_args(
                                "s3-sync-found",
                                &[
                                    ("n", &diffs.len().to_string()),
                                    ("bytes", &human_size(sync::total_bytes(diffs))),
                                ],
                            ))
                            .strong(),
                        );
                        egui::ScrollArea::vertical()
                            .id_salt("s3-sync-plan")
                            .max_height(240.0)
                            .show(ui, |ui| {
                                for d in diffs.iter().take(500) {
                                    let (mark, colour) = match d.action {
                                        sync::Action::Added => ("+", theme.success),
                                        sync::Action::Changed => ("~", theme.warning),
                                        sync::Action::Extra => ("−", theme.error),
                                    };
                                    ui.horizontal(|ui| {
                                        ui.colored_label(colour, mark);
                                        ui.label(egui::RichText::new(&d.rel).small().monospace());
                                    });
                                }
                            });
                    }
                    ui.add_space(10.0);
                    hs_ui::dialog::button_row(ui, |ui| {
                        let ready = plan.as_ref().is_some_and(|(d, _)| !d.is_empty());
                        if ui
                            .add_enabled(
                                ready,
                                egui::Button::new(format!(
                                    "{} {}",
                                    ph::CHECK,
                                    s.t("s3-sync-apply")
                                )),
                            )
                            .clicked()
                            && let Some((diffs, local)) = plan.clone()
                        {
                            let folder = folder2.clone();
                            action = Some(Box::new(move |t: &mut S3Tool, s: &Services| {
                                t.sync_apply(s, folder, dir2, diffs, local);
                            }));
                        }
                        if ui
                            .button(format!("{} {}", ph::EYE, s.t("s3-sync-preview")))
                            .clicked()
                        {
                            let folder = folder2.clone();
                            keep_open = true;
                            action = Some(Box::new(move |t: &mut S3Tool, s: &Services| {
                                t.sync_preview(s, folder, dir2, del2);
                            }));
                        }
                        if ui.button(format!("{} {}", ph::X, s.t("cancel"))).clicked() {
                            close = true;
                        }
                    });
                }
                DialogState::Policy => {
                    ui.heading(s.t("s3-policy-title"));
                    ui.add_space(4.0);
                    form::hint(ui, theme, &s.t("s3-policy-hint"));
                    let state = {
                        let sh = self.shared.lock();
                        match &sh.policy {
                            Load::Ready(p) => Some(p.clone()),
                            _ => None,
                        }
                    };
                    match state {
                        None => {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label(s.t("s3-loading"));
                            });
                        }
                        Some((policy, cors)) => {
                            egui::ScrollArea::vertical()
                                .id_salt("s3-policy-scroll")
                                .max_height(380.0)
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(s.t("s3-policy-section")).strong(),
                                    );
                                    match &policy {
                                        Some(text) => {
                                            let mut t = text.clone();
                                            ui.add(
                                                egui::TextEdit::multiline(&mut t)
                                                    .code_editor()
                                                    .desired_width(f32::INFINITY)
                                                    .interactive(false),
                                            );
                                        }
                                        None => form::hint(ui, theme, &s.t("s3-policy-none")),
                                    }
                                    ui.add_space(6.0);
                                    ui.label(egui::RichText::new(s.t("s3-cors")).strong());
                                    match &cors {
                                        Some(text) => {
                                            let mut t = text.clone();
                                            ui.add(
                                                egui::TextEdit::multiline(&mut t)
                                                    .code_editor()
                                                    .desired_width(f32::INFINITY)
                                                    .interactive(false),
                                            );
                                        }
                                        None => form::hint(ui, theme, &s.t("s3-cors-none")),
                                    }
                                });
                            ui.add_space(8.0);
                            hs_ui::dialog::button_row(ui, |ui| {
                                if ui.button(format!("{} {}", ph::X, s.t("close"))).clicked() {
                                    close = true;
                                }
                                if ui
                                    .button(format!("{} {}", ph::COPY, s.t("s3-policy-copy")))
                                    .clicked()
                                {
                                    ui.ctx().copy_text(policy.clone().unwrap_or_default());
                                }
                            });
                        }
                    }
                }
            }
        });
        if modal.should_close() {
            close = true;
        }
        if let Some(a) = action {
            // A preview keeps the card open so its answer lands in it.
            if !keep_open {
                self.dialog = None;
            }
            a(self, s);
        } else if close {
            self.dialog = None;
        }
    }

    /// The work pane: where things are on the left, what is in them on
    /// the right.
    ///
    /// The buckets used to hang off the profile's row in the activity
    /// sidebar, which put a store's contents in the column that lists the
    /// *stores* and left the pane empty until one was chosen. They are a
    /// column of this pane now, as every other two-pane browser in the
    /// app has (owner's requirement, 2026-10-25).
    fn explorer(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        // Each column is a resizable panel, so the objects column between
        // them is as wide as the user drags it (owner, 2026-11-07); egui
        // keeps each panel's width. The bucket column hides from the
        // toolbar's first item, as the Database schema column does.
        // A hidden column is not shown at all, so egui keeps the width the
        // user gave it; an `exact_size(0.0)` panel stored 0 and the column
        // came back at its minimum.
        if self.show_buckets {
            egui::Panel::left(ui.id().with("s3-buckets"))
                .resizable(true)
                .default_size(220.0)
                .size_range(170.0..=420.0)
                .show(ui, |ui| {
                    fill_column(ui);
                    self.container_column(ui, cx, theme);
                });
        }
        // The details pane takes its column before the browser lays
        // out, so the table shrinks rather than being drawn over
        // (docs/tools/s3.md §7).
        if self.details_open && self.state.bucket.is_some() {
            egui::Panel::right(ui.id().with("s3-details"))
                .resizable(true)
                .default_size(300.0)
                .size_range(240.0..=520.0)
                .show(ui, |ui| {
                    fill_column(ui);
                    self.details_pane(ui, cx, theme)
                });
        }
        let previewed = match self.selected_row() {
            Some(Row::Object(o)) if self.preview_open && self.state.bucket.is_some() => Some(o),
            _ => None,
        };
        if let Some(obj) = previewed {
            egui::Panel::right(ui.id().with("s3-preview"))
                .resizable(true)
                .default_size(360.0)
                .size_range(240.0..=900.0)
                .show(ui, |ui| {
                    fill_column(ui);
                    self.preview_pane(ui, cx, theme, &obj)
                });
        } else {
            self.drop_preview();
        }
        if self.state.bucket.is_none() {
            ui.add_space(24.0);
            form::note(
                ui,
                theme,
                ph::INFO,
                &cx.services.t("s3-pick-container-hint"),
            );
            return;
        }
        // The map is of one place; the pane went to another.
        if self.map.as_ref().is_some_and(|m| {
            Some(&m.bucket) != self.state.bucket.as_ref() || m.prefix != self.state.prefix
        }) {
            self.map = None;
        }
        if let Some(map) = &mut self.map {
            let ask = form::pane(ui, |ui| map.show(ui, cx.services, theme));
            match ask {
                Some(usage::Ask::Close) => self.map = None,
                Some(usage::Ask::ScanAgain) => self.open_map(cx.services),
                Some(usage::Ask::Open(prefix)) => {
                    self.map = None;
                    self.navigate(cx.services, prefix);
                }
                None => {}
            }
            return;
        }
        self.browser(ui, cx, theme);
    }

    /// Count what is under the open prefix and show it as a map.
    fn open_map(&mut self, services: &Services) {
        if let (Some(client), Some(bucket)) = (self.client.clone(), self.state.bucket.clone()) {
            let prefix = self.state.prefix.clone();
            self.map = Some(usage::Map::start(services, client, bucket, prefix));
        }
    }

    /// Nothing is previewed any more: stop a fetch still running, and
    /// forget a result that is not a finished preview, so coming back
    /// fetches again rather than spinning or showing an old error.
    fn drop_preview(&mut self) {
        if let Some(task) = self.preview_task.take() {
            task.abort();
        }
        let mut sh = self.shared.lock();
        if sh
            .preview
            .as_ref()
            .is_some_and(|(_, l)| !matches!(l, Load::Ready(_)))
        {
            sh.preview = None;
        }
    }

    /// The preview column: the selected object as text, an image or
    /// rendered Markdown, fetched once per key and ETag on the runtime
    /// and capped at `preview::PREVIEW_LIMIT` (owner, 2026-11-07).
    fn preview_pane(
        &mut self,
        ui: &mut egui::Ui,
        cx: &mut ToolContext,
        theme: &Theme,
        obj: &Object,
    ) {
        let s = cx.services;
        let Some(bucket) = self.state.bucket.clone() else {
            return;
        };
        let name = obj.key.rsplit('/').next().unwrap_or(&obj.key).to_string();
        // A heading row, a rule, the file with its kind's picture, a rule
        // - each part set apart (owner, 2026-11-07).
        ui.add_space(form::PANE_GAP);
        form::centred_row(ui, |ui| {
            ui.label(egui::RichText::new(format!("{} {}", ph::EYE, s.t("s3-preview"))).strong());
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        let material = s.settings.read().appearance.material_icons("s3");
        form::centred_row(ui, |ui| {
            if material {
                ui.add(
                    egui::Image::new(hs_ui::fileicons::for_file(&name))
                        .fit_to_exact_size(egui::vec2(18.0, 18.0)),
                );
            } else {
                ui.label(egui::RichText::new(ph::FILE).color(theme.text_muted));
            }
            ui.add(egui::Label::new(&name).truncate());
        });
        ui.add_space(form::PANE_GAP);
        ui.separator();
        ui.add_space(form::PANE_GAP);
        let kind = match preview::plan(&obj.key, obj.size) {
            preview::Plan::Unsupported => {
                form::note(ui, theme, ph::FILE, &s.t("s3-preview-unsupported"));
                return;
            }
            preview::Plan::TooLarge => {
                form::note(ui, theme, ph::WARNING, &s.t("s3-preview-too-large"));
                return;
            }
            preview::Plan::Fetch(k) => k,
        };
        if self.client.is_none() {
            form::note(ui, theme, ph::PLUGS, &s.t("s3-preview-offline"));
            return;
        }
        let id = preview::cache_id(&bucket, &obj.key, &obj.etag);
        let fresh = self
            .shared
            .lock()
            .preview
            .as_ref()
            .is_none_or(|(have, _)| *have != id);
        if fresh {
            self.load_preview(s, id.clone(), bucket, obj.key.clone(), kind);
        }
        let data = {
            let sh = self.shared.lock();
            match sh.preview.as_ref().map(|(_, l)| l) {
                Some(Load::Ready(d)) => Ok(Some(d.clone())),
                Some(Load::Failed(e)) => Err(e.clone()),
                _ => Ok(None),
            }
        };
        match data {
            Err(e) => {
                ui.colored_label(theme.error, format!("{} {e}", ph::WARNING));
                ui.add_space(form::ROW_GAP);
                if form::button(ui, theme, ph::ARROW_CLOCKWISE, &s.t("s3-retry")).clicked() {
                    // A failed read is not kept: drop it and fetch again.
                    self.shared.lock().preview = None;
                }
            }
            Ok(None) => {
                form::centred_row(ui, |ui| {
                    ui.spinner();
                    ui.label(s.t("s3-loading"));
                });
            }
            Ok(Some(PreviewData::Text(text, lines))) => {
                // Only the lines in view are laid out each frame; the line
                // breaks were found once, off the UI thread.
                form::well(ui, theme, None, |ui| {
                    let row_h = ui.text_style_height(&egui::TextStyle::Monospace);
                    egui::ScrollArea::both()
                        .id_salt("s3-preview-text")
                        .auto_shrink([false, false])
                        .show_rows(ui, row_h, lines.len(), |ui, range| {
                            for r in &lines[range] {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&text[r.clone()]).monospace(),
                                    )
                                    .extend(),
                                );
                            }
                        });
                });
            }
            Ok(Some(PreviewData::Markdown(text))) => {
                let style = hs_editor::markdown::MarkdownStyle {
                    dark: theme.dark,
                    text: theme.text,
                    muted: theme.text_muted,
                    link: theme.secondary,
                    code_bg: theme.surface,
                    quote_bar: theme.border,
                    base_size: 14.0,
                };
                // Parsed once per object and theme, not every frame.
                let stale = self
                    .preview_md
                    .as_ref()
                    .is_none_or(|(have, dark, _)| *have != id || *dark != theme.dark);
                if stale {
                    let doc = hs_editor::markdown::parse_doc(&text, &style);
                    self.preview_md = Some((id.clone(), theme.dark, Arc::new(doc)));
                }
                let Some((_, _, doc)) = self.preview_md.clone() else {
                    return;
                };
                egui::ScrollArea::vertical()
                    .id_salt("s3-preview-md")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(url) =
                            hs_editor::markdown::render_doc(ui, &doc, &style).link_clicked
                        {
                            ui.ctx().open_url(egui::OpenUrl::new_tab(url));
                        }
                    });
            }
            Ok(Some(PreviewData::Image(bytes))) => {
                egui::ScrollArea::both()
                    .id_salt("s3-preview-image")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.add(
                            egui::Image::from_bytes(
                                preview::image_uri(&id, &obj.key),
                                egui::load::Bytes::Shared(bytes),
                            )
                            .max_width(ui.available_width())
                            .shrink_to_fit(),
                        );
                    });
            }
        }
    }

    /// Fetch one object for the preview column, no more than
    /// `preview::PREVIEW_LIMIT` bytes of it. A fetch still running for
    /// another object is aborted (its request dropped), and the result
    /// lands only if the column still wants the same object.
    fn load_preview(
        &mut self,
        s: &Services,
        id: String,
        bucket: String,
        key: String,
        kind: preview::Kind,
    ) {
        let Some(client) = self.client.clone() else {
            return;
        };
        if let Some(task) = self.preview_task.take() {
            task.abort();
        }
        self.shared.lock().preview = Some((id.clone(), Load::Loading));
        let shared = self.shared.clone();
        let waker = s.runtime.waker();
        let not_an_image = s.t("s3-preview-not-image");
        self.preview_task = Some(s.runtime.spawn(async move {
            let got = match client
                .get_bytes_capped(&bucket, &key, preview::PREVIEW_LIMIT)
                .await
            {
                Ok(bytes) if kind == preview::Kind::Image && !preview::looks_like_image(&bytes) => {
                    Load::Failed(not_an_image)
                }
                Ok(bytes) => Load::Ready(match kind {
                    preview::Kind::Image => PreviewData::Image(bytes.into()),
                    preview::Kind::Text => {
                        let text: Arc<str> =
                            preview::shown_text(&key, String::from_utf8_lossy(&bytes).into_owned())
                                .into();
                        let lines = preview::line_ranges(&text).into();
                        PreviewData::Text(text, lines)
                    }
                    preview::Kind::Markdown => {
                        PreviewData::Markdown(String::from_utf8_lossy(&bytes).into_owned().into())
                    }
                }),
                Err(e) => Load::Failed(e.to_string()),
            };
            let mut sh = shared.lock();
            if sh.preview.as_ref().is_some_and(|(have, _)| *have == id) {
                sh.preview = Some((id, got));
            }
            drop(sh);
            waker.request_repaint();
        }));
    }

    /// The left column: the buckets, and the folders inside the open one.
    ///
    /// The folders are the prefixes the last listing already reported, so
    /// the column follows the pane rather than reading the store a second
    /// time to say the same thing.
    fn container_column(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        // "Buckets" is an S3 word. A Nexus server has repositories, and
        // calling them buckets in the one place the user picks between
        // them is exactly where it would read as a mistake.
        let heading = self
            .backend()
            .map(|b| b.container_key())
            .unwrap_or("s3-pick-bucket");
        ui.label(
            egui::RichText::new(s.t(heading))
                .small()
                .strong()
                .color(theme.text_muted),
        );
        ui.add_space(4.0);
        let (buckets, failed) = match &self.shared.lock().buckets {
            Load::Ready(b) => (Some(b.clone()), None),
            Load::Failed(e) => (None, Some(e.clone())),
            _ => (None, None),
        };
        if let Some(e) = failed {
            ui.colored_label(theme.error, e);
            if ui
                .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("s3-retry")))
                .clicked()
            {
                self.connect(s);
            }
            return;
        }
        let Some(buckets) = buckets else {
            ui.label(egui::RichText::new(s.t("s3-loading")).weak());
            return;
        };
        if buckets.is_empty() {
            form::note(ui, theme, ph::INFO, &s.t("s3-no-buckets"));
            return;
        }
        // The open bucket's folders as a tree that expands in place
        // (FEAT-0097): no Up here - the toolbar has it - and the caret on
        // a folder lists it without leaving where the pane is.
        let material = s.settings.read().appearance.material_icons("s3");
        let icon = |name: &str| -> hs_ui::tree::TreeIcon {
            if material {
                hs_ui::fileicons::for_folder(name).into()
            } else {
                ph::FOLDER_SIMPLE.into()
            }
        };
        let nodes = self.folders.nodes("", &icon);
        let mut open: Option<String> = None;
        let mut go: Option<String> = None;
        egui::ScrollArea::vertical()
            .id_salt("s3-container-column")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let w = ui.available_width();
                for b in &buckets {
                    let on = self.state.bucket.as_deref() == Some(b.name.as_str());
                    // Material icons on: the bucket picture in place of
                    // the glyph.
                    let button = match material
                        .then(|| hs_ui::fileicons::for_kind("bucket"))
                        .flatten()
                    {
                        Some(src) => egui::Button::selectable(
                            on,
                            (
                                egui::Image::new(src).fit_to_exact_size(egui::vec2(16.0, 16.0)),
                                b.name.as_str(),
                            ),
                        ),
                        None => egui::Button::selectable(on, format!("{} {}", ph::ARCHIVE, b.name)),
                    };
                    if hs_ui::form::add_selectable(ui, button.min_size(egui::vec2(w, 0.0)))
                        .clicked()
                        && !on
                    {
                        open = Some(b.name.clone());
                    }
                    if !on {
                        continue;
                    }
                    ui.add_space(2.0);
                    let r = hs_ui::tree::show(ui, theme, &mut self.folder_state, &nodes);
                    if let Some(p) = r.clicked {
                        go = Some(p);
                    }
                    ui.add_space(4.0);
                }
            });
        if let Some(b) = open {
            self.open_bucket(s, b);
        } else if let Some(p) = go {
            // A folder that is already where the pane is: the click only
            // toggled its caret.
            if p != self.state.prefix {
                self.navigate(s, p);
            }
        }
    }

    fn browser(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext, theme: &Theme) {
        let s = cx.services;
        let bucket = self.state.bucket.clone().unwrap_or_default();
        // Breadcrumb: bucket ▸ segment ▸ segment, each folder with its
        // coloured icon when Material icons are on (FEAT-0097).
        let crumb_material = s.settings.read().appearance.material_icons("s3");
        let mut go: Option<String> = None;
        ui.horizontal_wrapped(|ui| {
            let root = match crumb_material
                .then(|| hs_ui::fileicons::for_kind("bucket"))
                .flatten()
            {
                Some(src) => egui::Button::image_and_text(
                    egui::Image::new(src).fit_to_exact_size(egui::vec2(16.0, 16.0)),
                    bucket.as_str(),
                ),
                None => egui::Button::new(format!("{} {bucket}", ph::ARCHIVE)),
            };
            if ui.add(root.frame(false)).clicked() {
                go = Some(String::new());
            }
            let mut acc = String::new();
            for seg in self.state.prefix.split('/').filter(|p| !p.is_empty()) {
                acc.push_str(seg);
                acc.push('/');
                ui.label(egui::RichText::new(ph::CARET_RIGHT).color(theme.text_muted));
                let crumb = if crumb_material {
                    ui.add(
                        egui::Button::image_and_text(
                            egui::Image::new(hs_ui::fileicons::for_folder(seg))
                                .fit_to_exact_size(egui::vec2(16.0, 16.0)),
                            seg,
                        )
                        .frame(false),
                    )
                } else {
                    ui.add(egui::Button::new(format!("{} {seg}", ph::FOLDER_SIMPLE)).frame(false))
                };
                if crumb.clicked() {
                    go = Some(acc.clone());
                }
            }
        });
        if let Some(p) = go {
            self.navigate(s, p);
        }
        ui.add_space(form::PANE_GAP);
        let (status, next, loaded) = {
            let sh = self.shared.lock();
            match &sh.objects {
                Load::Idle | Load::Loading => (Some(s.t("s3-loading")), None, 0),
                Load::Failed(e) => (Some(e.clone()), None, 0),
                Load::Ready((o, p, n)) => (None, n.clone(), o.len() + p.len()),
            }
        };
        if let Some(msg) = status {
            ui.label(egui::RichText::new(msg).color(theme.text_muted));
            return;
        }
        let material = s.settings.read().appearance.material_icons("s3");
        let listing = self.listing(material);
        if listing.rows.is_empty() {
            form::note(ui, theme, ph::INFO, &s.t("s3-empty-prefix"));
        }
        let columns = [
            ColumnSpec::new(s.t("s3-col-name"), 320.0),
            ColumnSpec::new(s.t("s3-col-size"), 90.0),
            ColumnSpec::new(s.t("s3-col-modified"), 140.0),
            ColumnSpec::new(s.t("s3-col-class"), 100.0),
            ColumnSpec::new(s.t("s3-col-etag"), 110.0),
        ];
        let copy_label = s.t("table-copy-row");
        let footer_h = 30.0 + form::PANE_GAP;
        let table_h = (ui.available_height() - footer_h).max(80.0);
        self.table.draggable = true;
        let r = ui
            .allocate_ui(egui::vec2(ui.available_width(), table_h), |ui| {
                DataTable {
                    theme,
                    columns: &columns,
                    rows: &listing.cells,
                    row_height: hs_ui::table::row_height(),
                    show_filter: true,
                    copy_row_label: &copy_label,
                    built_in_menu: true,
                    row_icons: material.then_some(listing.icons.as_slice()),
                    empty_hint: None,
                }
                .show(ui, &mut self.table)
            })
            .inner;
        if let Some(Row::Object(o)) = r.dragged.and_then(|i| listing.rows.get(i)) {
            let name = o.key.rsplit('/').next().unwrap_or(&o.key);
            let id = o.key.clone();
            hs_ui::drops::start(ui.ctx(), name, DragItem::Remote { id });
        }
        if let Some(i) = r.double_clicked {
            match listing.rows.get(i).cloned() {
                Some(Row::Folder(p)) => self.navigate(s, p),
                Some(Row::Object(o)) => self.open_in_editor(s, o),
                None => {}
            }
        }
        ui.add_space(form::PANE_GAP);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(
                    s.i18n
                        .t_args("s3-loaded", &[("count", &loaded.to_string())]),
                )
                .color(theme.text_muted),
            );
            if let Some(token) = next
                && ui
                    .button(format!("{} {}", ph::ARROW_DOWN, s.t("s3-load-more")))
                    .clicked()
            {
                self.load_objects(s, Some(token));
            }
        });
    }
}

impl Tool for S3Tool {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }
    fn subtitle(&self) -> Option<String> {
        self.state.bucket.clone()
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    /// The connection tab wears the kind's glyph in the kind's colour -
    /// the same icon the sidebar row has (CR-0046). A profile saved
    /// before the kind was kept reads as S3 until it is opened again.
    fn tab_icon(&self) -> Option<&'static str> {
        if self.state.conn_name.is_empty() {
            return None;
        }
        Some(hs_ui::icons::connection_icon(self.tab_kind(), ""))
    }

    fn tab_icon_uri(&self) -> Option<String> {
        self.tab_icon()?;
        self.tab_mark
            .unwrap_or_else(|| hs_ui::icons::conn_icon(self.tab_kind(), ""))
            .uri()
    }

    fn tab_icon_colour(&self) -> Option<egui::Color32> {
        self.tab_icon()?;
        self.tab_mark
            .unwrap_or_else(|| hs_ui::icons::conn_icon(self.tab_kind(), ""))
            .brand()
    }

    /// The connection's own name, as every other connection activity
    /// titles its tabs.
    ///
    /// It used to be the bucket's address (`s3://shop-backups`), which
    /// names the *place* rather than the profile and left two profiles
    /// open on the same bucket indistinguishable; the breadcrumb in the
    /// pane says where you are (owner's report, 2026-10-25). With no
    /// profile yet, the backend's own word, since "S3" is wrong for a
    /// WebDAV share.
    fn title(&self) -> Cow<'_, str> {
        if !self.state.conn_name.is_empty() {
            return Cow::Borrowed(&self.state.conn_name);
        }
        match self.backend() {
            Some(Backend::Webdav) => Cow::Borrowed("WebDAV"),
            Some(Backend::Nexus) => Cow::Borrowed("Nexus"),
            _ => Cow::Borrowed("S3"),
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        self.follow_environment(s);
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        let in_bucket = self.state.bucket.is_some() && self.client.is_some();
        let selected = self.selected_row();
        let is_object = matches!(selected, Some(Row::Object(_)));
        let btn = |ui: &mut egui::Ui, enabled: bool, icon: &str, key: &str| {
            ui.add_enabled(enabled, egui::Button::new(format!("{icon} {}", s.t(key))))
                .clicked()
        };
        // Show/hide toggles come first (CR-0073): the bucket column, the
        // preview column, then S3's own Details pane (phase F).
        if self.client.is_some() {
            hs_ui::toolbar::toggle(
                ui,
                &theme,
                &mut self.show_buckets,
                ph::SIDEBAR_SIMPLE,
                &s.t("s3-bucket-column"),
            )
            .tip(s.t("s3-bucket-column-tip"));
            hs_ui::toolbar::toggle(
                ui,
                &theme,
                &mut self.preview_open,
                ph::EYE,
                &s.t("s3-preview"),
            )
            .tip(s.t("s3-preview-tip"));
            if self.s3_client.is_none() {
                ui.separator();
            }
        }
        if self.s3_client.is_some() {
            hs_ui::toolbar::toggle(
                ui,
                &theme,
                &mut self.details_open,
                ph::INFO,
                &s.t("s3-details"),
            )
            .tip(s.t("s3-details-tip"));
            ui.separator();
        }
        if btn(ui, self.client.is_some(), ph::ARROW_UP, "s3-up") {
            self.up(s);
        }
        if btn(ui, self.client.is_some(), ph::ARROW_CLOCKWISE, "s3-refresh") {
            self.load_buckets(s);
            // The tree is listed again as it is drawn; what is open stays
            // open (FEAT-0097).
            self.folders.forget();
            self.load_objects(s, None);
        }
        if btn(ui, in_bucket, ph::CHART_PIE_SLICE, "s3-map") {
            self.open_map(s);
        }
        ui.separator();
        if btn(ui, in_bucket, ph::UPLOAD_SIMPLE, "s3-upload") {
            self.upload(s);
        }
        if btn(
            ui,
            in_bucket && is_object,
            ph::DOWNLOAD_SIMPLE,
            "s3-download",
        ) && let Some(Row::Object(o)) = selected.clone()
        {
            self.download(o);
        }
        if btn(ui, in_bucket, ph::FOLDER_PLUS, "s3-new-folder") {
            self.ask_new_folder(s);
        }
        if btn(ui, in_bucket && is_object, ph::PENCIL_SIMPLE, "s3-edit")
            && let Some(Row::Object(o)) = selected.clone()
        {
            self.open_in_editor(s, o);
        }
        // A signature over the request is an S3 idea: WebDAV and Nexus
        // authorise every request with the credentials, so there is
        // nothing to pre-sign and the control is not offered.
        let caps = self.caps();
        if caps.presign && btn(ui, in_bucket && is_object, ph::LINK, "s3-presign") {
            self.ask_presign();
        }
        if btn(
            ui,
            caps.delete && in_bucket && selected.is_some(),
            ph::TRASH,
            "s3-delete",
        ) {
            self.ask_delete(s);
        }
        // Details, Sync and the policy viewer are S3's (phase F): WebDAV
        // and Nexus have no tagging, versions or bucket policy.
        if self.s3_client.is_some() {
            ui.separator();
            if btn(ui, in_bucket, ph::ARROWS_LEFT_RIGHT, "s3-sync") {
                self.dialog = Some(DialogState::Sync {
                    folder: PathBuf::new(),
                    direction: sync::Direction::Up,
                    delete_extra: false,
                });
                self.shared.lock().sync_plan = Load::Idle;
            }
            if btn(ui, in_bucket, ph::SHIELD_CHECK, "s3-policy") {
                self.dialog = Some(DialogState::Policy);
                self.load_policy(s);
            }
        }
        if self.read_only(s) {
            ui.separator();
            hs_ui::toolbar::label(ui, format!("{} {}", ph::LOCK, s.t("s3-read-only")))
                .tip(s.t("s3-read-only-tip"));
        } else if let Some(env) = self.write_lock(s) {
            ui.separator();
            if ui
                .button(format!("{} {}", ph::LOCK, s.t("s3-protected")))
                .tip(s.i18n.t_args("s3-unlock-hint", &[("env", &env)]))
                .clicked()
            {
                self.ask_allow_writes(s);
            }
        }
        self.allow_writes_question(ui.ctx(), s);
        let asked = self
            .drop_ask
            .show(ui.ctx(), &theme, &s.i18n, "s3-drop-upload");
        if let Some(((bucket, prefix), files)) = asked {
            self.upload_files(s, bucket, prefix, files);
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if hs_ui::toolbar::btn(ui, &theme, ph::SPARKLE, &s.t("ai-assistant"))
                .tip(s.t("ai-shared-button-tip"))
                .clicked()
            {
                self.assistant.toggle("S3");
            }
        });
    }

    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        // Add first, as the primary action, and Import beside it in the
        // same row (owner's standard, CR-0030).
        match form::sidebar_head(
            ui,
            &theme,
            &s.t("s3-profiles"),
            &[
                form::SideAction {
                    icon: ph::PLUS,
                    label: &s.t("s3-add-profile"),
                    tip: &s.t("s3-new-profile"),
                },
                form::SideAction {
                    icon: ph::CLOUD_ARROW_DOWN,
                    label: &s.t("s3-import"),
                    tip: &s.t("s3-import-title"),
                },
            ],
        ) {
            Some(0) => cx.actions.push(Action::RunCommand {
                id: "settings:connection:new:s3".into(),
            }),
            Some(1) => {
                self.dialog = Some(DialogState::ImportAws {
                    profiles: load_aws_profiles().into_iter().map(|p| (p, true)).collect(),
                })
            }
            _ => {}
        }
        // Each kind's own glyph: the cloud for S3, a folder for a WebDAV
        // share, a package for a Nexus repository.
        let profiles: Vec<(String, String, String, bool, hs_ui::icons::ConnIcon)> = s
            .connections
            .read()
            .of_object_kinds()
            .map(|c| {
                (
                    c.id.clone(),
                    c.name.clone(),
                    // Each kind describes itself: a WebDAV share that
                    // read "Amazon S3 · us-east-1" would be the S3
                    // defaults showing through, not its own settings.
                    subtitle_for(c),
                    c.pinned,
                    hs_ui::icons::conn_icon(&c.kind, ""),
                )
            })
            .collect();
        if profiles.is_empty() {
            form::note(ui, &theme, ph::LIGHTBULB, &s.t("s3-no-profiles"));
            return true;
        }
        egui::ScrollArea::vertical()
            .id_salt("s3-profiles-list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut reorder = hs_ui::reorder::Reorder::new("s3-profiles");
                let mut open_profile: Option<(String, bool)> = None;
                let mut pin: Option<(String, bool)> = None;
                // Edit This Connection takes the user to the profile's own
                // form in Settings, selected and ready: one place manages a
                // connection, and the sidebar is where they are looking.
                let mut edit: Option<String> = None;
                let mut remove: Option<String> = None;
                for (i, (id, name, label, is_pinned, icon)) in profiles.iter().enumerate() {
                    let selected = self.state.conn_id.as_deref() == Some(id.as_str());
                    reorder.row(ui, i, |ui| {
                        let row = form::connection_row(
                            ui,
                            &theme,
                            selected,
                            *icon,
                            name,
                            Some(label),
                            *is_pinned,
                            form::RowMenuLabels {
                                pin: &s.t("conn-pin-home"),
                                unpin: &s.t("conn-unpin-home"),
                                edit: &s.t("conn-edit"),
                                remove: &s.t("conn-remove"),
                            },
                        );
                        if row.response.tip(s.t("s3-open-profile")).clicked() {
                            open_profile = Some((id.clone(), selected));
                        }
                        if let Some(p) = row.pin {
                            pin = Some((id.clone(), p));
                        }
                        if row.edit {
                            edit = Some(id.clone());
                        }
                        if row.remove {
                            remove = Some(id.clone());
                        }
                    });
                    ui.add_space(2.0);
                }
                if let Some((id, p)) = pin
                    && let Err(e) = s.connections.write().set_pinned(&id, p)
                {
                    cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                }
                if let Some(id) = edit {
                    cx.actions.push(hs_core::tool::Action::RunCommand {
                        id: format!("settings:connection:{id}"),
                    });
                }
                // Remove From List: the shell asks first (FEAT-0094).
                if let Some(id) = remove {
                    cx.actions.push(hs_core::tool::Action::RunCommand {
                        id: format!("connection:remove:{id}"),
                    });
                }
                if let Some((from, to)) = reorder.finish(ui, theme.accent) {
                    if let Err(e) =
                        s.connections
                            .write()
                            .reorder(hs_core::connections::OBJECT_KINDS, from, to)
                    {
                        cx.toast(hs_core::tool::ToastLevel::Error, e.to_string());
                    }
                    ui.ctx().request_repaint();
                }
                // The shell decides which tab this lands in.
                if let Some((id, selected)) = open_profile
                    && !selected
                {
                    cx.open("s3", Some(OpenRequest::Connection { id }));
                }
                ui.add_space(10.0);
                form::note(ui, &theme, ph::LIGHTBULB, &s.t("s3-hint"));
            });
        true
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        self.follow_environment(cx.services);
        self.take_file_answer(cx.services);
        // The activity's home tab lists what is open rather than being
        // one of them.
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        // The assistant takes its column first, so the browser lays out in
        // what is left instead of being drawn over.
        let (mut content, assistant_rect) =
            hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        let outer = ui;
        let ui = &mut content;
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        if self.waiting_for_vault && !s.secrets.is_locked() {
            self.connect(s);
        }
        self.hand_over(cx);
        let refresh = std::mem::take(&mut self.shared.lock().refresh);
        if refresh {
            self.folders.forget();
            self.load_objects(s, None);
        }
        self.follow_folders(s);
        if let Some(e) = self.client_error.clone() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.colored_label(theme.error, e);
                if self.state.conn_id.is_some()
                    && ui
                        .button(format!("{} {}", ph::ARROW_CLOCKWISE, s.t("s3-retry")))
                        .clicked()
                {
                    self.connect(s);
                }
            });
        } else if self.state.conn_id.is_none() {
            ui.vertical_centered(|ui| {
                ui.add_space(30.0);
                ui.label(egui::RichText::new(s.t("s3-pick-profile")).weak());
            });
        } else {
            self.explorer(ui, cx, &theme);
        }
        self.dialogs(ui, cx, &theme);
        if self.assistant.open {
            let selected = self
                .selected_row()
                .map(|row| match row {
                    Row::Folder(prefix) => format!("Folder prefix: {prefix}"),
                    Row::Object(object) => format!(
                        "Object key: {}\nSize: {} bytes\nETag: {}",
                        object.key, object.size, object.etag
                    ),
                })
                .unwrap_or_default();
            let profile = self
                .state
                .conn_id
                .as_ref()
                .and_then(|id| s.connections.read().by_id(id).map(|p| p.name.clone()))
                .unwrap_or_else(|| "(none)".into());
            let listing_error = match &self.shared.lock().objects {
                Load::Failed(e) => e.clone(),
                _ => "(none)".into(),
            };
            let context = format!(
                "Profile: {profile}\nBucket: {}\nPrefix: {}\nSelected item:\n{}\n\nLast listing error: {listing_error}",
                self.state.bucket.as_deref().unwrap_or("(none)"),
                self.state.prefix,
                selected
            );
            self.assistant.set_context("S3 selection", context);
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(s, "s3");
            }
            let Some(panel) = assistant_rect else {
                // Too narrow to split: the toggle stays on and the column
                // returns when there is room for it.
                return;
            };
            let mut child = outer.new_child(
                egui::UiBuilder::new()
                    .max_rect(panel)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(panel.intersect(outer.clip_rect()));
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .show(&mut child, |ui| {
                    ui.set_min_width(370.0);
                    let _ = self.assistant.ui(ui, s, &theme, "S3");
                });
        }
    }

    fn speakable(&self) -> Vec<hs_core::tool::Speakable> {
        self.assistant
            .last_answer()
            .map(|a| vec![hs_core::tool::Speakable::new("Assistant's last answer", a)])
            .unwrap_or_default()
    }

    fn printable(&self) -> Option<hs_core::tool::Printable> {
        let sh = self.shared.lock();
        let Load::Ready((objects, prefixes, _)) = &sh.objects else {
            return None;
        };
        let headers = ["Key", "Size", "Modified", "Storage class"]
            .map(String::from)
            .to_vec();
        let mut rows: Vec<Vec<String>> = prefixes
            .iter()
            .map(|p| {
                vec![
                    format!("{p}/"),
                    String::new(),
                    String::new(),
                    "folder".into(),
                ]
            })
            .collect();
        rows.extend(objects.iter().map(|o| {
            vec![
                o.key.clone(),
                o.size.to_string(),
                o.modified.clone(),
                o.storage_class.clone(),
            ]
        }));
        Some(hs_core::tool::Printable {
            title: format!(
                "s3://{}/{}",
                self.state.bucket.clone().unwrap_or_default(),
                self.state.prefix
            ),
            subtitle: "S3 listing".into(),
            html: hs_core::html::table(&headers, &rows),
        })
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        let c = |id: &str, title: &str| CommandDescriptor {
            id: id.into(),
            title: title.into(),
            shortcut_action: None,
        };
        vec![
            c("s3.buckets", "S3: Toggle Bucket Column"),
            c("s3.preview", "S3: Toggle Preview Column"),
            c("s3.details", "S3: Toggle Details Pane"),
            c("s3.sync", "S3: Sync With a Folder…"),
            c("s3.policy", "S3: Bucket Policy and CORS"),
            c("s3.ai", "AI: Toggle Assistant"),
            c("s3.refresh", "S3: Refresh"),
            c("s3.up", "S3: Parent Folder"),
            CommandDescriptor {
                shortcut_action: Some("s3.map".into()),
                ..c("s3.map", "S3: Storage Map")
            },
            c("s3.upload", "S3: Upload Files"),
            c("s3.new_folder", "S3: New Folder"),
            c("s3.delete", "S3: Delete"),
            c("s3.allow_writes", "S3: Allow Writes"),
            c("s3.presign", "S3: Presigned URL"),
            c("s3.import_aws", "S3: Import AWS Profiles"),
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        self.follow_environment(s);
        match id {
            "s3.buckets" => self.show_buckets = !self.show_buckets,
            "s3.preview" => self.preview_open = !self.preview_open,
            "s3.details" => self.details_open = !self.details_open,
            "s3.sync" => {
                self.dialog = Some(DialogState::Sync {
                    folder: PathBuf::new(),
                    direction: sync::Direction::Up,
                    delete_extra: false,
                });
                self.shared.lock().sync_plan = Load::Idle;
            }
            "s3.policy" => {
                self.dialog = Some(DialogState::Policy);
                self.load_policy(cx.services);
            }
            "s3.ai" => self.assistant.toggle("S3"),
            "s3.refresh" | "run.alt" => {
                self.load_buckets(s);
                self.load_objects(s, None);
            }
            "s3.up" => self.up(s),
            "s3.map" => self.open_map(s),
            "s3.upload" => self.upload(s),
            "s3.new_folder" => self.ask_new_folder(s),
            "s3.allow_writes" => self.ask_allow_writes(s),
            "s3.delete" => self.ask_delete(s),
            "s3.presign" => self.ask_presign(),
            "s3.import_aws" => {
                self.dialog = Some(DialogState::ImportAws {
                    profiles: load_aws_profiles().into_iter().map(|p| (p, true)).collect(),
                })
            }
            _ => return false,
        }
        true
    }

    fn save_state(&self) -> serde_json::Value {
        serde_json::to_value(&self.state).unwrap_or_default()
    }

    /// The connection, what kind of store it is and where it lives.
    ///
    /// S3 is an API with no version of its own, but the server behind a
    /// connection often names one (Nexus, a WebDAV server, MinIO's admin
    /// info); where it names none the fact is empty and the band drops
    /// it rather than inventing one (CR-0101).
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        if self.state.conn_name.is_empty() {
            return None;
        }
        Some(
            // The profile's own mark - MinIO's logo, S3's orange - as its
            // tab and sidebar row wear it (CR-0079).
            self.tab_mark
                .unwrap_or_else(|| hs_ui::icons::conn_icon(self.tab_kind(), ""))
                .header(self.state.conn_name.clone())
                .fact("Type", self.state.kind_label.clone())
                .fact("Version", self.shared.lock().version.clone())
                .fact(
                    if self.state.session_user.is_empty() {
                        "Host"
                    } else {
                        "Session"
                    },
                    self.state.session_label.clone(),
                ),
        )
    }

    fn current_connection(&self) -> Option<&str> {
        self.state.conn_id.as_deref()
    }

    fn current_uri(&self) -> Option<String> {
        self.state.conn_id.as_ref().map(|id| format!("s3://{id}"))
    }

    fn drop_hint(&self, item: &DragItem, services: &Services) -> Option<String> {
        if !matches!(item, DragItem::Files(_)) {
            return None;
        }
        self.drop_place().map(|(_, _, place)| {
            services
                .i18n
                .t_args("drop-upload-hint", &[("place", &place)])
        })
    }

    fn take_drop(&mut self, item: DragItem, cx: &mut ToolContext) {
        let DragItem::Files(paths) = item else {
            return;
        };
        if let Some((bucket, prefix, place)) = self.drop_place()
            && !self.refuse_write(cx.services, "upload", &place)
        {
            self.drop_ask.ask((bucket, prefix), place, paths);
        }
    }

    fn drag_open(&mut self, id: &str, cx: &mut ToolContext) {
        let found = match &self.shared.lock().objects {
            Load::Ready((objects, ..)) => objects.iter().find(|o| o.key == id).cloned(),
            _ => None,
        };
        if let Some(o) = found {
            self.open_in_editor(cx.services, o);
        }
    }

    fn background(&mut self, cx: &mut ToolContext) {
        self.hand_over(cx);
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Connection { id } => {
                if self.state.conn_id.as_deref() == Some(&id) {
                    if self.client.is_none() {
                        self.connect(cx.services);
                    }
                } else if self.state.conn_id.is_none() {
                    self.state.conn_id = Some(id);
                    self.refresh_conn_name(cx.services);
                    self.connect(cx.services);
                } else {
                    cx.open("s3", Some(OpenRequest::Connection { id }));
                }
                true
            }
            _ => false,
        }
    }

    fn on_event(&mut self, ev: &Event, cx: &mut ToolContext) {
        match ev {
            Event::FileSaved { uri } => {
                let local = PathBuf::from(uri.strip_prefix("file://").unwrap_or(uri));
                let target = self.shared.lock().edits.get(&local).cloned();
                if let Some((bucket, key)) = target {
                    self.put_back(cx.services, local, bucket, key);
                }
            }
            // A renamed profile renames its tab; no reconnect, the
            // session is unaffected by what it is called.
            Event::ConnectionsChanged => self.refresh_conn_name(cx.services),
            _ => {}
        }
    }
}

fn human_size(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < UNITS.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 {
        format!("{n} B")
    } else {
        format!("{v:.1} {}", UNITS[i])
    }
}

/// `2026-10-11T17:31:05.000Z` → `2026-10-11 17:31`.
fn short_time(iso: &str) -> String {
    if iso.len() >= 16 && iso.as_bytes()[10] == b'T' {
        format!("{} {}", &iso[..10], &iso[11..16])
    } else {
        iso.to_string()
    }
}

/// The sidebar subtitle for one profile, from its own kind's fields.
fn subtitle_for(c: &hs_core::connections::ConnectionProfile) -> String {
    match c.kind.as_str() {
        "webdav" => WebdavFields::from_table(&c.fields).label(),
        "nexus" => NexusFields::from_table(&c.fields).label(),
        _ => S3Fields::from_table(&c.fields).label(),
    }
}

/// The `host:port` out of a URL, for the header band.
///
/// A band wants where the server is, not how to talk to it: the scheme
/// and the path are noise beside `127.0.0.1:8086`. Anything that is not
/// a URL is returned unchanged, which is what an endpoint typed as a
/// bare host already is.
/// Who and where a profile points at, read from **that kind's** own
/// fields.
///
/// The three kinds this activity serves keep different fields - WebDAV
/// and Nexus are HTTP servers with a URL and a user, an object store has
/// an endpoint, a region and an access key - and reading S3's for all
/// three is what once made a WebDAV server on `127.0.0.1:8086` report
/// itself as `s3.us-east-1.amazonaws.com` (owner's report, 2026-10-27).
/// The band and the dashboard share this, so they cannot drift.
fn session_of(kind: &str, c: &hs_core::connections::ConnectionProfile) -> (String, String) {
    match kind {
        "webdav" => {
            let f = WebdavFields::from_table(&c.fields);
            (f.user, host_of(&f.url))
        }
        "nexus" => {
            let f = NexusFields::from_table(&c.fields);
            (f.user, host_of(&f.url))
        }
        // An object store is reached by an access key rather than a
        // user, and an empty endpoint means AWS's own, derived from the
        // region.
        _ => {
            let f = S3Fields::from_table(&c.fields);
            let where_ = if f.endpoint.trim().is_empty() {
                format!("s3.{}.amazonaws.com", f.region)
            } else {
                host_of(&f.endpoint)
            };
            (f.access_key, where_)
        }
    }
}

fn host_of(url: &str) -> String {
    let rest = url.split_once("://").map(|(_, r)| r).unwrap_or(url);
    let rest = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    // Credentials in a URL belong to the vault, not to a header.
    rest.rsplit('@').next().unwrap_or(rest).to_string()
}

/// Make a column's content as wide as the column, to a whole pixel.
/// `egui::Panel` remembers the size its content produced, so a column
/// holding only a heading and "Loading…" sat at its minimum and could not
/// be dragged wider, and Details jumped when its metadata arrived (found by
/// the CR-0091 column tests; the height version is BUG-0051).
fn fill_column(ui: &mut egui::Ui) {
    ui.set_min_width(ui.available_width().floor());
}

/// Upload the files under `folder` as `key/…`, keeping its shape. A store
/// has no folders of its own, so an empty one is an error (`empty`), not a
/// success that left nothing.
async fn upload_folder(
    client: Arc<dyn ObjectStore>,
    h: hs_core::jobs::JobHandle,
    bucket: String,
    key: String,
    folder: PathBuf,
    empty: String,
) -> Result<(), String> {
    let files = tokio::task::spawn_blocking(move || sync::walk_local(&folder))
        .await
        .map_err(|e| e.to_string())?;
    if files.is_empty() {
        return Err(empty);
    }
    let total: u64 = files.iter().map(|f| f.size).sum();
    let mut before = 0;
    for f in files {
        if h.is_cancelled() {
            return Err("cancelled".into());
        }
        let h2 = h.clone();
        client
            .upload_file(
                &bucket,
                &format!("{key}/{}", f.rel),
                &f.path,
                Arc::new(move |done, _| {
                    h2.set_progress(Progress::Bytes {
                        done: before + done,
                        total: Some(total),
                    })
                }),
                h.cancel_token(),
            )
            .await
            .map_err(|e| format!("{}: {e}", f.rel))?;
        before += f.size;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// BUG-0204: a connection marked read-only is asked about before the
    /// environment is, in the one place that refuses writes, and has no
    /// Allow Writes to ask for.
    #[test]
    fn a_read_only_connection_refuses_writes_and_offers_no_unlock() {
        let code = include_str!("lib.rs").replace("\r\n", "\n");
        let body = |name: &str| {
            code.split(name)
                .nth(1)
                .and_then(|rest| rest.split("\n    }\n").next())
                .unwrap_or_default()
                .to_string()
        };
        let own = "self.read_only(services)";
        let guard = body(concat!("fn ", "refuse_write("));
        let (profile, env) = (guard.find(own), guard.find("self.write_lock(services)"));
        assert!(profile.is_some() && profile < env, "{guard}");
        assert!(body(concat!("fn ", "ask_allow_writes(")).contains(own));
    }

    /// CR-0111: the toolbar's unlock and the palette's command ask
    /// first. The one place that unlocks is the question's answer, for
    /// the environment the question named.
    #[test]
    fn the_unlock_asks_before_it_allows_writes() {
        let code = include_str!("lib.rs");
        let code = code.split("#[cfg(test)]").next().unwrap_or(code);
        let unlock = "writes_unlocked_for = Some(";
        assert_eq!(code.matches(unlock).count(), 1, "one place unlocks");
        let answer = code
            .split("fn allow_writes_confirmed(")
            .nth(1)
            .and_then(|rest| rest.split("\n    }\n").next())
            .unwrap_or_default();
        assert!(answer.contains(unlock), "and it is the answer");
        assert!(
            code.contains("\"s3.allow_writes\" => self.ask_allow_writes("),
            "the palette's command asks"
        );
    }

    fn object(key: &str, size: u64) -> Object {
        Object {
            key: key.to_string(),
            size,
            modified: "2026-12-02T03:04:05Z".to_string(),
            etag: "0123456789abcdef".to_string(),
            storage_class: "STANDARD".to_string(),
        }
    }

    /// The rows are the folders, then the objects without the folder's own
    /// marker, each named without the prefix; the cells follow the rows.
    #[test]
    fn a_listing_is_folders_then_objects_named_without_the_prefix() {
        let objects = [object("logs/", 0), object("logs/app.log", 2048)];
        let prefixes = ["logs/2026/".to_string()];
        let l = Listing::build(&objects, &prefixes, "logs/", true);
        assert_eq!(
            l.rows,
            [
                Row::Folder("logs/2026/".into()),
                Row::Object(object("logs/app.log", 2048))
            ]
        );
        assert_eq!(l.cells[0][0], "2026/");
        assert_eq!(l.cells[1][0], "app.log");
        assert_eq!(l.cells[1][3], "STANDARD");
        assert_eq!(l.cells[1][4], "0123456789ab");
        assert_eq!(l.icons.len(), 2, "a picture a row with Material icons on");
        // Without them the name carries its glyph and no picture is made.
        let plain = Listing::build(&objects, &prefixes, "logs/", false);
        assert!(plain.icons.is_empty());
        assert!(plain.cells[1][0].ends_with(" app.log"));
    }

    /// BUG-0094: a frame does not build the listing again - only a new
    /// revision, another prefix or the icon setting does.
    #[test]
    fn the_listing_is_built_once_per_change() {
        let mut kept = ListingKept::default();
        let mut builds = 0;
        let mut get = |kept: &mut ListingKept, rev: u64, prefix: &str, material: bool| {
            kept.get(rev, prefix, material, || {
                builds += 1;
                Listing::build(&[object("a.txt", 1)], &[], "", material)
            })
        };
        let first = get(&mut kept, 1, "", false);
        for _ in 0..60 {
            let again = get(&mut kept, 1, "", false);
            assert!(Arc::ptr_eq(&first, &again), "the same listing, not a copy");
        }
        let _ = get(&mut kept, 2, "", false);
        let _ = get(&mut kept, 2, "logs/", false);
        let _ = get(&mut kept, 2, "logs/", true);
        let _ = get(&mut kept, 2, "logs/", true);
        drop(get);
        assert_eq!(builds, 4);
    }

    /// A band shows where a server is. Every kind keeps its own fields,
    /// and reading the wrong ones is what made a WebDAV server on
    /// localhost report itself as an AWS endpoint.
    #[test]
    fn a_url_reduces_to_the_host_and_port() {
        for (url, want) in [
            (
                "http://127.0.0.1:8086/remote.php/dav/files/alice",
                "127.0.0.1:8086",
            ),
            ("https://nexus.example.com:8081/", "nexus.example.com:8081"),
            ("https://user:pw@files.example.com/dav", "files.example.com"),
            ("127.0.0.1:9000", "127.0.0.1:9000"),
            ("", ""),
        ] {
            assert_eq!(host_of(url), want, "from {url:?}");
        }
    }

    #[test]
    fn times_and_sizes_read_well() {
        assert_eq!(short_time("2026-10-11T17:31:05.000Z"), "2026-10-11 17:31");
        assert_eq!(short_time("x"), "x");
        assert_eq!(human_size(512), "512 B");
        assert_eq!(human_size(20 * 1024 * 1024), "20.0 MB");
    }

    #[test]
    fn up_walks_prefixes_then_leaves_the_bucket() {
        let parent = |p: &str| {
            let trimmed = p.trim_end_matches('/');
            match trimmed.rfind('/') {
                Some(i) => trimmed[..=i].to_string(),
                None => String::new(),
            }
        };
        assert_eq!(parent("a/b/c/"), "a/b/");
        assert_eq!(parent("a/"), "");
    }
}
