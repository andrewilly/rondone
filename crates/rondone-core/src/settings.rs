//! Persisted user settings (`settings.json`).

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::search::SearchEngine;

/// Page opened when no address is given and the Home button is pressed.
pub const DEFAULT_HOME: &str = "about:blank";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub home_url: String,
    pub search_engine: SearchEngine,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            home_url: DEFAULT_HOME.to_string(),
            search_engine: SearchEngine::DuckDuckGo,
        }
    }
}

impl Settings {
    /// Load settings from `path`, falling back to defaults when the file is
    /// missing or unreadable. Never fails: a broken config must not block startup.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent)?;
        }
        let json =
            serde_json::to_string_pretty(self).map_err(|err| io::Error::other(err.to_string()))?;
        fs::write(path, format!("{json}\n"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_file(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("rondone-test-{}-{}", std::process::id(), name));
        path
    }

    #[test]
    fn defaults_are_sane() {
        let settings = Settings::default();
        assert_eq!(settings.home_url, "about:blank");
        assert_eq!(settings.search_engine, SearchEngine::DuckDuckGo);
    }

    #[test]
    fn missing_file_falls_back_to_defaults() {
        let path = temp_file("missing.json");
        let _ = fs::remove_file(&path);
        assert_eq!(Settings::load(&path), Settings::default());
    }

    #[test]
    fn corrupt_file_falls_back_to_defaults() {
        let path = temp_file("corrupt.json");
        fs::write(&path, "{ not json").unwrap();
        assert_eq!(Settings::load(&path), Settings::default());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn partial_json_keeps_defaults_for_missing_fields() {
        let path = temp_file("partial.json");
        fs::write(&path, r#"{"search_engine":"brave"}"#).unwrap();
        let settings = Settings::load(&path);
        assert_eq!(settings.search_engine, SearchEngine::Brave);
        assert_eq!(settings.home_url, DEFAULT_HOME);
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_file("roundtrip");
        let path = dir.join("nested").join("settings.json");
        let settings = Settings {
            home_url: "https://example.com".into(),
            search_engine: SearchEngine::Startpage,
        };
        settings.save(&path).unwrap();
        assert_eq!(Settings::load(&path), settings);
        assert_eq!(
            fs::read_to_string(&path).unwrap().trim(),
            "{\n  \"home_url\": \"https://example.com\",\n  \"search_engine\": \"startpage\"\n}"
        );
        let _ = fs::remove_dir_all(&dir);
    }
}
