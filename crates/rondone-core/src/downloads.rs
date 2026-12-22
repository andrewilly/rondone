//! Download destination helpers.
//!
//! Everything here is pure logic so the security-relevant parts (file name
//! sanitising, staying inside the downloads directory) are unit tested.

use std::path::{Path, PathBuf};

/// Convert a suggested file name into a safe single path component.
///
/// Directory separators are dropped (so `../x` can never escape the downloads
/// directory), control characters removed, and the result is bounded in length.
pub fn sanitize_filename(suggested: &str) -> String {
    let base = suggested.rsplit(['/', '\\']).next().unwrap_or("");
    let cleaned: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\')
        .collect();
    let trimmed = cleaned.trim().trim_matches('.');
    if trimmed.is_empty() {
        return "download".to_string();
    }
    let bounded: String = trimmed.chars().take(180).collect();
    // A trailing dot or space is invalid on Windows.
    let bounded = bounded.trim_end_matches(['.', ' ']);
    if bounded.is_empty() {
        "download".to_string()
    } else {
        bounded.to_string()
    }
}

/// Derive a file name from a URL path when the engine did not suggest one.
pub fn file_name_from_url(url: &str) -> String {
    let without_query = url.split(['?', '#']).next().unwrap_or(url);
    let path = match without_query.split_once("://") {
        Some((_, rest)) => rest.split_once('/').map(|(_, path)| path).unwrap_or(""),
        None => without_query,
    };
    let last = path.trim_end_matches('/').rsplit('/').next().unwrap_or("");
    if last.is_empty() {
        return "download".to_string();
    }
    sanitize_filename(last)
}

/// Pick a path inside `dir` that does not collide with an existing file,
/// appending ` (n)` before the extension when needed.
pub fn unique_path(dir: &Path, name: &str, exists: impl Fn(&Path) -> bool) -> PathBuf {
    let candidate = dir.join(name);
    if !exists(&candidate) {
        return candidate;
    }
    let (stem, ext) = split_extension(name);
    let mut counter: u32 = 1;
    loop {
        let candidate = dir.join(format!("{stem} ({counter}){ext}"));
        if !exists(&candidate) {
            return candidate;
        }
        counter = counter.saturating_add(1);
    }
}

fn split_extension(name: &str) -> (&str, &str) {
    match name.rfind('.') {
        Some(index) if index > 0 => (&name[..index], &name[index..]),
        _ => (name, ""),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    fn fake_fs(names: &[&str]) -> impl Fn(&Path) -> bool {
        let existing: HashSet<String> = names.iter().map(|name| name.to_string()).collect();
        move |path: &Path| {
            path.file_name()
                .map(|name| existing.contains(name.to_string_lossy().as_ref()))
                .unwrap_or(false)
        }
    }

    #[test]
    fn sanitize_keeps_plain_names() {
        assert_eq!(sanitize_filename("report.pdf"), "report.pdf");
        assert_eq!(sanitize_filename("my file (1).zip"), "my file (1).zip");
    }

    #[test]
    fn sanitize_strips_directories_and_traversal() {
        assert_eq!(sanitize_filename("../../etc/passwd"), "passwd");
        assert_eq!(
            sanitize_filename("C:\\Windows\\system32\\evil.dll"),
            "evil.dll"
        );
        assert_eq!(sanitize_filename("a/b/c"), "c");
    }

    #[test]
    fn sanitize_handles_empty_and_degenerate_names() {
        assert_eq!(sanitize_filename(""), "download");
        assert_eq!(sanitize_filename("   "), "download");
        assert_eq!(sanitize_filename(".."), "download");
        assert_eq!(sanitize_filename("."), "download");
        assert_eq!(sanitize_filename("name\u{0000}\n.txt"), "name.txt");
    }

    #[test]
    fn sanitize_bounds_length() {
        let long = "a".repeat(500);
        assert_eq!(sanitize_filename(&long).len(), 180);
        let with_ext = format!("{}.tar.gz", "b".repeat(300));
        let safe = sanitize_filename(&with_ext);
        assert!(safe.len() <= 180);
    }

    #[test]
    fn sanitize_rejects_trailing_dots_and_spaces() {
        assert_eq!(sanitize_filename("name..."), "name");
        assert_eq!(sanitize_filename("name . "), "name");
    }

    #[test]
    fn file_name_from_url_uses_the_last_path_segment() {
        assert_eq!(
            file_name_from_url("https://example.com/files/report.pdf"),
            "report.pdf"
        );
        assert_eq!(
            file_name_from_url("https://example.com/report.pdf?token=1#page=2"),
            "report.pdf"
        );
        assert_eq!(file_name_from_url("https://example.com/"), "download");
        assert_eq!(file_name_from_url("https://example.com"), "download");
        assert_eq!(file_name_from_url("https://example.com/a/../evil"), "evil");
    }

    #[test]
    fn unique_path_returns_the_plain_name_when_free() {
        let dir = Path::new("/downloads");
        let path = unique_path(dir, "report.pdf", fake_fs(&[]));
        assert_eq!(path, dir.join("report.pdf"));
    }

    #[test]
    fn unique_path_appends_counter_before_extension() {
        let dir = Path::new("/downloads");
        let path = unique_path(
            dir,
            "report.pdf",
            fake_fs(&["report.pdf", "report (1).pdf"]),
        );
        assert_eq!(path, dir.join("report (2).pdf"));
    }

    #[test]
    fn unique_path_handles_names_without_extension() {
        let dir = Path::new("/downloads");
        let path = unique_path(dir, "README", fake_fs(&["README"]));
        assert_eq!(path, dir.join("README (1)"));
    }

    #[test]
    fn unique_path_never_leaves_the_directory() {
        let dir = Path::new("/downloads");
        let name = sanitize_filename("../../secret.txt");
        let path = unique_path(dir, &name, fake_fs(&[]));
        assert_eq!(path, dir.join("secret.txt"));
        assert_eq!(path.parent(), Some(dir));
    }
}
