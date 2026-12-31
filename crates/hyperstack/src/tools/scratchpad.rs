//! Scratchpad: a collection of Markdown notes per workspace. Every note is a
//! file under `<workspace>/notes/<id>.md`; the sidebar lists them, one tab
//! shows one note (`note://<id>`) with the source on the left and the
//! rendered preview on the right, and edits are saved a moment after they
//! stop (Ctrl+S saves at once).

use std::borrow::Cow;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime};

use hs_core::Services;
use hs_core::tool::{
    Accept, CommandDescriptor, OpenRequest, Printable, SavedItem, SavedReader, Speakable,
    ToastLevel, Tool, ToolCategory, ToolContext, ToolDescriptor, ToolFactory,
};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use serde::{Deserialize, Serialize};

use super::note_links;

pub static DESCRIPTOR: ToolDescriptor = ToolDescriptor {
    id: "scratchpad",
    title_key: "tool-scratchpad",
    icon: hs_ui::icons::NOTE,
    category: ToolCategory::Utilities,
    accepts: &[Accept::Text, Accept::LocalFile],
};

/// Idle time after the last keystroke before a note is written.
const AUTOSAVE_AFTER: Duration = Duration::from_millis(1500);
/// How often the notes folder is re-read while the sidebar is shown.
const RESCAN_EVERY: Duration = Duration::from_secs(10);

pub struct ScratchpadFactory;

impl ToolFactory for ScratchpadFactory {
    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }
    fn create(&self, services: &Services, restore: Option<serde_json::Value>) -> Box<dyn Tool> {
        let mut state: State = restore
            .and_then(|v| serde_json::from_value(v).ok())
            .unwrap_or_default();
        // A saved note is read back from its file - wherever it now sits -
        // and the layout only carries the draft of a note never saved.
        let mut path = None;
        if let Some(id) = state.id.clone() {
            match find_note(&notes_dir(services), &id)
                .and_then(|p| std::fs::read_to_string(&p).ok().map(|t| (p, t)))
            {
                Some((p, text)) => {
                    state.text = text;
                    path = Some(p);
                }
                None => state.id = None,
            }
        }
        Box::new(Scratchpad::new(services, state, path))
    }
    /// Every note.
    fn saved_items(&self, s: &Services) -> Option<SavedReader> {
        let dir = notes_dir(s);
        let (untitled, tool) = (s.t("scratchpad-untitled"), s.t(DESCRIPTOR.title_key));
        Some(Box::new(move || {
            list_notes(&dir)
                .iter()
                .map(|n| SavedItem {
                    title: if n.title.is_empty() {
                        untitled.clone()
                    } else {
                        n.title.clone()
                    },
                    subtitle: if n.folder.is_empty() {
                        tool.clone()
                    } else {
                        format!("{tool} / {}", n.folder.replace('/', " / "))
                    },
                    icon: hs_ui::icons::ph::NOTE,
                    like: "note.md",
                    request: OpenRequest::File {
                        uri: note_item(&n.id),
                        line: None,
                    },
                })
                .collect()
        }))
    }
}

