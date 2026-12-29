//! What a note is about (docs/tools/scratchpad.md, FEAT-0242): a
//! connection, a saved query or an issue. The note lists its links under
//! its toolbar; the thing's own tab lists the note in its header's Notes.
//!
//! The links are `notes/links.json`, by note id, so moving a note between
//! folders keeps them. They hold names and addresses, never a credential.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use hs_core::Services;
use hs_core::runtime::Offload;
use hs_core::tool::{Action, NoteSubject, OpenRequest, Tool};
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Link {
    /// The activity it opens in.
    pub tool: String,
    #[serde(flatten)]
    pub about: NoteSubject,
}

pub type Links = BTreeMap<String, Vec<Link>>;

const CONNECTION: &str = "conn:";
/// How long the Notes menu shows the list it has before it reads again.
const FRESH: Duration = Duration::from_secs(3);

/// The links of the workspace on screen, read once: both the header and
/// the note's page ask on every frame.
static KEPT: Mutex<Option<(PathBuf, Arc<Links>)>> = Mutex::new(None);

pub fn read(dir: &Path) -> Arc<Links> {
    let mut kept = KEPT.lock();
    if let Some((of, links)) = &*kept
        && of == dir
    {
        return links.clone();
    }
    let links: Arc<Links> = Arc::new(
        std::fs::read_to_string(dir.join("links.json"))
            .ok()
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default(),
    );
    *kept = Some((dir.to_path_buf(), links.clone()));
    links
}

fn change(dir: &Path, f: impl FnOnce(&mut Links)) -> std::io::Result<()> {
    let mut links = (*read(dir)).clone();
    f(&mut links);
    links.retain(|_, l| !l.is_empty());
    std::fs::create_dir_all(dir)?;
    std::fs::write(
        dir.join("links.json"),
        serde_json::to_string_pretty(&links).unwrap_or_default(),
    )?;
    *KEPT.lock() = Some((dir.to_path_buf(), Arc::new(links)));
    Ok(())
}

pub fn add(dir: &Path, note: &str, link: Link) -> std::io::Result<()> {
    change(dir, |l| {
        let of = l.entry(note.to_string()).or_default();
        of.retain(|x| x.about.uri != link.about.uri);
        of.push(link);
    })
}

/// Keep only the links of `note` that `keep` says yes to.
pub fn retain(dir: &Path, note: &str, keep: impl Fn(&Link) -> bool) -> std::io::Result<()> {
    change(dir, |l| {
        if let Some(of) = l.get_mut(note) {
            of.retain(keep);
        }
    })
}

/// A deleted note takes its links with it.
pub fn forget(dir: &Path, note: &str) {
    if read(dir).contains_key(note)
        && let Err(e) = change(dir, |l| {
            l.remove(note);
        })
    {
        tracing::warn!("a deleted note's links stayed: {e}");
    }
}

/// Whether what the link names is still there, as far as can be told
/// without asking a server: its connection and its file.
pub fn is_there(s: &Services, link: &Link, gone: &std::collections::HashSet<String>) -> bool {
    let conn = link.about.connection.as_deref();
    conn.is_none_or(|id| s.connections.read().by_id(id).is_some())
        && link.about.file.as_ref().is_none_or(|f| !gone.contains(f))
}

/// The files the links name that are not under `root` any more. Reads the
/// disk: for the blocking pool.
pub fn gone(root: &Path, links: &Links) -> std::collections::HashSet<String> {
    links
        .values()
        .flatten()
        .filter_map(|l| l.about.file.clone())
        .filter(|f| !root.join(f).is_file())
        .collect()
}

/// A connection as a link.
pub fn connection(s: &Services, id: &str) -> Option<Link> {
    let conns = s.connections.read();
    let c = conns.by_id(id)?;
    Some(Link {
        tool: crate::launcher::tool_for_kind(&c.kind)?.to_string(),
        about: NoteSubject {
            uri: format!("{CONNECTION}{id}"),
            title: c.name.clone(),
            connection: Some(id.to_string()),
            file: None,
        },
    })
}

