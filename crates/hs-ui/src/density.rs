//! How much air a row has (FEAT-0260): Comfortable, the rows the app has
//! always drawn, or Compact, which fits more of a table, a list or a tree
//! in the same pane. One value for the whole window, set from Settings →
//! Appearance; the shared table, tree and list rows read their height
//! from it, so no screen keeps a row height of its own.

use std::sync::atomic::{AtomicU8, Ordering};

static DENSITY: AtomicU8 = AtomicU8::new(0);

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Density {
    #[default]
    Comfortable,
    Compact,
}

impl Density {
    pub const ALL: [Density; 2] = [Density::Comfortable, Density::Compact];

    /// The word `settings.toml` keeps.
    pub fn id(self) -> &'static str {
        match self {
            Density::Comfortable => "comfortable",
            Density::Compact => "compact",
        }
    }

    /// Anything but "compact" is Comfortable, so a settings file written
    /// before the setting existed draws as it always did.
    pub fn from_id(id: &str) -> Self {
        if id == "compact" {
            Density::Compact
        } else {
            Density::Comfortable
        }
    }

    pub fn other(self) -> Self {
        match self {
            Density::Comfortable => Density::Compact,
            Density::Compact => Density::Comfortable,
        }
    }
}

pub fn set(density: Density) {
    DENSITY.store(density as u8, Ordering::Relaxed);
}

pub fn get() -> Density {
    if DENSITY.load(Ordering::Relaxed) == Density::Compact as u8 {
        Density::Compact
    } else {
        Density::Comfortable
    }
}

/// `comfortable` or `compact`, whichever the window is drawn in.
pub fn pick(comfortable: f32, compact: f32) -> f32 {
    match get() {
        Density::Comfortable => comfortable,
        Density::Compact => compact,
    }
}
