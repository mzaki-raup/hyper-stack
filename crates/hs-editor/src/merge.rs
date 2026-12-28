//! The three-way merge editor (editor.md §4.7): what each side made of a
//! conflicted file beside what both began from, and the result under them,
//! which can be edited. The Editor and the Git activity both show it.

use std::ops::Range;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use egui::Color32;
use hs_core::services::Services;
use hs_core::tool::{ToastLevel, ToolContext};
use hs_git::conflict::{Choice, Parsed, Segment, Versions};
use hs_git::merge::Chunk;
use hs_git::write::ConflictSide;
use hs_ui::dialog::DialogResult;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use parking_lot::Mutex;

use crate::buffer::{Edit, EditKind};
use crate::view::EditorTheme;
use crate::{Buffer, Cursors, EditorView, languages};

/// The commands of the merge editor: id and palette name. They are offered
/// while one is in front.
pub const COMMANDS: [(&str, &str); 7] = [
    ("merge.next", "Merge: Next Conflict"),
    ("merge.previous", "Merge: Previous Conflict"),
    ("merge.ours", "Merge: Take Ours"),
    ("merge.theirs", "Merge: Take Theirs"),
    ("merge.both", "Merge: Take Both"),
    ("merge.base", "Merge: Keep Base"),
    ("merge.resolve", "Merge: Save and Mark Resolved"),
];

/// What a conflict takes from the sides.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Take {
    Ours,
    Theirs,
    /// Ours, then theirs.
    Both,
    /// Neither side's change.
    Base,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Status {
    Open,
    Taken(Take),
    /// The user's own text.
    Own,
}

struct Conflict {
    base: String,
    ours: String,
    theirs: String,
    /// What was taken last. It says nothing once the text is another.
    taken: Option<Take>,
}

impl Conflict {
    fn text(&self, take: Take) -> String {
        match take {
            Take::Ours => self.ours.clone(),
            Take::Theirs => self.theirs.clone(),
            Take::Base => self.base.clone(),
            Take::Both => {
                let gap = !self.ours.is_empty() && !self.ours.ends_with('\n');
                format!(
                    "{}{}{}",
                    self.ours,
                    if gap { "\n" } else { "" },
                    self.theirs
                )
            }
        }
    }
}

/// The merged text and what is still to be decided in it. The conflicts
/// are the buffer's regions, which move with the text.
struct Merge {
    conflicts: Vec<Conflict>,
    result: Buffer,
    /// The conflict that is being looked at.
    current: usize,
    ours_label: String,
    theirs_label: String,
    /// Per side (ours, base, theirs): its text, where each conflict is in
    /// it, and what it alone changed, as lines.
    sides: [SideText; 3],
    /// The file on disk is not as Git left it.
    changed_on_disk: bool,
}

#[derive(Default)]
struct SideText {
    text: String,
    conflicts: Vec<Range<usize>>,
    changes: Vec<Range<usize>>,
    lines: usize,
}

impl SideText {
    fn push(&mut self, text: &str) -> Range<usize> {
        let from = self.lines;
        self.text.push_str(text);
        self.lines += text.matches('\n').count();
        // A last line without a line break is a line too.
        let to = self.lines + usize::from(!text.is_empty() && !text.ends_with('\n'));
        from..to
    }
}

