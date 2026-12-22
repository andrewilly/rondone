//! Scripted end-to-end smoke test used by `--smoke` and CI.
//!
//! [`Smoke`] is a pure state machine: the event loop feeds it probe results and
//! ticks and executes the returned [`Action`]s on the real webviews. Keeping the
//! sequencing free of handles makes it unit-testable, while the shell part
//! stays a thin dispatcher.
//!
//! Flow: initial page load -> probe chrome (address, back state, tab count) and
//! the page viewport -> click the "new tab" button -> expect two tabs -> click
//! the close button of the active tab -> expect the first tab back.

use std::time::{Duration, Instant};

/// Reads the chrome toolbar state and the number of rendered tabs.
pub const CHROME_PROBE_JS: &str = "(document.getElementById('address').value || '') + '|' + (document.getElementById('back').disabled ? 'back=off' : 'back=on') + '|' + document.querySelectorAll('[data-tab]').length";
/// Reads the CSS viewport of the page webview.
pub const CONTENT_PROBE_JS: &str = "window.innerWidth + 'x' + window.innerHeight";
pub const CLICK_NEW_TAB_JS: &str = "document.getElementById('new-tab').click()";
pub const CLICK_CLOSE_ACTIVE_TAB_JS: &str =
    "(function(){ var b = document.querySelector('.tab.active .close'); if (b) { b.click(); } })()";

/// Grace period after the first load so the page title event can arrive.
pub const TICK_AFTER_LOAD: Duration = Duration::from_millis(300);
/// Time allowed for a chrome button click to travel through IPC and re-render.
pub const TICK_AFTER_CLICK: Duration = Duration::from_millis(600);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    AwaitLoad,
    AwaitMainTick,
    AwaitMainProbes,
    AwaitNewTabTick,
    AwaitNewTabProbe,
    AwaitCloseTick,
    AwaitCloseProbe,
    Done,
}

/// What the shell has to execute next.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    None,
    /// Evaluate [`CHROME_PROBE_JS`] on the chrome and [`CONTENT_PROBE_JS`] on
    /// the active tab.
    ProbeMain,
    /// Evaluate [`CHROME_PROBE_JS`] on the chrome.
    ProbeChrome,
    /// Click the "new tab" button in the chrome.
    ClickNewTab,
    /// Click the close button of the active tab in the chrome.
    ClickCloseActiveTab,
    /// End the run with either a report or a failure reason.
    Finished(Result<Report, String>),
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub url: String,
    pub content: String,
    pub elapsed_ms: u128,
}

pub struct Smoke {
    started: Instant,
    timeout: Duration,
    step: Step,
    loaded_url: String,
    expected_address: String,
    chrome_probe: Option<String>,
    content_probe: Option<String>,
}

impl Smoke {
    pub fn new(started: Instant, timeout: Duration) -> Self {
        Self {
            started,
            timeout,
            step: Step::AwaitLoad,
            loaded_url: String::new(),
            expected_address: String::new(),
            chrome_probe: None,
            content_probe: None,
        }
    }

    #[cfg(test)]
    pub fn is_finished(&self) -> bool {
        self.step == Step::Done
    }

    /// Feed a page-load-finished event. Returns `true` for the initial load the
    /// run is waiting for (the shell then schedules a tick).
    pub fn on_load_finished(&mut self, url: &str) -> bool {
        if self.step != Step::AwaitLoad {
            return false;
        }
        self.loaded_url = url.to_string();
        self.expected_address = pretty_address(url);
        self.step = Step::AwaitMainTick;
        true
    }

    pub fn on_tick(&mut self) -> Action {
        match self.step {
            Step::AwaitMainTick => {
                self.step = Step::AwaitMainProbes;
                Action::ProbeMain
            }
            Step::AwaitNewTabTick => {
                self.step = Step::AwaitNewTabProbe;
                Action::ProbeChrome
            }
            Step::AwaitCloseTick => {
                self.step = Step::AwaitCloseProbe;
                Action::ProbeChrome
            }
            _ => Action::None,
        }
    }

