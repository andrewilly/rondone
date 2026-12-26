//! Engine-independent logic for Rondone.
//!
//! This crate holds everything that does not depend on a window, a webview or an
//! operating system API: URL resolution, the search engines, persisted settings
//! and the browsing history. It is kept free of platform crates so it can be
//! unit tested everywhere and reused by alternative engine backends.

pub mod bookmarks;
pub mod downloads;
pub mod fsutil;
pub mod history;
pub mod paths;
pub mod search;
pub mod session;
pub mod settings;
pub mod suggest;
pub mod vault;

pub use bookmarks::Bookmarks;
pub use downloads::{file_name_from_url, sanitize_filename, unique_path};
pub use history::{History, HistoryEntry};
pub use paths::{config_dir, downloads_dir};
pub use search::{display_label, resolve_input, search_url, SearchEngine};
pub use session::{Session, WindowPosition, WindowState};
pub use settings::Settings;
pub use suggest::{suggest, Suggestion};
pub use vault::Vault;
