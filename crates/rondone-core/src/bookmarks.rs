//! Bookmarks (`bookmarks.json`), deduplicated by URL and bounded in size.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const MAX_BOOKMARKS: usize = 500;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmark {
    pub url: String,
    #[serde(default)]
    pub title: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Bookmarks {
    #[serde(default)]
    pub entries: Vec<Bookmark>,
}

impl Bookmarks {
    /// Load bookmarks from `path`; invalid or missing data yields an empty set.
    pub fn load(path: &Path) -> Self {
        let parsed = fs::read_to_string(path)
            .ok()
            .and_then(|raw| serde_json::from_str::<Bookmarks>(&raw).ok())
            .unwrap_or_default();
        parsed.sanitized()
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_string(self).map_err(|err| io::Error::other(err.to_string()))?;
        crate::fsutil::write_atomic(path, &json)
    }

    pub fn contains(&self, url: &str) -> bool {
        self.entries.iter().any(|entry| entry.url == url)
    }

    /// Add the URL when missing, remove it when present.
    /// Returns the resulting state: `true` when the URL is now bookmarked.
    pub fn toggle(&mut self, url: &str, title: &str) -> bool {
        if !is_bookmarkable(url) {
            return false;
        }
        if self.contains(url) {
            self.remove(url);
            false
        } else {
            self.entries.push(Bookmark {
                url: url.to_string(),
                title: title.to_string(),
            });
            self.trim();
            true
        }
    }

    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.url != url);
        self.entries.len() != before
    }

    pub fn entries(&self) -> &[Bookmark] {
        &self.entries
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    fn trim(&mut self) {
        if self.entries.len() > MAX_BOOKMARKS {
            let excess = self.entries.len() - MAX_BOOKMARKS;
            self.entries.drain(0..excess);
        }
    }

    fn sanitized(mut self) -> Self {
        let mut seen = std::collections::HashSet::new();
        self.entries
            .retain(|entry| is_bookmarkable(&entry.url) && seen.insert(entry.url.clone()));
        self.trim();
        self
    }
}

/// Only `http` and `https` pages can be bookmarked.
pub fn is_bookmarkable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_file(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("rondone-bookmarks-{}-{}", std::process::id(), name));
        path
    }

    #[test]
    fn toggle_adds_and_removes() {
        let mut bookmarks = Bookmarks::default();
        assert!(bookmarks.toggle("https://example.com", "Example"));
        assert!(bookmarks.contains("https://example.com"));
        assert_eq!(bookmarks.entries().len(), 1);
        assert!(!bookmarks.toggle("https://example.com", "Example"));
        assert!(!bookmarks.contains("https://example.com"));
        assert!(bookmarks.is_empty());
    }

    #[test]
    fn toggle_ignores_non_web_urls() {
        let mut bookmarks = Bookmarks::default();
        assert!(!bookmarks.toggle("about:blank", "New Tab"));
        assert!(!bookmarks.toggle("file:///tmp/a.html", "A"));
        assert!(!bookmarks.toggle("javascript:alert(1)", "x"));
        assert!(bookmarks.is_empty());
    }

    #[test]
    fn remove_reports_changes() {
        let mut bookmarks = Bookmarks::default();
        bookmarks.toggle("https://a.example", "A");
        assert!(bookmarks.remove("https://a.example"));
        assert!(!bookmarks.remove("https://a.example"));
    }

    #[test]
    fn limit_evicts_the_oldest_entries() {
        let mut bookmarks = Bookmarks::default();
        for i in 0..(MAX_BOOKMARKS + 5) {
            bookmarks.toggle(&format!("https://e{i}.example"), "t");
        }
        assert_eq!(bookmarks.entries().len(), MAX_BOOKMARKS);
        assert!(!bookmarks.contains("https://e0.example"));
        assert!(bookmarks.contains(&format!("https://e{}.example", MAX_BOOKMARKS + 4)));
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_file("roundtrip");
        let path = dir.join("bookmarks.json");
        let mut bookmarks = Bookmarks::default();
        bookmarks.toggle("https://example.com", "Example");
        bookmarks.toggle("https://rust-lang.org", "Rust");
        bookmarks.save(&path).unwrap();

        let loaded = Bookmarks::load(&path);
        assert_eq!(loaded.entries(), bookmarks.entries());
        assert_eq!(
            fs::read_to_string(&path).unwrap(),
            r#"{"entries":[{"url":"https://example.com","title":"Example"},{"url":"https://rust-lang.org","title":"Rust"}]}"#
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_drops_invalid_and_duplicate_entries() {
        let path = temp_file("dirty.json");
        fs::write(
            &path,
            r#"{"entries":[{"url":"about:blank"},{"url":"https://a.example","title":"A"},{"url":"https://a.example","title":"dup"}]}"#,
        )
        .unwrap();
        let loaded = Bookmarks::load(&path);
        assert_eq!(loaded.entries().len(), 1);
        assert_eq!(loaded.entries()[0].title, "A");

        fs::write(&path, "garbage").unwrap();
        assert!(Bookmarks::load(&path).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn missing_file_is_empty() {
        let path = temp_file("missing.json");
        let _ = fs::remove_file(&path);
        assert!(Bookmarks::load(&path).is_empty());
    }
}
