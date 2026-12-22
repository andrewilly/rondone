//! User-Agent override for the page webviews.
//!
//! On macOS, `WKWebView` sends
//! `Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko)`
//! — without the `Version/<n> Safari/605.1.15` tokens. Sites that sniff the
//! browser user agent (Google/Gmail in particular) then answer "this version of
//! the browser is no longer supported". We send the user agent of the Safari
//! installed on the machine instead, which is the same WebKit engine.
//!
//! `RONDONE_USER_AGENT` overrides the value (diagnostics and tests).

use std::sync::OnceLock;

/// The user agent to apply to page webviews, or `None` to keep the platform
/// default (Windows WebView2 and Linux WebKitGTK already send recognised UAs).
pub fn user_agent() -> Option<String> {
    static USER_AGENT: OnceLock<Option<String>> = OnceLock::new();
    USER_AGENT
        .get_or_init(|| {
            let custom = std::env::var("RONDONE_USER_AGENT").ok();
            build(custom.as_deref())
        })
        .clone()
}

fn build(override_ua: Option<&str>) -> Option<String> {
    if let Some(custom) = override_ua.map(str::trim).filter(|value| !value.is_empty()) {
        return Some(custom.to_string());
    }
    platform_user_agent()
}

#[cfg(target_os = "macos")]
fn platform_user_agent() -> Option<String> {
    let version = safari_version()
        .or_else(macos_major_version)
        .unwrap_or_else(|| "26.0".to_string());
    safari_user_agent(&version)
}

#[cfg(not(target_os = "macos"))]
fn platform_user_agent() -> Option<String> {
    None
}

/// Build the Safari user agent for the given version.
#[cfg(any(target_os = "macos", test))]
fn safari_user_agent(version: &str) -> Option<String> {
    let version = version.trim();
    if !is_valid_version(version) {
        return None;
    }
    Some(format!(
        "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/{version} Safari/605.1.15"
    ))
}

#[cfg(any(target_os = "macos", test))]
fn is_valid_version(version: &str) -> bool {
    !version.is_empty()
        && version.len() <= 18
        && version.chars().all(|c| c.is_ascii_digit() || c == '.')
        && version
            .split('.')
            .all(|part| !part.is_empty() && part.len() <= 5)
}

/// Version of the Safari.app shipped with this macOS installation.
#[cfg(target_os = "macos")]
fn safari_version() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/defaults")
        .args([
            "read",
            "/Applications/Safari.app/Contents/Info",
            "CFBundleShortVersionString",
        ])
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let version = String::from_utf8(output.stdout).ok()?.trim().to_string();
    is_valid_version(&version).then_some(version)
}

/// Fallback: macOS major version (Apple aligns Safari numbers with macOS).
#[cfg(target_os = "macos")]
fn macos_major_version() -> Option<String> {
    let output = std::process::Command::new("/usr/bin/sw_vers")
        .arg("-productVersion")
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let text = String::from_utf8(output.stdout).ok()?;
    let major = text.trim().split('.').next()?;
    if !major.is_empty() && major.chars().all(|c| c.is_ascii_digit()) {
        Some(format!("{major}.0"))
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safari_user_agent_has_the_tokens_sites_check() {
        let ua = safari_user_agent("27.3").unwrap();
        assert_eq!(
            ua,
            "Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/605.1.15 (KHTML, like Gecko) Version/27.3 Safari/605.1.15"
        );
        assert!(ua.contains("Version/27.3"));
        assert!(ua.contains("Safari/605.1.15"));
    }

    #[test]
    fn invalid_versions_are_rejected() {
        assert_eq!(safari_user_agent(""), None);
        assert_eq!(safari_user_agent("abc"), None);
        assert_eq!(safari_user_agent("26..1"), None);
        assert_eq!(safari_user_agent("26.1; touch /tmp/x"), None);
        assert_eq!(safari_user_agent("123456.1"), None);
        assert_eq!(
            safari_user_agent(" 26.0 ")
                .as_deref()
                .map(|u| u.contains("Version/26.0")),
            Some(true)
        );
    }

    #[test]
    fn explicit_override_wins() {
        assert_eq!(
            build(Some("  CustomUA/1.0  ")).as_deref(),
            Some("CustomUA/1.0")
        );
        assert_eq!(build(Some("   ")), platform_user_agent());
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn macos_always_yields_a_safari_like_agent() {
        let ua = build(None).expect("macOS must produce a Safari-like user agent");
        assert!(ua.starts_with("Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7)"));
        assert!(ua.contains(" Version/"));
        assert!(ua.ends_with(" Safari/605.1.15"));
    }
}
