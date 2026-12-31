//! HyperStack editor engine (docs/tools/editor.md): every text surface in the
//! app shares this — the editor tool, SQL and request bodies later, JSON
//! viewers, read-only buffers.
//!
//! - [`buffer`] — rope text with encoding/EOL handling and an undo stack
//! - [`cursor`] — cursors and selections (multi-cursor aware)
//! - [`languages`] — extension → syntax, comment token, indent width
//! - [`highlight`] — cached highlighting per line, by syntect or a syntax tree
//! - [`view`] — the egui widget: rendering, input, find/replace, go to line
//! - [`markdown`] — a Markdown renderer for previews
//! - [`mermaid`] — native flowchart and sequence diagrams for the preview

pub mod buffer;
pub mod cursor;
mod fold;
pub mod highlight;
pub mod languages;
pub mod markdown;
pub mod merge;
pub mod mermaid;
mod minimap;
mod snippet;
mod syntax;
mod tests_in;
pub mod view;

pub use buffer::{Buffer, Encoding, Eol};
pub use cursor::{Cursor, Cursors};
pub use tests_in::TestMark;
pub use view::{EditorResponse, EditorView, LineMark};
