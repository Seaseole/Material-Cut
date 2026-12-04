//! Recent-projects list, stored per user (`%APPDATA%\MaterialCut` on Windows,
//! `$XDG_CONFIG_HOME` or `~/.config` elsewhere).

use std::path::{Path, PathBuf};

const MAX_RECENT: usize = 8;
const FILE_NAME: &str = "recent.ron";

/// Per-user configuration directory, shared with the log file (`logfile.rs`).
pub(crate) fn config_dir() -> Option<PathBuf> {
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("XDG_CONFIG_HOME").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))?;
    Some(base.join("MaterialCut"))
}

/// Load the list, dropping files that no longer exist.
pub fn load() -> Vec<PathBuf> {
    let Some(file) = config_dir().map(|d| d.join(FILE_NAME)) else {
        return Vec::new();
    };
    let Ok(text) = std::fs::read_to_string(file) else {
        return Vec::new();
    };
    let list: Vec<PathBuf> = ron::de::from_str(&text).unwrap_or_default();
    list.into_iter()
        .filter(|p| p.exists())
        .take(MAX_RECENT)
        .collect()
}

/// Best effort: a failure to persist the list must never disturb the user.
pub fn save(list: &[PathBuf]) {
    let Some(dir) = config_dir() else { return };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    if let Ok(text) = ron::ser::to_string(list) {
        let _ = std::fs::write(dir.join(FILE_NAME), text);
    }
}

/// Move `path` to the front, removing duplicates and trimming to the limit.
pub fn push(list: &mut Vec<PathBuf>, path: &Path) {
    list.retain(|p| p != path);
    list.insert(0, path.to_path_buf());
    list.truncate(MAX_RECENT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn push_dedupes_and_caps() {
        let mut l = Vec::new();
        for i in 0..12 {
            push(&mut l, Path::new(&format!("p{}.hgb", i)));
        }
        assert_eq!(l.len(), MAX_RECENT);
        push(&mut l, Path::new("p9.hgb"));
        assert_eq!(l[0], PathBuf::from("p9.hgb"));
        assert_eq!(l.iter().filter(|p| p.as_os_str() == "p9.hgb").count(), 1);
    }
}
