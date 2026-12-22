//! Engine-independent logic for Rondone.
//!
//! This crate holds everything that does not depend on a window, a webview or an
//! operating system API: URL resolution, the search engines, persisted settings
//! and the browsing history. It is kept free of platform crates so it can be
//! unit tested everywhere and reused by alternative engine backends.

pub mod history;
pub mod paths;
pub mod search;
pub mod settings;

pub use history::{History, HistoryEntry};
pub use paths::config_dir;
pub use search::{display_label, resolve_input, search_url, SearchEngine};
pub use settings::Settings;
