//! Preferences that are remembered between runs, stored as JSON in
//! `%APPDATA%\Ferrosweep\settings.json` (or `~/.config/ferrosweep`).

use crate::model::ScanLevel;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::PathBuf;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Theme {
    /// Follow Windows' light or dark mode.
    #[default]
    System,
    Light,
    Dark,
}

/// Which programs the Programs list shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum ListFilter {
    #[default]
    All,
    Desktop,
    Store,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub theme: Theme,
    /// Leftover scan level used unless chosen otherwise.
    pub scan_level: ScanLevel,
    /// Run uninstallers silently when the program supports it.
    pub quiet: bool,
    /// Create a System Restore point before uninstalling.
    pub restore_point: bool,
    /// Show system components and updates in the Programs list.
    pub show_system: bool,
    pub list_filter: ListFilter,
    /// Where backups go; `None` for the default folder.
    pub backup_dir: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            theme: Theme::System,
            scan_level: ScanLevel::Standard,
            quiet: false,
            restore_point: true,
            show_system: false,
            list_filter: ListFilter::All,
            backup_dir: None,
        }
    }
}

/// Ferrosweep's folder for settings and records:
/// `%APPDATA%\Ferrosweep`, else `$XDG_CONFIG_HOME/ferrosweep` or
/// `~/.config/ferrosweep`. `FERROSWEEP_CONFIG_DIR` overrides it.
pub fn config_dir() -> PathBuf {
    if let Some(dir) = std::env::var_os("FERROSWEEP_CONFIG_DIR") {
        return PathBuf::from(dir);
    }
    if let Some(appdata) = std::env::var_os("APPDATA") {
        return PathBuf::from(appdata).join("Ferrosweep");
    }
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .unwrap_or_else(std::env::temp_dir)
        .join("ferrosweep")
}

fn file() -> PathBuf {
    config_dir().join("settings.json")
}

impl Settings {
    /// The saved settings, or the defaults if none were saved (or the file
    /// can't be read). Unknown or missing fields fall back to defaults.
    pub fn load() -> Self {
        fs::read(file())
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default()
    }

    pub fn save(&self) -> anyhow::Result<()> {
        let path = file();
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(&path, serde_json::to_vec_pretty(self)?)?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn missing_fields_use_defaults_and_round_trip() {
        let partial: Settings = serde_json::from_str(r#"{"theme":"Dark","quiet":true}"#).unwrap();
        assert_eq!(partial.theme, Theme::Dark);
        assert!(partial.quiet);
        assert!(partial.restore_point, "missing fields keep their defaults");
        assert_eq!(partial.scan_level, ScanLevel::Standard);

        let s = Settings {
            backup_dir: Some(PathBuf::from("D:/Backups")),
            list_filter: ListFilter::Store,
            ..partial
        };
        let back: Settings = serde_json::from_str(&serde_json::to_string(&s).unwrap()).unwrap();
        assert_eq!(back, s);
        assert!(serde_json::from_str::<Settings>("{}").unwrap() == Settings::default());
    }
}