impl Merge {
    fn new(v: &Versions) -> Option<Self> {
        let decode = |bytes: &Option<Vec<u8>>| Buffer::from_bytes(bytes.as_deref().unwrap_or(&[]));
        let (ours, theirs) = (decode(&v.ours), decode(&v.theirs));
        let (ours_text, theirs_text) = (ours.text(), theirs.text());
        let base_text = decode(&v.base).text();
        if [&ours_text, &theirs_text, &base_text]
            .iter()
            .any(|t| t.contains('\0'))
        {
            return None;
        }
        let mut sides: [SideText; 3] = Default::default();
        let mut merged = String::new();
        // Counted along: from the start each time would be slow in a large
        // file with many conflicts.
        let mut at = 0;
        let mut conflicts = Vec::new();
        let mut regions = Vec::new();
        for chunk in hs_git::merge::merge(&base_text, &ours_text, &theirs_text) {
            let (o, b, t, taken) = match chunk {
                Chunk::Same(s) => (s.clone(), s.clone(), s.clone(), s),
                Chunk::Ours { base, ours } => (ours.clone(), base.clone(), base, ours),
                Chunk::Theirs { base, theirs } => (base.clone(), base, theirs.clone(), theirs),
                Chunk::Conflict { base, ours, theirs } => {
                    for (side, text) in sides.iter_mut().zip([&ours, &base, &theirs]) {
                        let lines = side.push(text);
                        side.conflicts.push(lines);
                    }
                    let n = base.chars().count();
                    regions.push((at, at + n));
                    at += n;
                    merged.push_str(&base);
                    conflicts.push(Conflict {
                        base,
                        ours,
                        theirs,
                        taken: None,
                    });
                    continue;
                }
            };
            let changed = [o != b, o != b || t != b, t != b];
            for ((side, text), changed) in sides.iter_mut().zip([&o, &b, &t]).zip(changed) {
                let lines = side.push(text);
                if changed {
                    side.changes.push(lines);
                }
            }
            at += taken.chars().count();
            merged.push_str(&taken);
        }
        let on_disk = v.on_disk.as_ref().map(|_| decode(&v.on_disk).text());
        let parsed = on_disk.as_deref().map(hs_git::conflict::parse);
        let mut merge = Self {
            conflicts,
            result: Buffer::from_text(""),
            current: 0,
            ours_label: String::new(),
            theirs_label: String::new(),
            sides,
            changed_on_disk: false,
        };
        if let (Some(text), Some(parsed)) = (on_disk, parsed) {
            let first = parsed.segments.iter().find_map(|s| match s {
                Segment::Conflict(c) => Some(c),
                Segment::Context(_) => None,
            });
            if let Some(c) = first {
                merge.ours_label = c.ours_label.clone();
                merge.theirs_label = c.theirs_label.clone();
                merge.changed_on_disk =
                    [(Choice::Ours, Take::Ours), (Choice::Theirs, Take::Theirs)]
                        .into_iter()
                        .any(|(choice, take)| {
                            one_side(&parsed, choice) != merge.all(&merged, &regions, take)
                        });
            } else if !merge.conflicts.is_empty() {
                // Settled by hand, or saved from here: that is the result.
                merged = text;
                merge.conflicts.clear();
                regions.clear();
                for side in &mut merge.sides {
                    let was = std::mem::take(&mut side.conflicts);
                    side.changes.extend(was);
                }
            }
        }
        merge.result = Buffer::from_text(&merged);
        merge.result.encoding = ours.encoding;
        merge.result.eol = ours.eol;
        merge.result.set_regions(regions);
        Some(merge)
    }

    /// The merged text with every conflict taking the same.
    fn all(&self, merged: &str, regions: &[(usize, usize)], take: Take) -> String {
        let mut rest = merged.chars();
        let mut at = 0;
        let mut out = String::with_capacity(merged.len());
        for (c, (start, end)) in self.conflicts.iter().zip(regions) {
            out.extend(rest.by_ref().take(start - at));
            out.push_str(&c.text(take));
            rest.by_ref().take(end - start).for_each(drop);
            at = *end;
        }
        out.extend(rest);
        out
    }

    fn status(&self, i: usize) -> Status {
        let (start, end) = self.result.regions()[i];
        let c = &self.conflicts[i];
        let text = self.result.slice(start, end);
        match c.taken {
            Some(take) if text == c.text(take) => Status::Taken(take),
            _ if text == c.base => Status::Open,
            _ => Status::Own,
        }
    }

    /// The edits that make conflicts take a side, the last first.
    fn take(&mut self, which: Range<usize>, take: Take) -> Vec<(usize, usize, String)> {
        let mut edits = Vec::new();
        for i in which.rev() {
            let (start, end) = self.result.regions()[i];
            self.conflicts[i].taken = Some(take);
            let text = self.conflicts[i].text(take);
            if self.result.slice(start, end) != text {
                edits.push((start, end, text));
            }
        }
        edits
    }

    /// The file to write: a conflict that is still open goes in with Git's
    /// markers, so that nothing takes it for settled.
    fn to_bytes(&self) -> Vec<u8> {
        let mut out = Buffer::from_text(&self.result.text());
        out.encoding = self.result.encoding;
        out.eol = self.result.eol;
        let line = |text: &str| match text {
            "" => String::new(),
            t if t.ends_with('\n') => t.to_string(),
            t => format!("{t}\n"),
        };
        let mut edits = Vec::new();
        for (i, c) in self.conflicts.iter().enumerate().rev() {
            if self.status(i) == Status::Open {
                let (start, end) = self.result.regions()[i];
                edits.push(Edit {
                    pos: start,
                    removed: self.result.slice(start, end),
                    inserted: format!(
                        "<<<<<<< {}\n{}=======\n{}>>>>>>> {}\n",
                        self.ours_label,
                        line(&c.ours),
                        line(&c.theirs),
                        self.theirs_label
                    ),
                });
            }
        }
        out.apply(edits, EditKind::Other, Vec::new(), Vec::new());
        out.to_bytes()
    }
}

/// A file with markers, every block taking one side.
fn one_side(parsed: &Parsed, choice: Choice) -> String {
    let choices = vec![choice; parsed.conflicts()];
    hs_git::conflict::resolve(parsed, &choices).unwrap_or_default()
}

/// Why a file is not merged by lines.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Whole {
    OursDeleted,
    TheirsDeleted,
    BothDeleted,
    NotText,
}

enum Loaded {
    Merge(Box<Merge>),
    Whole(Whole),
}