    pub fn on_chrome_probe(&mut self, raw: &str) -> Action {
        match self.step {
            Step::AwaitMainProbes => {
                self.chrome_probe = Some(raw.to_string());
                self.try_complete_main()
            }
            Step::AwaitNewTabProbe => {
                let probe = parse_chrome_probe(raw);
                if probe.tabs != 2 {
                    return self.fail(format!("expected 2 tabs after new tab, got {}", probe.tabs));
                }
                if !probe.address.is_empty() {
                    return self.fail(format!(
                        "new tab should show an empty address, got {:?}",
                        probe.address
                    ));
                }
                if probe.can_back {
                    return self.fail("new tab should not allow going back".to_string());
                }
                self.step = Step::AwaitCloseTick;
                Action::ClickCloseActiveTab
            }
            Step::AwaitCloseProbe => {
                let probe = parse_chrome_probe(raw);
                if probe.tabs != 1 {
                    return self.fail(format!("expected 1 tab after closing, got {}", probe.tabs));
                }
                if probe.address != self.expected_address {
                    return self.fail(format!(
                        "address after closing tab: expected {:?}, got {:?}",
                        self.expected_address, probe.address
                    ));
                }
                self.finish_ok()
            }
            _ => Action::None,
        }
    }

    pub fn on_content_probe(&mut self, raw: &str) -> Action {
        if self.step != Step::AwaitMainProbes {
            return Action::None;
        }
        self.content_probe = Some(unquote(raw));
        self.try_complete_main()
    }

    pub fn on_timeout(&mut self) -> Option<Result<Report, String>> {
        if self.step == Step::Done {
            return None;
        }
        self.step = Step::Done;
        Some(Err(format!(
            "timeout after {} ms",
            self.timeout.as_millis()
        )))
    }

    fn try_complete_main(&mut self) -> Action {
        let Some(chrome_probe) = self.chrome_probe.clone() else {
            return Action::None;
        };
        if self.content_probe.is_none() {
            return Action::None;
        }

        let probe = parse_chrome_probe(&chrome_probe);
        if probe.address != self.expected_address {
            return self.fail(format!(
                "state-sync: expected address {:?}, got {:?}",
                self.expected_address, probe.address
            ));
        }
        if probe.tabs != 1 {
            return self.fail(format!("expected 1 tab after load, got {}", probe.tabs));
        }
        if probe.can_back {
            return self.fail("back button should be disabled after the first load".to_string());
        }
        self.step = Step::AwaitNewTabTick;
        Action::ClickNewTab
    }

    fn finish_ok(&mut self) -> Action {
        self.step = Step::Done;
        Action::Finished(Ok(Report {
            url: self.loaded_url.clone(),
            content: self.content_probe.clone().unwrap_or_default(),
            elapsed_ms: self.started.elapsed().as_millis(),
        }))
    }