impl Scratchpad {
    /// A tab on `state`, read from `path` when the note was found.
    fn new(services: &Services, state: State, path: Option<PathBuf>) -> Self {
        Self {
            saved: state.text.clone(),
            state,
            created: None,
            modified: None,
            stamped: None,
            home_title: None,
            notes: Vec::new(),
            // From the file, not empty: a background tab never draws the
            // sidebar, which is where the rescan lives, and the strip
            // asks every tab whether its note is pinned (CR-0041).
            pins: load_pins(&notes_dir(services)),
            folder_form: None,
            folder_focus: false,
            order: Vec::new(),
            folders: Vec::new(),
            orders: Default::default(),
            collapsed: Default::default(),
            path,
            untitled: services.t("scratchpad-untitled"),
            renaming: None,
            rename_focus: false,
            confirm_delete_folder: None,
            assistant: hs_ui::ai_assistant::AssistantPanel::default(),
            runbook: Default::default(),
            insert_pending: None,
            scanned: None,
            scanning: None,
            scan_seen: false,
            filter: String::new(),
            last_edit: None,
            confirm_delete: None,
            gone: Default::default(),
            material: services
                .settings
                .read()
                .appearance
                .material_icons("scratchpad"),
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
enum View {
    Edit,
    #[default]
    Split,
    Preview,
}

#[derive(Default, Serialize, Deserialize, Clone)]
#[serde(default)]
struct State {
    /// The note's file id; `None` for a note that was never saved.
    id: Option<String>,
    text: String,
    view: View,
    environment: Option<String>,
}

/// A note as listed in the sidebar.
#[derive(Clone)]
struct NoteMeta {
    id: String,
    title: String,
    modified: SystemTime,
    pinned: bool,
    /// The folder the note sits in, relative to `notes/` with `/` between
    /// levels; empty at the top level.
    folder: String,
}

pub struct Scratchpad {
    state: State,
    /// When this note's file was created and last written, for the
    /// header band. Re-read on a timer: `header()` runs every frame and
    /// has no business touching the disk that often.
    created: Option<std::time::SystemTime>,
    modified: Option<std::time::SystemTime>,
    stamped: Option<(String, std::time::Instant)>,
    /// Set when this tab is the activity's home tab: its name, which is the
    /// activity's rather than a note's. Owner's report, 2026-10-17.
    home_title: Option<String>,
    saved: String,
    notes: Vec<NoteMeta>,
    pins: Vec<String>,
    /// The header's Add Folder form, with what has been typed so far;
    /// `None` while the buttons show (CR-0030).
    folder_form: Option<String>,
    /// Focus the form's field on the frame it opens.
    folder_focus: bool,
    /// Saved order of unpinned notes; ids missing here sort newest first.
    order: Vec<String>,
    /// Every folder under `notes/`, as paths relative to it, sorted.
    folders: Vec<String>,
    /// Each level's saved order, by folder path (empty for the top level),
    /// read on every rescan rather than on every frame.
    orders: std::collections::HashMap<String, Vec<String>>,
    /// Folders the user collapsed (`notes/collapsed.json`).
    collapsed: std::collections::HashSet<String>,
    /// Where this tab's note was last found. Only a hint for the header's
    /// timestamps: a save looks the note up again, because another tab may
    /// have moved it into a folder in the meantime.
    path: Option<PathBuf>,
    /// "Untitled" in the user's language, for the note rows.
    untitled: String,
    /// The folder being renamed and the name typed so far.
    renaming: Option<(String, String)>,
    /// Put the cursor in the rename field on the next frame, once.
    rename_focus: bool,
    confirm_delete_folder: Option<String>,
    assistant: hs_ui::ai_assistant::AssistantPanel,
    /// The note's steps and what they last came to (docs §7).
    runbook: super::scratchpad_runbook::Runbook,
    /// Text to put into the note at the cursor on the next frame.
    insert_pending: Option<String>,
    scanned: Option<Instant>,
    /// The walk under way. A new one replaces it, so the answer that is
    /// applied is always the one asked for last - after every write this
    /// tab made before asking.
    scanning: Option<hs_core::runtime::Offload<Scan>>,
    /// Whether any walk has been applied yet: until one has, an empty
    /// list means "not read yet", not "no notes".
    scan_seen: bool,
    filter: String,
    last_edit: Option<Instant>,
    confirm_delete: Option<String>,
    /// Whether this activity draws Material item icons, so the header
    /// band wears the same note picture as the tab; `header()` is handed
    /// no services, so it is read in `ui()`.
    material: bool,
    /// Files the notes' links name that the last walk did not find.
    gone: std::collections::HashSet<String>,
}

pub(super) fn notes_dir(s: &Services) -> PathBuf {
    s.workspace.read().root().join("notes")
}

/// The saved-item key of the tab showing note `id` (BUG-0139).
fn note_item(id: &str) -> String {
    format!("note://{id}")
}

fn note_path(dir: &Path, id: &str) -> PathBuf {
    dir.join(format!("{id}.md"))
}

/// The first heading, or the first non-empty line, trimmed to 60 chars.
fn title_of(text: &str) -> Option<String> {
    text.lines()
        .map(|l| l.trim().trim_start_matches('#').trim())
        .find(|l| !l.is_empty())
        .map(|l| l.chars().take(60).collect())
}

/// Read the notes folder and every folder under it: id, title (from the
/// first lines), mtime and folder, newest first. Only the first 4 KB of
/// each file is read for the title.
fn list_notes(dir: &Path) -> Vec<NoteMeta> {
    let mut out = Vec::new();
    collect_notes(dir, "", &mut out);
    out.sort_by_key(|a| std::cmp::Reverse(a.modified));
    out
}

fn collect_notes(dir: &Path, folder: &str, out: &mut Vec<NoteMeta>) {
    use std::io::Read;
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for e in entries.flatten() {
        let path = e.path();
        if path.is_dir() {
            if let Some(name) = folder_of_dir(&path) {
                collect_notes(&path, &join_folder(folder, &name), out);
            }
            continue;
        }
        if path.extension().and_then(|x| x.to_str()) != Some("md") {
            continue;
        }
        let Some(id) = path.file_stem().and_then(|x| x.to_str()) else {
            continue;
        };
        let modified = e
            .metadata()
            .and_then(|m| m.modified())
            .unwrap_or(SystemTime::UNIX_EPOCH);
        let mut head = Vec::with_capacity(4096);
        if let Ok(f) = std::fs::File::open(&path) {
            let _ = f.take(4096).read_to_end(&mut head);
        }
        let title = title_of(&String::from_utf8_lossy(&head)).unwrap_or_default();
        out.push(NoteMeta {
            id: id.to_string(),
            title,
            modified,
            pinned: false,
            folder: folder.to_string(),
        });
    }
}

/// Every note's id and title, newest first, for the Notes menu.
pub(super) fn titles(dir: &Path, untitled: &str) -> Vec<(String, String)> {
    list_notes(dir)
        .into_iter()
        .map(|n| {
            let title = if n.title.is_empty() {
                untitled.to_string()
            } else {
                n.title
            };
            (n.id, title)
        })
        .collect()
}

/// What a walk of the notes folder finds: everything the sidebar and the
/// dashboard are drawn from.
struct Scan {
    pins: Vec<String>,
    order: Vec<String>,
    folders: Vec<String>,
    orders: std::collections::HashMap<String, Vec<String>>,
    collapsed: std::collections::HashSet<String>,
    notes: Vec<NoteMeta>,
    /// Files the notes' links name that are gone (FEAT-0242).
    gone: std::collections::HashSet<String>,
}

/// Walk `dir`: every folder, every note's first 4 KB for its title, and
/// the small files that hold the pins, the orders and the collapsed
/// folders. This is the disk work of a rescan and runs on the blocking
/// pool (BUG-0090).
fn scan(dir: &Path) -> Scan {
    let pins = load_pins(dir);
    let order = load_order(dir);
    let folders = list_folders(dir);
    let orders = std::iter::once(String::new())
        .chain(folders.iter().cloned())
        .map(|f| {
            let order = load_order(&folder_dir(dir, &f));
            (f, order)
        })
        .collect();
    let collapsed = load_collapsed(dir);
    let notes = order_notes(list_notes(dir), &pins, &order);
    let gone = dir
        .parent()
        .map(|root| note_links::gone(root, &note_links::read(dir)))
        .unwrap_or_default();
    Scan {
        pins,
        order,
        folders,
        orders,
        collapsed,
        notes,
        gone,
    }
}

/// Every folder under `dir`, as paths relative to it, sorted.
fn list_folders(dir: &Path) -> Vec<String> {
    fn walk(dir: &Path, folder: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let path = e.path();
            if path.is_dir()
                && let Some(name) = folder_of_dir(&path)
            {
                let here = join_folder(folder, &name);
                walk(&path, &here, out);
                out.push(here);
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, "", &mut out);
    out.sort_by_key(|f| f.to_lowercase());
    out
}

/// A directory's name, when it is a folder of notes. A dot-directory is the
/// app's or someone else's housekeeping, not a folder the user made.
fn folder_of_dir(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    (!name.starts_with('.')).then(|| name.to_string())
}

/// `parent/name`, or just `name` at the top level.
fn join_folder(parent: &str, name: &str) -> String {
    if parent.is_empty() {
        name.to_string()
    } else {
        format!("{parent}/{name}")
    }
}

/// The folder a folder sits in; empty for one at the top level.
fn parent_of(folder: &str) -> &str {
    folder.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

/// The last part of a folder path, which is what the sidebar shows.
fn leaf_of(folder: &str) -> &str {
    folder.rsplit_once('/').map(|(_, n)| n).unwrap_or(folder)
}

/// Whether `inner` is `outer` or anywhere inside it. Compared without
/// regard to case, as the file system compares them.
fn is_within(outer: &str, inner: &str) -> bool {
    let (o, i) = (outer.to_lowercase(), inner.to_lowercase());
    i == o || i.starts_with(&format!("{o}/"))
}

/// The directory a folder path names under `root`.
fn folder_dir(root: &Path, folder: &str) -> PathBuf {
    folder
        .split('/')
        .filter(|p| !p.is_empty())
        .fold(root.to_path_buf(), |d, p| d.join(p))
}

/// Where note `id` lives now: at the top level, or in whichever folder it
/// has been moved to. Ids are unique across the whole tree.
fn find_note(root: &Path, id: &str) -> Option<PathBuf> {
    let top = note_path(root, id);
    if top.is_file() {
        return Some(top);
    }
    list_folders(root)
        .iter()
        .map(|f| note_path(&folder_dir(root, f), id))
        .find(|p| p.is_file())
}

/// Whether `path` is still note `id`'s file: named for it and there. A
/// note moved by another tab is renamed away from the remembered path, so
/// this is false and the folders are searched; otherwise a save needs one
/// look at the disk, not a walk of every folder (BUG-0090).
fn is_note_file(path: &Path, id: &str) -> bool {
    path.file_stem().and_then(|s| s.to_str()) == Some(id) && path.is_file()
}

/// A name a folder can have on every platform: no separators or other
/// characters a file name refuses, not `.` or `..`, and no trailing dot or
/// space - Windows strips those, so `Work.` would land on top of `Work`.
fn folder_name(wanted: &str) -> Option<String> {
    // Checked first: `safe_name` turns an empty name into "download".
    if wanted.trim().is_empty() {
        return None;
    }
    let cleaned = hs_core::download::safe_name(wanted);
    // Trimming trailing dots also disposes of `.` and `..`.
    let cleaned = cleaned.trim_end_matches(['.', ' ']).trim().to_string();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// A deleted note, kept in memory while its toast offers Undo
/// (FEAT-0262). Kept for the process, not by a tab: the tab that
/// deleted the note may have been showing it, and closed with it.
struct HeldNote {
    id: String,
    at: Instant,
    path: PathBuf,
    text: Vec<u8>,
    modified: Option<SystemTime>,
    /// Its place among the pinned notes, if it was one.
    pin: Option<usize>,
    links: Vec<note_links::Link>,
}

static HELD_NOTES: std::sync::Mutex<Vec<HeldNote>> = std::sync::Mutex::new(Vec::new());

/// How long a deleted note is kept: its toast's time and a little more,
/// for an Undo clicked as the toast goes.
const HELD_FOR: Duration = Duration::from_secs(15);

fn hold_note(note: HeldNote) {
    let mut held = HELD_NOTES.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|h| h.at.elapsed() < HELD_FOR);
    held.push(note);
}

fn take_held_note(id: &str) -> Option<HeldNote> {
    let mut held = HELD_NOTES.lock().unwrap_or_else(|e| e.into_inner());
    held.retain(|h| h.at.elapsed() < HELD_FOR);
    let at = held.iter().position(|h| h.id == id)?;
    Some(held.remove(at))
}

/// Write a held note back where it was. A file that has appeared there
/// meanwhile is left alone.
fn restore_note(held: &HeldNote) -> std::io::Result<()> {
    if held.path.exists() {
        return Err(std::io::Error::new(
            std::io::ErrorKind::AlreadyExists,
            held.path.display().to_string(),
        ));
    }
    if let Some(parent) = held.path.parent() {
        std::fs::create_dir_all(parent)?;
    }
    std::fs::write(&held.path, &held.text)?;
    if let Some(at) = held.modified {
        std::fs::File::options()
            .write(true)
            .open(&held.path)?
            .set_modified(at)?;
    }
    Ok(())
}

/// Saved order of the unpinned notes, in `notes/order.json`.
fn load_order(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("order.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_order(dir: &Path, order: &[String]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join("order.json"),
        serde_json::to_string_pretty(order).unwrap_or_default(),
    )
}

/// Broadcast when the pin list changes, so the other note tabs reload
/// it rather than waiting for their next rescan (CR-0041).
const PINS_TOPIC: &str = "scratchpad.pins";

/// Ids of the notes pinned to the top, in `notes/pins.json`.
fn load_pins(dir: &Path) -> Vec<String> {
    std::fs::read_to_string(dir.join("pins.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_pins(dir: &Path, pins: &[String]) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join("pins.json"),
        serde_json::to_string_pretty(pins).unwrap_or_default(),
    )
}

/// Pinned notes first (in pin order), then the rest newest first.
fn order_notes(mut notes: Vec<NoteMeta>, pins: &[String], order: &[String]) -> Vec<NoteMeta> {
    for n in &mut notes {
        n.pinned = pins.contains(&n.id);
    }
    let rank = |n: &NoteMeta| pins.iter().position(|p| *p == n.id).unwrap_or(usize::MAX);
    notes.sort_by(|a, b| match (a.pinned, b.pinned) {
        (true, true) => rank(a).cmp(&rank(b)),
        (true, false) => std::cmp::Ordering::Less,
        (false, true) => std::cmp::Ordering::Greater,
        (false, false) => {
            let rank = |n: &NoteMeta| {
                order
                    .iter()
                    .position(|id| id == &n.id)
                    .unwrap_or(usize::MAX)
            };
            match (rank(a) == usize::MAX, rank(b) == usize::MAX) {
                (true, true) => b.modified.cmp(&a.modified),
                (true, false) => std::cmp::Ordering::Less,
                (false, true) => std::cmp::Ordering::Greater,
                _ => rank(a).cmp(&rank(b)),
            }
        }
    });
    notes
}

/// One row of a level of the tree.
#[derive(Clone)]
enum Entry {
    Folder(String),
    Note(NoteMeta),
}

impl Entry {
    /// How the row is named in its level's `order.json`: a note by its id,
    /// a folder by `/` and its name. A slash can appear in neither a
    /// folder's name nor a note's id, so the two can never be confused, and
    /// an `order.json` written before folders existed - ids only - still
    /// reads correctly.
    fn key(&self) -> String {
        match self {
            Entry::Folder(f) => format!("/{}", leaf_of(f)),
            Entry::Note(n) => n.id.clone(),
        }
    }
}

/// The rows of one level: its folders and its unpinned notes, in the
/// level's saved order. Rows the order does not mention come first -
/// folders by name, then notes newest first - which is where a new note
/// has always appeared. Pinned notes are not in any level: they sit in
/// their own group at the top.
fn level_entries(
    folder: &str,
    notes: &[NoteMeta],
    folders: &[String],
    order: &[String],
) -> Vec<Entry> {
    use std::cmp::Ordering;
    let mut entries: Vec<Entry> = folders
        .iter()
        .filter(|f| parent_of(f) == folder)
        .map(|f| Entry::Folder(f.clone()))
        .chain(
            notes
                .iter()
                .filter(|n| !n.pinned && n.folder == folder)
                .map(|n| Entry::Note(n.clone())),
        )
        .collect();
    let rank = |e: &Entry| order.iter().position(|k| *k == e.key());
    entries.sort_by(|a, b| match (rank(a), rank(b)) {
        (Some(x), Some(y)) => x.cmp(&y),
        (None, Some(_)) => Ordering::Less,
        (Some(_), None) => Ordering::Greater,
        (None, None) => match (a, b) {
            (Entry::Folder(x), Entry::Folder(y)) => x.to_lowercase().cmp(&y.to_lowercase()),
            (Entry::Folder(_), Entry::Note(_)) => Ordering::Less,
            (Entry::Note(_), Entry::Folder(_)) => Ordering::Greater,
            (Entry::Note(x), Entry::Note(y)) => y.modified.cmp(&x.modified),
        },
    });
    entries
}

/// Folders the user collapsed, in `notes/collapsed.json`.
fn load_collapsed(dir: &Path) -> std::collections::HashSet<String> {
    std::fs::read_to_string(dir.join("collapsed.json"))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

fn save_collapsed(dir: &Path, set: &std::collections::HashSet<String>) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    let mut list: Vec<&String> = set.iter().collect();
    list.sort();
    std::fs::write(
        dir.join("collapsed.json"),
        serde_json::to_string_pretty(&list).unwrap_or_default(),
    )
}

/// The names already used in a directory - folders and files alike, since
/// a folder cannot take a name a file in the same place already has.
fn names_in(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .map(|it| {
            it.flatten()
                .filter_map(|e| e.file_name().to_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default()
}

fn invalid(message: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidInput, message.to_string())
}

/// Make a folder inside `parent`, called `wanted`, or `wanted 001` and so
/// on when that name is taken. Returns the new folder's path.
fn create_folder(root: &Path, parent: &str, wanted: &str) -> std::io::Result<String> {
    let name = folder_name(wanted).ok_or_else(|| invalid("a folder needs a name"))?;
    let here = folder_dir(root, parent);
    std::fs::create_dir_all(&here)?;
    let taken = names_in(&here);
    let name = hs_core::storage::unique_name(&name, taken.iter().map(String::as_str));
    std::fs::create_dir(here.join(&name))?;
    Ok(join_folder(parent, &name))
}

/// Rename a folder where it stands. Returns its new path; a name another
/// folder already has gets the usual ` 001` suffix.
fn rename_folder(root: &Path, folder: &str, wanted: &str) -> std::io::Result<String> {
    let name = folder_name(wanted).ok_or_else(|| invalid("a folder needs a name"))?;
    let own = leaf_of(folder);
    if name == own {
        return Ok(folder.to_string());
    }
    let parent = parent_of(folder);
    let here = folder_dir(root, parent);
    // The folder's own name is not a clash: renaming `work` to `Work` is a
    // change of case, not a collision with itself.
    let taken: Vec<String> = names_in(&here)
        .into_iter()
        .filter(|n| !n.eq_ignore_ascii_case(own))
        .collect();
    let name = hs_core::storage::unique_name(&name, taken.iter().map(String::as_str));
    std::fs::rename(folder_dir(root, folder), here.join(&name))?;
    Ok(join_folder(parent, &name))
}

/// Move a note into `folder` (empty for the top level). Notes are named by
/// id, so a move can never land on another note.
fn move_note(root: &Path, id: &str, folder: &str) -> std::io::Result<()> {
    let from = find_note(root, id).ok_or_else(|| {
        std::io::Error::new(std::io::ErrorKind::NotFound, "the note is no longer there")
    })?;
    let to_dir = folder_dir(root, folder);
    std::fs::create_dir_all(&to_dir)?;
    let to = note_path(&to_dir, id);
    if from != to {
        std::fs::rename(&from, &to)?;
    }
    Ok(())
}

/// Move a folder, with everything in it, into `into` (empty for the top
/// level). Returns its new path. It keeps its name unless the destination
/// already has one, when it gets the usual ` 001` suffix.
fn move_folder(root: &Path, folder: &str, into: &str) -> std::io::Result<String> {
    if is_within(folder, into) {
        return Err(invalid("a folder cannot go inside itself"));
    }
    if parent_of(folder) == into {
        return Ok(folder.to_string());
    }
    let dest = folder_dir(root, into);
    std::fs::create_dir_all(&dest)?;
    let taken = names_in(&dest);
    let name = hs_core::storage::unique_name(leaf_of(folder), taken.iter().map(String::as_str));
    std::fs::rename(folder_dir(root, folder), dest.join(&name))?;
    Ok(join_folder(into, &name))
}

/// The same set with every path at or under `old` moved to `new`, after a
/// folder was renamed or moved, so what was collapsed stays collapsed.
fn remap_folders(
    set: &std::collections::HashSet<String>,
    old: &str,
    new: &str,
) -> std::collections::HashSet<String> {
    set.iter()
        .map(|f| {
            if is_within(old, f) {
                format!("{new}{}", &f[old.len()..])
            } else {
                f.clone()
            }
        })
        .collect()
}

fn when(t: SystemTime) -> String {
    let dt: chrono::DateTime<chrono::Local> = t.into();
    let now = chrono::Local::now();
    if dt.date_naive() == now.date_naive() {
        dt.format("%H:%M").to_string()
    } else {
        dt.format("%Y-%m-%d").to_string()
    }
}

/// Something the sidebar asked for while it was being drawn. Collected and
/// carried out afterwards, because the tree is drawn by a recursive function
/// that only reads the tool.
enum SideAct {
    Open(String),
    TogglePin(String),
    ConfirmNote(String),
    ConfirmFolder(String),
    /// Flip whether a folder is collapsed.
    Collapse(String),
    /// Make a folder inside this one (empty for the top level).
    NewFolder(String),
    Rename(String),
    /// Row `index` of level `from` was dropped at boundary `to` of `into`.
    Drop {
        from: String,
        index: usize,
        into: String,
        to: usize,
    },
}

/// What drawing the tree needs to read.
struct Tree<'a> {
    notes: &'a [NoteMeta],
    folders: &'a [String],
    orders: &'a std::collections::HashMap<String, Vec<String>>,
    collapsed: &'a std::collections::HashSet<String>,
    selected: Option<&'a str>,
    untitled: &'a str,
    theme: &'a Theme,
    s: &'a Services,
    /// Whether this activity draws the Material item icons (FEAT-0084).
    /// Read once a frame rather than per row: every row would otherwise
    /// take the settings lock.
    material: bool,
}

impl Tree<'_> {
    fn title_of<'n>(&'n self, n: &'n NoteMeta) -> &'n str {
        if n.title.is_empty() {
            self.untitled
        } else {
            &n.title
        }
    }
}

/// Where a note is, for a row shown outside its folder (a pinned note, a
/// search hit): the folder's path, or the time for a note at the top level.
fn note_place(n: &NoteMeta) -> String {
    if n.folder.is_empty() {
        when(n.modified)
    } else {
        n.folder.replace('/', " / ")
    }
}

/// A note's right-click menu and click, the same wherever its row is drawn.
fn note_actions(r: &egui::Response, t: &Tree, n: &NoteMeta, acts: &mut Vec<SideAct>) {
    if r.clicked() && t.selected != Some(n.id.as_str()) {
        acts.push(SideAct::Open(n.id.clone()));
    }
    r.context_menu(|ui| {
        let (icon, key) = if n.pinned {
            (ph::PUSH_PIN_SLASH, "scratchpad-unpin")
        } else {
            (ph::PUSH_PIN, "scratchpad-pin")
        };
        if ui.button(format!("{icon} {}", t.s.t(key))).clicked() {
            acts.push(SideAct::TogglePin(n.id.clone()));
            ui.close();
        }
        if ui
            .button(format!("{} {}", hs_ui::icons::TRASH, t.s.t("delete")))
            .clicked()
        {
            acts.push(SideAct::ConfirmNote(n.id.clone()));
            ui.close();
        }
    });
}

/// A note row with no grip: a pinned note, or a search hit. The slot a grip
/// takes on a draggable row is kept, so every row lines up, and a pinned
/// note shows its pin there - a state, not a replacement for the icon.
fn plain_note_row(ui: &mut egui::Ui, t: &Tree, n: &NoteMeta, acts: &mut Vec<SideAct>) {
    let selected = t.selected == Some(n.id.as_str());
    let place = note_place(n);
    let r = ui
        .horizontal(|ui| {
            let (slot, _) = ui.allocate_exact_size(
                egui::vec2(hs_ui::reorder::GRIP_WIDTH, 22.0),
                egui::Sense::hover(),
            );
            let icon = hs_ui::fileicons::item_icon(t.material, "note", ph::NOTE);
            let r = form::list_row_icon(ui, t.theme, selected, &icon, t.title_of(n), Some(&place));
            if n.pinned {
                let body = ui.min_rect();
                ui.painter().text(
                    egui::pos2(slot.center().x, body.center().y),
                    egui::Align2::CENTER_CENTER,
                    ph::PUSH_PIN,
                    // A step bigger than it was (CR-0103), still inside
                    // the grip's slot.
                    egui::FontId::proportional(13.0),
                    // The same mark the tab wears, in the colour chosen
                    // in Settings -> Appearance -> Scratchpad (CR-0041).
                    t.theme.pin,
                );
            }
            r
        })
        .inner;
    note_actions(&r, t, n, acts);
}

/// A note row draws its glyph at 20 px (`form::list_row`); a folder's is a
/// little bigger, so a folder reads as the container at a glance
/// (FEAT-0076).
const FOLDER_GLYPH: f32 = 22.0;

/// One folder header row: the Material folder icon when this activity has
/// them on, else the enlarged glyph of FEAT-0076, then the folder's name.
/// Drawn by hand because the row lives inside `CollapsingState::show_header`
/// (FEAT-0084).
fn folder_header_row(ui: &mut egui::Ui, t: &Tree, name: &str) {
    ui.spacing_mut().item_spacing.x = 6.0;
    match hs_ui::fileicons::folder_icon(t.material, name, ph::FOLDER) {
        hs_ui::tree::TreeIcon::Image(src) => {
            ui.add(egui::Image::new(src).fit_to_exact_size(egui::Vec2::splat(FOLDER_GLYPH)));
            ui.label(name);
        }
        hs_ui::tree::TreeIcon::Glyph(_) => {
            let body = egui::TextStyle::Body.resolve(ui.style());
            let colour = ui.visuals().text_color();
            ui.label(folder_header(name, body, colour));
        }
    }
}

/// A folder header: the glyph at [`FOLDER_GLYPH`], the name in `body`.
fn folder_header(name: &str, body: egui::FontId, colour: egui::Color32) -> egui::text::LayoutJob {
    let mut job = egui::text::LayoutJob::default();
    job.append(
        ph::FOLDER,
        0.0,
        egui::TextFormat {
            font_id: egui::FontId::proportional(FOLDER_GLYPH),
            color: colour,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    job.append(
        name,
        6.0,
        egui::TextFormat {
            font_id: body,
            color: colour,
            valign: egui::Align::Center,
            ..Default::default()
        },
    );
    job
}

/// The dashboard's figures, in the order they are shown: folders before
/// notes (FEAT-0076), then the open tabs.
fn dashboard_figures(
    folders: usize,
    notes: usize,
    tabs: usize,
) -> [(&'static str, usize, &'static str); 3] {
    [
        (ph::FOLDER, folders, "dash-folders"),
        (ph::NOTE, notes, "dash-notes"),
        (ph::COLUMNS, tabs, "dash-open-tabs"),
    ]
}

/// One level of the tree: its folders and unpinned notes in their saved
/// order, each draggable. A folder is a collapsing header with its own level
/// inside; a row can be dropped between two others - in this level or
/// another - or onto a folder's header to go into it. The same shape as the
/// Browser's favourites (`tool-browser::side`), so the gesture is one the
/// app already teaches.
fn draw_level(ui: &mut egui::Ui, t: &Tree, folder: &str, acts: &mut Vec<SideAct>) {
    use hs_ui::reorder::{Move, Reorder};
    let order = t.orders.get(folder).map(Vec::as_slice).unwrap_or(&[]);
    let entries = level_entries(folder, t.notes, t.folders, order);
    let mut reorder = Reorder::scoped(("scratchpad-level", folder.to_string()), folder);
    for (index, entry) in entries.iter().enumerate() {
        match entry {
            Entry::Folder(f) => {
                // `CollapsingHeader` draws its title as one `LayoutJob`,
                // which cannot hold a picture, so the header is built from
                // `CollapsingState` instead: `show_header` lets the row be
                // drawn by hand (the Material folder icon, or the enlarged
                // glyph of FEAT-0076 when Material icons are off) and
                // `body` hands back the same full-width header response the
                // click, the drop target and the context menu below used to
                // get from `CollapsingHeader` (FEAT-0084).
                let header_id = ui.make_persistent_id(("scratchpad-folder", f));
                let open_now = !t.collapsed.contains(f);
                // The grip sits on the folder's own line, not beside its
                // open children (owner, 2026-11-07).
                let head_h = (ui.text_style_height(&egui::TextStyle::Body)
                    + 2.0 * ui.spacing().button_padding.y)
                    .max(FOLDER_GLYPH);
                let r = reorder.group_row(ui, index, head_h, |ui| {
                    // `ui.vertical` is required, not tidiness:
                    // `CollapsingState::body` indents, and
                    // `Ui::indent` asserts the layout is vertical.
                    // `Reorder::row` runs this closure inside a
                    // `ui.horizontal`, so calling `body` on that `ui`
                    // panics the UI thread - which reads as a frozen
                    // window at near-zero CPU rather than a crash
                    // (BUG-0040). `CollapsingHeader` never tripped it
                    // because it makes its own vertical child.
                    ui.vertical(|ui| {
                        let state =
                            egui::collapsing_header::CollapsingState::load_with_default_open(
                                ui.ctx(),
                                header_id,
                                open_now,
                            );
                        // The header row is the folder picture's height
                        // before it opens, so the caret, picture and name
                        // share one middle line; the body gets the usual
                        // height back (owner, 2026-11-07).
                        let row_h = (ui.text_style_height(&egui::TextStyle::Body)
                            + 2.0 * ui.spacing().button_padding.y)
                            .max(FOLDER_GLYPH);
                        let saved_h = ui.spacing().interact_size.y;
                        ui.spacing_mut().interact_size.y = row_h;
                        let (_, header, _) = state
                            .show_header(ui, |ui| folder_header_row(ui, t, leaf_of(f)))
                            .body(|ui| {
                                ui.spacing_mut().interact_size.y = saved_h;
                                draw_level(ui, t, f, acts)
                            });
                        ui.spacing_mut().interact_size.y = saved_h;
                        // The header's own response is its layout's, which
                        // only hovers: the row is given a click of its own,
                        // over the picture and the name, or neither a click
                        // nor a right-click reaches it (BUG-0118).
                        ui.interact(
                            header.response.rect,
                            header_id.with("row"),
                            egui::Sense::click(),
                        )
                    })
                    .inner
                });
                if r.clicked() {
                    // The caret toggles itself; a click on the rest of the
                    // row has to say so, as `CollapsingHeader` used to.
                    if let Some(mut st) =
                        egui::collapsing_header::CollapsingState::load(ui.ctx(), header_id)
                    {
                        st.toggle(ui);
                        st.store(ui.ctx());
                    }
                    acts.push(SideAct::Collapse(f.clone()));
                }
                // A folder takes a drop of its own, so a collapsed or empty
                // one can still be where a note goes.
                let rect = r.rect;
                if hs_ui::reorder::dragged_scope(ui.ctx()).is_some() {
                    if ui
                        .input(|i| i.pointer.interact_pos())
                        .is_some_and(|p| rect.contains(p))
                    {
                        reorder.suppress_target();
                    }
                    if let Some(d) = hs_ui::reorder::drop_onto(ui, rect, t.theme.accent) {
                        acts.push(SideAct::Drop {
                            from: d.scope,
                            index: d.index,
                            into: f.clone(),
                            to: usize::MAX,
                        });
                    }
                }
                r.context_menu(|ui| {
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::FOLDER_PLUS,
                            t.s.t("scratchpad-new-folder")
                        ))
                        .clicked()
                    {
                        acts.push(SideAct::NewFolder(f.clone()));
                        ui.close();
                    }
                    if ui
                        .button(format!(
                            "{} {}",
                            ph::PENCIL_SIMPLE,
                            t.s.t("scratchpad-rename")
                        ))
                        .clicked()
                    {
                        acts.push(SideAct::Rename(f.clone()));
                        ui.close();
                    }
                    ui.separator();
                    if ui
                        .button(format!("{} {}", hs_ui::icons::TRASH, t.s.t("delete")))
                        .clicked()
                    {
                        acts.push(SideAct::ConfirmFolder(f.clone()));
                        ui.close();
                    }
                });
            }
            Entry::Note(n) => {
                let selected = t.selected == Some(n.id.as_str());
                let sub = when(n.modified);
                let r = reorder.row(ui, index, |ui| {
                    let icon = hs_ui::fileicons::item_icon(t.material, "note", ph::NOTE);
                    form::list_row_icon(ui, t.theme, selected, &icon, t.title_of(n), Some(&sub))
                });
                note_actions(&r, t, n, acts);
            }
        }
    }
    if let Some(mv) = reorder.finish_move(ui, t.theme.accent) {
        let (from, index, to) = match mv {
            Move::Within { from, to } => (folder.to_string(), from, to),
            Move::From { scope, from, to } => (scope, from, to),
        };
        acts.push(SideAct::Drop {
            from,
            index,
            into: folder.to_string(),
            to,
        });
    }
}

impl Scratchpad {
    /// The home tab: what this activity has open, with the last picture of
    /// each pane. Owner's requirement, 2026-10-17.
    /// The activity's home page: a band, the figures, and then one
    /// section per thing a reader might want to do here - start a note,
    /// open a saved one, or go back to a note already open (owner's
    /// requirement, 2026-10-27).
    fn dashboard(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = hs_ui::theme::Theme::from_settings(&s.settings.read().appearance);
        // The dashboard is the one surface that shows the whole list, so
        // it has to be looking at a current one.
        self.apply_scan();
        if self.scanned.is_none_or(|t| t.elapsed() > RESCAN_EVERY) {
            self.rescan(s);
        }
        let notes = self.notes.clone();
        // An empty list before the first walk is "not read yet".
        let read_yet = self.scan_seen;
        let tabs = s.open_tabs.of("scratchpad");
        let labels = hs_ui::dashboard::DashboardLabels {
            open_heading: &s.t("dash-open"),
            nothing_open: &s.t("dash-nothing-open"),
            no_preview: &s.t("dash-no-preview"),
        };
        let untitled = s.t("scratchpad-untitled");
        let material = s.settings.read().appearance.material_icons("scratchpad");
        let mut new_note = false;
        let mut open: Option<String> = None;
        let mut focus: Option<u64> = None;
        egui::ScrollArea::vertical()
            .id_salt("scratchpad-dashboard")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                hs_ui::dashboard::head(
                    ui,
                    &theme,
                    ph::NOTE_PENCIL,
                    &s.t("tool-scratchpad"),
                    &s.t("scratchpad-dashboard-sub"),
                );
                hs_ui::dashboard::rule(ui, &theme);

                let figures = dashboard_figures(self.folders.len(), notes.len(), tabs.len());
                let values: Vec<String> = figures.iter().map(|f| f.1.to_string()).collect();
                let stat_labels: Vec<String> = figures.iter().map(|f| s.t(f.2)).collect();
                // Material icons on: folders and notes wear the pictures
                // their sidebar rows do, the open tabs a window's (CR-0106).
                let pictures = [
                    material.then(|| hs_ui::fileicons::for_folder("")),
                    hs_ui::dashboard::picture(material, "note"),
                    hs_ui::dashboard::picture(material, "tabs"),
                ];
                let stats: Vec<hs_ui::dashboard::Stat> = figures
                    .iter()
                    .zip(values.iter().zip(&stat_labels))
                    .zip(pictures)
                    .map(|((f, (value, label)), picture)| hs_ui::dashboard::Stat {
                        icon: f.0,
                        value,
                        label,
                        picture,
                    })
                    .collect();
                hs_ui::dashboard::stats(ui, &theme, &stats);
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("dash-start-here"));
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    if ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(format!(
                                    "{} {}",
                                    ph::PLUS,
                                    s.t("scratchpad-new")
                                ))
                                .size(14.0)
                                .color(egui::Color32::WHITE),
                            )
                            .min_size(egui::vec2(170.0, 32.0))
                            .fill(theme.accent),
                        )
                        .tip(s.t("scratchpad-new-tip"))
                        .clicked()
                    {
                        new_note = true;
                    }
                });
                hs_ui::dashboard::rule(ui, &theme);

                hs_ui::dashboard::section(ui, &theme, &s.t("dash-saved-notes"));
                if notes.is_empty() {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let key = if read_yet {
                            "scratchpad-empty"
                        } else {
                            "scratchpad-reading"
                        };
                        form::hint(ui, &theme, &s.t(key));
                    });
                } else {
                    // A grid of equal buttons rather than a column of
                    // rows: the names are short and a single column
                    // would leave most of a wide pane empty.
                    const BUTTON: f32 = 230.0;
                    let spacing = ui.spacing().item_spacing.x;
                    let avail = (ui.available_width() - 32.0).max(BUTTON);
                    let columns =
                        (((avail + spacing) / (BUTTON + spacing)).floor() as usize).max(1);
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        egui::Grid::new("scratchpad-saved-notes")
                            .num_columns(columns)
                            .spacing([spacing, spacing])
                            .show(ui, |ui| {
                                for (i, n) in notes.iter().enumerate() {
                                    let title = if n.title.is_empty() {
                                        untitled.as_str()
                                    } else {
                                        n.title.as_str()
                                    };
                                    let icon = if n.pinned { ph::PUSH_PIN } else { ph::NOTE };
                                    // Material icons on: the note picture, a
                                    // pinned note's pin kept as a badge on it.
                                    let r =
                                        match hs_ui::fileicons::item_icon(material, "note", icon) {
                                            hs_ui::tree::TreeIcon::Image(src) => {
                                                let r = ui.add(
                                                    egui::Button::new((
                                                        egui::Image::new(src).fit_to_exact_size(
                                                            egui::vec2(16.0, 16.0),
                                                        ),
                                                        title,
                                                    ))
                                                    .min_size(egui::vec2(BUTTON, 30.0))
                                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                                );
                                                if n.pinned {
                                                    let x = r.rect.left()
                                                        + ui.spacing().button_padding.x
                                                        + 20.0;
                                                    ui.painter().text(
                                                        egui::pos2(x, r.rect.center().y + 10.0),
                                                        egui::Align2::RIGHT_BOTTOM,
                                                        ph::PUSH_PIN,
                                                        egui::FontId::proportional(10.0),
                                                        theme.text,
                                                    );
                                                }
                                                r
                                            }
                                            hs_ui::tree::TreeIcon::Glyph(g) => ui.add(
                                                egui::Button::new(format!("{g}  {title}"))
                                                    .min_size(egui::vec2(BUTTON, 30.0))
                                                    .wrap_mode(egui::TextWrapMode::Truncate),
                                            ),
                                        };
                                    if r.tip(when(n.modified)).clicked() {
                                        open = Some(n.id.clone());
                                    }
                                    if (i + 1) % columns == 0 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });
                }
                hs_ui::dashboard::rule(ui, &theme);

                if let Some(id) = hs_ui::dashboard::open_tabs_section(ui, &theme, &tabs, &labels) {
                    focus = Some(id);
                }
                ui.add_space(8.0);
            });
        if new_note {
            cx.open_new_tab("scratchpad", None);
        }
        if let Some(id) = open {
            cx.open(
                "scratchpad",
                Some(OpenRequest::File {
                    uri: format!("note://{id}"),
                    line: None,
                }),
            );
        }
        if let Some(tab_id) = focus {
            cx.actions.push(hs_core::tool::Action::FocusTab { tab_id });
        }
    }

    /// Ask for the notes folder to be read again. The walk - every
    /// folder, and every note opened for its title - runs on the blocking
    /// pool; it ran here, on the UI thread, every ten seconds while the
    /// Scratchpad showed and after every save (autosave is 1.5 s after
    /// typing stops) (BUG-0090). What is on screen stays until the answer
    /// is applied by [`Scratchpad::apply_scan`]. An action that changes
    /// the folder's structure uses [`Scratchpad::rescan_now`] instead.
    fn rescan(&mut self, s: &Services) {
        let dir = notes_dir(s);
        self.untitled = s.t("scratchpad-untitled");
        self.scanned = Some(Instant::now());
        self.scanning = Some(s.runtime.offload(move || scan(&dir)));
    }

    /// Read the notes folder again here and now, for an action that
    /// changed its structure - a row dropped somewhere else, a folder
    /// made, renamed or deleted, a note deleted. The next such action
    /// builds what it writes from the lists this fills (`level_keys`, the
    /// saved orders), so it must not find them a walk behind: a second
    /// drag made before a walk on the blocking pool had come back would
    /// write an order without the first one in it. These are single
    /// clicks; what ran unasked and often - the timer and the rescan
    /// after every save - is what `rescan` takes off the UI thread.
    fn rescan_now(&mut self, s: &Services) {
        let dir = notes_dir(s);
        self.untitled = s.t("scratchpad-untitled");
        self.scanned = Some(Instant::now());
        // A walk under way read the folder as it was before this.
        self.scanning = None;
        self.apply_found(scan(&dir));
    }

    /// Take the walk's answer if it has arrived. Called at the top of
    /// every frame's sidebar, dashboard and pane.
    fn apply_scan(&mut self) {
        let Some(found) = self.scanning.as_ref().and_then(|w| w.take()) else {
            return;
        };
        self.scanning = None;
        self.apply_found(found);
    }

    fn apply_found(&mut self, found: Scan) {
        self.scan_seen = true;
        self.pins = found.pins;
        self.order = found.order;
        self.folders = found.folders;
        self.orders = found.orders;
        self.collapsed = found.collapsed;
        self.notes = found.notes;
        self.gone = found.gone;
    }

    /// The keys of level `folder` in the order it is drawn.
    fn level_keys(&self, folder: &str) -> Vec<String> {
        let order = self.orders.get(folder).map(Vec::as_slice).unwrap_or(&[]);
        level_entries(folder, &self.notes, &self.folders, order)
            .iter()
            .map(Entry::key)
            .collect()
    }

    /// Row `index` of level `folder`, as the drag that started on it saw it.
    fn entry_at(&self, folder: &str, index: usize) -> Option<Entry> {
        let order = self.orders.get(folder).map(Vec::as_slice).unwrap_or(&[]);
        level_entries(folder, &self.notes, &self.folders, order)
            .into_iter()
            .nth(index)
    }

    /// A row was dropped: row `index` of level `from`, at boundary `to` of
    /// level `into` (`usize::MAX` for "onto the folder", meaning its end).
    /// Within one level that is a reorder; across levels it moves the note
    /// or the folder on disk and writes both levels' orders.
    fn drop_entry(
        &mut self,
        from: &str,
        index: usize,
        into: &str,
        to: usize,
        cx: &mut ToolContext,
    ) {
        let root = notes_dir(cx.services);
        let Some(entry) = self.entry_at(from, index) else {
            return;
        };
        let old_key = entry.key();
        let result = if from == into {
            let mut keys = self.level_keys(into);
            let to = to.min(keys.len());
            hs_ui::reorder::move_item(&mut keys, index, to);
            save_order(&folder_dir(&root, into), &keys)
        } else {
            let moved = match &entry {
                Entry::Note(n) => move_note(&root, &n.id, into).map(|()| old_key.clone()),
                Entry::Folder(f) => {
                    // Onto itself or into its own subfolder: a gesture with
                    // nowhere to go, not a mistake worth a toast.
                    if is_within(f, into) {
                        return;
                    }
                    move_folder(&root, f, into).map(|new| {
                        self.collapsed = remap_folders(&self.collapsed, f, &new);
                        let _ = save_collapsed(&root, &self.collapsed);
                        format!("/{}", leaf_of(&new))
                    })
                }
            };
            moved.and_then(|new_key| {
                self.forget(&root, from, &old_key);
                let mut keys = self.level_keys(into);
                keys.retain(|k| *k != new_key);
                keys.insert(to.min(keys.len()), new_key);
                save_order(&folder_dir(&root, into), &keys)
            })
        };
        if let Err(e) = result {
            cx.toast(ToastLevel::Error, e.to_string());
        }
        self.rescan_now(cx.services);
    }

    /// Take `key` out of level `folder`'s saved order, after its row left.
    fn forget(&self, root: &Path, folder: &str, key: &str) {
        let mut order = self.orders.get(folder).cloned().unwrap_or_default();
        let before = order.len();
        order.retain(|k| k != key);
        if order.len() != before {
            let _ = save_order(&folder_dir(root, folder), &order);
        }
    }

    /// Make a folder inside `parent` and put its name up for editing.
    /// Make a top-level folder with the name typed into the header's
    /// form. Named before it exists, so a Cancel leaves nothing behind
    /// (CR-0030).
    fn create_named_folder(&mut self, name: &str, cx: &mut ToolContext) {
        let root = notes_dir(cx.services);
        match create_folder(&root, "", name) {
            Ok(_) => self.rescan_now(cx.services),
            Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
        }
    }

    fn new_folder(&mut self, parent: &str, cx: &mut ToolContext) {
        let root = notes_dir(cx.services);
        match create_folder(&root, parent, &cx.services.t("scratchpad-new-folder")) {
            Ok(path) => {
                // The parent opens, so the new folder can be seen.
                if self.collapsed.remove(parent) {
                    let _ = save_collapsed(&root, &self.collapsed);
                }
                self.renaming = Some((path.clone(), leaf_of(&path).to_string()));
                self.rename_focus = true;
                self.rescan_now(cx.services);
            }
            Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
        }
    }

    fn rename(&mut self, folder: &str, wanted: &str, cx: &mut ToolContext) {
        let root = notes_dir(cx.services);
        match rename_folder(&root, folder, wanted) {
            Ok(new) => {
                if new != folder {
                    self.collapsed = remap_folders(&self.collapsed, folder, &new);
                    let _ = save_collapsed(&root, &self.collapsed);
                    // The folder keeps its place in its parent's order.
                    let parent = parent_of(folder).to_string();
                    let (old_key, new_key) = (
                        format!("/{}", leaf_of(folder)),
                        format!("/{}", leaf_of(&new)),
                    );
                    let mut order = self.orders.get(&parent).cloned().unwrap_or_default();
                    if let Some(k) = order.iter_mut().find(|k| **k == old_key) {
                        *k = new_key;
                        let _ = save_order(&folder_dir(&root, &parent), &order);
                    }
                }
                self.rescan_now(cx.services);
            }
            Err(e) => cx.toast(ToastLevel::Error, e.to_string()),
        }
    }

    /// Carry out what the sidebar asked for while it was being drawn.
    fn apply(&mut self, act: SideAct, cx: &mut ToolContext) {
        match act {
            SideAct::Open(id) => cx.open(
                "scratchpad",
                Some(OpenRequest::File {
                    uri: format!("note://{id}"),
                    line: None,
                }),
            ),
            SideAct::TogglePin(id) => self.toggle_pin(&id, cx),
            SideAct::ConfirmNote(id) => self.confirm_delete = Some(id),
            SideAct::ConfirmFolder(folder) => self.confirm_delete_folder = Some(folder),
            SideAct::Collapse(folder) => {
                if !self.collapsed.remove(&folder) {
                    self.collapsed.insert(folder);
                }
                if let Err(e) = save_collapsed(&notes_dir(cx.services), &self.collapsed) {
                    cx.toast(ToastLevel::Warning, e.to_string());
                }
                // A walk already under way may have read the file before
                // this write; a new one replaces it.
                self.rescan(cx.services);
            }
            SideAct::NewFolder(parent) => self.new_folder(&parent, cx),
            SideAct::Rename(folder) => {
                self.renaming = Some((folder.clone(), leaf_of(&folder).to_string()));
                self.rename_focus = true;
            }
            SideAct::Drop {
                from,
                index,
                into,
                to,
            } => self.drop_entry(&from, index, &into, to, cx),
        }
    }

    /// Delete a folder and every note in it, once the user confirmed.
    fn delete_folder(&mut self, folder: &str, cx: &mut ToolContext) {
        let root = notes_dir(cx.services);
        let inside: Vec<String> = self
            .notes
            .iter()
            .filter(|n| is_within(folder, &n.folder))
            .map(|n| n.id.clone())
            .collect();
        if let Err(e) = std::fs::remove_dir_all(folder_dir(&root, folder)) {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        // A pin on a note that no longer exists would only take up a slot.
        let pins = self.pins.len();
        self.pins.retain(|p| !inside.contains(p));
        if self.pins.len() != pins {
            let _ = save_pins(&root, &self.pins);
        }
        // Every note's tab goes with the folder (BUG-0139).
        for id in &inside {
            note_links::forget(&root, id);
            cx.actions.push(hs_core::tool::Action::CloseTabsShowing {
                item: note_item(id),
            });
        }
        self.forget(&root, parent_of(folder), &format!("/{}", leaf_of(folder)));
        self.collapsed.retain(|c| !is_within(folder, c));
        let _ = save_collapsed(&root, &self.collapsed);
        if self.state.id.as_ref().is_some_and(|id| inside.contains(id)) {
            self.state.id = None;
            self.state.text.clear();
            self.saved.clear();
            self.path = None;
        }
        self.rescan_now(cx.services);
        cx.toast(ToastLevel::Info, cx.services.t("scratchpad-folder-deleted"));
    }

    /// Pin a note to the top of the list, or unpin it.
    fn toggle_pin(&mut self, id: &str, cx: &mut ToolContext) {
        tracing::debug!(id, pins = ?self.pins, "scratchpad: toggle pin");
        if let Err(e) = self.write_pins(id, None, cx.services) {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        // A pinned note is one the strip shows. Pinning one that no tab
        // has open opens it, so the pin lands on the strip at once
        // rather than at the next click on the row; one already open is
        // focused instead (owner's report, BUG-0041).
        if self.pins.iter().any(|p| p == id) {
            cx.open(
                "scratchpad",
                Some(OpenRequest::File {
                    uri: format!("note://{id}"),
                    line: None,
                }),
            );
        }
    }

    /// Add or remove `id` in the pin list, save it, and tell the other
    /// note tabs. One list is the whole truth: the sidebar reads it for
    /// its order and the tab strip reads it through
    /// [`Tool::tab_pinned`], so a pin set in either place is the same
    /// pin (owner's rule, CR-0041).
    fn write_pins(&mut self, id: &str, pinned: Option<bool>, s: &Services) -> std::io::Result<()> {
        // From disk, not from this tab's copy: another note tab may have
        // pinned something since this one last looked, and a toggle has
        // to flip what is actually stored.
        let dir = notes_dir(s);
        self.pins = load_pins(&dir);
        let pinned = pinned.unwrap_or_else(|| !self.pins.iter().any(|p| p == id));
        match (pinned, self.pins.iter().position(|p| p == id)) {
            (true, None) => self.pins.push(id.to_string()),
            (false, Some(i)) => {
                self.pins.remove(i);
            }
            _ => {}
        }
        let out = save_pins(&dir, &self.pins);
        s.events.publish(hs_core::events::Event::Custom {
            topic: PINS_TOPIC.into(),
            payload: String::new(),
        });
        self.rescan_now(s);
        out
    }

    /// Write the note (giving it an id on the first save).
    fn save(&mut self, cx: &mut ToolContext) -> bool {
        let dir = notes_dir(cx.services);
        if let Err(e) = std::fs::create_dir_all(&dir) {
            cx.toast(ToastLevel::Error, e.to_string());
            return false;
        }
        let id = self.state.id.get_or_insert_with(hs_core::new_id).clone();
        // Wherever the note now is - another tab may have moved it into a
        // folder - and at the top level for one that was never written.
        // Writing to a remembered path would leave a stale copy behind.
        let path = self
            .path
            .clone()
            .filter(|p| is_note_file(p, &id))
            .or_else(|| find_note(&dir, &id))
            .unwrap_or_else(|| note_path(&dir, &id));
        match std::fs::write(&path, &self.state.text) {
            Ok(()) => {
                self.path = Some(path);
                self.saved = self.state.text.clone();
                self.last_edit = None;
                self.rescan(cx.services);
                true
            }
            Err(e) => {
                cx.toast(ToastLevel::Error, e.to_string());
                false
            }
        }
    }

    fn delete(&mut self, id: &str, cx: &mut ToolContext) {
        let dir = notes_dir(cx.services);
        let path = find_note(&dir, id).unwrap_or_else(|| note_path(&dir, id));
        // Kept while the toast offers Undo (FEAT-0262). A note that
        // cannot be read is deleted all the same, without the offer.
        let held = std::fs::read(&path).ok().map(|text| HeldNote {
            id: id.to_string(),
            at: Instant::now(),
            modified: std::fs::metadata(&path).and_then(|m| m.modified()).ok(),
            path: path.clone(),
            text,
            pin: self.pins.iter().position(|p| p == id),
            links: note_links::read(&dir).get(id).cloned().unwrap_or_default(),
        });
        if let Err(e) = std::fs::remove_file(&path) {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        // Its tabs go with it, this one included (BUG-0139). The shell
        // closes them after this returns, by which time its pin is gone.
        cx.actions.push(hs_core::tool::Action::CloseTabsShowing {
            item: note_item(id),
        });
        note_links::forget(&dir, id);
        if self.state.id.as_deref() == Some(id) {
            self.state.id = None;
            self.state.text.clear();
            self.saved.clear();
        }
        if self.pins.iter().any(|p| p == id) {
            self.pins.retain(|p| p != id);
            let _ = save_pins(&notes_dir(cx.services), &self.pins);
        }
        self.rescan_now(cx.services);
        match held {
            Some(held) => {
                hold_note(held);
                cx.toast_undo(
                    cx.services.t("scratchpad-deleted"),
                    "scratchpad",
                    format!("scratchpad.undo:{id}"),
                );
            }
            None => cx.toast(ToastLevel::Info, cx.services.t("scratchpad-deleted")),
        }
    }

    /// Undo on a deleted note's toast: the file is written again with
    /// the time it had, so it takes its old row, and its pin and links
    /// come back with it.
    fn undo_delete(&mut self, id: &str, cx: &mut ToolContext) {
        let Some(held) = take_held_note(id) else {
            return;
        };
        let dir = notes_dir(cx.services);
        if let Err(e) = restore_note(&held) {
            cx.toast(ToastLevel::Error, e.to_string());
            return;
        }
        if let Some(at) = held.pin {
            let mut pins = load_pins(&dir);
            if !pins.contains(&held.id) {
                pins.insert(at.min(pins.len()), held.id.clone());
                let _ = save_pins(&dir, &pins);
            }
            self.pins = pins;
        }
        for link in held.links {
            let _ = note_links::add(&dir, &held.id, link);
        }
        self.rescan_now(cx.services);
        cx.toast(ToastLevel::Success, cx.services.t("scratchpad-restored"));
    }

    fn editor(&mut self, ui: &mut egui::Ui) {
        let id = ui.id().with("scratchpad-text");
        if let Some(text) = self.insert_pending.take() {
            // At the cursor when the editor has one, else at the end, as
            // its own paragraph.
            let at = egui::TextEdit::load_state(ui.ctx(), id)
                .and_then(|st| st.cursor.char_range())
                .map(|r| r.primary.index.0)
                .unwrap_or(self.state.text.chars().count());
            let byte = self
                .state
                .text
                .char_indices()
                .nth(at)
                .map(|(b, _)| b)
                .unwrap_or(self.state.text.len());
            let before = &self.state.text[..byte];
            let mut piece = String::new();
            if !before.is_empty() && !before.ends_with("\n\n") {
                piece.push_str(if before.ends_with('\n') { "\n" } else { "\n\n" });
            }
            piece.push_str(text.trim_end());
            piece.push('\n');
            self.state.text.insert_str(byte, &piece);
            self.last_edit = Some(Instant::now());
        }
        egui::ScrollArea::vertical()
            .id_salt("scratchpad-edit")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                // The note's own font (Settings → Appearance → Scratchpad
                // Font), at the size code is drawn at everywhere else.
                let font = egui::FontId::new(
                    egui::TextStyle::Monospace.resolve(ui.style()).size,
                    hs_ui::fonts::scratchpad_family(),
                );
                let r = ui.add_sized(
                    [ui.available_width(), ui.available_height().max(200.0)],
                    egui::TextEdit::multiline(&mut self.state.text)
                        .id(id)
                        .code_editor()
                        .font(font)
                        .frame(egui::Frame::NONE),
                );
                if r.changed() {
                    self.last_edit = Some(Instant::now());
                }
            });
    }

    /// The rendered note. `{{name}}` is resolved through the active
    /// environment and the globals before rendering - what a reader
    /// sees is the value, not the placeholder - and an unknown name is
    /// left as written rather than refused. A link the reader clicks
    /// is returned, to be opened as a page in the Browser activity
    /// (owner's requirement, 2026-10-29).
    fn preview(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) -> Option<String> {
        let style = preview_style(theme);
        egui::ScrollArea::vertical()
            .id_salt("scratchpad-preview")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                egui::Frame::new()
                    .inner_margin(egui::Margin::same(16))
                    .show(ui, |ui| {
                        if self.state.text.trim().is_empty() {
                            ui.label(egui::RichText::new("…").color(theme.text_muted));
                            None
                        } else {
                            self.runbook.show(ui, theme, s, &self.state.text, &style)
                        }
                    })
                    .inner
            })
            .inner
    }
}

