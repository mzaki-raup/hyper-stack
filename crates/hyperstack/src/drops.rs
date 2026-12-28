//! Where files dropped on the window go (docs/04, FEAT-0222): to the tab in
//! front when it says it takes them, else into the tool that opens them.
//! And where an item dragged from another tool goes (FEAT-0223): to the tab
//! in front, or nowhere.

use std::path::Path;

use hs_core::tool::{DragItem, Tool, ToolContext};

/// More than this many at once would be more tabs than anyone meant.
pub const MAX_OPENED: usize = 20;

/// Hand `item` to the tab in front if it takes it as it stands; else it
/// comes back.
pub fn give(
    front: Option<&mut dyn Tool>,
    item: DragItem,
    cx: &mut ToolContext,
) -> Option<DragItem> {
    match front {
        Some(tool) if !cx.is_home && tool.drop_hint(&item, cx.services).is_some() => {
            tool.take_drop(item, cx);
            None
        }
        _ => Some(item),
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