/// What a note made from this tab is about: the issue or the query it
/// shows, else its connection.
pub fn subject(s: &Services, factory: &str, tool: &dyn Tool) -> Option<Link> {
    match tool.note_subject() {
        Some(about) => Some(Link {
            tool: factory.to_string(),
            about,
        }),
        None => connection(s, tool.current_connection()?),
    }
}

/// The request that opens what a link names.
pub fn request(link: &Link) -> OpenRequest {
    match link.about.uri.strip_prefix(CONNECTION) {
        Some(id) => OpenRequest::Connection { id: id.to_string() },
        None => OpenRequest::File {
            uri: link.about.uri.clone(),
            line: None,
        },
    }
}

pub fn mark(s: &Services, theme: &Theme, link: &Link) -> form::Mark {
    if link.about.uri.starts_with(CONNECTION)
        && let Some(id) = &link.about.connection
        && let Some(c) = s.connections.read().by_id(id)
    {
        return form::Mark::conn(hs_ui::icons::profile_conn_icon(c), theme);
    }
    if link.about.file.is_some() {
        form::Mark::glyph(ph::FILE_SQL, Some(hs_ui::palette8::by_index(0)))
    } else {
        form::Mark::glyph(ph::TICKET, Some(hs_ui::palette8::by_index(1)))
    }
}

/// The notes on `link`, or on the connection it belongs to.
fn on(links: &Links, link: &Link) -> Vec<String> {
    let conn = link
        .about
        .connection
        .as_ref()
        .map(|c| format!("{CONNECTION}{c}"));
    links
        .iter()
        .filter(|(_, of)| {
            of.iter()
                .any(|x| x.about.uri == link.about.uri || Some(&x.about.uri) == conn.as_ref())
        })
        .map(|(note, _)| note.clone())
        .collect()
}

/// Open a new note about `link`, headed with its name.
pub fn new_note(s: &Services, link: Link, actions: &mut Vec<Action>) {
    let dir = super::scratchpad::notes_dir(s);
    let id = hs_core::new_id();
    let made = std::fs::create_dir_all(&dir)
        .and_then(|()| {
            let head = link.about.title.replace(['\n', '\r'], " ");
            std::fs::write(dir.join(format!("{id}.md")), format!("# {head}\n\n"))
        })
        .and_then(|()| add(&dir, &id, link));
    match made {
        Ok(()) => actions.push(open(&id)),
        Err(e) => actions.push(Action::Toast {
            level: hs_core::tool::ToastLevel::Error,
            text: e.to_string(),
        }),
    }
}

fn open(note: &str) -> Action {
    Action::OpenTool {
        factory_id: "scratchpad".into(),
        request: Some(OpenRequest::File {
            uri: format!("note://{note}"),
            line: None,
        }),
    }
}

/// The Notes menu at the right end of a tab's header.
#[derive(Default)]
pub struct NotesMenu {
    /// Every note, newest first: its id and its title.
    notes: Vec<(String, String)>,
    read: Option<(PathBuf, Instant)>,
    coming: Option<Offload<Vec<(String, String)>>>,
}