pub(super) fn preview_style(theme: &Theme) -> hs_editor::markdown::MarkdownStyle {
    hs_editor::markdown::MarkdownStyle {
        dark: theme.dark,
        text: theme.text,
        muted: theme.text_muted,
        link: theme.secondary,
        code_bg: theme.surface,
        quote_bar: theme.border,
        base_size: 14.0,
    }
}

/// The kinds of step Add Step offers: the block's language, its glyph and
/// its name (docs/tools/scratchpad.md §7).
const STEPS: [(&str, &str, &str); 4] = [
    ("sql", ph::DATABASE, "runbook-kind-sql"),
    ("bash", ph::TERMINAL_WINDOW, "runbook-kind-bash"),
    ("http", ph::GLOBE, "runbook-kind-http"),
    ("restart", ph::ARROWS_CLOCKWISE, "runbook-kind-restart"),
];

impl Scratchpad {
    /// Write a step of `lang` for the connection `on` into the note, and
    /// show the note with its preview.
    fn add_step(&mut self, lang: &str, on: &str) {
        let code = match lang {
            "sql" => "select 1",
            "bash" => "uptime",
            "http" => "GET {{base_url}}/health",
            _ => "",
        };
        let step = hs_core::runbook::Step {
            lang: lang.into(),
            on: on.into(),
            code: code.into(),
        };
        self.insert_pending = Some(step.block());
        self.state.view = View::Split;
    }

