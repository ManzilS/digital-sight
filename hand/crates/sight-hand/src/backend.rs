//! Input backends: what actually moves the mouse and presses keys.

use std::fmt;
use std::sync::{Arc, Mutex};

use serde::Serialize;

use crate::protocol::Point;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Button {
    Left,
    Right,
}

/// One input step, as sent to a backend. Coordinates are virtual-desktop pixels.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum InputAction {
    /// Move the pointer without clicking (so hover effects settle before a baseline is taken).
    Move {
        at: Point,
    },
    Click {
        at: Point,
        button: Button,
        count: u8,
    },
    Type {
        text: String,
    },
    Key {
        combo: String,
    },
    Scroll {
        at: Option<Point>,
        notches: i32,
    },
    Drag {
        from: Point,
        to: Point,
    },
}

#[derive(Debug)]
pub struct BackendError(pub String);

impl fmt::Display for BackendError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for BackendError {}

pub trait InputBackend: Send {
    fn name(&self) -> &'static str;
    /// True when the backend only records input and sends nothing.
    fn is_dry_run(&self) -> bool;
    fn send(&mut self, action: &InputAction) -> Result<(), BackendError>;
    /// Title of the window that would receive input now, if the backend can tell.
    fn foreground_title(&self) -> Option<String> {
        None
    }
    /// Hardware/cursor fail-safe check (e.g., cursor slammed into top-left corner).
    fn kill_switch_tripped(&self) -> bool {
        false
    }
}

/// Records and logs input without sending it. The default, so nothing on the machine moves
/// until real input is turned on.
#[derive(Clone, Default)]
pub struct DryRun {
    log: Arc<Mutex<Vec<InputAction>>>,
    quiet: bool,
    /// The window title to pretend is in front (for tests); `None`: unknown.
    title: Arc<Mutex<Option<String>>>,
}

impl DryRun {
    pub fn new() -> Self {
        Self::default()
    }

    /// No console output (for tests).
    pub fn quiet() -> Self {
        Self {
            quiet: true,
            ..Self::default()
        }
    }

    /// Pretend this window is in front. Clones share it.
    pub fn set_title(&self, title: Option<&str>) {
        if let Ok(mut t) = self.title.lock() {
            *t = title.map(str::to_string);
        }
    }

    /// Everything "sent" so far. Clones share one log.
    pub fn recorded(&self) -> Vec<InputAction> {
        self.log.lock().map(|l| l.clone()).unwrap_or_default()
    }
}

impl InputBackend for DryRun {
    fn name(&self) -> &'static str {
        "dry_run"
    }

    fn is_dry_run(&self) -> bool {
        true
    }

    fn foreground_title(&self) -> Option<String> {
        self.title.lock().ok().and_then(|t| t.clone())
    }

    fn send(&mut self, action: &InputAction) -> Result<(), BackendError> {
        if !self.quiet {
            eprintln!(
                "[hand] dry run: {}",
                serde_json::to_string(action).unwrap_or_default()
            );
        }
        if let Ok(mut log) = self.log.lock() {
            log.push(action.clone());
        }
        Ok(())
    }
}

/// Parses `"ctrl+shift+a"` into lowercase parts, with common aliases folded together.
pub fn parse_combo(combo: &str) -> Result<Vec<String>, BackendError> {
    // "ctrl++" is ctrl and the plus key
    let (front, plus) = match combo.trim().strip_suffix('+') {
        Some(front) if front.is_empty() || front.trim_end().ends_with('+') => {
            (front.trim_end().trim_end_matches('+'), true)
        }
        _ => (combo, false),
    };
    let parts: Vec<String> = front
        .split('+')
        .filter(|p| !(plus && front.is_empty() && p.is_empty()))
        .chain(plus.then_some("plus"))
        .map(|p| p.trim().to_ascii_lowercase())
        .map(|p| match p.as_str() {
            "control" => "ctrl".to_string(),
            "return" => "enter".to_string(),
            "escape" => "esc".to_string(),
            "del" => "delete".to_string(),
            "option" => "alt".to_string(),
            // the names models use, "page_down" also in our own prompt
            "page_down" | "page down" | "pgdn" | "pgdown" => "pagedown".to_string(),
            "page_up" | "page up" | "pgup" => "pageup".to_string(),
            "arrowdown" | "arrow_down" => "down".to_string(),
            "arrowup" | "arrow_up" => "up".to_string(),
            "arrowleft" | "arrow_left" => "left".to_string(),
            "arrowright" | "arrow_right" => "right".to_string(),
            "minus" => "-".to_string(),
            "cmd" | "super" | "meta" => "win".to_string(),
            _ => p,
        })
        .collect();
    if parts.is_empty() || parts.iter().any(String::is_empty) {
        return Err(BackendError(format!("can't read key combo '{combo}'")));
    }
    Ok(parts)
}

#[cfg(test)]
mod tests {
    use super::parse_combo;

    #[test]
    fn the_names_models_use_for_keys_are_understood() {
        for (said, meant) in [
            ("page_down", vec!["pagedown"]),
            ("PageUp", vec!["pageup"]),
            ("shift+arrow_down", vec!["shift", "down"]),
            ("ctrl+-", vec!["ctrl", "-"]),
            ("ctrl++", vec!["ctrl", "plus"]),
            ("ctrl + +", vec!["ctrl", "plus"]),
            ("+", vec!["plus"]),
            ("ctrl+a", vec!["ctrl", "a"]),
        ] {
            assert_eq!(parse_combo(said).unwrap(), meant, "{said}");
        }
        for broken in ["", "ctrl+", "+a"] {
            assert!(parse_combo(broken).is_err(), "{broken}");
        }
    }
}