fn load(root: &Path, path: &str) -> Result<Loaded, String> {
    let v = hs_git::conflict::versions(root, path).map_err(|e| e.to_string())?;
    let whole = match (&v.ours, &v.theirs) {
        // Resolved meanwhile, in a terminal.
        (None, None) if v.base.is_none() => return Err(String::new()),
        (None, None) => Whole::BothDeleted,
        (None, _) => Whole::OursDeleted,
        (_, None) => Whole::TheirsDeleted,
        _ if v.special => Whole::NotText,
        _ => match Merge::new(&v) {
            Some(merge) => return Ok(Loaded::Merge(Box::new(merge))),
            None => Whole::NotText,
        },
    };
    Ok(Loaded::Whole(whole))
}

/// One of the three texts above the result.
struct Column {
    buf: Buffer,
    cursors: Cursors,
    view: EditorView,
}

struct Open {
    merge: Merge,
    columns: [Column; 3],
    cursors: Cursors,
    view: EditorView,
    /// Each conflict's status, and the version of the result it is for.
    status: (u64, Vec<Status>),
    show_base: Option<bool>,
}

enum State {
    Loading,
    Failed(String),
    Whole(Whole),
    Open(Box<Open>),
}

/// What a write in the background is for.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Work {
    Save,
    Resolve,
}

type Slot<T> = Arc<Mutex<Option<T>>>;

/// The merge editor of one conflicted file.
pub struct MergePane {
    root: PathBuf,
    path: String,
    id: egui::Id,
    state: State,
    loaded: Slot<Result<Loaded, String>>,
    working: Option<Work>,
    /// Keeping this side deletes the file: asked about first.
    deleting: Option<ConflictSide>,
    worked: Slot<Result<(), String>>,
}

/// What the pane's owner has to do.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MergeEvent {
    /// The file on disk was written; it is still in conflict.
    Saved,
    /// The file is staged: there is nothing left to show.
    Resolved,
}

impl MergePane {
    pub fn new(s: &Services, root: PathBuf, path: String) -> Self {
        let pane = Self {
            id: egui::Id::new(("merge", hs_core::new_id())),
            state: State::Loading,
            loaded: Slot::default(),
            working: None,
            deleting: None,
            worked: Slot::default(),
            root,
            path,
        };
        let (root, path, slot) = (pane.root.clone(), pane.path.clone(), pane.loaded.clone());
        s.runtime
            .spawn_blocking(move || *slot.lock() = Some(load(&root, &path)));
        pane
    }

