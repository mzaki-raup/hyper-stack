//! "Download" for anything a tool produces: a save dialog, then the bytes
//! or a copy of a file land where the user chose - asked without holding
//! the frame and written off the UI thread (BUG-0098). Folders go out as a
//! ZIP written by the caller (`tool-editor::zip_dir`); this module only
//! covers single files so every tool saves the same way.

use std::hash::Hash;
use std::path::{Path, PathBuf};

use crate::file_dialog;

/// Ask where to save `suggested_name`; once a place is picked `bytes`
/// are written there, off the UI thread. Returns at once: `false` when a
/// dialog is up already. [`saved`] gives the result on a later frame.
pub fn save_bytes(key: impl Hash, suggested_name: &str, bytes: Vec<u8>) -> bool {
    let name = safe_name(suggested_name);
    file_dialog::ask_then(
        key,
        || file_dialog::Dialog::new().set_file_name(name).save_file(),
        Some(Box::new(move |paths| match paths.first() {
            Some(path) => {
                std::fs::write(path, &bytes).map_err(|e| format!("{}: {e}", path.display()))
            }
            None => Ok(()),
        })),
    )
}

/// Ask where to save a copy of `src` (its own file name suggested); the
/// copy is made off the UI thread and [`saved`] gives the result.
pub fn save_copy(key: impl Hash, src: &Path) -> bool {
    let name = src
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| "file".into());
    let src = src.to_path_buf();
    file_dialog::ask_then(
        key,
        || file_dialog::Dialog::new().set_file_name(name).save_file(),
        Some(Box::new(move |paths| match paths.first() {
            Some(path) => std::fs::copy(&src, path)
                .map(|_| ())
                .map_err(|e| format!("{}: {e}", path.display())),
            None => Ok(()),
        })),
    )
}

/// How the save asked for under `key` went, once: the path written, or
/// why not. `None` while the dialog is up or the file is being written,
/// and for a dialog that was cancelled.
pub fn saved(key: impl Hash) -> Option<Result<PathBuf, String>> {
    let outcome = file_dialog::outcome(key)?;
    let path = outcome.paths.into_iter().next()?;
    Some(outcome.done.map(|()| path))
}

/// A file name a dialog will accept: path separators and control
/// characters replaced, empty names given a default.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .trim()
        .chars()
        .map(|c| match c {
            '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
            c if c.is_control() => '_',
            c => c,
        })
        .collect();
    if cleaned.is_empty() {
        "download".into()
    } else {
        cleaned.chars().take(120).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::safe_name;

    #[test]
    fn names_are_made_safe() {
        assert_eq!(safe_name("a/b:c?.json"), "a_b_c_.json");
        assert_eq!(safe_name("   "), "download");
        assert_eq!(safe_name("note.md"), "note.md");
    }
}
