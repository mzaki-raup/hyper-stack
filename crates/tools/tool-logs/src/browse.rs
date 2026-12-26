//! The browse column of an HTTP server source (docs/tools/logs.md §22):
//! the server's folders and files as a tree rooted at the source's URL,
//! each folder listed when it is first opened. Listings are read on the
//! runtime and taken at frame start; the tree's nodes are rebuilt only
//! when a listing changes.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use hs_core::Services;
use hs_ui::form;
use hs_ui::icons::ph;
use hs_ui::theme::Theme;
use hs_ui::tip::TipExt;
use hs_ui::tree::{TreeIcon, TreeNode, TreeState};
use parking_lot::Mutex;

use crate::http::{self, Entry};

/// The column's width: never narrower than its head.
pub const MIN_WIDTH: f32 = 220.0;
pub const DEFAULT_WIDTH: f32 = 280.0;
pub const MAX_WIDTH: f32 = 560.0;

/// A row that is a state, not an entry: its id starts with this, and a
/// click on it does nothing.
const STATE_ROW: char = '\u{1}';

/// One folder's listing.
#[derive(Default)]
struct Folder {
    /// The address it is read from (after redirects, once read).
    address: String,
    entries: Vec<Entry>,
    loading: bool,
    /// Read at least once.
    loaded: bool,
    error: Option<String>,
}

/// A listing's answer: the folder's key, then its address and entries.
type Answer = (String, Result<(String, Vec<Entry>), String>);

#[derive(Default)]
pub struct Browse {
    /// The source's URL, which is also the root folder's key.
    root: String,
    /// Each folder read so far, by its entry's address.
    folders: HashMap<String, Folder>,
    /// Entries listed without a trailing slash that turned out to be
    /// pages: opened as folders (a folder linked without its slash).
    as_folder: HashSet<String>,
    tree: TreeState,
    answers: Arc<Mutex<Vec<Answer>>>,
    nodes: Vec<TreeNode>,
    dirty: bool,
    material: bool,
    /// The file being read and its address, so the join is made once per
    /// file rather than once per frame.
    current: (String, Option<String>),
}

impl Browse {
    /// Keep the column in step with the tab: start over for another
    /// server, and take the listings that have arrived. A tab that opens
    /// already reading `file` (a restored session, a URL typed down to a
    /// file) opens the tree down to it, so its marked row is in sight.
    pub fn sync(&mut self, s: &Services, root: &str, file: &str) {
        if self.root != root {
            *self = Browse {
                root: root.to_string(),
                ..Default::default()
            };
            self.request(s, root.to_string(), root.to_string());
            for folder in ancestors(root, file) {
                self.tree.expanded.insert(folder.clone());
                self.request(s, folder.clone(), folder);
            }
        }
        let arrived: Vec<Answer> = std::mem::take(&mut *self.answers.lock());
        for (key, out) in arrived {
            let Some(f) = self.folders.get_mut(&key) else {
                continue;
            };
            f.loading = false;
            f.loaded = true;
            match out {
                Ok((address, entries)) => {
                    f.address = address;
                    f.entries = entries;
                    f.error = None;
                }
                Err(e) => f.error = Some(hs_core::fmt::sentence(&e)),
            }
            self.dirty = true;
        }
    }

    /// Read a folder's page on the runtime.
    fn request(&mut self, s: &Services, key: String, address: String) {
        let f = self.folders.entry(key.clone()).or_default();
        if f.loading {
            return;
        }
        if f.address.is_empty() {
            f.address = address;
        }
        f.loading = true;
        self.dirty = true;
        let address = f.address.clone();
        let answers = self.answers.clone();
        let waker = s.runtime.waker();
        s.runtime.spawn(async move {
            let out = async {
                let client = http::client()?;
                let url = reqwest::Url::parse(&address).map_err(|e| e.to_string())?;
                let (at, entries) = http::list(&client, &url).await?;
                Ok((at.to_string(), entries))
            }
            .await;
            answers.lock().push((key, out));
            waker.request_repaint();
        });
    }

    /// Read the root and every open folder again: a new day's file
    /// appears, a deleted one goes.
    pub fn refresh(&mut self, s: &Services) {
        let open: Vec<String> = self
            .folders
            .keys()
            .filter(|k| **k == self.root || self.tree.expanded.contains(*k))
            .cloned()
            .collect();
        for key in open {
            self.request(s, key.clone(), key);
        }
    }

    /// An entry listed as a file answered as a page: show it as a folder,
    /// opened, and read its listing from where the server sent us.
    pub fn open_as_folder(&mut self, s: &Services, entry: &str, page: &str) {
        self.as_folder.insert(entry.to_string());
        self.tree.expanded.insert(entry.to_string());
        self.request(s, entry.to_string(), page.to_string());
    }

    /// Why the source's own page could not be listed, when it could not:
    /// there is nothing to browse then, and the tab says so.
    pub fn root_error(&self) -> Option<&str> {
        self.folders.get(&self.root)?.error.as_deref()
    }