    pub fn path(&self) -> &str {
        &self.path
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Whether anything was decided or typed that is not in the file yet.
    pub fn dirty(&self) -> bool {
        matches!(&self.state, State::Open(o) if o.merge.result.dirty())
    }

    /// One of [`COMMANDS`], or Save. Returns whether it was.
    pub fn command(&mut self, id: &str, s: &Services) -> bool {
        if id == "file.save" {
            self.write(Work::Save, s);
            return true;
        }
        let ours = COMMANDS.iter().any(|(known, _)| *known == id);
        let State::Open(open) = &mut self.state else {
            return ours;
        };
        match id {
            "merge.next" => open.step(true),
            "merge.previous" => open.step(false),
            "merge.ours" => open.take_current(Take::Ours),
            "merge.theirs" => open.take_current(Take::Theirs),
            "merge.both" => open.take_current(Take::Both),
            "merge.base" => open.take_current(Take::Base),
            "merge.resolve" => self.write(Work::Resolve, s),
            _ => return false,
        }
        true
    }

    /// Write the file as it stands; an open conflict keeps its markers.
    fn write(&mut self, work: Work, s: &Services) {
        let State::Open(open) = &mut self.state else {
            return;
        };
        open.count();
        if self.working.is_some() || work == Work::Resolve && open.left() > 0 {
            return;
        }
        let bytes = open.merge.to_bytes();
        open.merge.result.mark_saved();
        open.merge.changed_on_disk = false;
        let (root, path) = (self.root.clone(), self.path.clone());
        self.work(work, s, move || {
            std::fs::write(root.join(&path), bytes).map_err(|e| e.to_string())?;
            if work == Work::Resolve {
                hs_git::write::stage(&root, &[&path]).map_err(|e| e.to_string())?;
            }
            Ok(())
        });
    }

    fn keep(&mut self, side: ConflictSide, s: &Services) {
        let (root, path) = (self.root.clone(), self.path.clone());
        self.work(Work::Resolve, s, move || {
            hs_git::conflict::keep(&root, &path, side).map_err(|e| e.to_string())
        });
    }

    fn work(
        &mut self,
        work: Work,
        s: &Services,
        run: impl FnOnce() -> Result<(), String> + Send + 'static,
    ) {
        self.working = Some(work);
        let slot = self.worked.clone();
        s.runtime.spawn_blocking(move || *slot.lock() = Some(run()));
    }

    fn poll(&mut self, dark: bool, cx: &mut ToolContext) -> Option<MergeEvent> {
        let s = cx.services;
        let loaded = self.loaded.lock().take();
        if let Some(loaded) = loaded {
            self.state = match loaded {
                Ok(Loaded::Merge(merge)) => {
                    State::Open(Box::new(Open::new(*merge, self.id, &self.path, dark, s)))
                }
                Ok(Loaded::Whole(why)) => State::Whole(why),
                Err(e) if e.is_empty() => State::Failed(s.t("merge-no-conflict")),
                Err(e) => State::Failed(e),
            };
        }
        let worked = self.worked.lock().take()?;
        let work = self.working.take()?;
        if let Err(e) = worked {
            cx.toast(ToastLevel::Error, e);
            if let State::Open(open) = &mut self.state {
                open.merge.result.mark_modified_externally();
            }
            return None;
        }
        let (event, said) = match work {
            Work::Save => (MergeEvent::Saved, "merge-saved"),
            Work::Resolve => (MergeEvent::Resolved, "git-conflict-resolved"),
        };
        cx.toast(ToastLevel::Success, s.t(said));
        Some(event)
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        cx: &mut ToolContext,
    ) -> Option<MergeEvent> {
        let event = self.poll(theme.dark, cx);
        let s = cx.services;
        if self.working.is_some() || matches!(self.state, State::Loading) {
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(50));
        }
        let idle = self.working.is_none();
        let mut keep = None;
        let mut write = None;
        match &mut self.state {
            State::Loading => form::pane(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.spinner();
                    ui.label(s.t("git-conflict-loading"));
                });
            }),
            State::Failed(e) => form::pane(ui, |ui| form::note(ui, theme, ph::WARNING, e)),
            State::Whole(why) => form::pane(ui, |ui| {
                ui.label(egui::RichText::new(&self.path).strong());
                ui.add_space(form::ROW_GAP);
                form::note(
                    ui,
                    theme,
                    ph::WARNING,
                    &s.t(match why {
                        Whole::OursDeleted => "merge-ours-deleted",
                        Whole::TheirsDeleted => "merge-theirs-deleted",
                        Whole::BothDeleted => "merge-both-deleted",
                        Whole::NotText => "merge-not-text",
                    }),
                );
                ui.add_space(form::ROW_GAP);
                ui.horizontal_wrapped(|ui| {
                    ui.spacing_mut().item_spacing.x = form::BUTTON_GAP;
                    let delete = (ph::TRASH, "merge-delete");
                    let keep_file = |side| (ph::CHECK, side);
                    let (ours, theirs) = match why {
                        Whole::OursDeleted => (Some(delete), Some(keep_file("git-keep-theirs"))),
                        Whole::TheirsDeleted => (Some(keep_file("git-keep-ours")), Some(delete)),
                        Whole::BothDeleted => (Some(delete), None),
                        Whole::NotText => (
                            Some(keep_file("git-keep-ours")),
                            Some(keep_file("git-keep-theirs")),
                        ),
                    };
                    for (side, button) in
                        [(ConflictSide::Ours, ours), (ConflictSide::Theirs, theirs)]
                    {
                        if let Some((icon, label)) = button
                            && ui
                                .add_enabled(idle, |ui: &mut egui::Ui| {
                                    form::button(ui, theme, icon, &s.t(label))
                                })
                                .clicked()
                        {
                            if label == "merge-delete" {
                                self.deleting = Some(side);
                            } else {
                                keep = Some(side);
                            }
                        }
                    }
                });
            }),
            State::Open(open) => write = open.ui(ui, theme, s, &self.path, idle),
        }
        if let Some(side) = self.deleting {
            match hs_ui::dialog::confirm(
                ui.ctx(),
                theme,
                "merge-delete",
                &s.t("merge-delete"),
                &s.i18n.t_args("merge-delete-body", &[("path", &self.path)]),
                &s.t("merge-delete"),
                &s.t("cancel"),
                true,
            ) {
                DialogResult::Ok => {
                    self.deleting = None;
                    keep = Some(side);
                }
                DialogResult::Cancel => self.deleting = None,
                DialogResult::Open => {}
            }
        }
        if let Some(side) = keep {
            self.keep(side, s);
        }
        if let Some(work) = write {
            self.write(work, s);
        }
        event
    }
}

/// Bring the merge editor of a file to the front (the last of `panes`),
/// with what was decided in it before.
pub fn open(panes: &mut Vec<MergePane>, s: &Services, root: &Path, path: &str) {
    let known = panes.iter().position(|p| p.root == root && p.path == path);
    let pane = match known.map(|i| panes.remove(i)) {
        // What nothing was decided in is read again: Git may have moved on.
        Some(pane) if pane.dirty() || pane.working.is_some() => pane,
        _ => MergePane::new(s, root.to_path_buf(), path.to_string()),
    };
    panes.push(pane);
}

/// Close the merge editors of a repository whose file is not in conflict any
/// more: the merge was aborted, or the file settled elsewhere. Returns
/// whether the one in front went.
pub fn keep_conflicted(
    panes: &mut Vec<MergePane>,
    root: &Path,
    conflicted: impl Fn(&str) -> bool,
) -> bool {
    let stays = |p: &MergePane| p.root != root || p.working.is_some() || conflicted(&p.path);
    let front_goes = panes.last().is_some_and(|p| !stays(p));
    panes.retain(stays);
    front_goes
}

