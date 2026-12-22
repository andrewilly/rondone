//! Address bar resolution: turn whatever the user typed into a URL.

use serde::{Deserialize, Serialize};
use url::Url;

/// Search engines selectable from the address bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum SearchEngine {
    #[serde(rename = "duckduckgo")]
    DuckDuckGo,
    Google,
    Bing,
    Brave,
    Startpage,
}

impl SearchEngine {
    pub const ALL: [SearchEngine; 5] = [
        SearchEngine::DuckDuckGo,
        SearchEngine::Google,
        SearchEngine::Bing,
        SearchEngine::Brave,
        SearchEngine::Startpage,
    ];

    /// Stable identifier used in `settings.json`.
    pub fn id(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "duckduckgo",
            SearchEngine::Google => "google",
            SearchEngine::Bing => "bing",
            SearchEngine::Brave => "brave",
            SearchEngine::Startpage => "startpage",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "DuckDuckGo",
            SearchEngine::Google => "Google",
            SearchEngine::Bing => "Bing",
            SearchEngine::Brave => "Brave",
            SearchEngine::Startpage => "Startpage",
        }
    }

    /// Search URL template; `%s` is replaced by the percent-encoded query.
    pub fn template(self) -> &'static str {
        match self {
            SearchEngine::DuckDuckGo => "https://duckduckgo.com/?q=%s",
            SearchEngine::Google => "https://www.google.com/search?q=%s",
            SearchEngine::Bing => "https://www.bing.com/search?q=%s",
            SearchEngine::Brave => "https://search.brave.com/search?q=%s",
            SearchEngine::Startpage => "https://www.startpage.com/sp/search?query=%s",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let id = id.trim().to_ascii_lowercase();
        Self::ALL.into_iter().find(|engine| engine.id() == id)
    }
}

/// Percent-encode a query (RFC 3986 unreserved set kept, spaces as `%20`) and
/// inject it into the engine template.
pub fn search_url(engine: SearchEngine, query: &str) -> String {
    let encoded = encode_query(query.trim());
    engine.template().replace("%s", &encoded)
}

fn encode_query(input: &str) -> String {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    let mut out = String::with_capacity(input.len());
    for &byte in input.as_bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'.' | b'_' | b'~') {
            out.push(byte as char);
        } else {
            out.push('%');
            out.push(HEX[(byte >> 4) as usize] as char);
            out.push(HEX[(byte & 0x0f) as usize] as char);
        }
    }
    out
}

