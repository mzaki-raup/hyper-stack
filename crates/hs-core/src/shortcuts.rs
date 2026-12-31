//! Rebindable keyboard shortcuts. Stored as `shortcuts.toml`: `action = "Ctrl+Shift+P"`.

use std::collections::BTreeMap;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::storage;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct KeyCombo {
    pub ctrl: bool,
    pub shift: bool,
    pub alt: bool,
    pub key: egui::Key,
}

impl KeyCombo {
    /// Parse "Ctrl+Shift+P", "Alt+F4", "F1", "Ctrl+`".
    pub fn parse(s: &str) -> Option<Self> {
        let mut c = Self {
            ctrl: false,
            shift: false,
            alt: false,
            key: egui::Key::Escape,
        };
        let mut key_set = false;
        for part in s.split('+').map(str::trim).filter(|p| !p.is_empty()) {
            match part.to_ascii_lowercase().as_str() {
                "ctrl" | "control" | "cmd" | "command" => c.ctrl = true,
                "shift" => c.shift = true,
                "alt" | "option" => c.alt = true,
                other => {
                    c.key = key_from_name(other)?;
                    key_set = true;
                }
            }
        }
        key_set.then_some(c)
    }

    pub fn matches(&self, input: &egui::InputState) -> bool {
        let m = input.modifiers;
        m.command == self.ctrl
            && m.shift == self.shift
            && m.alt == self.alt
            && input.key_pressed(self.key)
    }

    pub fn display(&self) -> String {
        let mut parts = Vec::new();
        if self.ctrl {
            parts.push("Ctrl".to_string());
        }
        if self.shift {
            parts.push("Shift".to_string());
        }
        if self.alt {
            parts.push("Alt".to_string());
        }
        parts.push(key_name(self.key));
        parts.join("+")
    }
}

fn key_from_name(name: &str) -> Option<egui::Key> {
    use egui::Key::*;
    Some(match name {
        "a" => A,
        "b" => B,
        "c" => C,
        "d" => D,
        "e" => E,
        "f" => F,
        "g" => G,
        "h" => H,
        "i" => I,
        "j" => J,
        "k" => K,
        "l" => L,
        "m" => M,
        "n" => N,
        "o" => O,
        "p" => P,
        "q" => Q,
        "r" => R,
        "s" => S,
        "t" => T,
        "u" => U,
        "v" => V,
        "w" => W,
        "x" => X,
        "y" => Y,
        "z" => Z,
        "0" => Num0,
        "1" => Num1,
        "2" => Num2,
        "3" => Num3,
        "4" => Num4,
        "5" => Num5,
        "6" => Num6,
        "7" => Num7,
        "8" => Num8,
        "9" => Num9,
        "f1" => F1,
        "f2" => F2,
        "f3" => F3,
        "f4" => F4,
        "f5" => F5,
        "f6" => F6,
        "f7" => F7,
        "f8" => F8,
        "f9" => F9,
        "f10" => F10,
        "f11" => F11,
        "f12" => F12,
        "escape" | "esc" => Escape,
        "tab" => Tab,
        "enter" | "return" => Enter,
        "space" => Space,
        "backspace" => Backspace,
        "delete" | "del" => Delete,
        "insert" => Insert,
        "home" => Home,
        "end" => End,
        "pageup" | "pgup" => PageUp,
        "pagedown" | "pgdn" => PageDown,
        "up" => ArrowUp,
        "down" => ArrowDown,
        "left" => ArrowLeft,
        "right" => ArrowRight,
        "`" | "backtick" | "grave" => Backtick,
        "," | "comma" => Comma,
        "." | "period" => Period,
        "/" | "slash" => Slash,
        "\\" | "backslash" => Backslash,
        "-" | "minus" => Minus,
        "=" | "equals" | "plus" => Equals,
        "[" => OpenBracket,
        "]" => CloseBracket,
        ";" | "semicolon" => Semicolon,
        "'" | "quote" => Quote,
        _ => return None,
    })
}