/// Lines of the result that a range of its characters covers.
fn lines(buf: &Buffer, (start, end): (usize, usize)) -> Range<usize> {
    let from = buf.char_to_line_col(start).0;
    if start == end {
        return from..from;
    }
    from..buf.char_to_line_col(end - 1).0 + 1
}

impl Open {
    fn new(merge: Merge, id: egui::Id, path: &str, dark: bool, s: &Services) -> Self {
        let settings = s.settings.read();
        let (size, paste) = (
            settings.editor.font_size,
            settings.editor.right_click_copy_paste,
        );
        drop(settings);
        let view = |name: &str, read_only: bool| {
            let mut v = EditorView::new(id.with(name), languages::detect(path), dark, size);
            v.read_only = read_only;
            v.right_click_copy_paste = paste;
            v
        };
        let column = |i: usize, name: &str| Column {
            buf: Buffer::from_text(&merge.sides[i].text),
            cursors: Cursors::single(0),
            view: view(name, true),
        };
        let columns = [column(0, "ours"), column(1, "base"), column(2, "theirs")];
        let mut open = Self {
            columns,
            cursors: Cursors::single(0),
            view: view("result", false),
            status: (u64::MAX, Vec::new()),
            show_base: None,
            merge,
        };
        open.go_to(0);
        open
    }

    /// Bring the statuses up to date with the text.
    fn count(&mut self) {
        let version = self.merge.result.version();
        if self.status.0 != version {
            let all = (0..self.merge.conflicts.len()).map(|i| self.merge.status(i));
            self.status = (version, all.collect());
        }
    }

    fn left(&self) -> usize {
        self.status.1.iter().filter(|s| **s == Status::Open).count()
    }

    /// Show a conflict in all four texts.
    fn go_to(&mut self, i: usize) {
        let Some(&(start, _)) = self.merge.result.regions().get(i) else {
            return;
        };
        self.merge.current = i;
        self.cursors = Cursors::single(start);
        self.view.centre_cursor();
        for (column, side) in self.columns.iter_mut().zip(&self.merge.sides) {
            let at = column.buf.line_start(side.conflicts[i].start);
            column.cursors = Cursors::single(at);
            column.view.centre_cursor();
        }
    }

    fn step(&mut self, forward: bool) {
        let n = self.merge.conflicts.len();
        if n > 0 {
            let by = if forward { 1 } else { n - 1 };
            self.go_to((self.merge.current + by) % n);
        }
    }

    fn take_current(&mut self, take: Take) {
        let i = self.merge.current;
        if i < self.merge.conflicts.len() {
            self.take(i..i + 1, take);
        }
    }

    fn take(&mut self, which: Range<usize>, take: Take) {
        let edits = self.merge.take(which, take);
        self.status.0 = u64::MAX;
        self.view
            .apply_edits(&mut self.merge.result, &mut self.cursors, &edits, None);
        // Beside the conflict it was, wherever the edits left the cursor.
        self.go_to(self.merge.current);
    }

    fn ui(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        path: &str,
        idle: bool,
    ) -> Option<Work> {
        self.count();
        let mut write = None;
        let show_base = self.show_base.unwrap_or(ui.available_width() >= 900.0);
        let total = self.merge.conflicts.len();
        let left = self.left();
        egui::Frame::new()
            .inner_margin(egui::Margin::symmetric(
                form::PANE_MARGIN as i8,
                form::PANE_GAP as i8,
            ))
            .show(ui, |ui| {
                form::centred_row_wrapped(ui, |ui| {
                    ui.label(egui::RichText::new(path).strong());
                    let (text, colour) = if total == 0 {
                        (s.t("merge-settled"), theme.text_muted)
                    } else {
                        let n = |n: usize| n.to_string();
                        let args = [
                            ("current", n(self.merge.current + 1)),
                            ("total", n(total)),
                            ("left", n(left)),
                        ];
                        let args: Vec<(&str, &str)> =
                            args.iter().map(|(k, v)| (*k, v.as_str())).collect();
                        let (key, colour) = if left > 0 {
                            ("merge-position", theme.warning)
                        } else {
                            ("merge-position-done", theme.success)
                        };
                        (s.i18n.t_args(key, &args), colour)
                    };
                    ui.label(egui::RichText::new(text).color(colour));
                });
                if self.merge.changed_on_disk {
                    ui.add_space(form::ROW_GAP);
                    form::note(ui, theme, ph::WARNING, &s.t("merge-changed-on-disk"));
                }
                ui.add_space(form::PANE_GAP);
                write = self.toolbar(ui, theme, s, idle, show_base);
            });
        ui.separator();
        let height = ui.available_height();
        egui::Panel::top(self.view.id.with("sides"))
            .frame(egui::Frame::new())
            .default_size((height * 0.45).max(100.0))
            .size_range(80.0..=(height - 120.0).max(80.0))
            .resizable(true)
            .show(ui, |ui| self.sides(ui, theme, s, show_base));
        heading(ui, theme, &s.t("merge-result"), "", theme.text);
        let regions = self.merge.result.regions().iter();
        self.view.bands = regions
            .zip(&self.status.1)
            .enumerate()
            .map(|(i, (region, status))| {
                let colour = match status {
                    Status::Open => theme.warning,
                    Status::Taken(Take::Ours) => theme.success,
                    Status::Taken(Take::Theirs) => theme.secondary,
                    _ => theme.accent,
                };
                let strong = i == self.merge.current;
                (lines(&self.merge.result, *region), tint(colour, strong))
            })
            .collect();
        let colours = EditorTheme::for_theme(theme);
        let r = self
            .view
            .show(ui, &mut self.merge.result, &mut self.cursors, &colours);
        if r.save_requested && idle {
            write = Some(Work::Save);
        }
        // The conflict the cursor is in is the current one.
        let head = self.cursors.primary().head;
        let regions = self.merge.result.regions();
        if let Some(i) = regions.iter().position(|r| r.0 <= head && head < r.1) {
            self.merge.current = i;
        }
        write
    }

