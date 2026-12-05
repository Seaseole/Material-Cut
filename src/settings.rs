//! Persisted preferences, stored per user beside `recent.ron`
//! (`%APPDATA%\MaterialCut` on Windows, `$XDG_CONFIG_HOME` or `~/.config` elsewhere).
//!
//! The app used to offer a theme choice and then discard it on every launch,
//! which is worse than not offering it: each start began by undoing the user's
//! last decision. Versioned from day one - an unreadable file, or one written
//! by a build with a different shape, falls back to defaults instead of failing
//! startup - and sanitised on load, because RON happily parses `NaN` and `inf`
//! out of a hand-edited file and a zoom of either would make the canvas
//! unusable forever once written back.

use crate::theme::ThemeMode;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

const FILE_NAME: &str = "settings.ron";

/// Bumped when the shape changes meaning. A file from another version is
/// dropped rather than migrated: preferences are cheap to lose, wrong ones
/// are not.
const VERSION: u32 = 1;

/// Canvas zoom limits, shared by the load-time sanitiser and the UI's clamps.
pub const ZOOM_MIN: f32 = 0.1;
pub const ZOOM_MAX: f32 = 5.0;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Settings {
    pub version: u32,
    pub theme: ThemeMode,
    pub auto_calculate: bool,
    pub canvas_zoom: f32,
    pub last_dir: Option<PathBuf>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: ThemeMode::Dark,
            auto_calculate: true,
            canvas_zoom: 1.0,
            last_dir: None,
        }
    }
}

impl Settings {
    /// Repair what a hand-edited or truncated file can smuggle in.
    fn sanitized(mut self) -> Self {
        if !self.canvas_zoom.is_finite() {
            self.canvas_zoom = 1.0;
        }
        self.canvas_zoom = self.canvas_zoom.clamp(ZOOM_MIN, ZOOM_MAX);
        self.version = VERSION;
        self
    }
}

/// Load from the per-user config dir, falling back to defaults for any failure.
pub fn load() -> Settings {
    let Some(file) = crate::recent::config_dir().map(|d| d.join(FILE_NAME)) else {
        return Settings::default();
    };
    load_from(&file)
}

pub fn load_from(path: &Path) -> Settings {
    let Ok(text) = std::fs::read_to_string(path) else {
        return Settings::default();
    };
    let Ok(settings) = ron::de::from_str::<Settings>(&text) else {
        return Settings::default();
    };
    if settings.version != VERSION {
        return Settings::default();
    }
    settings.sanitized()
}

/// Best effort: a failure to persist preferences must never disturb the user.
pub fn save(settings: &Settings) {
    let Some(dir) = crate::recent::config_dir() else {
        return;
    };
    save_to(settings, &dir.join(FILE_NAME));
}

pub fn save_to(settings: &Settings, path: &Path) {
    let Some(dir) = path.parent() else { return };
    if std::fs::create_dir_all(dir).is_err() {
        return;
    }
    if let Ok(text) = ron::ser::to_string(settings) {
        let _ = std::fs::write(path, text);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_path(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("material-cut-settings-{name}.ron"))
    }

    #[test]
    fn round_trips_through_disk() {
        let path = temp_path("round");
        let s = Settings {
            theme: ThemeMode::Light,
            auto_calculate: false,
            canvas_zoom: 2.5,
            last_dir: Some(PathBuf::from("C:/sheets")),
            ..Default::default()
        };
        save_to(&s, &path);
        assert_eq!(load_from(&path), s);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_corrupt_file_falls_back_to_defaults() {
        let path = temp_path("corrupt");
        let _ = std::fs::write(&path, "not ron at all ((");
        assert_eq!(load_from(&path), Settings::default());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_file_from_another_version_is_dropped() {
        let path = temp_path("version");
        save_to(
            &Settings {
                version: VERSION + 1,
                theme: ThemeMode::Light,
                ..Default::default()
            },
            &path,
        );
        assert_eq!(load_from(&path), Settings::default());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn hostile_zoom_values_are_repaired_on_load() {
        let path = temp_path("zoom");
        let _ = std::fs::write(
            &path,
            "(version:1, theme:Dark, auto_calculate:true, canvas_zoom:NaN, last_dir:None)",
        );
        assert_eq!(load_from(&path).canvas_zoom, 1.0);
        let _ = std::fs::write(
            &path,
            "(version:1, theme:Dark, auto_calculate:true, canvas_zoom:99.0, last_dir:None)",
        );
        assert_eq!(load_from(&path).canvas_zoom, ZOOM_MAX);
        let _ = std::fs::remove_file(&path);
    }
}