    /// Add Step: a kind, then the connection it runs on.
    fn add_step_menu(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services) {
        let mut add = None;
        let label = format!("{} {}", ph::PLAY_CIRCLE, s.t("runbook-add"));
        ui.menu_button(label, |ui| {
            for (i, (lang, icon, key)) in STEPS.into_iter().enumerate() {
                let mark = form::Mark::glyph(icon, Some(hs_ui::palette8::by_index(i)));
                let Some(runner) = s.runbook.for_lang(lang) else {
                    continue;
                };
                if !runner.needs_connection() {
                    if form::mark_selectable(ui, false, mark, s.t(key)).clicked() {
                        add = Some((lang, String::new()));
                        ui.close();
                    }
                    continue;
                }
                form::mark_menu_button(ui, mark, s.t(key), |ui| {
                    egui::ScrollArea::vertical()
                        .max_height(360.0)
                        .show(ui, |ui| {
                            let conns = s.connections.read();
                            let mut any = false;
                            for c in conns.all().iter().filter(|c| runner.handles(&c.kind)) {
                                any = true;
                                let icon = hs_ui::icons::profile_conn_icon(c);
                                let mark = form::Mark::conn(icon, theme);
                                if form::mark_selectable(ui, false, mark, &c.name).clicked() {
                                    add = Some((lang, c.name.clone()));
                                    ui.close();
                                }
                            }
                            if !any {
                                ui.colored_label(theme.text_muted, s.t("runbook-add-none"));
                            }
                        });
                });
            }
        })
        .response
        .tip(s.t("runbook-add-tip"));
        if let Some((lang, on)) = add {
            self.add_step(lang, &on);
        }
    }

