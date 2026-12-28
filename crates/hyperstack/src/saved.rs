//! What every tool has saved, read from the workspace for Quick Open and
//! Search Everywhere with the tools closed (docs/04 §4, FEAT-0224).

use hs_core::Services;
use hs_core::tool::{SavedItem, ToolFactory};

/// A saved item and the tool that opens it.
#[derive(Debug, Clone, PartialEq)]
pub struct Saved {
    pub tool: &'static str,
    pub item: SavedItem,
}

/// The reading of every tool's items. Asking the tools is quick and done
/// here; what this returns opens files, and runs off the UI thread.
pub fn reader(
    factories: &[Box<dyn ToolFactory>],
    services: &Services,
) -> impl FnOnce() -> Vec<Saved> + Send + 'static + use<> {
    let readers: Vec<_> = factories
        .iter()
        .filter_map(|f| Some((f.descriptor().id, f.saved_items(services)?)))
        .collect();
    move || {
        let mut out = Vec::new();
        for (tool, read) in readers {
            out.extend(read().into_iter().map(|item| Saved { tool, item }));
        }
        out
    }
}