    fn fail(&mut self, reason: String) -> Action {
        self.step = Step::Done;
        Action::Finished(Err(reason))
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct ChromeProbe {
    address: String,
    can_back: bool,
    tabs: usize,
}

fn parse_chrome_probe(raw: &str) -> ChromeProbe {
    let decoded = unquote(raw);
    let mut parts = decoded.split('|');
    let address = parts.next().unwrap_or("").to_string();
    let can_back = parts.next().unwrap_or("") == "back=on";
    let tabs = parts
        .next()
        .and_then(|count| count.trim().parse::<usize>().ok())
        .unwrap_or(0);
    ChromeProbe {
        address,
        can_back,
        tabs,
    }
}

/// Mirror of the chrome's `prettyUrl`: scheme and trailing slash are hidden.
pub fn pretty_address(url: &str) -> String {
    if url.is_empty() || url == "about:blank" {
        return String::new();
    }
    url.trim_start_matches("https://")
        .trim_start_matches("http://")
        .trim_end_matches('/')
        .to_string()
}

/// `evaluate_script_with_callback` hands back the JSON encoding of the result;
/// the probe expressions always return plain strings.
pub fn unquote(value: &str) -> String {
    let trimmed = value.trim();
    if trimmed.starts_with('"') {
        if let Ok(decoded) = serde_json::from_str::<String>(trimmed) {
            return decoded;
        }
    }
    trimmed.to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MAIN_CHROME: &str = "\"127.0.0.1:8765|back=off|1\"";
    const MAIN_CONTENT: &str = "\"1200x637\"";

    fn started() -> Smoke {
        Smoke::new(Instant::now(), Duration::from_secs(20))
    }

    #[test]
    fn full_flow_succeeds() {
        let mut smoke = started();
        assert!(smoke.on_load_finished("http://127.0.0.1:8765/"));
        assert!(!smoke.on_load_finished("http://127.0.0.1:8765/other"));
        assert_eq!(smoke.on_tick(), Action::ProbeMain);

        assert_eq!(smoke.on_chrome_probe(MAIN_CHROME), Action::None);
        assert_eq!(smoke.on_content_probe(MAIN_CONTENT), Action::ClickNewTab);

        assert_eq!(smoke.on_tick(), Action::ProbeChrome);
        assert_eq!(
            smoke.on_chrome_probe("\"|back=off|2\""),
            Action::ClickCloseActiveTab
        );

        assert_eq!(smoke.on_tick(), Action::ProbeChrome);
        match smoke.on_chrome_probe(MAIN_CHROME) {
            Action::Finished(Ok(report)) => {
                assert_eq!(report.url, "http://127.0.0.1:8765/");
                assert_eq!(report.content, "1200x637");
            }
            other => panic!("expected success, got {other:?}"),
        }
        assert!(smoke.is_finished());
    }

    #[test]
    fn content_probe_may_arrive_before_chrome_probe() {
        let mut smoke = started();
        smoke.on_load_finished("http://127.0.0.1:8765/");
        assert_eq!(smoke.on_tick(), Action::ProbeMain);
        assert_eq!(smoke.on_content_probe(MAIN_CONTENT), Action::None);
        assert_eq!(smoke.on_chrome_probe(MAIN_CHROME), Action::ClickNewTab);
    }

    #[test]
    fn address_mismatch_fails() {
        let mut smoke = started();
        smoke.on_load_finished("http://127.0.0.1:8765/");
        smoke.on_tick();
        smoke.on_chrome_probe("\"wrong|back=off|1\"");
        match smoke.on_content_probe(MAIN_CONTENT) {
            Action::Finished(Err(reason)) => assert!(reason.contains("state-sync")),
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn missing_new_tab_fails() {
        let mut smoke = started();
        smoke.on_load_finished("http://127.0.0.1:8765/");
        smoke.on_tick();
        smoke.on_chrome_probe(MAIN_CHROME);
        smoke.on_content_probe(MAIN_CONTENT);
        smoke.on_tick();
        match smoke.on_chrome_probe(MAIN_CHROME) {
            Action::Finished(Err(reason)) => assert!(reason.contains("2 tabs")),
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn leaked_tab_fails() {
        let mut smoke = started();
        smoke.on_load_finished("http://127.0.0.1:8765/");
        smoke.on_tick();
        smoke.on_chrome_probe(MAIN_CHROME);
        smoke.on_content_probe(MAIN_CONTENT);
        smoke.on_tick();
        smoke.on_chrome_probe("\"|back=off|2\"");
        smoke.on_tick();
        match smoke.on_chrome_probe("\"127.0.0.1:8765|back=off|2\"") {
            Action::Finished(Err(reason)) => assert!(reason.contains("1 tab")),
            other => panic!("expected failure, got {other:?}"),
        }
    }

    #[test]
    fn timeout_is_reported_once() {
        let mut smoke = started();
        assert!(matches!(smoke.on_timeout(), Some(Err(_))));
        assert_eq!(smoke.on_timeout(), None);
    }

    #[test]
    fn probe_parsing_handles_escapes() {
        assert_eq!(
            pretty_address("http://127.0.0.1:8765/a/b"),
            "127.0.0.1:8765/a/b"
        );
        assert_eq!(pretty_address("about:blank"), "");
        assert_eq!(unquote("\"a\\/b\""), "a/b");
        let probe = parse_chrome_probe("\"example.com/path|back=on|3\"");
        assert_eq!(probe.address, "example.com/path");
        assert!(probe.can_back);
        assert_eq!(probe.tabs, 3);
    }
}