    fn toolbar(
        &mut self,
        ui: &mut egui::Ui,
        theme: &Theme,
        s: &Services,
        idle: bool,
        show_base: bool,
    ) -> Option<Work> {
        let mut write = None;
        let total = self.merge.conflicts.len();
        let ready = idle && self.left() == 0;
        ui.horizontal_wrapped(|ui| {
            hs_ui::toolbar::strip_style(ui);
            let mut base = show_base;
            if form::toggle_value(
                ui,
                &mut base,
                format!("{} {}", ph::COLUMNS, s.t("merge-base")),
            )
            .tip(s.t("merge-base-tip"))
            .clicked()
            {
                self.show_base = Some(base);
            }
            ui.separator();
            let some = total > 0 && idle;
            let button = |ui: &mut egui::Ui, on: bool, icon: &str, label: &str, tip: &str| {
                ui.add_enabled(on, |ui: &mut egui::Ui| {
                    hs_ui::toolbar::btn(ui, theme, icon, &s.t(label))
                })
                .tip(s.t(tip))
                .clicked()
            };
            for (forward, icon, label, tip) in [
                (false, ph::ARROW_UP, "merge-previous", "merge-previous-tip"),
                (true, ph::ARROW_DOWN, "merge-next", "merge-next-tip"),
            ] {
                if button(ui, some, icon, label, tip) {
                    self.step(forward);
                }
            }
            ui.separator();
            for (take, icon, label, tip) in [
                (
                    Take::Ours,
                    ph::ARROW_LEFT,
                    "merge-take-ours",
                    "merge-take-ours-tip",
                ),
                (
                    Take::Theirs,
                    ph::ARROW_RIGHT,
                    "merge-take-theirs",
                    "merge-take-theirs-tip",
                ),
                (
                    Take::Both,
                    ph::ARROWS_LEFT_RIGHT,
                    "merge-take-both",
                    "merge-take-both-tip",
                ),
                (
                    Take::Base,
                    ph::ARROW_COUNTER_CLOCKWISE,
                    "merge-keep-base",
                    "merge-keep-base-tip",
                ),
            ] {
                if button(ui, some, icon, label, tip) {
                    self.take_current(take);
                }
            }
            ui.separator();
            for (take, icon, label, tip) in [
                (
                    Take::Ours,
                    ph::ARROW_FAT_LEFT,
                    "git-conflict-all-ours",
                    "merge-all-ours-tip",
                ),
                (
                    Take::Theirs,
                    ph::ARROW_FAT_RIGHT,
                    "git-conflict-all-theirs",
                    "merge-all-theirs-tip",
                ),
            ] {
                if button(ui, some, icon, label, tip) {
                    self.take(0..total, take);
                }
            }
            ui.separator();
            if button(ui, idle, ph::FLOPPY_DISK, "merge-save", "merge-save-tip") {
                write = Some(Work::Save);
            }
            let tip = if self.left() == 0 {
                "merge-resolve-tip"
            } else {
                "merge-resolve-left-tip"
            };
            if button(ui, ready, ph::CHECK, "git-conflict-save", tip) {
                write = Some(Work::Resolve);
            }
        });
        write
    }