    /// Link To: the connections this note can be about. An issue or a saved
    /// query is linked from its own tab (docs §8).
    fn link_menu(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let mut picked = None;
        ui.menu_button(format!("{} {}", ph::LINK, s.t("scratchpad-link")), |ui| {
            egui::ScrollArea::vertical()
                .max_height(360.0)
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
                    for c in s.connections.read().all() {
                        let mark = form::Mark::conn(hs_ui::icons::profile_conn_icon(c), theme);
                        if form::mark_selectable(ui, false, mark, &c.name).clicked() {
                            picked = Some(c.id.clone());
                            ui.close();
                        }
                    }
                });
            ui.separator();
            ui.colored_label(theme.text_muted, s.t("scratchpad-link-hint"));
        })
        .response
        .tip(s.t("scratchpad-link-tip"));
        // A note never saved has no id for the link to be kept by.
        if let Some(link) = picked.and_then(|id| note_links::connection(s, &id))
            && (self.state.id.is_some() || self.save(cx))
            && let Some(id) = &self.state.id
            && let Err(e) = note_links::add(&notes_dir(s), id, link)
        {
            cx.toast(ToastLevel::Error, e.to_string());
        }
    }

    /// What the note is about, above its text: each opens where it lives.
    /// A deleted connection or query takes its link along; the note stays.
    fn links_row(&mut self, ui: &mut egui::Ui, theme: &Theme, cx: &mut ToolContext) {
        let s = cx.services;
        let Some(id) = self.state.id.clone() else {
            return;
        };
        let dir = notes_dir(s);
        let all = note_links::read(&dir);
        let Some(of) = all.get(&id) else {
            return;
        };
        let (live, dead): (Vec<_>, Vec<_>) = of
            .iter()
            .partition(|l| note_links::is_there(s, l, &self.gone));
        // No connection at all is more likely a file that was not read
        // than every one deleted: hidden then, but kept.
        let mut drop: Vec<String> = Vec::new();
        if !s.connections.read().all().is_empty() {
            drop.extend(dead.iter().map(|l| l.about.uri.clone()));
        }
        if !live.is_empty() {
            ui.add_space(form::PANE_GAP);
            form::centred_row_wrapped(ui, |ui| {
                ui.add_space(form::PANE_MARGIN);
                hs_ui::toolbar::label(ui, s.t("scratchpad-about"));
                for link in live {
                    let mark = note_links::mark(s, theme, link);
                    let title = hs_core::presentation::shown(&link.about.title).to_string();
                    if form::mark_selectable(ui, false, mark, title)
                        .tip(s.t("scratchpad-about-open"))
                        .clicked()
                    {
                        cx.open(&link.tool, Some(note_links::request(link)));
                    }
                    if form::icon_button(ui, theme, ph::X, 12.0, false)
                        .tip(s.t("scratchpad-about-remove"))
                        .clicked()
                    {
                        drop.push(link.about.uri.clone());
                    }
                    ui.add_space(form::ROW_GAP);
                }
            });
            ui.add_space(form::PANE_GAP);
            ui.separator();
        }
        if !drop.is_empty()
            && let Err(e) = note_links::retain(&dir, &id, |l| !drop.contains(&l.about.uri))
        {
            cx.toast(ToastLevel::Error, e.to_string());
        }
    }

    /// Re-read the note file's created and modified times for the header
    /// band - at most twice a second, and only when the note changed.
    ///
    /// `header()` is asked every frame and is handed no services, so the
    /// answer has to be sitting on the tool; statting the file sixty
    /// times a second to keep it there would be worse than the problem.
    fn refresh_stamps(&mut self, s: &Services) {
        let Some(id) = self.state.id.clone() else {
            self.created = None;
            self.modified = None;
            self.stamped = None;
            return;
        };
        let fresh = matches!(
            &self.stamped,
            Some((seen, at)) if *seen == id && at.elapsed() < std::time::Duration::from_millis(500)
        );
        if fresh {
            return;
        }
        // The remembered path first; only a note that has moved since is
        // looked for, which keeps this to one stat in the usual case.
        let path = self
            .path
            .clone()
            .filter(|p| p.is_file())
            .or_else(|| find_note(&notes_dir(s), &id));
        let meta = path.as_ref().and_then(|p| std::fs::metadata(p).ok());
        self.path = path;
        self.created = meta.as_ref().and_then(|m| m.created().ok());
        self.modified = meta.as_ref().and_then(|m| m.modified().ok());
        self.stamped = Some((id, std::time::Instant::now()));
    }
}

impl Tool for Scratchpad {
    fn wants_home_tab(&self) -> bool {
        true
    }

    fn home_is_dashboard(&self) -> bool {
        true
    }

    fn descriptor(&self) -> &ToolDescriptor {
        &DESCRIPTOR
    }

    /// A note is pinned in one place - the sidebar's list - and the tab
    /// showing it says the same thing. The home tab and a note that has
    /// never been saved have nothing to pin, so they leave the shell's
    /// own flag alone (owner's rule, CR-0041).
    fn tab_pinned(&self) -> Option<bool> {
        let id = self.state.id.as_ref()?;
        Some(self.pins.iter().any(|p| p == id))
    }

    fn pin_rank(&self) -> Option<usize> {
        let id = self.state.id.as_ref()?;
        self.pins.iter().position(|p| p == id)
    }

    /// A pinned note's tab stays: pinning it is how you say so. Unpin it
    /// and the cross comes back (owner's rule, CR-0041).
    fn tab_closable(&self) -> bool {
        !self.tab_pinned().unwrap_or(false)
    }

    /// A pinned note wears the pin on its tab; an unpinned one keeps its
    /// Material icon (owner's rule, CR-0041).
    fn tab_icon_is_pin(&self) -> bool {
        self.tab_pinned().unwrap_or(false)
    }