impl NotesMenu {
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        link: &Link,
        actions: &mut Vec<Action>,
    ) {
        let dir = super::scratchpad::notes_dir(s);
        let mine = on(&read(&dir), link);
        let label = if mine.is_empty() {
            s.t("notes-menu")
        } else {
            s.i18n
                .t_args("notes-menu-count", &[("n", &mine.len().to_string())])
        };
        let text = egui::RichText::new(format!("{} {label}", ph::NOTE)).size(12.5);
        ui.spacing_mut().button_padding.y = 2.0;
        ui.menu_button(text, |ui| {
            self.follow(s, &dir);
            ui.set_min_width(240.0);
            ui.spacing_mut().item_spacing.y = form::MENU_ROW_GAP;
            let title = |id: &str| {
                self.notes
                    .iter()
                    .find(|(n, _)| n == id)
                    .map(|(_, t)| t.clone())
            };
            let note = || form::Mark::glyph(ph::NOTE, Some(theme.accent));
            for id in &mine {
                // Not in the list: read again in a moment, or deleted.
                let Some(title) = title(id) else { continue };
                if form::mark_selectable(ui, false, note(), title).clicked() {
                    actions.push(open(id));
                    ui.close();
                }
            }
            if mine.is_empty() {
                ui.colored_label(theme.text_muted, s.t("notes-menu-none"));
            }
            ui.separator();
            let plus = form::Mark::glyph(ph::PLUS, Some(theme.success));
            if form::mark_selectable(ui, false, plus, s.t("notes-menu-new")).clicked() {
                new_note(s, link.clone(), actions);
                self.read = None;
                ui.close();
            }
            let chain = form::Mark::glyph(ph::LINK, Some(theme.accent));
            form::mark_menu_button(ui, chain, s.t("notes-menu-link"), |ui| {
                egui::ScrollArea::vertical()
                    .max_height(360.0)
                    .show(ui, |ui| {
                        let rest = self.notes.iter().filter(|(id, _)| !mine.contains(id));
                        let mut any = false;
                        for (id, title) in rest {
                            any = true;
                            if form::mark_selectable(ui, false, note(), title).clicked() {
                                if let Err(e) = add(&dir, id, link.clone()) {
                                    actions.push(Action::Toast {
                                        level: hs_core::tool::ToastLevel::Error,
                                        text: e.to_string(),
                                    });
                                }
                                ui.close();
                            }
                        }
                        if !any {
                            ui.colored_label(theme.text_muted, s.t("notes-menu-no-other"));
                        }
                    });
            });
        });
    }

    /// Read the notes' titles off the UI thread, while the menu is open.
    fn follow(&mut self, s: &Services, dir: &Path) {
        if let Some(found) = self.coming.as_ref().and_then(Offload::take) {
            self.notes = found;
            self.coming = None;
        }
        let fresh = self
            .read
            .as_ref()
            .is_some_and(|(of, at)| of == dir && at.elapsed() < FRESH);
        if fresh || self.coming.is_some() {
            return;
        }
        if self.read.as_ref().is_some_and(|(of, _)| of != dir) {
            self.notes.clear();
        }
        self.read = Some((dir.to_path_buf(), Instant::now()));
        let (dir, untitled) = (dir.to_path_buf(), s.t("scratchpad-untitled"));
        self.coming = Some(
            s.runtime
                .offload(move || super::scratchpad::titles(&dir, &untitled)),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn link(uri: &str, connection: Option<&str>, file: Option<&str>) -> Link {
        Link {
            tool: "db".into(),
            about: NoteSubject {
                uri: uri.into(),
                title: "Orders".into(),
                connection: connection.map(Into::into),
                file: file.map(Into::into),
            },
        }
    }

    /// Links are kept by the note's id, once each, and go with the note;
    /// a query's tab shows the notes on its connection too.
    #[test]
    fn links_are_kept_by_note_and_found_from_the_thing() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("notes");
        let conn = link("conn:c1", Some("c1"), None);
        let query = link(
            "db-query://queries/a.sql",
            Some("c1"),
            Some("queries/a.sql"),
        );
        add(&dir, "n1", conn.clone()).unwrap();
        add(&dir, "n1", conn.clone()).unwrap();
        add(&dir, "n2", query.clone()).unwrap();
        let text = std::fs::read_to_string(dir.join("links.json")).unwrap();
        let kept: Links = serde_json::from_str(&text).unwrap();
        assert_eq!(kept["n1"].as_slice(), std::slice::from_ref(&conn));
        assert_eq!(on(&kept, &conn), ["n1"]);
        assert_eq!(on(&kept, &query), ["n1", "n2"]);

        // The query's file is not there: the note stays, the link goes.
        let missing = gone(tmp.path(), &kept);
        assert!(missing.contains("queries/a.sql"));
        retain(&dir, "n2", |l| {
            l.about.file.as_ref().is_none_or(|f| !missing.contains(f))
        })
        .unwrap();
        forget(&dir, "n1");
        let text = std::fs::read_to_string(dir.join("links.json")).unwrap();
        assert_eq!(serde_json::from_str::<Links>(&text).unwrap(), Links::new());
    }
}
