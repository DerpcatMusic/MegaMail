//! User preference persistence (`~/.config/megamail/prefs.json`).

use std::io::Read as _;
use std::path::Path;

use crate::store::types::UserPrefs;

const FILE: &str = "prefs.json";
const MAX_BYTES: u64 = 256 * 1024;

pub fn load() -> UserPrefs {
    let Some(path) = megamail_core::config::config_base().map(|dir| dir.join(FILE)) else {
        return UserPrefs::default();
    };
    load_from(&path)
}

pub fn save(prefs: &UserPrefs) -> Result<(), String> {
    let dir = megamail_core::config::config_base()
        .ok_or_else(|| "Preferences directory is unavailable.".to_owned())?;
    save_to(&dir.join(FILE), prefs)
}

pub fn load_from(path: &Path) -> UserPrefs {
    let mut bytes = Vec::new();
    let ok = std::fs::File::open(path)
        .and_then(|file| file.take(MAX_BYTES).read_to_end(&mut bytes))
        .is_ok();
    if !ok {
        return UserPrefs::default();
    }
    serde_json::from_slice(&bytes).unwrap_or_default()
}

pub fn save_to(path: &Path, prefs: &UserPrefs) -> Result<(), String> {
    let json = serde_json::to_string_pretty(prefs)
        .map_err(|e| format!("Could not encode preferences: {e}"))?;
    megamail_core::config::write_private_file(path, &json)
        .map_err(|e| format!("Could not save preferences: {e}"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::types::{LayoutMode, ReaderMode};

    #[test]
    fn prefs_round_trip_and_defaults() {
        let dir = std::env::temp_dir().join(format!("megamail-prefs-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join(FILE);

        let defaults = load_from(&path);
        assert_eq!(defaults.layout, LayoutMode::Right);
        assert_eq!(defaults.reader_mode, ReaderMode::Original);
        assert!(defaults.auto_load_images);
        assert!(!defaults.show_sender_panel);

        let mut updated = defaults;
        updated.layout = LayoutMode::Below;
        updated.reader_mode = ReaderMode::Clean;
        updated.dark_mode = Some(true);
        updated.nav_collapsed = true;
        save_to(&path, &updated).expect("save prefs");

        let loaded = load_from(&path);
        assert_eq!(loaded.layout, LayoutMode::Below);
        assert_eq!(loaded.reader_mode, ReaderMode::Clean);
        assert_eq!(loaded.dark_mode, Some(true));
        assert!(loaded.nav_collapsed);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
