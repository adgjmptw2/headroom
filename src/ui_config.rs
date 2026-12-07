//! The tray's own settings, `ui.toml` next to the data: how the panel and the taskbar widget look and behave.
//! Missing or broken values fall back to the defaults; saving replaces the file in one step.

use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::{paths, store};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ThemeChoice {
    /// Follow the Windows taskbar theme.
    #[default]
    System,
    Dark,
    Light,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum BarStyle {
    /// Ten small segments.
    #[default]
    Segments,
    Solid,
}

/// How the panel and the taskbar strip are drawn.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanelStyle {
    /// Cards with bars.
    #[default]
    Slate,
    /// Two rings per tool: 5 hours outside, the week inside.
    Rings,
    /// Dot-matrix numbers and dot bars, one accent colour.
    Dots,
    /// A terminal: fixed-width text and block bars.
    Terminal,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WidgetMode {
    /// Over the right end of the task buttons, inside the taskbar (only for taskbars with room to spare: Windows 10
    /// does not let other programs narrow the button area).
    Taskbar,
    /// A small strip just above the taskbar, by the clock.
    #[default]
    Floating,
    Off,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct UiConfig {
    /// The panel stays open until closed, instead of closing when something else is clicked.
    pub pinned: bool,
    pub style: PanelStyle,
    pub theme: ThemeChoice,
    pub bars: BarStyle,
    pub widget: WidgetMode,
    /// The taskbar widget leaves out the time left, to take less room.
    pub compact: bool,
    /// Where the pinned panel was dragged to (screen pixels of its top-left corner), if it was.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub panel_pos: Option<(i32, i32)>,
}

impl Default for UiConfig {
    fn default() -> Self {
        UiConfig {
            pinned: true,
            style: PanelStyle::default(),
            theme: ThemeChoice::default(),
            bars: BarStyle::default(),
            widget: WidgetMode::default(),
            compact: false,
            panel_pos: None,
        }
    }
}

pub fn path() -> PathBuf {
    paths::data_dir().join("ui.toml")
}

impl UiConfig {
    /// The saved settings, or the defaults when the file is missing or unreadable.
    pub fn load_from(path: &Path) -> UiConfig {
        std::fs::read_to_string(path)
            .ok()
            .and_then(|t| toml::from_str(&t).ok())
            .unwrap_or_default()
    }

    pub fn save_to(&self, path: &Path) -> io::Result<()> {
        let text = toml::to_string(self).map_err(io::Error::other)?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        // a name of its own per save: two sessions sharing the folder never write into the same temporary file
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let tmp = path.with_extension(format!("toml.{}.{nanos}.tmp", std::process::id()));
        std::fs::write(&tmp, text)?;
        store::replace_file(&tmp, path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_and_survives_a_broken_file() {
        let dir = tempfile::tempdir().unwrap();
        let p = dir.path().join("ui.toml");
        assert_eq!(UiConfig::load_from(&p), UiConfig::default(), "missing file");
        assert!(
            UiConfig::default().pinned,
            "the panel stays open unless asked otherwise"
        );
        let ui = UiConfig {
            pinned: false,
            style: PanelStyle::Dots,
            theme: ThemeChoice::Light,
            bars: BarStyle::Solid,
            widget: WidgetMode::Floating,
            compact: true,
            panel_pos: Some((-1200, 300)),
        };
        ui.save_to(&p).unwrap();
        assert_eq!(UiConfig::load_from(&p), ui);
        std::fs::write(&p, "pinned = \"yes\"\ntheme = \"light\"").unwrap();
        assert_eq!(UiConfig::load_from(&p), UiConfig::default(), "a bad value falls back");
        std::fs::write(&p, "theme = \"dark\"").unwrap();
        let partial = UiConfig::load_from(&p);
        assert_eq!(
            (partial.theme, partial.pinned, partial.style),
            (ThemeChoice::Dark, true, PanelStyle::Slate),
            "missing keys take defaults (a file from before styles keeps working)"
        );
        std::fs::write(&p, "style = \"terminal\"").unwrap();
        assert_eq!(UiConfig::load_from(&p).style, PanelStyle::Terminal);
    }
}
