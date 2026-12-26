//! Address bar suggestions from the browsing history and the bookmarks.
//!
//! Pure logic: the shell feeds the current stores and renders whatever list
//! comes back. Results are ranked by how directly they match what was typed
//! (host prefix beats title prefix beats plain substring), recency breaks ties,
//! and every URL appears at most once.

use std::collections::HashSet;

use serde::Serialize;

use crate::bookmarks::Bookmarks;
use crate::history::History;

/// Upper bound on the suggestions handed to the chrome for one query.
pub const MAX_SUGGESTIONS: usize = 8;

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Suggestion {
    pub url: String,
    pub title: String,
}

/// Rank history and bookmark entries matching `query`.
///
/// Returns an empty list for a blank query. `limit` caps the output.
pub fn suggest(
    query: &str,
    history: &History,
    bookmarks: &Bookmarks,
    limit: usize,
) -> Vec<Suggestion> {
    let query = query.trim().to_lowercase();
    if query.is_empty() || limit == 0 {
        return Vec::new();
    }

    // (score, order, suggestion): higher score wins, lower order wins ties.
    let mut candidates: Vec<(u8, usize, Suggestion)> = Vec::new();

    for (i, entry) in history.entries().iter().rev().enumerate() {
        if let Some(score) = match_score(&query, &entry.url, &entry.title) {
            candidates.push((
                score,
                i,
                Suggestion {
                    url: entry.url.clone(),
                    title: entry.title.clone(),
                },
            ));
        }
    }
    let history_len = history.entries().len();
    for (i, bookmark) in bookmarks.entries().iter().rev().enumerate() {
        if let Some(score) = match_score(&query, &bookmark.url, &bookmark.title) {
            candidates.push((
                score,
                history_len + i,
                Suggestion {
                    url: bookmark.url.clone(),
                    title: bookmark.title.clone(),
                },
            ));
        }
    }

    candidates.sort_by(|a, b| b.0.cmp(&a.0).then(a.1.cmp(&b.1)));

    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (_, _, suggestion) in candidates {
        if seen.insert(suggestion.url.clone()) {
            out.push(suggestion);
            if out.len() >= limit {
                break;
            }
        }
    }
    out
}

fn match_score(query: &str, url: &str, title: &str) -> Option<u8> {
    let url_lower = url.to_lowercase();
    let title_lower = title.to_lowercase();
    let host = url_lower
        .split_once("://")
        .map(|(_, rest)| rest)
        .unwrap_or(&url_lower);
    let host = host.split(['/', '?', '#']).next().unwrap_or(host);

    if host == query {
        return Some(6);
    }
    if host.starts_with(query) {
        return Some(5);
    }
    if title_lower.starts_with(query) {
        return Some(4);
    }
    if title_lower
        .split_whitespace()
        .any(|word| word.starts_with(query))
    {
        return Some(3);
    }
    if title_lower.contains(query) {
        return Some(2);
    }
    if url_lower.contains(query) {
        return Some(1);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures() -> (History, Bookmarks) {
        let mut history = History::default();
        history.record(
            "https://github.com/rust-lang/rust",
            "GitHub - rust-lang/rust",
            1,
        );
        history.record("https://gmail.com/", "Inbox - Gmail", 2);
        history.record("https://docs.rs/wry", "wry - Rust", 3);
        let mut bookmarks = Bookmarks::default();
        bookmarks.toggle("https://github.com/andrewilly/rondone", "Rondone on GitHub");
        bookmarks.toggle("https://example.com/", "Example");
        (history, bookmarks)
    }

    #[test]
    fn blank_query_has_no_suggestions() {
        let (history, bookmarks) = fixtures();
        assert!(suggest("", &history, &bookmarks, MAX_SUGGESTIONS).is_empty());
        assert!(suggest("   ", &history, &bookmarks, MAX_SUGGESTIONS).is_empty());
        assert!(suggest("git", &history, &bookmarks, 0).is_empty());
    }

    #[test]
    fn host_prefix_ranks_first() {
        let (history, bookmarks) = fixtures();
        let list = suggest("g", &history, &bookmarks, MAX_SUGGESTIONS);
        // gmail.com (host prefix, history) before github.com and before title-only matches
        assert_eq!(list[0].url, "https://gmail.com/");
        let urls: Vec<&str> = list.iter().map(|s| s.url.as_str()).collect();
        assert!(urls.contains(&"https://github.com/rust-lang/rust"));
        assert!(urls.contains(&"https://github.com/andrewilly/rondone"));
    }

    #[test]
    fn exact_host_wins_and_duplicates_collapse() {
        let (history, bookmarks) = fixtures();
        let list = suggest("github.com", &history, &bookmarks, MAX_SUGGESTIONS);
        assert_eq!(list.len(), 2);
        assert_eq!(list[0].url, "https://github.com/rust-lang/rust");
        assert_eq!(list[1].url, "https://github.com/andrewilly/rondone");
    }

    #[test]
    fn title_and_path_matches_are_found() {
        let (history, bookmarks) = fixtures();
        let by_title = suggest("inbox", &history, &bookmarks, MAX_SUGGESTIONS);
        assert_eq!(by_title.len(), 1);
        assert_eq!(by_title[0].url, "https://gmail.com/");
        let by_path = suggest("wry", &history, &bookmarks, MAX_SUGGESTIONS);
        assert_eq!(by_path[0].url, "https://docs.rs/wry");
        let by_word = suggest("rust", &history, &bookmarks, MAX_SUGGESTIONS);
        let urls: Vec<&str> = by_word.iter().map(|s| s.url.as_str()).collect();
        assert!(urls.contains(&"https://github.com/rust-lang/rust"));
        assert!(urls.contains(&"https://docs.rs/wry"));
    }

    #[test]
    fn limit_is_respected_and_case_is_ignored() {
        let (history, bookmarks) = fixtures();
        let all = suggest("G", &history, &bookmarks, MAX_SUGGESTIONS);
        assert!(all.len() >= 3);
        let limited = suggest("g", &history, &bookmarks, 1);
        assert_eq!(limited.len(), 1);
        assert_eq!(limited[0].url, "https://gmail.com/");
    }

    #[test]
    fn recent_history_breaks_ties() {
        let mut history = History::default();
        history.record("https://alpha.example/a", "Same", 1);
        history.record("https://alpha.example/b", "Same", 2);
        let bookmarks = Bookmarks::default();
        let list = suggest("alpha", &history, &bookmarks, MAX_SUGGESTIONS);
        assert_eq!(list[0].url, "https://alpha.example/b");
        assert_eq!(list[1].url, "https://alpha.example/a");
    }
}