    /// A picked entry's path below the root, as the saved source keeps
    /// it; its whole address when the server moved it somewhere else.
    pub fn relative(&self, url: &str) -> String {
        url.strip_prefix(&self.root).unwrap_or(url).to_string()
    }

    /// The address of the file being read, for the tree's mark.
    fn current_url(&mut self, file: &str) -> Option<&str> {
        if self.current.0 != file {
            let url = (!file.is_empty())
                .then(|| http::file_url(&self.root, file).ok())
                .flatten()
                .map(|u| u.to_string());
            self.current = (file.to_string(), url);
        }
        self.current.1.as_deref()
    }

    fn state_row(key: &str, text: &str, icon: &str, tint: Option<egui::Color32>) -> TreeNode {
        let mut n = TreeNode::leaf(format!("{STATE_ROW}{key}"), text, icon);
        n.tint = tint;
        n
    }

    /// A folder's rows: its entries, or the one row that says why there
    /// are none.
    fn rows(&self, key: &str, words: &Words, theme: &Theme) -> Vec<TreeNode> {
        let Some(f) = self.folders.get(key) else {
            return Vec::new();
        };
        if let Some(e) = &f.error {
            return vec![Self::state_row(key, e, ph::WARNING, Some(theme.error))];
        }
        if f.entries.is_empty() {
            return vec![if f.loaded {
                Self::state_row(key, &words.empty, ph::INFO, Some(theme.text_muted))
            } else {
                Self::state_row(key, &words.loading, ph::HOURGLASS, Some(theme.text_muted))
            }];
        }
        f.entries
            .iter()
            .map(|e| {
                let folder = e.folder || self.as_folder.contains(&e.url);
                let base = e.name.rsplit('/').next().unwrap_or(&e.name);
                let icon: TreeIcon = match (self.material, folder) {
                    (true, true) => hs_ui::fileicons::for_folder(base).into(),
                    (true, false) => hs_ui::fileicons::for_file(base).into(),
                    (false, true) => ph::FOLDER_SIMPLE.into(),
                    (false, false) => ph::FILE_TEXT.into(),
                };
                // Size and when it changed, where the listing gave them:
                // beside the name when there is room, else its tooltip.
                let badge = match (&e.size, &e.modified) {
                    (Some(size), Some(at)) => Some(format!("{size} · {at}")),
                    (Some(one), None) | (None, Some(one)) => Some(one.clone()),
                    (None, None) => None,
                };
                TreeNode {
                    id: e.url.clone(),
                    label: e.name.clone(),
                    icon,
                    children: if folder {
                        self.folders
                            .contains_key(&e.url)
                            .then(|| self.rows(&e.url, words, theme))
                    } else {
                        None
                    },
                    leaf: !folder,
                    badge,
                    tint: None,
                    icon_tint: None,
                }
            })
            .collect()
    }

    fn is_folder(&self, url: &str) -> bool {
        self.as_folder.contains(url)
            || self
                .folders
                .values()
                .flat_map(|f| f.entries.iter())
                .any(|e| e.url == url && e.folder)
    }

    /// Draw the column. Returns the address of a file that was picked.
    pub fn show(
        &mut self,
        ui: &mut egui::Ui,
        s: &Services,
        theme: &Theme,
        file: &str,
    ) -> Option<String> {
        let material = s.settings.read().appearance.material_icons("logs");
        if material != self.material {
            self.material = material;
            self.dirty = true;
        }
        if self.dirty {
            let words = Words {
                loading: s.t("logs-http-loading"),
                empty: s.t("logs-http-no-files"),
            };
            self.nodes = self.rows(&self.root, &words, theme);
            self.dirty = false;
        }
        // The head: the root's address, then Refresh, then a rule.
        ui.add_space(form::PANE_GAP);
        form::centred_row(ui, |ui| {
            ui.label(egui::RichText::new(ph::GLOBE).color(theme.text_muted));
            ui.add(egui::Label::new(egui::RichText::new(&self.root).strong()).truncate())
                .tip(self.root.as_str());
        });
        let mut refresh = false;
        hs_ui::toolbar::sub_strip(ui, |ui| {
            let busy = self.folders.values().any(|f| f.loading);
            if hs_ui::toolbar::btn_enabled(
                ui,
                theme,
                !busy,
                ph::ARROWS_CLOCKWISE,
                &s.t("logs-http-refresh"),
            )
            .tip(s.t("logs-http-refresh-tip"))
            .clicked()
            {
                refresh = true;
            }
        });
        ui.separator();
        ui.add_space(form::PANE_GAP);
        // No root, no tree: the sentence whole, wrapped, where a row of
        // the tree would cut it at the column's edge.
        if let Some(e) = self.root_error() {
            let text = format!("{} {e}", ph::WARNING);
            ui.add(egui::Label::new(egui::RichText::new(text).color(theme.error)).wrap());
            if refresh {
                self.refresh(s);
            }
            return None;
        }
        // The file being read is the marked row, whatever was clicked last.
        self.tree.selected = self.current_url(file).map(str::to_string);
        let mut picked = None;
        let mut load: Vec<String> = Vec::new();
        egui::ScrollArea::vertical()
            .id_salt("logs-http-tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let r = hs_ui::tree::show(ui, theme, &mut self.tree, &self.nodes);
                load = r.load;
                if let Some(id) = r.clicked
                    && !id.starts_with(STATE_ROW)
                    && !self.is_folder(&id)
                {
                    picked = Some(id);
                }
            });
        for key in load {
            self.request(s, key.clone(), key);
        }
        if refresh {
            self.refresh(s);
        }
        picked
    }
}

