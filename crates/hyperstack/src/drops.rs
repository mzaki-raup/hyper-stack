//! Where files dropped on the window go (docs/04, FEAT-0222): to the tab in
//! front when it says it takes them, else into the tool that opens them.

use std::path::{Path, PathBuf};

use hs_core::tool::{Tool, ToolContext};

/// More than this many at once would be more tabs than anyone meant.
pub const MAX_OPENED: usize = 20;

/// Hand `paths` to the tab in front if it takes files as it stands; what
/// it does not take comes back, to be opened.
pub fn give(
    front: Option<&mut dyn Tool>,
    paths: Vec<PathBuf>,
    cx: &mut ToolContext,
) -> Vec<PathBuf> {
    match front {
        Some(tool) if !cx.is_home && tool.drop_hint(cx.services).is_some() => {
            tool.drop_files(paths, cx);
            Vec::new()
        }
        _ => paths,
    }
}

/// The tool that opens `path`: pictures in Graphics, everything else in
/// the Editor, as from the command line.
pub fn opener(path: &Path) -> &'static str {
    if hs_core::sniff::is_image_path(path) {
        "graphics"
    } else {
        "editor"
    }
}