fn key_name(key: egui::Key) -> String {
    use egui::Key::*;
    match key {
        Backtick => "`".into(),
        Comma => ",".into(),
        Period => ".".into(),
        Slash => "/".into(),
        Backslash => "\\".into(),
        Minus => "-".into(),
        Equals => "=".into(),
        OpenBracket => "[".into(),
        CloseBracket => "]".into(),
        Semicolon => ";".into(),
        Quote => "'".into(),
        ArrowUp => "Up".into(),
        ArrowDown => "Down".into(),
        ArrowLeft => "Left".into(),
        ArrowRight => "Right".into(),
        other => {
            let s = format!("{other:?}");
            s.strip_prefix("Num").map(str::to_string).unwrap_or(s)
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct KeymapFile {
    pub schema: u32,
    pub bindings: BTreeMap<String, String>,
}

/// Action id → combo, with defaults (docs/04 §7) overridden by the user file.
#[derive(Debug, Clone, Default)]
pub struct Keymap {
    bindings: BTreeMap<String, KeyCombo>,
    overrides: BTreeMap<String, String>,
    /// Changes whenever the bindings do ([`Keymap::revision`]).
    revision: u64,
}

/// The next revision: counted across every keymap of the run, so one
/// loaded in place of another never repeats the other's number.
fn next_revision() -> u64 {
    static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);
    NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
}

pub const DEFAULTS: &[(&str, &str)] = &[
    ("tab.new", "Ctrl+T"),
    ("tab.close", "Ctrl+W"),
    ("tab.reopen", "Ctrl+Shift+T"),
    ("tab.note", "Ctrl+Alt+Shift+F5"),
    ("tab.next", "Ctrl+PageDown"),
    ("tab.prev", "Ctrl+PageUp"),
    // The same two moves on the keys a browser uses. egui moves the focus
    // only on a bare Tab or Shift+Tab, so these never fight it.
    ("tab.cycle", "Ctrl+Tab"),
    ("tab.cycle_back", "Ctrl+Shift+Tab"),
    // Alt+Tab is the operating system's; the activities take the keys
    // beside the tabs' own.
    ("activity.next", "Alt+PageDown"),
    ("activity.prev", "Alt+PageUp"),
    ("palette.commands", "Ctrl+Shift+P"),
    ("palette.quick_open", "Ctrl+P"),
    ("view.sidebar", "Ctrl+B"),
    ("view.dock", "Ctrl+J"),
    ("view.maximize_tab", "Ctrl+Alt+F11"),
    ("terminal.new", "Ctrl+Shift+`"),
    ("terminal.find", "Ctrl+Shift+F"),
    ("terminal.previous_command", "Ctrl+Shift+Up"),
    ("terminal.next_command", "Ctrl+Shift+Down"),
    ("terminal.copy_output", "Ctrl+Shift+Y"),
    ("ssh.many", "Ctrl+Alt+Shift+1"),
    ("logs.patterns", "Ctrl+Alt+Shift+2"),
    ("containers.why", "Ctrl+Alt+Shift+3"),
    ("automation.compare", "Ctrl+Alt+Shift+4"),
    ("env.switch", "Ctrl+Shift+E"),
    ("app.settings", "Ctrl+,"),
    ("app.audit", "Ctrl+Alt+Shift+A"),
    ("app.presentation", "Ctrl+Alt+Shift+P"),
    ("home.health", "Ctrl+Alt+Shift+L"),
    ("home.compare", "Ctrl+Alt+Shift+T"),
    ("home.timeline", "Ctrl+Alt+Shift+I"),
    ("scratchpad.run_next", "Ctrl+Alt+Shift+Enter"),
    ("app.shortcuts", "F1"),
    ("file.save", "Ctrl+S"),
    ("file.save_as", "Ctrl+Shift+S"),
    ("file.open", "Ctrl+O"),
    ("file.new", "Ctrl+N"),
    ("editor.preview", "Ctrl+Shift+M"),
    ("editor.ai", "Ctrl+Shift+I"),
    ("git.source_control", "Ctrl+Shift+G"),
    ("git.history", "Ctrl+Shift+H"),
    ("editor.close_file", "Ctrl+F4"),
    ("editor.complete", "Ctrl+Space"),
    ("editor.hover", "Ctrl+Shift+Space"),
    ("editor.definition", "F12"),
    ("editor.references", "Shift+F12"),
    ("editor.rename_symbol", "F2"),
    ("editor.format", "Shift+Alt+F"),
    ("editor.problems", "Ctrl+Shift+J"),
    // Ctrl+` was the dock's terminal until that was removed; it is a
    // tool-local action now, so the editor sees the key itself.
    ("editor.terminal", "Ctrl+`"),
    ("editor.build", "Ctrl+Shift+B"),
    ("editor.stop", "Ctrl+Shift+F2"),
    ("editor.configs", "Ctrl+Alt+Shift+F10"),
    ("editor.debug_configs", "Ctrl+Alt+Shift+F9"),
    ("editor.tree.expand_all", "Ctrl+Alt+="),
    ("editor.tree.collapse_all", "Ctrl+Alt+-"),
    ("editor.fold", "Ctrl+Shift+["),
    ("editor.unfold", "Ctrl+Shift+]"),
    ("editor.fold_all", "Ctrl+Alt+["),
    ("editor.unfold_all", "Ctrl+Alt+]"),
    ("editor.minimap", "Alt+Shift+M"),
    // The merge editor's (docs/tools/editor.md §4.7), in the Editor and Git.
    ("merge.next", "Alt+Shift+N"),
    ("merge.previous", "Alt+Shift+P"),
    ("merge.ours", "Alt+Shift+O"),
    ("merge.theirs", "Alt+Shift+T"),
    ("merge.both", "Alt+Shift+B"),
    ("merge.base", "Alt+Shift+K"),
    ("merge.resolve", "Alt+Shift+Enter"),
    ("debug.start", "Ctrl+F5"),
    ("debug.stop", "Shift+F5"),
    ("debug.step_over", "F10"),
    ("debug.step_into", "F11"),
    ("debug.step_out", "Shift+F11"),
    ("debug.toggle_breakpoint", "F9"),
    ("debug.panel", "Ctrl+Shift+D"),
    ("editor.next_file", "Ctrl+Alt+PageDown"),
    ("editor.prev_file", "Ctrl+Alt+PageUp"),
    ("run", "Ctrl+Enter"),
    ("run.alt", "F5"),
    ("api.run_collection", "Ctrl+F6"),
    ("api.mock", "Ctrl+Shift+F6"),
    ("api.mock_toggle", "Ctrl+Alt+F6"),
    ("api.new_grpc", "Ctrl+Shift+F7"),
    ("api.grpc_services", "Ctrl+Alt+F8"),
    ("api.grpc_fill", "Ctrl+Alt+Shift+F7"),
    ("api.grpc_cancel", "Ctrl+Alt+Shift+F6"),
    ("api.export_openapi", "Ctrl+Alt+Shift+O"),
    ("api.save_example", "Ctrl+Alt+Shift+G"),
    ("api.copy_code", "Ctrl+Alt+Shift+Q"),
    ("api.compare_response", "Ctrl+Alt+Shift+U"),
    ("nosql.compare", "Ctrl+Alt+Shift+F8"),
    ("redis.watch", "Ctrl+Alt+Shift+Z"),
    ("db.chart", "Ctrl+Alt+Shift+F11"),
    ("editor.local_history", "Ctrl+Alt+Shift+5"),
    ("queue.send_back", "Ctrl+Alt+Shift+F4"),
    ("s3.map", "Ctrl+Alt+Shift+F1"),
    ("db.pin", "Ctrl+Alt+Shift+F2"),
    ("db.compare_pinned", "Ctrl+Alt+Shift+F3"),
    ("db.run_script", "Ctrl+Shift+Enter"),
    ("db.explain", "Ctrl+Shift+Q"),
    ("db.refresh_schema", "Ctrl+Shift+R"),
    ("db.commit", "Alt+C"),
    ("db.rollback", "Alt+R"),
    ("db.export", "Ctrl+Alt+E"),
    ("db.erd", "Ctrl+Alt+D"),
    ("db.erd_export", "Ctrl+Alt+Shift+D"),
    ("db.ddl", "Ctrl+Alt+G"),
    ("db.compare_schema", "Ctrl+Alt+K"),
    ("db.compare_data", "Ctrl+Alt+Shift+K"),
    ("queue.peek", "Ctrl+Alt+M"),
    ("automation.run", "Ctrl+Alt+R"),
    ("automation.open_log", "Ctrl+Alt+L"),
    ("automation.projects", "Ctrl+Alt+J"),
    ("tracker.search", "Ctrl+Alt+F"),
    ("tracker.new", "Ctrl+Alt+N"),
    ("tracker.transition", "Ctrl+Alt+T"),
    ("tracker.projects", "Ctrl+Alt+Shift+J"),
    ("tracker.builder", "Ctrl+Alt+Shift+F"),
    ("idm.search", "Ctrl+Alt+U"),
    ("idm.realm", "Ctrl+Alt+Shift+R"),
    ("analytics.search", "Ctrl+Alt+B"),
    ("analytics.browse", "Ctrl+Alt+Shift+B"),
    ("etl.search", "Ctrl+Alt+H"),
    ("etl.browse", "Ctrl+Alt+Shift+H"),
    ("etl.tables", "Ctrl+Alt+Shift+0"),
    ("email.compare", "Ctrl+Alt+Shift+F12"),
    ("email.width", "Ctrl+Alt+Shift+W"),
    ("email.search", "Ctrl+Alt+Shift+E"),
    ("queue.publish", "Ctrl+Alt+Shift+M"),
    ("vault.lock", "Ctrl+Shift+L"),
    ("zoom.in", "Ctrl+="),
    ("zoom.out", "Ctrl+-"),
    ("density.toggle", "Ctrl+Alt+Q"),
    ("undo.delete", "Ctrl+Alt+Z"),
    ("snip.tab", "Ctrl+Alt+S"),
    ("snip.pane", "Ctrl+Alt+Shift+S"),
    ("print.tab", "Ctrl+Alt+P"),
    // Search Everywhere also opens on Shift, Shift ([`DoubleTap`]), which
    // a combo cannot say.
    ("palette.everywhere", "Ctrl+Alt+A"),
    ("editor.implementation", "Ctrl+Alt+F12"),
    ("editor.usages_popup", "Ctrl+Alt+F7"),
    ("editor.type_definition", "Ctrl+Shift+F12"),
    // A NoSQL tab's own keys (docs/tools/nosql.md §14).
    ("nosql/nosql.explain", "Ctrl+Shift+Q"),
    ("nosql/nosql.schema", "Ctrl+Shift+I"),
    ("nosql/nosql.export", "Ctrl+Alt+E"),
    ("nosql/nosql.import", "Ctrl+Alt+I"),
    ("nosql/nosql.copy", "Ctrl+Alt+O"),
    ("nosql/nosql.new_index", "Ctrl+Alt+Shift+N"),
    ("nosql/nosql.views", "Ctrl+Alt+W"),
    ("nosql/nosql.new_view", "Ctrl+Alt+Shift+W"),
    ("nosql/nosql.replication", "Ctrl+Alt+Y"),
    ("nosql/nosql.new_replication", "Ctrl+Alt+Shift+Y"),
    ("browser/browser.requests", "Ctrl+Alt+R"),
    ("containers/containers.draw", "Ctrl+Alt+D"),
    ("tracker/tracker.start", "Ctrl+Alt+S"),
    ("git/git.bisect", "Ctrl+Alt+B"),
    ("git/git.bisect_good", "Ctrl+Alt+G"),
    ("git/git.bisect_bad", "Ctrl+Alt+N"),
    ("git/git.bisect_skip", "Ctrl+Alt+K"),
    ("git/git.bisect_stop", "Ctrl+Alt+Shift+B"),
    // IntelliJ's keys, while an Editor tab is in front (FEAT-0181). A
    // `scope/action` row wins over a global one with the same keys there
    // and is unknown everywhere else.
    ("editor/editor.definition", "Ctrl+B"),
    ("editor/editor.implementation", "Ctrl+Alt+I"),
    ("editor/editor.type_definition", "Ctrl+Shift+B"),
    ("editor/editor.references", "Alt+F7"),
    ("editor/editor.build", "Ctrl+F9"),
    ("editor/editor.stop", "Ctrl+F2"),
    ("editor/editor.configs", "Alt+Shift+F10"),
    ("editor/editor.debug_configs", "Alt+Shift+F9"),
    ("editor/editor.run_test", "Ctrl+Shift+F10"),
    ("editor/editor.run_file_tests", "Ctrl+Alt+Shift+T"),
    ("editor/editor.rerun_tests", "Ctrl+Shift+F9"),
    ("editor/editor.tests", "Alt+4"),
    ("editor/editor.recent_files", "Ctrl+E"),
    ("editor/editor.file_structure", "Ctrl+F12"),
    ("editor/editor.back", "Ctrl+Alt+Left"),
    ("editor/editor.forward", "Ctrl+Alt+Right"),
    ("editor/editor.format", "Ctrl+Alt+L"),
    ("editor/editor.hover", "Ctrl+Q"),
    ("editor/palette.quick_open", "Ctrl+Shift+N"),
    ("editor/palette.commands", "Ctrl+Shift+A"),
    ("editor/editor.tool.project", "Alt+1"),
    ("editor/debug.panel", "Alt+5"),
    ("editor/editor.problems", "Alt+6"),
    ("editor/editor.tool.structure", "Alt+7"),
    ("editor/editor.tool.build", "Alt+8"),
    ("editor/editor.tool.commit", "Alt+0"),
    ("editor/editor.terminal", "Alt+F12"),
    ("editor/editor.hide_tool_window", "Shift+Escape"),
];

/// The scope and the action of a binding's id: `editor/editor.back` is
/// `editor.back` while an Editor tab is in front; an id with no `/` is
/// global.
pub fn split_scope(id: &str) -> (Option<&str>, &str) {
    match id.split_once('/') {
        Some((scope, action)) => (Some(scope), action),
        None => (None, id),
    }
}

/// How long each step of a double tap may take, in seconds.
const DOUBLE_TAP_STEP: f64 = 0.3;

/// A modifier pressed twice on its own (Shift, Shift): down, up, down, up,
/// each step within [`DOUBLE_TAP_STEP`] of the one before, and nothing
/// else in between. Fed once a frame.
#[derive(Debug, Clone, Copy, Default)]
pub struct DoubleTap {
    /// Steps done so far (0-3) and when the last one was.
    step: u8,
    at: f64,
    was_down: bool,
}

impl DoubleTap {
    /// One frame: the time, whether the modifier is down, and whether
    /// anything else happened (a key, a click, another modifier, text,
    /// the window losing focus). True on the frame the second tap ends.
    pub fn frame(&mut self, now: f64, down: bool, disturbed: bool) -> bool {
        if disturbed {
            self.step = 0;
            // A modifier held through the disturbance (Shift+A) is not
            // the start of a tap when it is let go.
            self.was_down = down;
            return false;
        }
        let changed = down != self.was_down;
        self.was_down = down;
        if !changed {
            if self.step > 0 && now - self.at > DOUBLE_TAP_STEP {
                self.step = 0;
            }
            return false;
        }
        let in_time = self.step == 0 || now - self.at <= DOUBLE_TAP_STEP;
        // Even steps are waiting for a press, odd ones for a release.
        let expected = self.step.is_multiple_of(2);
        if !in_time || down != expected {
            // A press that came too late starts a new tap.
            self.step = u8::from(down);
            self.at = now;
            return false;
        }
        self.step += 1;
        self.at = now;
        if self.step == 4 {
            self.step = 0;
            return true;
        }
        false
    }
}

impl Keymap {
    pub fn load(path: &Path) -> Self {
        let mut km = Self::default();
        for (action, combo) in DEFAULTS {
            if let Some(c) = KeyCombo::parse(combo) {
                km.bindings.insert((*action).to_string(), c);
            }
        }
        if path.exists()
            && let Ok(file) = storage::read_toml::<KeymapFile>(path)
        {
            for (action, combo) in file.bindings {
                if let Some(c) = KeyCombo::parse(&combo) {
                    km.bindings.insert(action.clone(), c);
                    km.overrides.insert(action, combo);
                }
            }
        }
        km.revision = next_revision();
        km
    }

    /// A number that is different after any change to the bindings, so
    /// what is derived from them can be kept until it moves.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn save(&self, path: &Path) -> storage::Result<()> {
        storage::write_toml(
            path,
            &KeymapFile {
                schema: 1,
                bindings: self.overrides.clone(),
            },
        )
    }

    pub fn get(&self, action: &str) -> Option<KeyCombo> {
        self.bindings.get(action).copied()
    }

    pub fn set(&mut self, action: &str, combo: &str) -> bool {
        match KeyCombo::parse(combo) {
            Some(c) => {
                self.bindings.insert(action.to_string(), c);
                self.overrides.insert(action.to_string(), combo.to_string());
                self.revision = next_revision();
                true
            }
            None => false,
        }
    }

    pub fn all(&self) -> impl Iterator<Item = (&String, &KeyCombo)> {
        self.bindings.iter()
    }

    /// Actions bound to the same combo (shown on the shortcuts page). A
    /// scoped binding shadows a global one on purpose, so only bindings of
    /// one scope are compared.
    pub fn conflicts(&self) -> Vec<(KeyCombo, Vec<String>)> {
        let mut by_combo: BTreeMap<(Option<&str>, String), Vec<String>> = BTreeMap::new();
        for (a, c) in &self.bindings {
            by_combo
                .entry((split_scope(a).0, c.display()))
                .or_default()
                .push(a.clone());
        }
        by_combo
            .into_values()
            .filter(|v| v.len() > 1)
            .map(|v| (self.bindings[&v[0]], v))
            .collect()
    }

    /// Which action (if any) the current frame's input triggers.
    pub fn triggered(&self, input: &egui::InputState) -> Option<&str> {
        self.triggered_in(input, None).map(|(a, _)| a)
    }

    /// The action the frame's input triggers while a tab of `scope` (a
    /// tool's id) is in front, and whether it was one of that scope's own
    /// bindings, which win over the global ones.
    pub fn triggered_in(
        &self,
        input: &egui::InputState,
        scope: Option<&str>,
    ) -> Option<(&str, bool)> {
        let hit = |want: Option<&str>| {
            self.bindings
                .iter()
                .filter(|(a, _)| split_scope(a).0 == want)
                .find(|(_, c)| c.matches(input))
                .map(|(a, _)| split_scope(a).1)
        };
        if scope.is_some()
            && let Some(a) = hit(scope)
        {
            return Some((a, true));
        }
        hit(None).map(|a| (a, false))
    }

    /// The keys of `action` while a tab of `scope` is in front: the
    /// scope's own binding, else the global one.
    pub fn get_in(&self, scope: &str, action: &str) -> Option<KeyCombo> {
        self.get(&format!("{scope}/{action}"))
            .or_else(|| self.get(action))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn combos_parse_and_display() {
        let c = KeyCombo::parse("Ctrl+Shift+P").unwrap();
        assert!(c.ctrl && c.shift && !c.alt);
        assert_eq!(c.key, egui::Key::P);
        assert_eq!(c.display(), "Ctrl+Shift+P");
        assert_eq!(KeyCombo::parse("Ctrl+`").unwrap().display(), "Ctrl+`");
        assert_eq!(KeyCombo::parse("F1").unwrap().display(), "F1");
        assert_eq!(KeyCombo::parse("Ctrl+1").unwrap().display(), "Ctrl+1");
        assert!(KeyCombo::parse("Ctrl+").is_none());
        assert!(KeyCombo::parse("Ctrl+Bogus").is_none());
    }

    /// Every default parses (a binding that does not is silently absent)
    /// and no two actions share a key - the four that turn tabs and
    /// activities among them (FEAT-0158).
    #[test]
    fn the_defaults_parse_and_do_not_collide() {
        for (action, combo) in DEFAULTS {
            assert!(KeyCombo::parse(combo).is_some(), "{action}: {combo}");
        }
        let km = Keymap::load(Path::new("no-such-folder/shortcuts.toml"));
        assert_eq!(km.all().count(), DEFAULTS.len());
        let conflicts: Vec<String> = km
            .conflicts()
            .into_iter()
            .map(|(combo, actions)| format!("{} -> {}", combo.display(), actions.join(", ")))
            .collect();
        assert!(conflicts.is_empty(), "{conflicts:?}");
        for (action, combo) in [
            ("tab.cycle", "Ctrl+Tab"),
            ("tab.cycle_back", "Ctrl+Shift+Tab"),
            ("activity.next", "Alt+PageDown"),
            ("activity.prev", "Alt+PageUp"),
        ] {
            assert_eq!(km.get(action).map(|c| c.display()).as_deref(), Some(combo));
        }
    }

    /// BUG-0189: egui-winit makes Ctrl with X, C or V - Shift and Alt held
    /// or not - a cut, copy or paste event, so no such key press ever comes.
    #[test]
    fn no_default_is_a_key_the_window_layer_takes() {
        use egui::Key;
        let dead: Vec<_> = DEFAULTS
            .iter()
            .filter(|(_, combo)| {
                let c = KeyCombo::parse(combo).expect("a default parses");
                (c.ctrl && matches!(c.key, Key::X | Key::C | Key::V))
                    || (c.shift && matches!(c.key, Key::Insert | Key::Delete))
            })
            .collect();
        assert!(dead.is_empty(), "{dead:?}");
    }

    /// FEAT-0181: an Editor tab's own keys win there and nowhere else.
    #[test]
    fn a_scoped_binding_wins_in_its_scope_only() {
        let km = Keymap::load(Path::new("no-such-folder/shortcuts.toml"));
        assert_eq!(km.get("view.sidebar").unwrap().display(), "Ctrl+B");
        assert_eq!(
            km.get_in("editor", "editor.definition").unwrap().display(),
            "Ctrl+B"
        );
        assert_eq!(
            km.get_in("db", "editor.definition").unwrap().display(),
            "F12"
        );
        // CR-0116: Ctrl+Alt+B was another program's on the owner's machine.
        assert_eq!(
            km.get_in("editor", "editor.implementation")
                .unwrap()
                .display(),
            "Ctrl+Alt+I"
        );
        let press = |scope: Option<&str>| {
            let ctx = egui::Context::default();
            let mut found = None;
            let raw = egui::RawInput {
                modifiers: egui::Modifiers::COMMAND | egui::Modifiers::CTRL,
                events: vec![egui::Event::Key {
                    key: egui::Key::B,
                    physical_key: None,
                    pressed: true,
                    repeat: false,
                    modifiers: egui::Modifiers::COMMAND | egui::Modifiers::CTRL,
                }],
                ..Default::default()
            };
            let _ = ctx.run_ui(raw, |ui| {
                found = ui.input(|i| {
                    km.triggered_in(i, scope)
                        .map(|(a, scoped)| (a.to_string(), scoped))
                });
            });
            found
        };
        assert_eq!(
            press(Some("editor")),
            Some(("editor.definition".into(), true))
        );
        assert_eq!(press(Some("db")), Some(("view.sidebar".into(), false)));
        assert_eq!(press(None), Some(("view.sidebar".into(), false)));
    }

    /// FEAT-0182: Shift, Shift - and nothing that only looks like it.
    #[test]
    fn a_double_tap_is_two_clean_taps_in_time() {
        let mut d = DoubleTap::default();
        let seq = |d: &mut DoubleTap, steps: &[(f64, bool, bool)]| -> bool {
            steps.iter().any(|(t, down, dis)| d.frame(*t, *down, *dis))
        };
        // Down, up, down, up.
        assert!(seq(
            &mut d,
            &[
                (0.0, true, false),
                (0.1, false, false),
                (0.2, true, false),
                (0.3, false, false)
            ]
        ));
        // Too slow between the taps.
        assert!(!seq(
            &mut d,
            &[
                (1.0, true, false),
                (1.1, false, false),
                (1.6, true, false),
                (1.7, false, false)
            ]
        ));
        // Shift+A, then Shift: a key came between.
        assert!(!seq(
            &mut d,
            &[
                (3.0, true, false),
                (3.05, true, true),
                (3.1, false, false),
                (3.2, true, false),
                (3.3, false, false)
            ]
        ));
        // A held modifier is one long press, not two.
        assert!(!seq(
            &mut d,
            &[
                (5.0, true, false),
                (5.9, false, false),
                (6.0, true, false),
                (6.1, false, false)
            ]
        ));
        // And it works again afterwards.
        assert!(seq(
            &mut d,
            &[
                (8.0, true, false),
                (8.1, false, false),
                (8.2, true, false),
                (8.3, false, false)
            ]
        ));
    }

    #[test]
    fn a_change_to_the_bindings_moves_the_revision() {
        let mut km = Keymap::load(Path::new("no-such-folder/shortcuts.toml"));
        let first = km.revision();
        assert!(!km.set("tab.new", "Ctrl+"));
        assert_eq!(km.revision(), first);
        assert!(km.set("tab.new", "Ctrl+Alt+T"));
        assert_ne!(km.revision(), first);
        // Another keymap in its place is another revision too.
        assert_ne!(
            Keymap::load(Path::new("no-such-folder/shortcuts.toml")).revision(),
            first
        );
    }

    #[test]
    fn user_overrides_persist_and_conflicts_are_found() {
        let tmp = tempfile::tempdir().unwrap();
        let p = tmp.path().join("shortcuts.toml");
        let mut km = Keymap::load(&p);
        assert_eq!(
            km.get("palette.commands").unwrap().display(),
            "Ctrl+Shift+P"
        );
        assert!(km.set("palette.commands", "Ctrl+K"));
        assert!(km.set("tab.new", "Ctrl+K"));
        km.save(&p).unwrap();
        let km2 = Keymap::load(&p);
        assert_eq!(km2.get("palette.commands").unwrap().display(), "Ctrl+K");
        let conflicts = km2.conflicts();
        assert_eq!(conflicts.len(), 1);
        assert_eq!(conflicts[0].1.len(), 2);
    }
}