/// The folders between the root and a file below it, outermost first, as
/// the tree keys them: `app/logs/app.log` under `http://h/` is
/// `http://h/app/` and `http://h/app/logs/`. A file kept by its whole
/// address (the server moved it elsewhere) has none.
fn ancestors(root: &str, file: &str) -> Vec<String> {
    if file.contains("://") {
        return Vec::new();
    }
    file.match_indices('/')
        .map(|(i, _)| format!("{root}{}", &file[..=i]))
        .collect()
}

/// The two sentences a folder's state row may say.
struct Words {
    loading: String,
    empty: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, url: &str, folder: bool) -> Entry {
        Entry {
            name: name.into(),
            url: url.into(),
            folder,
            size: (!folder).then(|| "1.2M".to_string()),
            modified: Some("2026-12-02 16:11".into()),
        }
    }

    fn words() -> Words {
        Words {
            loading: "Loading…".into(),
            empty: "This page lists no files.".into(),
        }
    }

    #[test]
    fn a_file_below_the_root_names_the_folders_down_to_it() {
        assert_eq!(
            ancestors("http://h/", "app/logs/app.log"),
            ["http://h/app/", "http://h/app/logs/"]
        );
        assert!(ancestors("http://h/logs/", "app.log").is_empty());
        assert!(ancestors("http://h/", "").is_empty());
        assert!(ancestors("http://h/", "http://other/x/app.log").is_empty());
    }

    #[test]
    fn a_folder_is_a_branch_listed_when_opened_and_a_file_a_leaf() {
        let root = "http://h/app/";
        let mut b = Browse {
            root: root.into(),
            ..Default::default()
        };
        b.folders.insert(
            root.into(),
            Folder {
                address: root.into(),
                entries: vec![
                    entry("logs", "http://h/app/logs/", true),
                    entry("app.log", "http://h/app/app.log", false),
                ],
                loaded: true,
                ..Default::default()
            },
        );
        let theme = Theme::dark();
        let rows = b.rows(root, &words(), &theme);
        assert_eq!(rows.len(), 2);
        // Not read yet: a caret, and no children until it is opened.
        assert!(!rows[0].leaf && rows[0].children.is_none());
        assert!(rows[1].leaf);
        assert_eq!(rows[1].badge.as_deref(), Some("1.2M · 2026-12-02 16:11"));
        assert_eq!(rows[0].badge.as_deref(), Some("2026-12-02 16:11"));

        // Being read: one row that says so; read and empty: one that
        // says there is nothing.
        b.folders.insert(
            "http://h/app/logs/".into(),
            Folder {
                loading: true,
                ..Default::default()
            },
        );
        let rows = b.rows(root, &words(), &theme);
        let inside = rows[0].children.as_ref().expect("its rows");
        assert_eq!(inside[0].label, "Loading…");
        assert!(inside[0].id.starts_with(STATE_ROW));
        b.folders.get_mut("http://h/app/logs/").unwrap().loaded = true;
        let rows = b.rows(root, &words(), &theme);
        assert_eq!(
            rows[0].children.as_ref().unwrap()[0].label,
            "This page lists no files."
        );
        // Refused: the server's sentence, in the tree.
        b.folders.get_mut("http://h/app/logs/").unwrap().error = Some("Not allowed (403)".into());
        let rows = b.rows(root, &words(), &theme);
        assert_eq!(
            rows[0].children.as_ref().unwrap()[0].label,
            "Not allowed (403)"
        );
    }

    #[test]
    fn a_file_that_answers_as_a_page_becomes_a_folder() {
        let root = "http://h/";
        let mut b = Browse {
            root: root.into(),
            ..Default::default()
        };
        b.folders.insert(
            root.into(),
            Folder {
                entries: vec![entry("docs", "http://h/docs", false)],
                loaded: true,
                ..Default::default()
            },
        );
        assert!(!b.is_folder("http://h/docs"));
        b.as_folder.insert("http://h/docs".into());
        assert!(b.is_folder("http://h/docs"));
        let rows = b.rows(root, &words(), &Theme::dark());
        assert!(!rows[0].leaf);
        // What a pick is saved as: the path below the source's URL.
        assert_eq!(b.relative("http://h/app/logs/app.log"), "app/logs/app.log");
        assert_eq!(b.relative("http://other/x.log"), "http://other/x.log");
        assert_eq!(b.current_url("app/app.log"), Some("http://h/app/app.log"));
        assert_eq!(b.current_url(""), None);
    }
}