    fn sides(&mut self, ui: &mut egui::Ui, theme: &Theme, s: &Services, show_base: bool) {
        let names = [
            (
                s.t("git-conflict-ours"),
                self.merge.ours_label.as_str(),
                theme.success,
            ),
            (s.t("merge-base"), "", theme.text_muted),
            (
                s.t("git-conflict-theirs"),
                self.merge.theirs_label.as_str(),
                theme.secondary,
            ),
        ];
        let colours = EditorTheme::for_theme(theme);
        let shown = if show_base { 3.0 } else { 2.0 };
        // The columns are laid out by hand; the panel is as tall as this.
        let mut left = ui.available_rect_before_wrap();
        ui.expand_to_include_rect(left);
        let gap = 1.0;
        let width = (left.width() - gap * (shown - 1.0)) / shown;
        let mut clicked = None;
        let all = self.columns.iter_mut().zip(&self.merge.sides).zip(names);
        for (i, ((column, side), (name, label, colour))) in all.enumerate() {
            if i == 1 && !show_base {
                continue;
            }
            let (rect, rest) = left.split_left_right_at_x(left.left() + width);
            left = rest;
            left.min.x += gap;
            if left.width() > 1.0 {
                ui.painter().vline(
                    rect.right(),
                    rect.y_range(),
                    egui::Stroke::new(gap, theme.border),
                );
            }
            let mut ui = ui.new_child(egui::UiBuilder::new().id_salt(i).max_rect(rect));
            // Each column's text stays in its own column.
            ui.set_clip_rect(rect.intersect(ui.clip_rect()));
            heading(&mut ui, theme, &name, label, colour);
            let current = self.merge.current;
            let conflicts = side.conflicts.iter().enumerate();
            column.view.bands = conflicts
                .map(|(n, lines)| (lines.clone(), tint(colour, n == current)))
                .chain(
                    side.changes
                        .iter()
                        .map(|l| (l.clone(), tint(theme.text_muted, false))),
                )
                .collect();
            let before = column.cursors.primary().head;
            column
                .view
                .show(&mut ui, &mut column.buf, &mut column.cursors, &colours);
            let head = column.cursors.primary().head;
            if head != before {
                // A click on a conflict makes it the one to decide.
                let line = column.buf.char_to_line_col(head).0;
                clicked = side.conflicts.iter().position(|c| c.contains(&line));
            }
        }
        if let Some(i) = clicked.filter(|i| *i != self.merge.current) {
            self.go_to(i);
        }
    }
}

fn tint(colour: Color32, strong: bool) -> Color32 {
    colour.linear_multiply(if strong { 0.24 } else { 0.10 })
}

fn heading(ui: &mut egui::Ui, theme: &Theme, name: &str, label: &str, colour: Color32) {
    egui::Frame::new()
        .inner_margin(egui::Margin::symmetric(form::PANE_MARGIN as i8, 6))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(name).strong().color(colour));
                if !label.is_empty() {
                    ui.add(
                        egui::Label::new(egui::RichText::new(label).color(theme.text_muted))
                            .truncate(),
                    );
                }
            });
        });
}

#[cfg(test)]
mod tests {
    use super::*;

    const BASE: &str = "one\ntwo\nthree\nfour\nfive\nsix\nseven\n";
    const OURS: &str = "one\nTWO\nthree\nours\nfive\nsix\nO\n";
    const THEIRS: &str = "one\ntwo\nthree\ntheirs\nfive\nsix\nT1\nT2\n";

    fn versions(on_disk: &str) -> Versions {
        let some = |s: &str| Some(s.as_bytes().to_vec());
        Versions {
            base: some(BASE),
            ours: some(OURS),
            theirs: some(THEIRS),
            on_disk: some(on_disk),
            special: false,
        }
    }

    /// As Git writes it.
    const MARKED: &str = "one\nTWO\nthree\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> side\nfive\nsix\n<<<<<<< HEAD\nO\n=======\nT1\nT2\n>>>>>>> side\n";

    fn merge() -> Merge {
        Merge::new(&versions(MARKED)).unwrap()
    }

    fn take(m: &mut Merge, which: Range<usize>, what: Take) {
        for (start, end, text) in m.take(which, what) {
            edit(m, start, end, &text);
        }
    }

    fn edit(m: &mut Merge, start: usize, end: usize, text: &str) {
        let removed = m.result.slice(start, end);
        let e = Edit {
            pos: start,
            removed,
            inserted: text.into(),
        };
        m.result
            .apply(vec![e], EditKind::Other, Vec::new(), Vec::new());
    }

    #[test]
    fn a_change_on_one_side_is_in_the_result_and_the_rest_is_open() {
        let m = merge();
        assert_eq!(m.result.text(), "one\nTWO\nthree\nfour\nfive\nsix\nseven\n");
        assert_eq!(m.conflicts.len(), 2);
        assert!((0..2).all(|i| m.status(i) == Status::Open));
        assert_eq!(
            (m.ours_label.as_str(), m.theirs_label.as_str()),
            ("HEAD", "side")
        );
        assert!(!m.changed_on_disk);
        // Saved like this, it is the file Git left.
        assert_eq!(String::from_utf8(m.to_bytes()).unwrap(), MARKED);
        assert_eq!(m.sides[0].conflicts, [3..4, 6..7]);
        assert_eq!(m.sides[2].conflicts, [3..4, 6..8]);
        assert_eq!(m.sides[0].changes, vec![Range { start: 1, end: 2 }]);
        assert!(m.sides[2].changes.is_empty());
    }