/// Resolve raw address bar input into a navigable URL.
///
/// Returns `None` only for blank input. Everything else becomes an explicit
/// URL (when it already has an allowed scheme), an `https://` URL (when it
/// looks like a host name), or a search query.
pub fn resolve_input(input: &str, engine: SearchEngine) -> Option<String> {
    let text = input.trim();
    if text.is_empty() {
        return None;
    }

    if let Some(scheme) = scheme_of(text) {
        if matches!(scheme.as_str(), "http" | "https" | "file" | "about") {
            return Some(text.to_string());
        }
    }

    if text.chars().any(char::is_whitespace) {
        return Some(search_url(engine, text));
    }

    if is_local_host(text) {
        return Some(format!("http://{text}"));
    }

    if looks_like_domain(text) {
        let candidate = format!("https://{text}");
        if Url::parse(&candidate).is_ok() {
            return Some(candidate);
        }
    }

    Some(search_url(engine, text))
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

fn is_local_host(text: &str) -> bool {
    let host = text
        .split(['/', '?', '#'])
        .next()
        .unwrap_or(text)
        .to_ascii_lowercase();
    host == "localhost"
        || host.starts_with("localhost:")
        || host.starts_with("127.")
        || host == "0.0.0.0"
        || host.starts_with("0.0.0.0:")
        || host == "[::1]"
        || host.starts_with("[::1]:")
}

fn looks_like_domain(text: &str) -> bool {
    let host = text.split(['/', '?', '#']).next().unwrap_or(text);
    if host.is_empty() || host.starts_with('.') || host.ends_with('.') || !host.contains('.') {
        return false;
    }
    if host.chars().any(|c| c.is_whitespace() || c == '@') {
        return false;
    }
    // "3.14" is a decimal number, not a host name.
    if host.chars().all(|c| c.is_ascii_digit() || c == '.') {
        return is_ipv4(host);
    }
    true
}

fn is_ipv4(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            !part.is_empty()
                && part.len() <= 3
                && part.parse::<u16>().is_ok_and(|octet| octet <= 255)
        })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DDG: SearchEngine = SearchEngine::DuckDuckGo;

    #[test]
    fn blank_input_is_none() {
        assert_eq!(resolve_input("", DDG), None);
        assert_eq!(resolve_input("   \t\n", DDG), None);
    }

    #[test]
    fn explicit_urls_pass_through() {
        assert_eq!(
            resolve_input("https://example.com/a?b=1", DDG).as_deref(),
            Some("https://example.com/a?b=1")
        );
        assert_eq!(
            resolve_input("  http://example.com  ", DDG).as_deref(),
            Some("http://example.com")
        );
        assert_eq!(
            resolve_input("HTTPS://example.com", DDG).as_deref(),
            Some("HTTPS://example.com")
        );
        assert_eq!(
            resolve_input("file:///tmp/index.html", DDG).as_deref(),
            Some("file:///tmp/index.html")
        );
        assert_eq!(
            resolve_input("about:blank", DDG).as_deref(),
            Some("about:blank")
        );
    }

    #[test]
    fn bare_domains_get_https() {
        assert_eq!(
            resolve_input("example.com", DDG).as_deref(),
            Some("https://example.com")
        );
        assert_eq!(
            resolve_input("example.com/path?q=1#top", DDG).as_deref(),
            Some("https://example.com/path?q=1#top")
        );
        assert_eq!(
            resolve_input("sub.domain.co.uk", DDG).as_deref(),
            Some("https://sub.domain.co.uk")
        );
    }

    #[test]
    fn localhost_and_loopback_get_http() {
        assert_eq!(
            resolve_input("localhost:3000", DDG).as_deref(),
            Some("http://localhost:3000")
        );
        assert_eq!(
            resolve_input("localhost", DDG).as_deref(),
            Some("http://localhost")
        );
        assert_eq!(
            resolve_input("127.0.0.1:8080/app", DDG).as_deref(),
            Some("http://127.0.0.1:8080/app")
        );
        assert_eq!(
            resolve_input("[::1]:5173", DDG).as_deref(),
            Some("http://[::1]:5173")
        );
    }

    #[test]
    fn ipv4_addresses_are_hosts_but_decimals_are_not() {
        assert_eq!(
            resolve_input("192.168.1.10", DDG).as_deref(),
            Some("https://192.168.1.10")
        );
        assert_eq!(
            resolve_input("3.14", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=3.14")
        );
    }

    #[test]
    fn words_become_search_queries() {
        assert_eq!(
            resolve_input("rust programming", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=rust%20programming")
        );
        assert_eq!(
            resolve_input("rondone", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=rondone")
        );
    }

    #[test]
    fn queries_are_percent_encoded() {
        assert_eq!(
            resolve_input("caffè & cornetto", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=caff%C3%A8%20%26%20cornetto")
        );
    }

    #[test]
    fn engine_templates_are_used() {
        assert_eq!(
            search_url(SearchEngine::Google, "a b"),
            "https://www.google.com/search?q=a%20b"
        );
        assert_eq!(
            search_url(SearchEngine::Brave, "x"),
            "https://search.brave.com/search?q=x"
        );
        assert_eq!(
            search_url(SearchEngine::Startpage, "x"),
            "https://www.startpage.com/sp/search?query=x"
        );
    }

    #[test]
    fn engine_ids_round_trip() {
        for engine in SearchEngine::ALL {
            assert_eq!(SearchEngine::from_id(engine.id()), Some(engine));
        }
        assert_eq!(SearchEngine::from_id("nope"), None);
        assert_eq!(
            SearchEngine::from_id(" Google "),
            Some(SearchEngine::Google)
        );
    }

    #[test]
    fn unknown_schemes_become_searches() {
        assert_eq!(
            resolve_input("mailto:ada@example.com", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=mailto%3Aada%40example.com")
        );
        assert_eq!(
            resolve_input("javascript:alert(1)", DDG).as_deref(),
            Some("https://duckduckgo.com/?q=javascript%3Aalert%281%29")
        );
    }
}

/// Short human label for a URL: the host without scheme, used as the tab title
/// fallback while a page has no `<title>` yet.
///
/// `about:blank` and empty URLs map to "New Tab".
pub fn display_label(url: &str) -> String {
    if url.is_empty() || url == "about:blank" {
        return "New Tab".to_string();
    }
    let rest = url.split_once("://").map(|(_, rest)| rest).unwrap_or(url);
    let host = rest.split(['/', '?', '#']).next().unwrap_or(rest);
    if host.is_empty() {
        url.to_string()
    } else {
        host.to_string()
    }
}

#[cfg(test)]
mod label_tests {
    use super::display_label;

    #[test]
    fn blank_and_empty_urls_are_new_tab() {
        assert_eq!(display_label(""), "New Tab");
        assert_eq!(display_label("about:blank"), "New Tab");
    }

    #[test]
    fn host_is_extracted_without_scheme_or_path() {
        assert_eq!(display_label("https://example.com/path?q=1"), "example.com");
        assert_eq!(display_label("http://127.0.0.1:8765/"), "127.0.0.1:8765");
        assert_eq!(
            display_label("https://sub.domain.co.uk"),
            "sub.domain.co.uk"
        );
    }

    #[test]
    fn file_urls_without_a_host_fall_back_to_the_url() {
        assert_eq!(
            display_label("file:///tmp/index.html"),
            "file:///tmp/index.html"
        );
    }
}
