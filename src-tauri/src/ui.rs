//! Small UI state that isn't configuration: collapsed or not, and where the floating window
//! was left. Saved in `%APPDATA%\\cc-sidebar\\ui.json`.
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct UiPrefs {
    #[serde(default)]
    pub collapsed: bool,
    /// Floating window x, y, width, height in physical pixels.
    #[serde(default)]
    pub float_rect: Option<(i32, i32, i32, i32)>,
    /// The floating window was left maximised.
    #[serde(default)]
    pub float_maximized: bool,
    /// Font size of the terminal window's views (Ctrl+wheel, Ctrl+-/+, Ctrl+0); None = default.
    #[serde(default)]
    pub term_font_size: Option<u16>,
}

fn path() -> Option<std::path::PathBuf> {
    crate::config::dir().map(|d| d.join("ui.json"))
}

impl UiPrefs {
    pub fn load() -> UiPrefs {
        path()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .and_then(|t| serde_json::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) {
        if let (Some(p), Ok(json)) = (path(), serde_json::to_string_pretty(self)) {
            let _ = std::fs::write(p, json);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn term_font_size_round_trips_and_defaults() {
        let old: UiPrefs = serde_json::from_str(r#"{"collapsed":true}"#).unwrap();
        assert_eq!(old.term_font_size, None);
        let p = UiPrefs {
            term_font_size: Some(18),
            ..Default::default()
        };
        let back: UiPrefs = serde_json::from_str(&serde_json::to_string(&p).unwrap()).unwrap();
        assert_eq!(back, p);
    }
}
