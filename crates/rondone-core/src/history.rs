//! Browsing history (`history.json`), capped and deduplicated by URL.

use std::fs;
use std::io;
use std::path::Path;

use serde::{Deserialize, Serialize};

pub const DEFAULT_LIMIT: usize = 5_000;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HistoryEntry {
    pub url: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub visited_at: u64,
}

#[derive(Debug, Clone)]
pub struct History {
    entries: Vec<HistoryEntry>,
    limit: usize,
}

impl Default for History {
    fn default() -> Self {
        Self::new(DEFAULT_LIMIT)
    }
}

impl History {
    pub fn new(limit: usize) -> Self {
        Self {
            entries: Vec::new(),
            limit: limit.max(1),
        }
    }

    /// Load history from `path`; returns an empty history when missing or unreadable.
    pub fn load(path: &Path, limit: usize) -> Self {
        let mut history = Self::new(limit);
        if let Ok(raw) = fs::read_to_string(path) {
            if let Ok(entries) = serde_json::from_str::<Vec<HistoryEntry>>(&raw) {
                history.entries = entries;
                history.trim();
            }
        }
        history
    }

    pub fn save(&self, path: &Path) -> io::Result<()> {
        let json = serde_json::to_string(&self.entries)
            .map_err(|err| io::Error::other(err.to_string()))?;
        crate::fsutil::write_atomic(path, &json)
    }

    /// Record a visit. Non-web URLs are ignored, repeated visits move the entry
    /// to the top instead of duplicating it.
    ///
    /// Returns `true` when the history actually changed (the caller can then
    /// persist it).
    pub fn record(&mut self, url: &str, title: &str, visited_at: u64) -> bool {
        if !is_recordable(url) {
            return false;
        }
        if let Some(last) = self.entries.last() {
            if last.url == url && last.title == title && last.visited_at == visited_at {
                return false;
            }
        }
        self.entries.retain(|entry| entry.url != url);
        self.entries.push(HistoryEntry {
            url: url.to_string(),
            title: title.to_string(),
            visited_at,
        });
        self.trim();
        true
    }

    pub fn entries(&self) -> &[HistoryEntry] {
        &self.entries
    }

    pub fn len(&self) -> usize {
        self.entries.len()
    }

    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    pub fn clear(&mut self) {
        self.entries.clear();
    }

    /// Drop the entry for `url`. Returns `true` when an entry was removed.
    pub fn remove(&mut self, url: &str) -> bool {
        let before = self.entries.len();
        self.entries.retain(|entry| entry.url != url);
        self.entries.len() != before
    }

    fn trim(&mut self) {
        if self.entries.len() > self.limit {
            let excess = self.entries.len() - self.limit;
            self.entries.drain(0..excess);
        }
    }
}

/// Only `http` and `https` pages belong in the history.
pub fn is_recordable(url: &str) -> bool {
    let lower = url.to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://")
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    fn temp_file(name: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("rondone-history-{}-{}", std::process::id(), name));
        path
    }

    #[test]
    fn non_web_urls_are_not_recorded() {
        let mut history = History::default();
        assert!(!history.record("about:blank", "New Tab", 1));
        assert!(!history.record("file:///tmp/a.html", "A", 2));
        assert!(!history.record("data:text/html,hi", "Hi", 3));
        assert!(history.is_empty());
    }

    #[test]
    fn record_dedupes_by_url_and_moves_to_top() {
        let mut history = History::default();
        assert!(history.record("https://a.example", "A", 10));
        assert!(history.record("https://b.example", "B", 20));
        assert!(history.record("https://a.example", "A again", 30));
        assert_eq!(history.len(), 2);
        assert_eq!(history.entries()[0].url, "https://b.example");
        assert_eq!(history.entries()[1].url, "https://a.example");
        assert_eq!(history.entries()[1].title, "A again");
        assert_eq!(history.entries()[1].visited_at, 30);
    }

    #[test]
    fn identical_visit_is_a_no_op() {
        let mut history = History::default();
        assert!(history.record("https://a.example", "A", 10));
        assert!(!history.record("https://a.example", "A", 10));
        assert_eq!(history.len(), 1);
    }

    #[test]
    fn title_update_on_last_entry_is_reported() {
        let mut history = History::default();
        history.record("https://a.example", "", 10);
        assert!(history.record("https://a.example", "Title", 10));
        assert_eq!(history.entries()[0].title, "Title");
    }

    #[test]
    fn limit_evicts_oldest_entries() {
        let mut history = History::new(3);
        for i in 0..5 {
            history.record(&format!("https://e{i}.example"), "t", i as u64);
        }
        assert_eq!(history.len(), 3);
        let urls: Vec<&str> = history.entries().iter().map(|e| e.url.as_str()).collect();
        assert_eq!(
            urls,
            vec![
                "https://e2.example",
                "https://e3.example",
                "https://e4.example"
            ]
        );
    }

    #[test]
    fn remove_drops_only_the_matching_entry() {
        let mut history = History::default();
        history.record("https://a.example", "A", 1);
        history.record("https://b.example", "B", 2);
        assert!(history.remove("https://a.example"));
        assert!(!history.remove("https://a.example"));
        assert_eq!(history.len(), 1);
        assert_eq!(history.entries()[0].url, "https://b.example");
    }

    #[test]
    fn save_and_load_round_trip() {
        let dir = temp_file("roundtrip");
        let path = dir.join("history.json");
        let mut history = History::default();
        history.record("https://example.com", "Example", 1234);
        history.save(&path).unwrap();

        let loaded = History::load(&path, DEFAULT_LIMIT);
        assert_eq!(loaded.entries(), history.entries());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn load_of_missing_or_corrupt_file_is_empty() {
        let path = temp_file("corrupt.json");
        let _ = fs::remove_file(&path);
        assert!(History::load(&path, DEFAULT_LIMIT).is_empty());
        fs::write(&path, "not json").unwrap();
        assert!(History::load(&path, DEFAULT_LIMIT).is_empty());
        let _ = fs::remove_file(&path);
    }

    #[test]
    fn load_applies_limit() {
        let path = temp_file("overlimit.json");
        let mut history = History::default();
        for i in 0..10 {
            history.record(&format!("https://e{i}.example"), "t", i);
        }
        history.save(&path).unwrap();
        let loaded = History::load(&path, 4);
        assert_eq!(loaded.len(), 4);
        assert_eq!(loaded.entries()[0].url, "https://e6.example");
        let _ = fs::remove_file(&path);
    }
}