    #[test]
    fn every_conflict_takes_its_own_side_or_text() {
        let mut m = merge();
        take(&mut m, 1..2, Take::Both);
        assert_eq!(m.status(1), Status::Taken(Take::Both));
        take(&mut m, 0..1, Take::Theirs);
        assert_eq!(
            m.result.text(),
            "one\nTWO\nthree\ntheirs\nfive\nsix\nO\nT1\nT2\n"
        );
        // Another choice takes the place of the first.
        take(&mut m, 1..2, Take::Ours);
        take(&mut m, 0..1, Take::Base);
        assert_eq!(m.result.text(), "one\nTWO\nthree\nfour\nfive\nsix\nO\n");
        assert_eq!(m.status(0), Status::Taken(Take::Base));
        let (start, end) = m.result.regions()[0];
        edit(&mut m, start, end - 1, "mine");
        assert_eq!(m.status(0), Status::Own);
        assert_eq!(m.status(1), Status::Taken(Take::Ours));
        assert_eq!(m.result.text(), "one\nTWO\nthree\nmine\nfive\nsix\nO\n");
    }

    #[test]
    fn undo_opens_a_conflict_again() {
        let mut m = merge();
        take(&mut m, 0..1, Take::Ours);
        take(&mut m, 1..2, Take::Theirs);
        m.result.undo();
        assert_eq!(m.status(0), Status::Taken(Take::Ours));
        assert_eq!(m.status(1), Status::Open);
        m.result.redo();
        assert_eq!(m.status(1), Status::Taken(Take::Theirs));
        // Deleting everything and taking it back leaves them in place.
        let all = m.result.len_chars();
        edit(&mut m, 0, all, "");
        m.result.undo();
        assert_eq!(m.status(0), Status::Taken(Take::Ours));
        assert_eq!(m.status(1), Status::Taken(Take::Theirs));
        take(&mut m, 0..2, Take::Ours);
        assert_eq!(m.result.text(), OURS);
    }

    #[test]
    fn a_side_without_lines_is_taken_too() {
        let some = |s: &str| Some(s.as_bytes().to_vec());
        let v = Versions {
            base: some("a\nb\nc\n"),
            ours: some("a\nc\n"),
            theirs: some("a\nB\nc\n"),
            ..Versions::default()
        };
        let mut m = Merge::new(&v).unwrap();
        take(&mut m, 0..1, Take::Ours);
        assert_eq!(m.result.text(), "a\nc\n");
        assert_eq!(m.status(0), Status::Taken(Take::Ours));
        take(&mut m, 0..1, Take::Theirs);
        assert_eq!(m.result.text(), "a\nB\nc\n");
    }

    #[test]
    fn a_file_added_twice_keeps_its_encoding_and_a_missing_last_break() {
        let v = Versions {
            ours: Some(b"\xEF\xBB\xBFx\r\nours".to_vec()),
            theirs: Some(b"\xEF\xBB\xBFx\r\ntheirs".to_vec()),
            ..Versions::default()
        };
        let mut m = Merge::new(&v).unwrap();
        assert_eq!(m.conflicts.len(), 1);
        take(&mut m, 0..1, Take::Both);
        assert_eq!(m.to_bytes(), b"\xEF\xBB\xBFx\r\nours\r\ntheirs");
    }

    #[test]
    fn a_file_settled_by_hand_is_the_result_and_a_changed_one_is_told_of() {
        let settled = Merge::new(&versions("mine\n")).unwrap();
        assert_eq!(settled.result.text(), "mine\n");
        assert!(settled.conflicts.is_empty());
        assert_eq!(settled.to_bytes(), b"mine\n");
        let part = MARKED.replacen(
            "<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> side\n",
            "mine\n",
            1,
        );
        assert!(Merge::new(&versions(&part)).unwrap().changed_on_disk);
        let diff3 = MARKED.replacen("ours\n=======", "ours\n||||||| 1234\nfour\n=======", 1);
        assert!(!Merge::new(&versions(&diff3)).unwrap().changed_on_disk);
    }

    #[test]
    fn a_file_that_is_not_text_is_not_merged() {
        let v = Versions {
            ours: Some(vec![0, 1, 2, 0]),
            theirs: Some(vec![0, 1, 3, 0]),
            ..Versions::default()
        };
        assert!(Merge::new(&v).is_none());
    }

    #[test]
    fn a_merge_closes_when_its_file_is_not_in_conflict_any_more() {
        let pane = |root: &str, path: &str| MergePane {
            root: root.into(),
            path: path.into(),
            id: egui::Id::new((root, path)),
            state: State::Loading,
            loaded: Slot::default(),
            working: None,
            deleting: None,
            worked: Slot::default(),
        };
        let mut panes = vec![pane("a", "one"), pane("b", "one"), pane("a", "two")];
        // The one in front stays when another goes.
        assert!(!keep_conflicted(&mut panes, Path::new("a"), |p| p == "two"));
        assert_eq!(panes.len(), 2);
        // A write under way says itself when it is done.
        panes[1].working = Some(Work::Resolve);
        assert!(!keep_conflicted(&mut panes, Path::new("a"), |_| false));
        panes[1].working = None;
        assert!(keep_conflicted(&mut panes, Path::new("a"), |_| false));
        // Another repository's is left alone.
        assert_eq!(panes.len(), 1);
        assert_eq!(panes[0].root(), Path::new("b"));
    }
}
