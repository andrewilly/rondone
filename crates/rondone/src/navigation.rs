//! Navigation policy shared by every page webview.
//!
//! The page webviews only ever show web content. Links that target another
//! application (`mailto:`, `tel:`, `sms:`) are handed to the operating system
//! instead of being loaded as a document, and everything else the engine does
//! not understand is refused before it can replace the current page.

/// Longest external URL handed to the operating system.
const MAX_EXTERNAL_URL: usize = 2048;

/// What the shell should do with a navigation URL.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum NavigationDecision {
    /// Let the webview navigate.
    Allow,
    /// Refuse the navigation.
    Block,
    /// Refuse the navigation and hand the URL to the OS handler.
    OpenExternal(String),
}

/// Classify a navigation URL.
///
/// Web schemes the engine can render are allowed, as are relative URLs and
/// fragment navigations. Hand-off schemes are limited to the small set of
/// plain messaging/telephony URIs; anything else (custom application schemes,
/// `intent:`, `ftp:`, …) is refused.
pub fn navigation_decision(url: &str) -> NavigationDecision {
    let trimmed = url.trim();
    if trimmed.is_empty() {
        return NavigationDecision::Allow;
    }
    match scheme_of(trimmed) {
        None => NavigationDecision::Allow,
        Some(scheme) => match scheme.as_str() {
            "http" | "https" | "file" | "about" | "data" | "blob" | "javascript" => {
                NavigationDecision::Allow
            }
            "mailto" | "tel" | "sms" => {
                if trimmed.len() <= MAX_EXTERNAL_URL && !trimmed.chars().any(|c| c.is_control()) {
                    NavigationDecision::OpenExternal(trimmed.to_string())
                } else {
                    NavigationDecision::Block
                }
            }
            _ => NavigationDecision::Block,
        },
    }
}

/// Whether a URL coming from a page (a new-window request) may open in a tab.
pub fn should_open_in_tab(url: &str) -> bool {
    let lower = url.trim().to_ascii_lowercase();
    lower.starts_with("http://") || lower.starts_with("https://") || lower.starts_with("file://")
}

/// Hand a validated external URL to the operating system's default handler.
pub fn open_external(url: &str) -> Result<(), String> {
    match navigation_decision(url) {
        NavigationDecision::OpenExternal(url) => open_with_os(&url),
        _ => Err("unsupported external url".to_string()),
    }
}

fn open_with_os(url: &str) -> Result<(), String> {
    let mut command = if cfg!(target_os = "macos") {
        std::process::Command::new("open")
    } else if cfg!(windows) {
        // explorer.exe resolves URI schemes through the shell without parsing
        // the URL as a command line (no `cmd /C` quoting pitfalls).
        std::process::Command::new("explorer")
    } else {
        std::process::Command::new("xdg-open")
    };
    command
        .arg(url)
        .spawn()
        .map(|_| ())
        .map_err(|err| format!("cannot open {url}: {err}"))
}

fn scheme_of(text: &str) -> Option<String> {
    let idx = text.find(':')?;
    if idx == 0 {
        return None;
    }
    let scheme = &text[..idx];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic() {
        return None;
    }
    if !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')) {
        return None;
    }
    Some(scheme.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn web_schemes_are_allowed() {
        for url in [
            "https://example.com",
            "http://127.0.0.1:8765/",
            "FILE:///tmp/index.html",
            "about:blank",
            "data:text/html,<b>x</b>",
            "blob:https://example.com/1234",
            "javascript:void(0)",
        ] {
            assert!(
                matches!(navigation_decision(url), NavigationDecision::Allow),
                "{url} should be allowed, got {:?}",
                navigation_decision(url)
            );
        }
    }

    #[test]
    fn external_schemes_are_handed_off() {
        assert_eq!(
            navigation_decision("mailto:ada@example.com"),
            NavigationDecision::OpenExternal("mailto:ada@example.com".into())
        );
        assert_eq!(
            navigation_decision("  tel:+39 123 "),
            NavigationDecision::OpenExternal("tel:+39 123".into())
        );
        assert_eq!(
            navigation_decision("sms:123"),
            NavigationDecision::OpenExternal("sms:123".into())
        );
    }

    #[test]
    fn control_characters_and_long_urls_are_blocked() {
        assert_eq!(
            navigation_decision("mailto:a@b.example\n--flag"),
            NavigationDecision::Block
        );
        let long = format!("mailto:{}@example.com", "a".repeat(MAX_EXTERNAL_URL));
        assert_eq!(navigation_decision(&long), NavigationDecision::Block);
    }

    #[test]
    fn unknown_schemes_and_relative_urls() {
        assert_eq!(
            navigation_decision("magnet:?xt=urn:btih:abc"),
            NavigationDecision::Block
        );
        assert_eq!(
            navigation_decision("intent://scan/#Intent;scheme=zxing;end"),
            NavigationDecision::Block
        );
        assert_eq!(
            navigation_decision("ftp://example.com/x"),
            NavigationDecision::Block
        );
        assert_eq!(
            navigation_decision("vbscript:msgbox(1)"),
            NavigationDecision::Block
        );
        assert_eq!(
            navigation_decision("/relative/path"),
            NavigationDecision::Allow
        );
        assert_eq!(navigation_decision("#fragment"), NavigationDecision::Allow);
        assert_eq!(navigation_decision(""), NavigationDecision::Allow);
    }

    #[test]
    fn only_web_urls_open_in_tabs() {
        assert!(should_open_in_tab("https://example.com"));
        assert!(should_open_in_tab("http://localhost:3000"));
        assert!(should_open_in_tab("file:///tmp/x.html"));
        assert!(!should_open_in_tab("about:blank"));
        assert!(!should_open_in_tab("javascript:alert(1)"));
        assert!(!should_open_in_tab("mailto:a@b.example"));
        assert!(!should_open_in_tab(""));
    }

    #[test]
    fn open_external_refuses_non_external_urls() {
        assert!(open_external("https://example.com").is_err());
        assert!(open_external("file:///tmp/x").is_err());
        assert!(open_external("mailto:a@b.example\n--flag").is_err());
    }
}