    /// A note tab wears the same Material note icon its sidebar row
    /// does. The home tab is the activity's, not a note (CR-0041).
    fn tab_item_kind(&self) -> Option<&'static str> {
        self.home_title.is_none().then_some("note")
    }

    /// Pin or unpin from the tab's menu: the same list the sidebar
    /// writes, and the same broadcast, so the other note tabs and the
    /// sidebar follow within the frame (CR-0041).
    fn set_tab_pinned(&mut self, pinned: bool, services: &Services) {
        let Some(id) = self.state.id.clone() else {
            return;
        };
        if let Err(e) = self.write_pins(&id, Some(pinned), services) {
            tracing::warn!(error = %e, "scratchpad: could not save the pins");
        }
    }

    fn set_home_tab(&mut self, home: bool, services: &Services) {
        self.home_title = home.then(|| services.t("tool-scratchpad"));
    }

    fn title(&self) -> Cow<'_, str> {
        // The home tab is the activity's; it holds no note.
        if let Some(name) = &self.home_title {
            return Cow::Borrowed(name);
        }
        match title_of(&self.state.text) {
            Some(t) => Cow::Owned(t),
            None => Cow::Borrowed("New Note"),
        }
    }
    /// Note name, when it was written and last changed, and whether
    /// what is on screen has been saved.
    fn header(&self) -> Option<hs_core::tool::ToolHeader> {
        // The dashboard is looking at the activity, not at a note.
        if self.home_title.is_some() {
            return None;
        }
        let status = if self.dirty() {
            "Draft"
        } else if self.state.id.is_some() {
            "Saved"
        } else {
            "Draft"
        };
        // The note's Material picture when the tab wears it, else the
        // tab's own glyph (ui.md, "The work-pane header wears the tab's
        // mark").
        let head = hs_core::tool::ToolHeader::new(DESCRIPTOR.icon, self.title().to_string());
        let head = match self
            .material
            .then(|| hs_ui::fileicons::for_kind("note"))
            .flatten()
        {
            Some(egui::ImageSource::Bytes { uri, .. }) => head.icon_image(uri.to_string()),
            Some(egui::ImageSource::Uri(uri)) => head.icon_image(uri.to_string()),
            _ => head,
        };
        Some(
            head.fact("Date Created", hs_core::tool::stamp(self.created))
                .fact("Date Modified", hs_core::tool::stamp(self.modified))
                .fact("Note Status", status),
        )
    }

    fn dirty(&self) -> bool {
        self.state.text != self.saved
    }
    fn sidebar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) -> bool {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        self.apply_scan();
        if self.scanned.is_none_or(|t| t.elapsed() > RESCAN_EVERY) {
            self.rescan(s);
        }
        // The shared sidebar header (CR-0030): the title, then Add Note
        // and Add Folder in one row. While a folder is being named, the
        // form takes the buttons' place in that same band, and Create or
        // Cancel brings the buttons back.
        if let Some(mut name) = self.folder_form.take() {
            form::sidebar_head(ui, &theme, &s.t("scratchpad-notes"), &[]);
            let mut done: Option<bool> = None;
            form::sidebar_action_row(ui, &theme, |ui| {
                let r = form::text_field_width(
                    ui,
                    &mut name,
                    &s.t("scratchpad-folder-name"),
                    ui.available_width().min(form::FIELD_MAX_WIDTH),
                );
                if self.folder_focus {
                    r.request_focus();
                    self.folder_focus = false;
                }
                let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
                let esc = ui.input(|i| i.key_pressed(egui::Key::Escape));
                let named = !name.trim().is_empty();
                if ui
                    .add_enabled(
                        named,
                        egui::Button::new(
                            egui::RichText::new(format!(
                                "{} {}",
                                ph::CHECK,
                                s.t("scratchpad-folder-create")
                            ))
                            .color(egui::Color32::WHITE),
                        )
                        .fill(theme.accent),
                    )
                    .clicked()
                    || (enter && named)
                {
                    done = Some(true);
                }
                // Words only: `ph::X` draws as a boxed cross, not a plain
                // one, and the label says it better.
                if hs_ui::toolbar::btn(ui, &theme, "", &s.t("scratchpad-folder-cancel")).clicked()
                    || esc
                {
                    done = Some(false);
                }
            });
            match done {
                Some(true) => self.create_named_folder(name.trim(), cx),
                Some(false) => {}
                None => self.folder_form = Some(name),
            }
        } else {
            match form::sidebar_head(
                ui,
                &theme,
                &s.t("scratchpad-notes"),
                &[
                    form::SideAction {
                        icon: ph::PLUS,
                        label: &s.t("scratchpad-add-note"),
                        tip: &s.t("scratchpad-new-tip"),
                    },
                    form::SideAction {
                        icon: ph::FOLDER_PLUS,
                        label: &s.t("scratchpad-add-folder"),
                        tip: &s.t("scratchpad-new-folder-tip"),
                    },
                ],
            ) {
                Some(0) => cx.open_new_tab("scratchpad", None),
                Some(1) => {
                    self.folder_form = Some(String::new());
                    self.folder_focus = true;
                }
                _ => {}
            }
        }
        ui.add(
            hs_ui::form::line_edit(&mut self.filter)
                .hint_text(s.t("scratchpad-search"))
                .desired_width(f32::INFINITY),
        );
        ui.add_space(4.0);
        if let Some(id) = self.confirm_delete.clone() {
            let title = self
                .notes
                .iter()
                .find(|n| n.id == id)
                .map(|n| n.title.clone())
                .filter(|t| !t.is_empty())
                .unwrap_or_else(|| s.t("scratchpad-untitled"));
            form::note(
                ui,
                &theme,
                hs_ui::icons::ph::WARNING,
                &s.i18n
                    .t_args("scratchpad-delete-confirm", &[("title", &title)]),
            );
            ui.horizontal(|ui| {
                if form::danger_button(
                    ui,
                    &theme,
                    &format!("{} {}", hs_ui::icons::TRASH, s.t("delete")),
                )
                .clicked()
                {
                    self.confirm_delete = None;
                    self.delete(&id, cx);
                }
                if form::button(ui, &theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                    self.confirm_delete = None;
                }
            });
            ui.add_space(4.0);
        }
        if let Some(folder) = self.confirm_delete_folder.clone() {
            let count = self
                .notes
                .iter()
                .filter(|n| is_within(&folder, &n.folder))
                .count();
            form::note(
                ui,
                &theme,
                hs_ui::icons::ph::WARNING,
                &s.i18n.t_args(
                    "scratchpad-folder-delete-confirm",
                    &[("name", leaf_of(&folder)), ("count", &count.to_string())],
                ),
            );
            ui.horizontal(|ui| {
                if form::danger_button(
                    ui,
                    &theme,
                    &format!("{} {}", hs_ui::icons::TRASH, s.t("delete")),
                )
                .clicked()
                {
                    self.confirm_delete_folder = None;
                    self.delete_folder(&folder, cx);
                }
                if form::button(ui, &theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                    self.confirm_delete_folder = None;
                }
            });
            ui.add_space(4.0);
        }
        // Renaming a folder gets a line of its own, like the confirmations
        // above: in place of the header's text it would be cramped in a
        // sidebar column.
        if let Some((folder, mut name)) = self.renaming.clone() {
            form::hint(ui, &theme, &s.t("scratchpad-rename-folder"));
            let r = ui.add(hs_ui::form::line_edit(&mut name).desired_width(f32::INFINITY));
            if std::mem::take(&mut self.rename_focus) {
                r.request_focus();
            }
            let enter = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let escape = ui.input(|i| i.key_pressed(egui::Key::Escape));
            let mut done = escape;
            ui.horizontal(|ui| {
                if form::primary_button(
                    ui,
                    &theme,
                    &format!(
                        "{} {}",
                        hs_ui::icons::ph::PENCIL_SIMPLE,
                        s.t("scratchpad-rename")
                    ),
                )
                .clicked()
                    || enter
                {
                    self.rename(&folder, &name, cx);
                    done = true;
                }
                if form::button(ui, &theme, hs_ui::icons::ph::X, &s.t("cancel")).clicked() {
                    done = true;
                }
            });
            self.renaming = (!done).then_some((folder, name));
            ui.add_space(4.0);
        }
        let filter = self.filter.trim().to_lowercase();
        if self.notes.is_empty() && self.folders.is_empty() {
            let key = if self.scan_seen {
                "scratchpad-empty"
            } else {
                "scratchpad-reading"
            };
            form::hint(ui, &theme, &s.t(key));
        }
        let mut acts: Vec<SideAct> = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("scratchpad-notes")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let tree = Tree {
                    notes: &self.notes,
                    folders: &self.folders,
                    orders: &self.orders,
                    collapsed: &self.collapsed,
                    selected: self.state.id.as_deref(),
                    untitled: &self.untitled,
                    theme: &theme,
                    s,
                    material: s.settings.read().appearance.material_icons("scratchpad"),
                };
                if filter.is_empty() {
                    // Pinned notes keep their place at the top, whichever
                    // folder they live in, and cannot be dragged: unpin one
                    // to move it.
                    for n in self.notes.iter().filter(|n| n.pinned) {
                        plain_note_row(ui, &tree, n, &mut acts);
                    }
                    draw_level(ui, &tree, "", &mut acts);
                } else {
                    // A search lists its matches flat, each with the folder
                    // it sits in: a tree with most branches pruned away is
                    // harder to read than a list.
                    let hits: Vec<&NoteMeta> = self
                        .notes
                        .iter()
                        .filter(|n| {
                            n.title.to_lowercase().contains(&filter)
                                || n.folder.to_lowercase().contains(&filter)
                        })
                        .collect();
                    if hits.is_empty() {
                        form::hint(ui, &theme, &s.t("scratchpad-no-match"));
                    }
                    for n in hits {
                        plain_note_row(ui, &tree, n, &mut acts);
                    }
                }
            });
        for act in acts {
            self.apply(act, cx);
        }
        true
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        let s = cx.services;
        let theme = Theme::from_settings(&s.settings.read().appearance);
        for (view, icon, key) in [
            (View::Edit, ph::PENCIL_SIMPLE, "scratchpad-view-edit"),
            (View::Split, ph::COLUMNS, "scratchpad-view-split"),
            (View::Preview, ph::EYE, "scratchpad-view-preview"),
        ] {
            if hs_ui::toolbar::tab(ui, &theme, self.state.view == view, icon, &s.t(key)).clicked() {
                self.state.view = view;
            }
        }
        ui.separator();
        if hs_ui::toolbar::btn(ui, &theme, hs_ui::icons::CHECK, &s.t("save")).clicked()
            && self.save(cx)
        {
            cx.toast(ToastLevel::Success, s.t("toast-saved"));
        }
        if let Some(id) = self.state.id.clone() {
            let pinned = self.pins.contains(&id);
            let (icon, key) = if pinned {
                (ph::PUSH_PIN_SLASH, "scratchpad-unpin")
            } else {
                (ph::PUSH_PIN, "scratchpad-pin")
            };
            if hs_ui::toolbar::tab(ui, &theme, pinned, icon, &s.t(key)).clicked() {
                self.toggle_pin(&id, cx);
            }
        }
        self.add_step_menu(ui, &theme, s);
        self.link_menu(ui, &theme, cx);
        if hs_ui::toolbar::btn(ui, &theme, ph::DOWNLOAD_SIMPLE, &s.t("download"))
            .tip(s.t("scratchpad-download-tip"))
            .clicked()
        {
            let name = format!(
                "{}.md",
                hs_core::download::safe_name(
                    &title_of(&self.state.text).unwrap_or_else(|| "note".into())
                )
            );
            hs_core::download::save_bytes(
                "scratchpad-download",
                &name,
                self.state.text.as_bytes().to_vec(),
            );
        }
        match hs_core::download::saved("scratchpad-download") {
            Some(Ok(p)) => cx.toast(
                ToastLevel::Success,
                s.i18n
                    .t_args("download-saved", &[("path", &p.display().to_string())]),
            ),
            Some(Err(e)) => cx.toast(ToastLevel::Error, e),
            None => {}
        }
        hs_ui::toolbar::hard_right(ui, |ui| {
            // The assistant is the same control in every tool, so it sits in
            // the same place: hard right of the toolbar.
            if hs_ui::toolbar::tab(
                ui,
                &theme,
                self.assistant.open,
                ph::SPARKLE,
                &s.t("ai-assistant"),
            )
            .tip(s.t("scratchpad-ai-tip"))
            .clicked()
            {
                self.assistant.toggle("Scratchpad");
            }
        });
        if self.state.environment.is_none()
            && let Some(env) = cx.env_id
        {
            self.state.environment = Some(env.to_string());
        }
    }

    /// Another note tab changed the pin list: reload it, so this tab's
    /// sidebar order and its own pin both follow (CR-0041).
    fn on_event(&mut self, ev: &hs_core::events::Event, cx: &mut ToolContext) {
        if let hs_core::events::Event::Custom { topic, .. } = ev
            && topic == PINS_TOPIC
        {
            self.rescan(cx.services);
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, cx: &mut ToolContext) {
        if cx.is_home {
            self.dashboard(ui, cx);
            return;
        }
        self.apply_scan();
        self.refresh_stamps(cx.services);
        self.material = cx
            .services
            .settings
            .read()
            .appearance
            .material_icons("scratchpad");
        // Autosave a moment after typing stops. A brand-new empty note is
        // not written: it only becomes a file once it has content.
        if self.dirty()
            && !self.state.text.trim().is_empty()
            && self.last_edit.is_some_and(|t| t.elapsed() > AUTOSAVE_AFTER)
        {
            self.save(cx);
        }
        let theme = Theme::from_settings(&cx.services.settings.read().appearance);
        let s = cx.services;
        // The same split every other tool uses: the column shrinks to keep
        // room for the note and steps aside in a narrow window, instead of a
        // fixed 390 px cut that left the column looking like it floated.
        let (mut main, panel) = hs_ui::ai_assistant::split_for_assistant(ui, self.assistant.open);
        self.links_row(&mut main, &theme, cx);
        let mut link: Option<String> = None;
        match self.state.view {
            View::Edit => self.editor(&mut main),
            View::Preview => link = self.preview(&mut main, &theme, s),
            View::Split => {
                let half = (main.available_width() * 0.5).round();
                egui::Panel::left(main.id().with("scratchpad-split"))
                    .resizable(true)
                    .default_size(half)
                    .size_range(160.0..=f32::INFINITY)
                    .show(&mut main, |ui| self.editor(ui));
                link = egui::CentralPanel::default()
                    .frame(egui::Frame::new().fill(theme.panel_bg))
                    .show(&mut main, |ui| self.preview(ui, &theme, s))
                    .inner;
            }
        }
        // A web address opens as a page in the Browser activity rather
        // than in the system browser: the note is part of the work, and
        // so is the page it points at. Only the preview's links do this;
        // the source pane is for editing.
        if let Some(url) = link
            && (url.starts_with("http://") || url.starts_with("https://"))
        {
            cx.open("browser", Some(OpenRequest::Url { url }));
        }
        if let Some(panel) = panel {
            // The note is the context; the system prompt asks for Markdown
            // pieces in fences so Insert can place them at the cursor.
            self.assistant
                .set_context("the open note", self.state.text.clone());
            self.assistant.extra_system = s.t("scratchpad-ai-system");
            self.assistant.can_insert = true;
            // Settings → Prompt Buttons → Scratchpad (FEAT-0179).
            if self.assistant.quick_actions.is_empty() {
                self.assistant.quick_actions =
                    hs_ui::ai_assistant::QuickAction::for_activity(s, "scratchpad");
            }
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(panel)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            child.set_clip_rect(panel.intersect(ui.clip_rect()));
            egui::Frame::new()
                .fill(theme.panel_bg)
                .stroke(egui::Stroke::new(1.0, theme.border))
                .show(&mut child, |ui| {
                    ui.set_min_width(370.0);
                    let out = self.assistant.ui(ui, s, &theme, "Scratchpad");
                    if let Some(block) = out.use_block {
                        // Markdown goes in as it is; any other language is
                        // kept as a fenced block of that language.
                        let lang = out.use_block_lang.trim().to_ascii_lowercase();
                        let text = if lang.is_empty() || lang == "markdown" || lang == "md" {
                            block
                        } else {
                            format!("```{lang}\n{block}\n```")
                        };
                        self.insert_pending = Some(text);
                    }
                });
        }
    }

    fn commands(&self) -> Vec<CommandDescriptor> {
        vec![
            CommandDescriptor {
                id: "scratchpad.save".into(),
                title: "Scratchpad: Save Note".into(),
                shortcut_action: Some("file.save".into()),
            },
            CommandDescriptor {
                id: "scratchpad.new".into(),
                title: "Scratchpad: New Note".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.new_folder".into(),
                title: "Scratchpad: New Folder".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.clear".into(),
                title: "Scratchpad: Clear Note".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.run_next".into(),
                title: "Scratchpad: Run Next Step".into(),
                shortcut_action: Some("scratchpad.run_next".into()),
            },
            CommandDescriptor {
                id: "scratchpad.add_sql".into(),
                title: "Scratchpad: Add SQL Step".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.add_bash".into(),
                title: "Scratchpad: Add SSH Command Step".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.add_http".into(),
                title: "Scratchpad: Add API Request Step".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.add_restart".into(),
                title: "Scratchpad: Add Container Restart Step".into(),
                shortcut_action: None,
            },
            CommandDescriptor {
                id: "scratchpad.ai".into(),
                title: "Scratchpad: Toggle AI Assistant".into(),
                shortcut_action: None,
            },
        ]
    }

    fn run_command(&mut self, id: &str, cx: &mut ToolContext) -> bool {
        if let Some(note) = id.strip_prefix("scratchpad.undo:") {
            self.undo_delete(note, cx);
            return true;
        }
        match id {
            "scratchpad.save" => {
                if self.save(cx) {
                    cx.toast(ToastLevel::Success, cx.services.t("toast-saved"));
                }
                true
            }
            "scratchpad.new" => {
                cx.open_new_tab("scratchpad", None);
                true
            }
            "scratchpad.new_folder" => {
                self.new_folder("", cx);
                true
            }
            "scratchpad.clear" => {
                self.state.text.clear();
                self.last_edit = Some(Instant::now());
                true
            }
            "scratchpad.run_next" => {
                let theme = Theme::from_settings(&cx.services.settings.read().appearance);
                if self.state.view == View::Edit {
                    self.state.view = View::Split;
                }
                let style = preview_style(&theme);
                self.runbook.run_next(&self.state.text, cx.services, &style);
                true
            }
            "scratchpad.add_sql"
            | "scratchpad.add_bash"
            | "scratchpad.add_http"
            | "scratchpad.add_restart" => {
                self.add_step(id.trim_start_matches("scratchpad.add_"), "");
                true
            }
            "scratchpad.ai" => {
                self.assistant.toggle("Scratchpad");
                true
            }
            _ => false,
        }
    }

    fn save_state(&self) -> serde_json::Value {
        let mut st = self.state.clone();
        if st.id.is_some() {
            // The file is the source of truth for a saved note.
            st.text.clear();
        }
        serde_json::to_value(&st).unwrap_or_default()
    }

    fn current_uri(&self) -> Option<String> {
        self.state.id.as_ref().map(|id| format!("note://{id}"))
    }

    /// The note this tab shows, so deleting it closes the tab (BUG-0139).
    fn saved_item(&self) -> Option<String> {
        self.state.id.as_deref().map(note_item)
    }

    /// The tab showing a note takes requests for it; an empty new tab takes
    /// any note; a tab with another note never does.
    fn uri_affinity(&self, uri: &str) -> Option<u8> {
        let id = uri.strip_prefix("note://")?;
        match &self.state.id {
            Some(mine) if mine == id => Some(0),
            None if self.state.text.trim().is_empty() => Some(200),
            _ => None,
        }
    }

    fn open(&mut self, item: OpenRequest, cx: &mut ToolContext) -> bool {
        match item {
            OpenRequest::Text { body, .. } => {
                self.state.text = body;
                self.last_edit = Some(Instant::now());
                true
            }
            OpenRequest::File { uri, .. } => {
                tracing::debug!(%uri, current = ?self.state.id, "scratchpad: open");
                if let Some(id) = uri.strip_prefix("note://") {
                    // Quick-open hands an item to the tab that listed it,
                    // not to the tab that should show it. A tab holding
                    // another note - or the dashboard - passes the request
                    // to the shell, which focuses the note's own tab or opens
                    // one: one tab per note, and nothing typed here lost.
                    // The shell never routes a note to this tab in return
                    // (`uri_affinity` is `None` for another note, and the
                    // dashboard is never a candidate), so this cannot loop.
                    let mine = self.state.id.as_deref() == Some(id);
                    let empty = self.state.id.is_none() && self.state.text.trim().is_empty();
                    if self.home_title.is_some() || !(mine || empty) {
                        cx.open(
                            "scratchpad",
                            Some(OpenRequest::File {
                                uri: uri.clone(),
                                line: None,
                            }),
                        );
                        return true;
                    }
                    let Some(path) = find_note(&notes_dir(cx.services), id) else {
                        return false;
                    };
                    return match std::fs::read_to_string(&path) {
                        Ok(text) => {
                            self.runbook.clear();
                            self.state.id = Some(id.to_string());
                            self.saved = text.clone();
                            self.state.text = text;
                            self.last_edit = None;
                            self.path = Some(path);
                            true
                        }
                        Err(_) => false,
                    };
                }
                // A Markdown file from elsewhere starts a new note with its
                // content (the original file is not touched).
                let path = uri.strip_prefix("file://").unwrap_or(&uri);
                match std::fs::read_to_string(path) {
                    Ok(t) => {
                        self.runbook.clear();
                        self.state.id = None;
                        self.saved.clear();
                        self.state.text = t;
                        self.last_edit = Some(Instant::now());
                        true
                    }
                    Err(_) => false,
                }
            }
            _ => false,
        }
    }

    fn speakable(&self) -> Vec<Speakable> {
        let mut out = Vec::new();
        if !self.state.text.trim().is_empty() {
            out.push(Speakable::new("Note", self.state.text.clone()));
        }
        if let Some(a) = self.assistant.last_answer() {
            out.push(Speakable::new("Assistant's last answer", a));
        }
        out
    }

    fn printable(&self) -> Option<Printable> {
        (!self.state.text.trim().is_empty()).then(|| Printable {
            title: self.title().to_string(),
            subtitle: "Scratchpad".into(),
            html: hs_editor::markdown::to_html(&self.state.text),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Pinning a note from the sidebar while no tab shows it has to put
    /// it on the strip. It used to only mark it, so the pinned tab
    /// appeared at the next click on the row (BUG-0041).
    #[test]
    fn pinning_a_note_from_the_sidebar_opens_it() {
        use std::sync::Arc;

        use hs_core::paths::DataDir;
        use hs_core::runtime::NoopWaker;
        use hs_core::secrets::KdfParams;
        use hs_core::tool::Action;

        let tmp = std::env::temp_dir().join(format!("hs-scratch-{}", hs_core::new_id()));
        let paths = DataDir::resolve(Some(&tmp)).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let mut pad = Scratchpad::new(s, State::default(), None);
        let opened = |actions: &[Action]| {
            actions.iter().any(|a| {
                matches!(
                    a,
                    Action::OpenTool {
                        factory_id,
                        request: Some(OpenRequest::File { uri, .. }),
                    } if factory_id == "scratchpad" && uri == "note://n1"
                )
            })
        };

        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: s,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: true,
        };
        pad.toggle_pin("n1", &mut cx);
        assert!(pad.pins.iter().any(|p| p == "n1"), "the note is pinned");
        assert!(
            opened(&actions),
            "and opened, so the pin shows on the strip"
        );

        // Unpinning leaves the tab where it is.
        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: s,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: true,
        };
        pad.toggle_pin("n1", &mut cx);
        assert!(!pad.pins.iter().any(|p| p == "n1"));
        assert!(!opened(&actions), "unpinning opens nothing");
        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// FEAT-0262: a deleted note's toast offers Undo, and Undo - run by
    /// another Scratchpad tab, since the one that deleted it may have
    /// closed - puts the file back with its text, its time and its pin.
    #[test]
    fn an_undone_delete_puts_the_note_back_as_it_was() {
        use std::sync::Arc;

        use hs_core::paths::DataDir;
        use hs_core::runtime::NoopWaker;
        use hs_core::secrets::KdfParams;
        use hs_core::tool::Action;

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let dir = notes_dir(s);
        std::fs::create_dir_all(&dir).unwrap();
        let path = note_path(&dir, "undo-me");
        std::fs::write(&path, "# Kept\n\nevery word").unwrap();
        let then = SystemTime::now() - Duration::from_secs(86_400);
        std::fs::File::options()
            .write(true)
            .open(&path)
            .unwrap()
            .set_modified(then)
            .unwrap();
        save_pins(&dir, &["first".into(), "undo-me".into(), "last".into()]).unwrap();

        let mut pad = Scratchpad::new(s, State::default(), None);
        pad.pins = load_pins(&dir);
        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: s,
            tab_id: 1,
            env_id: None,
            actions: &mut actions,
            is_home: true,
        };
        pad.delete("undo-me", &mut cx);
        assert!(!path.exists(), "the delete is a delete");
        assert_eq!(load_pins(&dir), ["first", "last"]);
        let command = actions
            .iter()
            .find_map(|a| match a {
                Action::ToastUndo {
                    factory_id,
                    command,
                    ..
                } if factory_id == "scratchpad" => Some(command.clone()),
                _ => None,
            })
            .expect("the toast offers Undo");

        // Another tab runs the Undo.
        let mut other = Scratchpad::new(s, State::default(), None);
        let mut actions = Vec::new();
        let mut cx = ToolContext {
            services: s,
            tab_id: 2,
            env_id: None,
            actions: &mut actions,
            is_home: true,
        };
        assert!(other.run_command(&command, &mut cx));
        assert_eq!(
            std::fs::read_to_string(&path).unwrap(),
            "# Kept\n\nevery word"
        );
        let back = std::fs::metadata(&path).unwrap().modified().unwrap();
        let apart = back
            .duration_since(then)
            .or_else(|_| then.duration_since(back))
            .unwrap();
        assert!(apart < Duration::from_secs(2), "its time came back with it");
        assert_eq!(load_pins(&dir), ["first", "undo-me", "last"]);

        // Once undone, the same Undo does nothing more.
        std::fs::write(&path, "edited since").unwrap();
        assert!(other.run_command(&command, &mut cx));
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "edited since");
    }

    /// BUG-0090: asking for a rescan does not read the folder on the UI
    /// thread. The call comes back with the list as it was - nothing of
    /// the walk is applied by it - and the notes are there once the walk's
    /// answer has been taken by a later frame.
    #[test]
    fn a_rescan_is_asked_for_and_applied_by_a_later_frame() {
        use std::sync::Arc;

        use hs_core::paths::DataDir;
        use hs_core::runtime::NoopWaker;
        use hs_core::secrets::KdfParams;

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let dir = notes_dir(s);
        std::fs::create_dir_all(dir.join("Work")).unwrap();
        std::fs::write(dir.join("top.md"), "# Top").unwrap();
        std::fs::write(dir.join("Work").join("inner.md"), "# Inner").unwrap();

        let mut pad = Scratchpad::new(s, State::default(), None);
        pad.rescan(s);
        assert!(pad.notes.is_empty(), "the call applied nothing");
        assert!(!pad.scan_seen);
        assert!(pad.scanning.is_some(), "the walk was asked for");

        let deadline = Instant::now() + Duration::from_secs(30);
        while !pad.scan_seen {
            assert!(Instant::now() < deadline, "the walk never answered");
            std::thread::sleep(Duration::from_millis(5));
            pad.apply_scan();
        }
        let mut ids: Vec<&str> = pad.notes.iter().map(|n| n.id.as_str()).collect();
        ids.sort();
        assert_eq!(ids, ["inner", "top"]);
        assert_eq!(pad.folders, ["Work"]);
        assert!(pad.scanning.is_none());
    }

    /// FEAT-0242: a note shows what it is about; a deleted connection takes
    /// the link along and leaves the note.
    #[test]
    fn a_deleted_connection_drops_the_link_and_leaves_the_note() {
        use std::sync::Arc;

        use hs_core::connections::ConnectionProfile;
        use hs_core::paths::DataDir;
        use hs_core::runtime::NoopWaker;
        use hs_core::secrets::KdfParams;

        let tmp = tempfile::tempdir().unwrap();
        let paths = DataDir::resolve(Some(tmp.path())).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let conn = |name: &str| {
            let p = ConnectionProfile {
                name: name.into(),
                kind: "redis".into(),
                ..Default::default()
            };
            s.connections.write().upsert(p.clone()).unwrap();
            p.id
        };
        let (cache, other) = (conn("Shop Cache"), conn("Other"));
        let mut actions = Vec::new();
        let link = note_links::connection(s, &cache).unwrap();
        assert_eq!(link.tool, "redis");
        note_links::new_note(s, link, &mut actions);
        let dir = notes_dir(s);
        let id = list_notes(&dir)[0].id.clone();
        assert_eq!(list_notes(&dir)[0].title, "Shop Cache");
        note_links::add(&dir, &id, note_links::connection(s, &other).unwrap()).unwrap();

        let text = std::fs::read_to_string(note_path(&dir, &id)).unwrap();
        let state = State {
            id: Some(id.clone()),
            text,
            view: View::Edit,
            environment: None,
        };
        let pad = Scratchpad::new(s, state, None);
        let mut h = egui_kittest::Harness::builder()
            .with_size(egui::vec2(900.0, 600.0))
            .build_ui_state(
                |ui, (pad, fonts): &mut (Scratchpad, bool)| {
                    if !*fonts {
                        hs_ui::fonts::install(ui.ctx(), &Default::default());
                        *fonts = true;
                        return;
                    }
                    let mut actions = Vec::new();
                    let mut cx = ToolContext {
                        services: s,
                        tab_id: 1,
                        env_id: None,
                        actions: &mut actions,
                        is_home: false,
                    };
                    pad.ui(ui, &mut cx);
                },
                (pad, false),
            );
        use egui_kittest::kittest::Queryable;
        h.run_steps(3);
        assert!(h.query_by_label("Shop Cache").is_some());
        assert!(h.query_by_label("Other").is_some());

        s.connections.write().remove(&cache).unwrap();
        h.run_steps(3);
        assert!(h.query_by_label("Shop Cache").is_none());
        assert!(h.query_by_label("Other").is_some());
        let kept = std::fs::read_to_string(dir.join("links.json")).unwrap();
        assert!(!kept.contains(&cache) && kept.contains(&other), "{kept}");
        assert!(note_path(&dir, &id).is_file(), "the note stays");
    }

    /// A save looks for the note only when it is no longer where it was.
    #[test]
    fn a_note_file_is_its_own_while_it_is_named_for_it_and_there() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("abc.md");
        assert!(!is_note_file(&file, "abc"), "not written yet");
        std::fs::write(&file, "x").unwrap();
        assert!(is_note_file(&file, "abc"));
        assert!(!is_note_file(&file, "other"), "another note's id");
        std::fs::remove_file(&file).unwrap();
        assert!(!is_note_file(&file, "abc"), "moved away by another tab");
    }

    /// A folder row draws its header and body inside the horizontal layout
    /// `Reorder::row` provides. `CollapsingState::body` indents and
    /// `Ui::indent` asserts the layout is vertical, so without the
    /// `ui.vertical` wrap this panics the UI thread - which in the running
    /// app looked like a frozen window at near-zero CPU rather than a crash
    /// (BUG-0040, a regression shipped in v0.115.0).
    #[test]
    fn a_folder_level_draws_inside_a_horizontal_parent() {
        use std::sync::Arc;

        use egui_kittest::Harness;
        use hs_core::paths::DataDir;
        use hs_core::runtime::NoopWaker;
        use hs_core::secrets::KdfParams;

        let tmp = std::env::temp_dir().join(format!("hs-scratch-{}", hs_core::new_id()));
        let paths = DataDir::resolve(Some(&tmp)).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let theme = Theme::dark();
        let notes = vec![NoteMeta {
            id: "n1".into(),
            title: "a note".into(),
            modified: SystemTime::UNIX_EPOCH,
            pinned: false,
            folder: "Design".into(),
        }];
        let folders = vec!["Design".to_string()];
        let orders = std::collections::HashMap::new();
        let collapsed = std::collections::HashSet::new();

        for material in [true, false] {
            let t = Tree {
                notes: &notes,
                folders: &folders,
                orders: &orders,
                collapsed: &collapsed,
                selected: None,
                untitled: "Untitled",
                theme: &theme,
                s,
                material,
            };
            let mut harness = Harness::new_ui(|ui| {
                hs_ui::icons::install_fonts(ui.ctx());
                // The parent layout `Reorder::row` hands the folder arm.
                ui.horizontal(|ui| {
                    let mut acts = Vec::new();
                    draw_level(ui, &t, "", &mut acts);
                });
            });
            harness.run();
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// BUG-0118: a folder's row answers the pointer. Its header was the
    /// hover-only response of the row's layout since FEAT-0084, so a
    /// right-click opened no menu (no Rename, no Delete) and a click on the
    /// name did not fold it.
    #[test]
    fn a_folder_row_opens_its_menu_on_a_right_click() {
        use std::sync::Arc;

        use egui_kittest::Harness;
        use egui_kittest::kittest::Queryable;
        use hs_core::paths::DataDir;
        use hs_core::runtime::NoopWaker;
        use hs_core::secrets::KdfParams;

        let tmp = std::env::temp_dir().join(format!("hs-scratch-{}", hs_core::new_id()));
        let paths = DataDir::resolve(Some(&tmp)).unwrap();
        let boot = crate::bootstrap::services(paths, Arc::new(NoopWaker), KdfParams::FAST).unwrap();
        let s = &boot.services;
        let theme = Theme::dark();
        let folders = vec!["Design".to_string()];
        let orders = std::collections::HashMap::new();
        let collapsed = std::collections::HashSet::new();

        for material in [true, false] {
            let t = Tree {
                notes: &[],
                folders: &folders,
                orders: &orders,
                collapsed: &collapsed,
                selected: None,
                untitled: "Untitled",
                theme: &theme,
                s,
                material,
            };
            let clicked = std::cell::Cell::new(false);
            let mut harness = Harness::new_ui(|ui| {
                hs_ui::icons::install_fonts(ui.ctx());
                ui.horizontal(|ui| {
                    let mut acts = Vec::new();
                    draw_level(ui, &t, "", &mut acts);
                    if acts.iter().any(|a| matches!(a, SideAct::Collapse(_))) {
                        clicked.set(true);
                    }
                });
            });
            harness.run();
            harness.get_by_label_contains("Design").click();
            harness.run();
            assert!(
                clicked.get(),
                "a click folds the folder (material {material})"
            );
            harness.get_by_label_contains("Design").click_secondary();
            harness.run();
            for key in ["scratchpad-rename", "delete", "scratchpad-new-folder"] {
                let label = s.t(key);
                assert!(
                    harness.query_by_label_contains(&label).is_some(),
                    "the menu has {label} (material {material})"
                );
            }
        }

        let _ = std::fs::remove_dir_all(&tmp);
    }

    /// FEAT-0076: the folder count comes first, before the notes.
    #[test]
    fn the_dashboard_counts_folders_before_notes() {
        let f = dashboard_figures(3, 12, 2);
        assert_eq!(
            f.map(|x| x.2),
            ["dash-folders", "dash-notes", "dash-open-tabs"]
        );
        assert_eq!(f.map(|x| x.1), [3, 12, 2]);
    }

    /// FEAT-0076: a folder's glyph is drawn bigger than a note row's 20 px.
    #[test]
    fn a_folder_glyph_is_bigger_than_a_note_glyph() {
        let job = folder_header(
            "Work",
            egui::FontId::proportional(14.0),
            egui::Color32::WHITE,
        );
        assert_eq!(job.text, format!("{}Work", ph::FOLDER));
        let glyph = job.sections[0].format.font_id.size;
        assert!(glyph > 20.0, "{glyph}");
        assert_eq!(job.sections[1].format.font_id.size, 14.0);
    }

    #[test]
    fn title_comes_from_the_first_heading_or_line() {
        assert_eq!(title_of("# Shopping\n- milk").as_deref(), Some("Shopping"));
        assert_eq!(
            title_of("\n\n  plain first line\n").as_deref(),
            Some("plain first line")
        );
        assert_eq!(title_of("   \n"), None);
        assert_eq!(title_of("###   \nnext").as_deref(), Some("next"));
    }

    #[test]
    fn saved_order_positions_unpinned_notes() {
        let mk = |id: &str, secs: u64| NoteMeta {
            id: id.into(),
            title: id.into(),
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            pinned: false,
            folder: String::new(),
        };
        let notes = vec![mk("a", 1), mk("b", 2), mk("c", 3)];
        let out = order_notes(notes, &["b".into()], &["c".into(), "a".into()]);
        let ids: Vec<&str> = out.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["b", "c", "a"]);
    }

    #[test]
    fn pinned_notes_come_first_in_pin_order() {
        let mk = |id: &str, secs: u64| NoteMeta {
            id: id.into(),
            title: id.into(),
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            pinned: false,
            folder: String::new(),
        };
        let notes = vec![
            mk("old", 1),
            mk("new", 3),
            mk("mid", 2),
            mk("pinned-late", 0),
        ];
        let out = order_notes(notes, &["mid".into(), "pinned-late".into()], &[]);
        let ids: Vec<&str> = out.iter().map(|n| n.id.as_str()).collect();
        assert_eq!(ids, ["mid", "pinned-late", "new", "old"]);
        assert!(out[0].pinned && out[1].pinned && !out[2].pinned);
    }

    #[test]
    fn notes_are_listed_newest_first_with_titles() {
        let dir = std::env::temp_dir().join(format!("hs-notes-{}", hs_core::new_id()));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.md"), "# First\nbody").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        std::fs::write(dir.join("b.md"), "second line only").unwrap();
        std::fs::write(dir.join("ignored.txt"), "no").unwrap();
        let notes = list_notes(&dir);
        assert_eq!(notes.len(), 2);
        assert_eq!(notes[0].id, "b");
        assert_eq!(notes[0].title, "second line only");
        assert_eq!(notes[1].title, "First");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // ---- folders (depth programme phase O) -------------------------------

    /// `notes/` with a note at the top, one in `Work` and one in
    /// `Work/Sub`, plus a dot-directory that is not a folder of notes.
    fn tree() -> tempfile::TempDir {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir_all(root.join("Work").join("Sub")).unwrap();
        std::fs::create_dir_all(root.join(".git")).unwrap();
        std::fs::write(root.join("top.md"), "# Top").unwrap();
        std::fs::write(root.join("Work").join("w.md"), "# In work").unwrap();
        std::fs::write(root.join("Work").join("Sub").join("s.md"), "# Deep").unwrap();
        std::fs::write(root.join(".git").join("x.md"), "not a note").unwrap();
        dir
    }

    fn note(id: &str, folder: &str, secs: u64) -> NoteMeta {
        NoteMeta {
            id: id.into(),
            title: id.into(),
            modified: SystemTime::UNIX_EPOCH + Duration::from_secs(secs),
            pinned: false,
            folder: folder.into(),
        }
    }

    fn keys(entries: &[Entry]) -> Vec<String> {
        entries.iter().map(Entry::key).collect()
    }

    #[test]
    fn notes_and_folders_are_read_through_the_whole_tree() {
        let dir = tree();
        let mut notes: Vec<(String, String)> = list_notes(dir.path())
            .into_iter()
            .map(|n| (n.id, n.folder))
            .collect();
        notes.sort();
        assert_eq!(
            notes,
            [
                ("s".to_string(), "Work/Sub".to_string()),
                ("top".to_string(), String::new()),
                ("w".to_string(), "Work".to_string()),
            ],
            "every note, with the folder it sits in; nothing from .git"
        );
        assert_eq!(list_folders(dir.path()), ["Work", "Work/Sub"]);
    }

    #[test]
    fn a_note_is_found_wherever_it_was_moved() {
        let dir = tree();
        let root = dir.path();
        assert_eq!(find_note(root, "top"), Some(root.join("top.md")));
        assert_eq!(
            find_note(root, "s"),
            Some(root.join("Work").join("Sub").join("s.md"))
        );
        assert_eq!(find_note(root, "missing"), None);
    }

    #[test]
    fn a_moved_note_keeps_its_id_and_its_content() {
        let dir = tree();
        let root = dir.path();
        move_note(root, "top", "Work/Sub").unwrap();
        assert!(!root.join("top.md").exists(), "the old file is gone");
        let moved = root.join("Work").join("Sub").join("top.md");
        assert_eq!(std::fs::read_to_string(moved).unwrap(), "# Top");
        // Back to the top level.
        move_note(root, "top", "").unwrap();
        assert_eq!(find_note(root, "top"), Some(root.join("top.md")));
    }

    #[test]
    fn a_level_holds_its_own_folders_and_unpinned_notes() {
        let folders = vec!["B".to_string(), "a".into(), "B/inner".into()];
        let mut pinned = note("pinned", "", 9);
        pinned.pinned = true;
        let notes = vec![
            note("old", "", 1),
            note("new", "", 3),
            pinned,
            note("elsewhere", "B", 5),
        ];
        // Nothing saved: folders by name (case ignored), then notes newest
        // first. Pinned notes and other levels' rows are not here.
        let top = level_entries("", &notes, &folders, &[]);
        assert_eq!(keys(&top), ["/a", "/B", "new", "old"]);
        let inside = level_entries("B", &notes, &folders, &[]);
        assert_eq!(keys(&inside), ["/inner", "elsewhere"]);
    }

    #[test]
    fn a_saved_order_is_kept_and_new_rows_come_first() {
        let folders = vec!["F".to_string()];
        let notes = vec![note("a", "", 1), note("b", "", 2), note("fresh", "", 9)];
        // `fresh` was made after the order was saved, so it is not in it.
        let order = vec!["b".to_string(), "/F".into(), "a".into()];
        let level = level_entries("", &notes, &folders, &order);
        assert_eq!(keys(&level), ["fresh", "b", "/F", "a"]);
    }

    #[test]
    fn an_order_saved_before_folders_existed_still_reads() {
        // The old `order.json` held note ids and nothing else.
        let notes = vec![note("a", "", 1), note("b", "", 2)];
        let level = level_entries("", &notes, &[], &["a".to_string(), "b".into()]);
        assert_eq!(keys(&level), ["a", "b"]);
    }

    #[test]
    fn a_new_folder_whose_name_is_taken_gets_the_usual_suffix() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        assert_eq!(create_folder(root, "", "Work").unwrap(), "Work");
        assert_eq!(create_folder(root, "", "Work").unwrap(), "Work 001");
        assert_eq!(create_folder(root, "Work", "Inner").unwrap(), "Work/Inner");
        // `work` and `Work` are one folder on Windows and macOS.
        assert_eq!(create_folder(root, "", "work").unwrap(), "work 002");
        assert!(
            create_folder(root, "", "   ").is_err(),
            "a folder needs a name"
        );
    }

    #[test]
    fn renaming_a_folder_only_in_case_is_not_a_clash() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        create_folder(root, "", "work").unwrap();
        assert_eq!(rename_folder(root, "work", "Work").unwrap(), "Work");
        create_folder(root, "", "Home").unwrap();
        assert_eq!(rename_folder(root, "Home", "WORK").unwrap(), "WORK 001");
    }

    #[test]
    fn a_folder_moves_with_everything_in_it_but_never_into_itself() {
        let dir = tree();
        let root = dir.path();
        assert!(move_folder(root, "Work", "Work").is_err());
        assert!(move_folder(root, "Work", "Work/Sub").is_err());

        create_folder(root, "", "Archive").unwrap();
        assert_eq!(
            move_folder(root, "Work", "Archive").unwrap(),
            "Archive/Work"
        );
        assert_eq!(
            find_note(root, "s"),
            Some(root.join("Archive").join("Work").join("Sub").join("s.md")),
            "the folder took its notes with it"
        );
        // A destination that already has a folder of that name.
        create_folder(root, "", "Work").unwrap();
        assert_eq!(
            move_folder(root, "Work", "Archive").unwrap(),
            "Archive/Work 001"
        );
    }

    #[test]
    fn collapsed_folders_follow_a_rename() {
        let set: std::collections::HashSet<String> =
            ["Work".to_string(), "Work/Sub".into(), "Workshop".into()]
                .into_iter()
                .collect();
        let moved = remap_folders(&set, "Work", "Archive/Work");
        assert!(moved.contains("Archive/Work") && moved.contains("Archive/Work/Sub"));
        // A sibling whose name merely starts the same way is left alone.
        assert!(moved.contains("Workshop"));
        assert!(!moved.contains("Work"));
    }

    #[test]
    fn a_folder_name_is_one_every_platform_accepts() {
        assert_eq!(folder_name("Work").as_deref(), Some("Work"));
        assert_eq!(folder_name("a/b\\c").as_deref(), Some("a_b_c"));
        assert_eq!(folder_name("Work. ").as_deref(), Some("Work"));
        assert_eq!(folder_name(""), None);
        assert_eq!(folder_name("."), None);
        assert_eq!(folder_name(".."), None);
    }

    #[test]
    fn a_folder_holds_only_what_is_inside_it() {
        assert!(is_within("Work", "Work"));
        assert!(is_within("Work", "Work/Sub"));
        assert!(is_within("work", "Work/Sub"), "case is ignored, as on disk");
        assert!(!is_within("Work", "Workshop"));
        assert!(!is_within("Work/Sub", "Work"));
    }
}
