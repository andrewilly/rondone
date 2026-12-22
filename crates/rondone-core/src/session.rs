//! Last-session tabs (`session.json`), so a restart can bring back the open
//! pages. Only real page URLs are kept, and the list is bounded.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

/// Upper bound on restored tabs: keeps startup and memory predictable.
pub const MAX_RESTORED_TABS: usize = 16;

pub const MIN_WINDOW_WIDTH: u32 = 320;
pub const MIN_WINDOW_HEIGHT: u32 = 240;
pub const MAX_WINDOW_SIDE: u32 = 10_000;

/// Top-left corner of the window in physical screen pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowPosition {
    pub x: i32,
    pub y: i32,
}

/// Restorable window geometry, in logical pixels.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowState {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub maximized: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub position: Option<WindowPosition>,
}

impl WindowState {
    /// Clamp bogus values (0, tiny, absurd) into a usable range.
    pub fn sanitized(self) -> Self {
        Self {
            width: self.width.clamp(MIN_WINDOW_WIDTH, MAX_WINDOW_SIDE),
            height: self.height.clamp(MIN_WINDOW_HEIGHT, MAX_WINDOW_SIDE),
            maximized: self.maximized,
            position: self.position.map(|pos| WindowPosition {
                x: pos.x.clamp(-100_000, 100_000),
                y: pos.y.clamp(-100_000, 100_000),
            }),
        }
    }
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Session {
    #[serde(default)]
    pub tabs: Vec<String>,
    /// Last window size, restored even when the tabs are not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<WindowState>,
}

impl Session {
    /// Load the saved session, dropping anything that is not restorable.
    pub fn load(path: &Path) -> Self {
        fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Session>(&raw).ok())
            .map(Session::sanitized)
            .unwrap_or_default()
    }

    /// Build a session from the current tab URLs.
    pub fn from_tabs<'a>(urls: impl IntoIterator<Item = &'a str>) -> Self {
        let tabs: Vec<String> = urls
            .into_iter()
            .filter(|url| is_restorable(url))
            .take(MAX_RESTORED_TABS)
            .map(|url| url.to_string())
            .collect();
        Session { tabs, window: None }
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_string(self).map_err(|err| io::Error::other(err.to_string()))?;
        crate::fsutil::write_atomic(path, &json)
    }

    pub fn is_empty(&self) -> bool {
        self.tabs.is_empty()
    }

    fn sanitized(mut self) -> Self {
        self.tabs.retain(|url| is_restorable(url));
        self.tabs.truncate(MAX_RESTORED_TABS);
        self.window = self.window.map(WindowState::sanitized);
        self
    }
}

/// Pages worth restoring on the next launch. `about:blank` and internal views
/// are skipped so the restored window stays lean.
pub fn is_restorable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_file(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("rondone-session-{}-{}", std::process::id(), name));
        path
    }

    #[test]
    fn from_tabs_filters_and_bounds() {
        let session = Session::from_tabs([
            "https://a.example",
            "about:blank",
            "http://b.example/path",
            "file:///tmp/x.html",
            "javascript:alert(1)",
        ]);
        assert_eq!(
            session.tabs,
            vec![
                "https://a.example",
                "http://b.example/path",
                "file:///tmp/x.html"
            ]
        );

        let many: Vec<String> = (0..40).map(|i| format!("https://e{i}.example")).collect();
        let bounded = Session::from_tabs(many.iter().map(String::as_str));
        assert_eq!(bounded.tabs.len(), MAX_RESTORED_TABS);
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_file("roundtrip");
        let path = dir.join("session.json");
        let session = Session::from_tabs(["https://a.example", "https://b.example"]);
        session.save(&path).unwrap();
        let loaded = Session::load(&path);
        assert_eq!(loaded, session);
        assert!(!loaded.is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_sanitizes_corrupt_or_unexpected_entries() {
        let path = temp_file("dirty.json");
        fs::write(
            &path,
            r#"{"tabs":["about:blank","https://ok.example","javascript:x"]}"#,
        )
        .unwrap();
        assert_eq!(Session::load(&path).tabs, vec!["https://ok.example"]);
        fs::write(&path, "not json").unwrap();
        assert!(Session::load(&path).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_an_empty_session() {
        let path = temp_file("missing.json");
        let _ = fs::remove_file(&path);
        assert!(Session::load(&path).is_empty());
    }

    #[test]
    fn window_state_round_trips() {
        let dir = temp_file("window");
        let path = dir.join("session.json");
        let mut session = Session::from_tabs(["https://a.example"]);
        session.window = Some(WindowState {
            width: 1280,
            height: 720,
            maximized: true,
            position: Some(WindowPosition { x: 40, y: 60 }),
        });
        session.save(&path).unwrap();
        let raw = fs::read_to_string(&path).unwrap();
        assert!(raw.contains(
            "\"window\":{\"width\":1280,\"height\":720,\"maximized\":true,\"position\":{\"x\":40,\"y\":60}}"
        ));
        assert_eq!(Session::load(&path), session);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn window_field_is_omitted_when_absent() {
        let session = Session::from_tabs(["https://a.example"]);
        let raw = serde_json::to_string(&session).unwrap();
        assert_eq!(raw, r#"{"tabs":["https://a.example"]}"#);
    }

    #[test]
    fn window_state_is_clamped_on_load() {
        let path = temp_file("window-clamp.json");
        fs::write(&path, r#"{"tabs":[],"window":{"width":0,"height":999999}}"#).unwrap();
        let loaded = Session::load(&path);
        assert_eq!(
            loaded.window,
            Some(WindowState {
                width: MIN_WINDOW_WIDTH,
                height: MAX_WINDOW_SIDE,
                maximized: false,
                position: None,
            })
        );
        let _ = fs::remove_file(&path);
    }
}
