//! Window, webviews and event handling for Rondone.

use std::collections::hash_map::RandomState;
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use rondone_core::session::is_restorable;
use rondone_core::settings::DEFAULT_HOME;
use rondone_core::vault::{is_allowed_origin, MAX_PASSWORD_LEN, MAX_USERNAME_LEN};
use rondone_core::{
    display_label, file_name_from_url, resolve_input, sanitize_filename, suggest, unique_path,
    Bookmarks, History, SearchEngine, Session, Settings, Vault, WindowPosition, WindowState,
};
use serde::{Deserialize, Serialize};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowId};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{
    BackgroundThrottlingPolicy, NewWindowResponse, PermissionResponse, Rect, WebView,
    WebViewBuilder,
};

use crate::chrome::{
    BOOKMARKS_HTML, CHROME_HTML, CREDENTIALS_HTML, DOWNLOADS_HTML, HISTORY_HTML, SETTINGS_HTML,
};
use crate::cli::Cli;
use crate::icon;
use crate::navigation::{self, NavigationDecision};
use crate::secrets;
use crate::shortcuts::content_init_script;
use crate::smoke::{self, Smoke};
use crate::user_agent;

/// Height of the toolbar row, in logical pixels.
pub const TOOLBAR_HEIGHT: f64 = 40.0;
/// Height of the tab strip row, in logical pixels.
pub const TAB_BAR_HEIGHT: f64 = 32.0;
/// Total height reserved for Rondone's own chrome (tab strip + toolbar).
pub const CHROME_HEIGHT: f64 = TAB_BAR_HEIGHT + TOOLBAR_HEIGHT;
/// Height of the find bar row, shown under the toolbar while searching.
pub const FIND_BAR_HEIGHT: f64 = 32.0;

const DEFAULT_WIDTH: f64 = 1200.0;
const DEFAULT_HEIGHT: f64 = 800.0;
const MIN_WIDTH: f64 = 480.0;
const MIN_HEIGHT: f64 = 320.0;

/// How long an explicitly requested navigation may take to commit before the
/// loading indicator is cleared (covers DNS/TLS failures, for which WebKit
/// never reports a commit).
const LOAD_COMMIT_TIMEOUT: Duration = Duration::from_secs(15);

/// How many closed tabs can be reopened with the reopen-tab shortcut.
const MAX_CLOSED_TABS: usize = 10;
/// How many download entries the in-memory list keeps.
const MAX_DOWNLOAD_RECORDS: usize = 50;
/// How long a background tab may stay idle before its webview is discarded.
const MEMORY_SAVER_IDLE: Duration = Duration::from_secs(10 * 60);
/// Zoom step and bounds for the page zoom shortcuts.
const ZOOM_STEP: f64 = 1.1;
const MIN_ZOOM: f64 = 0.5;
const MAX_ZOOM: f64 = 3.0;
/// History entries sent to the history panel (newest first).
const HISTORY_PANEL_LIMIT: usize = 500;

pub type TabId = u64;

/// Message sent from the chrome, the settings overlay or a page through the
/// IPC bridge.
#[derive(Debug, Clone, Deserialize)]
struct IpcMessage {
    action: String,
    #[serde(default)]
    value: String,
    /// Session token attached by the injected page script.
    #[serde(default)]
    token: String,
}

/// Payload sent by the settings overlay when the user saves.
#[derive(Debug, Clone, Deserialize)]
struct SettingsPayload {
    home_url: String,
    search_engine: String,
    #[serde(default = "default_memory_saver")]
    memory_saver: bool,
}

fn default_memory_saver() -> bool {
    true
}

impl SettingsPayload {
    /// Merge user input over the current settings: an empty home page resets
    /// to the default, an unknown search engine keeps the current one.
    fn apply(&self, current: &Settings) -> Settings {
        let engine = SearchEngine::from_id(&self.search_engine).unwrap_or(current.search_engine);
        let home = self.home_url.trim();
        Settings {
            home_url: if home.is_empty() {
                DEFAULT_HOME.to_string()
            } else {
                home.to_string()
            },
            search_engine: engine,
            memory_saver: self.memory_saver,
        }
    }
}

/// Actions a web page is allowed to trigger (keyboard shortcuts and
/// `target="_blank"`). Anything else is ignored.
const CONTENT_ACTIONS: [&str; 23] = [
    "focus_address",
    "reload",
    "stop",
    "back",
    "forward",
    "close_tab",
    "new_tab",
    "new_private_tab",
    "reopen_tab",
    "next_tab",
    "prev_tab",
    "select_tab_index",
    "toggle_fullscreen",
    "toggle_bookmark",
    "credentials_lookup",
    "credentials_capture",
    "zoom_in",
    "zoom_out",
    "zoom_reset",
    "print",
    "find_open",
    "find_close",
    "open_history",
];

/// Which panel the overlay webview is currently showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayKind {
    Settings,
    Bookmarks,
    History,
    Downloads,
    Credentials,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
enum DownloadStatus {
    Pending,
    Done,
    Failed,
}

#[derive(Debug, Clone, Serialize)]
struct DownloadRecord {
    name: String,
    url: String,
    status: DownloadStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    path: Option<String>,
}

/// Credential captured from a login form; held only until the user answers the
/// "save password?" prompt in the chrome.
#[derive(Clone, Deserialize)]
struct CapturedCredential {
    origin: String,
    #[serde(default)]
    username: String,
    password: String,
}

impl Drop for CapturedCredential {
    fn drop(&mut self) {
        // Best-effort wipe before the buffer is released.
        unsafe {
            self.password.as_bytes_mut().fill(0);
        }
    }
}

/// What the chrome prompt shows: never the password.
#[derive(Debug, Clone, Serialize)]
struct CredentialPromptView {
    origin: String,
    username: String,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
struct TabView {
    id: TabId,
    title: String,
    url: String,
    loading: bool,
    private: bool,
}

/// State rendered by the browser chrome.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
struct ChromeView {
    tabs: Vec<TabView>,
    active_id: TabId,
    url: String,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    bookmarked: bool,
    credential_prompt: Option<CredentialPromptView>,
    zoom: u32,
    find_open: bool,
    find_query: String,
    find_status: String,
    load_failed: bool,
}

/// Events delivered to the winit event loop from webview callbacks.
#[derive(Debug, Clone)]
pub enum UserEvent {
    ChromeIpc(String),
    OverlayIpc(String),
    ContentIpc {
        tab: TabId,
        raw: String,
    },
    TitleChanged {
        tab: TabId,
        title: String,
    },
    LoadStarted {
        tab: TabId,
        url: String,
    },
    LoadFinished {
        tab: TabId,
        url: String,
    },
    SmokeTick,
    SmokeChromeProbe(String),
    SmokeContentProbe(String),
    SmokeTimeout,
    DownloadStarted {
        url: String,
        path: PathBuf,
    },
    DownloadFinished {
        url: String,
        ok: bool,
    },
    ExternalUrl(String),
    NewWindowRequested {
        tab: TabId,
        url: String,
    },
    FindResult {
        seq: u64,
        value: String,
    },
    /// A URL handed over by the operating system (macOS Apple Events).
    #[cfg(target_os = "macos")]
    OpenUrl(String),
}

struct Tab {
    id: TabId,
    /// Page webview. `None` while a restored tab waits to be loaded for the
    /// first time, or after the Memory Saver discarded its idle webview.
    webview: Option<WebView>,
    url: String,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    load_failed: bool,
    /// URL to load the next time the tab is shown (never persisted in `url`).
    pending_url: Option<String>,
    private: bool,
    zoom: f64,
    /// Instant the tab last became active, or stopped being active: the
    /// Memory Saver measures background idle time from here.
    last_active: Instant,
}

impl Tab {
    /// Title shown in the tab strip and window title bar.
    fn label(&self) -> String {
        if self.title.is_empty() {
            display_label(&self.url)
        } else {
            self.title.clone()
        }
    }
}

pub struct App {
    proxy: EventLoopProxy<UserEvent>,
    settings: Settings,
    settings_path: PathBuf,
    history: History,
    history_path: PathBuf,
    session: Session,
    session_path: PathBuf,
    restore_session: bool,
    bookmarks: Bookmarks,
    bookmarks_path: PathBuf,
    closed_tabs: Vec<String>,
    downloads: Vec<DownloadRecord>,
    vault: Option<Vault>,
    vault_key: Option<[u8; rondone_core::vault::KEY_LEN]>,
    vault_path: PathBuf,
    pending_credential: Option<CapturedCredential>,
    persist: bool,
    initial_url: String,
    downloads_dir: PathBuf,
    content_token: String,
    smoke: Option<Smoke>,
    exit_code: u8,
    verbose: bool,
    window: Option<Arc<Window>>,
    chrome: Option<WebView>,
    overlay: Option<WebView>,
    overlay_kind: Option<OverlayKind>,
    overlay_open: bool,
    tabs: Vec<Tab>,
    active: Option<TabId>,
    next_tab_id: TabId,
    chrome_ready: bool,
    last_state_json: String,
    /// Wall-clock instant after which a navigation that never committed is
    /// considered failed. Only armed for navigations requested by the shell.
    loading_deadline: Option<Instant>,
    find_open: bool,
    find_query: String,
    find_status: String,
    find_seq: u64,
}

/// Entry point used by `main`: builds the event loop and runs the app.
/// Returns the process exit code.
pub fn run(cli: &Cli) -> u8 {
    let smoke = cli.smoke;
    let config_dir = rondone_core::config_dir();
    let settings_path = config_dir.join("settings.json");
    let history_path = config_dir.join("history.json");
    let settings = Settings::load(&settings_path);
    let history = if smoke {
        History::default()
    } else {
        History::load(&history_path, rondone_core::history::DEFAULT_LIMIT)
    };

    let bookmarks_path = config_dir.join("bookmarks.json");
    let bookmarks = if smoke {
        Bookmarks::default()
    } else {
        Bookmarks::load(&bookmarks_path)
    };
    let vault_path = config_dir.join("vault.json");
    let (vault_key, vault) = if smoke {
        (None, None)
    } else {
        load_vault(&config_dir, &vault_path)
    };
    let session_path = config_dir.join("session.json");
    let restore_session = cli.url.is_none() && !smoke;
    // Always loaded: the window geometry is restored even when tabs are not.
    let session = Session::load(&session_path);
    let downloads_dir = rondone_core::downloads_dir();
    if let Err(err) = std::fs::create_dir_all(&downloads_dir) {
        eprintln!(
            "rondone: cannot create downloads directory {}: {err}",
            downloads_dir.display()
        );
    }

    let requested = cli.url.clone().unwrap_or_else(|| settings.home_url.clone());
    let initial_url = resolve_input(&requested, settings.search_engine)
        .unwrap_or_else(|| "about:blank".to_string());

    if let Err(err) = init_platform() {
        eprintln!("rondone: {err}");
        return 1;
    }

    let event_loop = match build_event_loop() {
        Ok(event_loop) => event_loop,
        Err(err) => {
            eprintln!("rondone: cannot start the event loop: {err}");
            return 1;
        }
    };
    let proxy = event_loop.create_proxy();

    // macOS delivers links clicked in other apps (and Finder "Open With"
    // documents) as Apple Events, never on the command line.
    #[cfg(target_os = "macos")]
    {
        crate::apple_events::install(proxy.clone());
        crate::apple_events::register();
    }

    let smoke_run = smoke.then(|| Smoke::new(Instant::now(), cli.smoke_timeout));

    if smoke {
        let timeout = cli.smoke_timeout;
        let timeout_proxy = proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(timeout);
            let _ = timeout_proxy.send_event(UserEvent::SmokeTimeout);
        });
    }

    let mut app = App {
        proxy,
        settings,
        settings_path,
        history,
        history_path,
        session,
        session_path,
        restore_session,
        bookmarks,
        bookmarks_path,
        persist: !smoke,
        initial_url,
        downloads_dir,
        content_token: session_token(),
        smoke: smoke_run,
        exit_code: 0,
        verbose: smoke || std::env::var_os("RONDONE_LOG").is_some(),
        window: None,
        chrome: None,
        overlay: None,
        overlay_kind: None,
        overlay_open: false,
        tabs: Vec::new(),
        active: None,
        next_tab_id: 1,
        closed_tabs: Vec::new(),
        downloads: Vec::new(),
        vault,
        vault_key,
        vault_path,
        pending_credential: None,
        chrome_ready: false,
        last_state_json: String::new(),
        loading_deadline: None,
        find_open: false,
        find_query: String::new(),
        find_status: String::new(),
        find_seq: 0,
    };

    if let Err(err) = event_loop.run_app(&mut app) {
        eprintln!("rondone: event loop error: {err}");
        return 1;
    }
    app.exit_code
}

fn build_event_loop() -> Result<EventLoop<UserEvent>, winit::error::EventLoopError> {
    let mut builder = EventLoop::<UserEvent>::with_user_event();
    #[cfg(target_os = "macos")]
    {
        use winit::platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS};
        builder.with_activation_policy(ActivationPolicy::Regular);
    }
    #[cfg(target_os = "linux")]
    {
        // wry's child webviews are X11 windows on Linux. Forcing the X11 backend
        // keeps the app working under Wayland sessions through XWayland.
        use winit::platform::x11::EventLoopBuilderExtX11;
        builder.with_x11();
    }
    builder.build()
}

/// One-time platform setup that must run before any webview is created.
#[cfg(target_os = "linux")]
fn init_platform() -> Result<(), String> {
    gtk::init().map_err(|err| format!("cannot initialize GTK: {err}"))?;
    // WebKitGTK can raise harmless BadWindow errors while views are resized.
    winit::platform::x11::register_xlib_error_hook(Box::new(|_, error| {
        let error = error as *mut x11_dl::xlib::XErrorEvent;
        unsafe { (*error).error_code == 170 }
    }));
    Ok(())
}

#[cfg(not(target_os = "linux"))]
fn init_platform() -> Result<(), String> {
    Ok(())
}

/// Split the window area into the chrome (tab strip + toolbar) and the page.
pub fn layout_bounds(size: PhysicalSize<u32>, scale_factor: f64) -> (Rect, Rect) {
    layout_bounds_for(size, scale_factor, false)
}

/// Same as [`layout_bounds`], with an optional extra row under the toolbar
/// (the find bar) carved out of the page area.
pub fn layout_bounds_for(
    size: PhysicalSize<u32>,
    scale_factor: f64,
    find_bar: bool,
) -> (Rect, Rect) {
    let scale = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let width = (size.width as f64 / scale).max(1.0);
    let height = (size.height as f64 / scale).max(1.0);
    let extra = if find_bar { FIND_BAR_HEIGHT } else { 0.0 };
    let chrome_height = (CHROME_HEIGHT + extra).min(height);

    let chrome = Rect {
        position: LogicalPosition::new(0.0, 0.0).into(),
        size: LogicalSize::new(width, chrome_height).into(),
    };
    let content = Rect {
        position: LogicalPosition::new(0.0, chrome_height).into(),
        size: LogicalSize::new(width, (height - chrome_height).max(1.0)).into(),
    };
    (chrome, content)
}

/// Index of the tab `step` positions after `current` (wrapping around).
/// Returns `None` when there is only one tab.
fn cycle_tab_index(current: usize, len: usize, step: i32) -> Option<usize> {
    if len < 2 || current >= len {
        return None;
    }
    Some((current as i32 + step).rem_euclid(len as i32) as usize)
}

/// Tab index for the number shortcuts: 1..=8 select that tab (when present),
/// 9 selects the last tab.
fn tab_index_for_number(number: usize, len: usize) -> Option<usize> {
    if len == 0 || !(1..=9).contains(&number) {
        return None;
    }
    let index = if number == 9 { len - 1 } else { number - 1 };
    (index < len).then_some(index)
}

/// Zoom factor after one zoom action: `direction` > 0 zooms in, < 0 zooms out
/// and 0 resets. Rounded to whole percentages so repeated steps stay stable.
fn zoom_step(current: f64, direction: i32) -> f64 {
    let next = match direction.signum() {
        1 => (current * ZOOM_STEP).min(MAX_ZOOM),
        -1 => (current / ZOOM_STEP).max(MIN_ZOOM),
        _ => 1.0,
    };
    (next * 100.0).round() / 100.0
}

/// Turn the JSON value returned by the page find helper into the short status
/// label shown in the find bar.
fn find_status_from_result(raw: &str) -> String {
    let value = serde_json::from_str::<serde_json::Value>(raw).ok();
    let value = match value {
        Some(serde_json::Value::String(text)) => {
            serde_json::from_str::<serde_json::Value>(&text).ok()
        }
        other => other,
    };
    let Some(value) = value else {
        return String::new();
    };
    if value.is_null() {
        return String::new();
    }
    let found = value
        .get("found")
        .and_then(|v| v.as_bool())
        .unwrap_or(false);
    let count = value.get("count").and_then(|v| v.as_u64()).unwrap_or(0);
    if count == 0 && !found {
        return "No matches".to_string();
    }
    match count {
        0 => "Match found".to_string(),
        1 => "1 match".to_string(),
        n => format!("{n} matches"),
    }
}

/// Push a closed tab URL on the reopen stack (bounded, consecutive duplicates ignored).
fn remember_closed_tab(closed: &mut Vec<String>, url: &str) {
    if !is_restorable(url) {
        return;
    }
    if closed.last().map(|last| last == url).unwrap_or(false) {
        return;
    }
    closed.push(url.to_string());
    if closed.len() > MAX_CLOSED_TABS {
        closed.remove(0);
    }
}

/// Whether a background tab is a candidate for the Memory Saver: it must
/// have a live webview, hold no pending URL, be idle (not loading) and point
/// at a page that can be reloaded when the tab is picked again.
fn is_memory_saver_candidate(
    is_active: bool,
    has_webview: bool,
    has_pending_url: bool,
    loading: bool,
    url: &str,
) -> bool {
    !is_active && has_webview && !has_pending_url && !loading && is_restorable(url)
}

/// Whether a saved window position overlaps a monitor enough to be usable.
fn position_is_visible(
    event_loop: &ActiveEventLoop,
    pos: WindowPosition,
    width: f64,
    height: f64,
) -> bool {
    let left = pos.x as f64;
    let top = pos.y as f64;
    let right = left + width;
    let bottom = top + height;
    for monitor in event_loop.available_monitors() {
        let area = monitor.position();
        let size = monitor.size();
        let mon_left = area.x as f64;
        let mon_top = area.y as f64;
        let mon_right = mon_left + size.width as f64;
        let mon_bottom = mon_top + size.height as f64;
        let overlap_w = right.min(mon_right) - left.max(mon_left);
        let overlap_h = bottom.min(mon_bottom) - top.max(mon_top);
        if overlap_w >= 100.0 && overlap_h >= 40.0 {
            return true;
        }
    }
    false
}

/// Load the sealed vault using the OS-stored key. A failure disables the
/// feature for this session instead of overwriting the user's data.
fn load_vault(
    config_dir: &Path,
    vault_path: &Path,
) -> (Option<[u8; rondone_core::vault::KEY_LEN]>, Option<Vault>) {
    let key = match secrets::load_or_create_key(config_dir) {
        Ok(key) => key,
        Err(err) => {
            eprintln!("rondone: credential vault disabled: {err}");
            return (None, None);
        }
    };
    if !vault_path.exists() {
        return (Some(key), Some(Vault::default()));
    }
    match std::fs::read_to_string(vault_path) {
        Ok(sealed) => match rondone_core::vault::open(&sealed, &key) {
            Ok(vault) => (Some(key), Some(vault)),
            Err(err) => {
                eprintln!("rondone: cannot open credential vault: {err}");
                (Some(key), None)
            }
        },
        Err(err) => {
            eprintln!("rondone: cannot read credential vault: {err}");
            (Some(key), None)
        }
    }
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Random per-process token that authenticates messages from the injected
/// page script (pages can reach `window.ipc`, but not this closure value).
fn session_token() -> String {
    let mut hasher = RandomState::new().build_hasher();
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or(0);
    hasher.write_u128(nanos);
    hasher.write_u32(std::process::id());
    format!("{:016x}", hasher.finish())
}

impl App {
    fn log(&self, args: std::fmt::Arguments<'_>) {
        if self.verbose {
            eprintln!("[rondone] {args}");
        }
    }

    fn arm_loading_deadline(&mut self) {
        self.loading_deadline = Some(Instant::now() + LOAD_COMMIT_TIMEOUT);
    }

    fn tab_index(&self, id: TabId) -> Option<usize> {
        self.tabs.iter().position(|tab| tab.id == id)
    }

    fn active_index(&self) -> Option<usize> {
        let id = self.active?;
        self.tab_index(id)
    }

    fn active_tab(&self) -> Option<&Tab> {
        self.active_index().map(|index| &self.tabs[index])
    }

    fn content_bounds(&self) -> Option<Rect> {
        let window = self.window.as_ref()?;
        Some(layout_bounds_for(window.inner_size(), window.scale_factor(), self.find_open).1)
    }

    fn create_ui(
        &mut self,
        event_loop: &ActiveEventLoop,
    ) -> Result<(), Box<dyn std::error::Error>> {
        let (width, height) = match self.session.window {
            Some(state) => (state.width as f64, state.height as f64),
            None => (DEFAULT_WIDTH, DEFAULT_HEIGHT),
        };
        let mut attributes = Window::default_attributes()
            .with_title("Rondone")
            .with_inner_size(winit::dpi::LogicalSize::new(width, height))
            .with_min_inner_size(winit::dpi::LogicalSize::new(MIN_WIDTH, MIN_HEIGHT));
        let saved_position = self.session.window.and_then(|state| state.position);
        let restored_position =
            saved_position.filter(|pos| position_is_visible(event_loop, *pos, width, height));
        if let Some(pos) = restored_position {
            attributes = attributes.with_position(winit::dpi::PhysicalPosition::new(pos.x, pos.y));
        }
        let window = Arc::new(event_loop.create_window(attributes)?);
        window.set_window_icon(icon::window_icon());
        if let Some(state) = self.session.window {
            if state.maximized {
                window.set_maximized(true);
            }
            self.log(format_args!(
                "window geometry restored: {}x{} maximized={} position={:?}",
                state.width, state.height, state.maximized, restored_position
            ));
        }

        let (chrome_bounds, _) = layout_bounds(window.inner_size(), window.scale_factor());

        let chrome_proxy = self.proxy.clone();
        let chrome = WebViewBuilder::new()
            .with_html(CHROME_HTML)
            .with_bounds(chrome_bounds)
            .with_ipc_handler(move |request| {
                let _ = chrome_proxy.send_event(UserEvent::ChromeIpc(request.body().clone()));
            })
            // `build` would replace the window content view and detach the other
            // webviews: every view is added as a child instead.
            .build_as_child(window.as_ref())?;

        self.window = Some(window);
        self.chrome = Some(chrome);

        if self.restore_session && !self.session.tabs.is_empty() {
            let restored = self.session.tabs.clone();
            self.create_tab(&restored[0], true)?;
            for url in restored.iter().skip(1) {
                self.create_lazy_tab(url);
            }
            self.log(format_args!(
                "restored {} tab(s) from session",
                restored.len()
            ));
        } else {
            let initial_url = self.initial_url.clone();
            self.create_tab(&initial_url, true)?;
        }
        self.arm_loading_deadline();

        // URLs that arrived while the app was launching were queued.
        #[cfg(target_os = "macos")]
        for url in crate::apple_events::mark_running() {
            self.open_url_from_os(url);
        }

        self.log(format_args!("ui ready"));
        Ok(())
    }

    fn build_webview(
        &self,
        start_url: Option<&str>,
        visible: bool,
        id: TabId,
        private: bool,
    ) -> Result<WebView, Box<dyn std::error::Error>> {
        let window = self
            .window
            .clone()
            .ok_or("cannot create a tab before the window")?;
        let (_, content_bounds) =
            layout_bounds_for(window.inner_size(), window.scale_factor(), self.find_open);

        let ipc_proxy = self.proxy.clone();
        let title_proxy = self.proxy.clone();
        let load_proxy = self.proxy.clone();
        let downloads_proxy = self.proxy.clone();
        let downloads_started_proxy = self.proxy.clone();
        let nav_proxy = self.proxy.clone();
        let new_window_proxy = self.proxy.clone();
        let downloads_dir = self.downloads_dir.clone();

        let mut builder = WebViewBuilder::new()
            .with_bounds(content_bounds)
            .with_visible(visible)
            .with_initialization_script(content_init_script(&self.content_token))
            .with_ipc_handler(move |request| {
                let _ = ipc_proxy.send_event(UserEvent::ContentIpc {
                    tab: id,
                    raw: request.body().clone(),
                });
            })
            .with_document_title_changed_handler(move |title| {
                let _ = title_proxy.send_event(UserEvent::TitleChanged { tab: id, title });
            })
            .with_on_page_load_handler(move |event, url| {
                let event = match event {
                    wry::PageLoadEvent::Started => UserEvent::LoadStarted { tab: id, url },
                    wry::PageLoadEvent::Finished => UserEvent::LoadFinished { tab: id, url },
                };
                let _ = load_proxy.send_event(event);
            })
            // Downloads are saved to the user's Downloads folder without a
            // prompt; the file name comes from the engine or the URL and is
            // sanitised so it can never leave that directory.
            .with_download_started_handler(move |url, destination| {
                let suggested = destination
                    .file_name()
                    .map(|name| name.to_string_lossy().into_owned())
                    .filter(|name| !name.is_empty())
                    .unwrap_or_else(|| file_name_from_url(&url));
                let name = sanitize_filename(&suggested);
                let target = unique_path(&downloads_dir, &name, |path| path.exists());
                let _ = downloads_started_proxy.send_event(UserEvent::DownloadStarted {
                    url,
                    path: target.clone(),
                });
                *destination = target;
                true
            })
            .with_download_completed_handler(move |url, _path, ok| {
                let _ = downloads_proxy.send_event(UserEvent::DownloadFinished { url, ok });
            })
            // Pages never get camera, microphone, location, notifications or
            // clipboard access: every permission request is refused.
            .with_permission_handler(|_kind| PermissionResponse::Deny)
            // Horizontal swipe goes back/forward on the platforms that
            // support it (macOS trackpad, touch screens).
            .with_back_forward_navigation_gestures(true)
            // Hidden tabs stop their timers until they are shown again.
            .with_background_throttling(BackgroundThrottlingPolicy::Suspend)
            .with_navigation_handler(move |url| match navigation::navigation_decision(&url) {
                NavigationDecision::Allow => true,
                NavigationDecision::Block => false,
                NavigationDecision::OpenExternal(url) => {
                    let _ = nav_proxy.send_event(UserEvent::ExternalUrl(url));
                    false
                }
            })
            // `window.open`/`target="_blank"` never spawn engine windows: the
            // request is refused here and reopened as a regular Rondone tab.
            .with_new_window_req_handler(move |url, _features| {
                let _ = new_window_proxy.send_event(UserEvent::NewWindowRequested { tab: id, url });
                NewWindowResponse::Deny
            });

        if private {
            builder = builder.with_incognito(true);
        }
        // Safari-compatible user agent on macOS: the WKWebView default lacks the
        // Safari tokens and sites such as Gmail reject it as unsupported.
        if let Some(user_agent) = user_agent::user_agent() {
            builder = builder.with_user_agent(user_agent);
        }
        if let Some(url) = start_url {
            builder = builder.with_url(url);
        }
        Ok(builder.build_as_child(window.as_ref())?)
    }

    fn create_tab(
        &mut self,
        url: &str,
        activate: bool,
    ) -> Result<TabId, Box<dyn std::error::Error>> {
        self.create_tab_with(url, activate, false)
    }

    fn create_tab_with(
        &mut self,
        url: &str,
        activate: bool,
        private: bool,
    ) -> Result<TabId, Box<dyn std::error::Error>> {
        let id = self.next_tab_id;
        let webview = self.build_webview(Some(url), activate, id, private)?;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            webview: Some(webview),
            url: url.to_string(),
            title: String::new(),
            loading: true,
            can_back: false,
            can_forward: false,
            load_failed: false,
            pending_url: None,
            private,
            zoom: 1.0,
            last_active: Instant::now(),
        });
        self.log(format_args!(
            "tab {id} created url={url}{}",
            if private { " private" } else { "" }
        ));

        if activate {
            self.activate(id);
        }
        self.save_session();
        Ok(id)
    }

    /// Restore a tab from the last session without a webview: it costs
    /// nothing until the user picks it, and loads its URL only then.
    fn create_lazy_tab(&mut self, url: &str) -> TabId {
        let id = self.next_tab_id;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            webview: None,
            url: url.to_string(),
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            load_failed: false,
            pending_url: Some(url.to_string()),
            private: false,
            zoom: 1.0,
            last_active: Instant::now(),
        });
        self.log(format_args!("tab {id} restored lazily url={url}"));
        self.save_session();
        id
    }

    /// Create the webview for a tab that does not have one (restored or
    /// discarded). Returns `true` when the tab now has a webview.
    fn ensure_webview(&mut self, index: usize) -> bool {
        let Some(tab) = self.tabs.get(index) else {
            return false;
        };
        if tab.webview.is_some() {
            return true;
        }
        let (id, private, zoom) = (tab.id, tab.private, tab.zoom);
        match self.build_webview(None, false, id, private) {
            Ok(webview) => {
                if let Some(bounds) = self.content_bounds() {
                    let _ = webview.set_bounds(bounds);
                }
                if (zoom - 1.0).abs() > f64::EPSILON {
                    let _ = webview.zoom(zoom);
                }
                let tab = &mut self.tabs[index];
                tab.webview = Some(webview);
                tab.can_back = false;
                tab.can_forward = false;
                self.log(format_args!("tab {id} webview ready"));
                true
            }
            Err(err) => {
                eprintln!("rondone: cannot create the tab webview: {err}");
                false
            }
        }
    }

    fn activate(&mut self, id: TabId) {
        let Some(index) = self.tab_index(id) else {
            return;
        };
        let now = Instant::now();
        if let Some(previous) = self.active {
            if previous != id {
                if let Some(prev_index) = self.tab_index(previous) {
                    self.tabs[prev_index].last_active = now;
                }
            }
        }
        if !self.ensure_webview(index) {
            return;
        }
        for (i, tab) in self.tabs.iter().enumerate() {
            if let Some(webview) = &tab.webview {
                let _ = webview.set_visible(i == index);
            }
        }
        self.tabs[index].last_active = now;
        self.active = Some(id);
        self.discard_overlay();
        if self.find_open {
            self.close_find();
        }
        // The pending URL stays set until the load is requested so any
        // "about:blank" event from the freshly built webview is ignored.
        let pending = self.tabs[index].pending_url.clone();
        if let Some(url) = pending {
            self.tabs[index].url = url.clone();
            self.tabs[index].loading = true;
            self.tabs[index].load_failed = false;
            if let Some(webview) = &self.tabs[index].webview {
                if let Err(err) = webview.load_url(&url) {
                    eprintln!("rondone: cannot load {url}: {err}");
                }
            }
            self.tabs[index].pending_url = None;
            self.arm_loading_deadline();
        }
        self.focus_content();
        self.apply_window_title();
        self.push_state();
    }

    fn close_tab(&mut self, event_loop: &ActiveEventLoop, id: TabId) {
        let Some(index) = self.tab_index(id) else {
            return;
        };
        let was_active = self.active == Some(id);
        let url = self.tabs[index]
            .pending_url
            .clone()
            .unwrap_or_else(|| self.tabs[index].url.clone());
        let private = self.tabs[index].private;
        // Dropping the webview removes it from the window.
        self.tabs.remove(index);
        if !private {
            remember_closed_tab(&mut self.closed_tabs, &url);
        }
        self.log(format_args!("tab {id} closed"));
        self.save_session();
        if self.tabs.is_empty() {
            event_loop.exit();
            return;
        }
        if was_active {
            let next = index.min(self.tabs.len() - 1);
            let next_id = self.tabs[next].id;
            self.activate(next_id);
        } else {
            self.push_state();
        }
    }

    fn new_tab(&mut self, url: Option<String>) {
        let url = url.unwrap_or_else(|| "about:blank".to_string());
        let blank = url == "about:blank";
        match self.create_tab_with(&url, true, false) {
            Ok(_) => {
                if blank {
                    self.focus_address();
                }
            }
            Err(err) => eprintln!("rondone: cannot create tab: {err}"),
        }
    }

    fn new_private_tab(&mut self) {
        match self.create_tab_with("about:blank", true, true) {
            Ok(_) => self.focus_address(),
            Err(err) => eprintln!("rondone: cannot create private tab: {err}"),
        }
    }

    fn load_in_active(&mut self, url: &str) {
        if let Some(index) = self.active_index() {
            self.ensure_webview(index);
            if let Some(webview) = &self.tabs[index].webview {
                if let Err(err) = webview.load_url(url) {
                    eprintln!("rondone: cannot load {url}: {err}");
                }
            }
            let tab = &mut self.tabs[index];
            tab.url = url.to_string();
            tab.loading = true;
            tab.load_failed = false;
        }
        self.focus_content();
        self.arm_loading_deadline();
        self.push_state();
    }

    /// Open a URL handed over by the operating system: a link clicked while
    /// Rondone is the default browser, or a document from Finder "Open With".
    #[cfg(target_os = "macos")]
    fn open_url_from_os(&mut self, url: String) {
        let target = url.trim().to_string();
        let lower = target.to_ascii_lowercase();
        if !(lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("file://"))
        {
            self.log(format_args!("ignored non-web url from OS: {target}"));
            return;
        }
        self.log(format_args!("open url from OS: {target}"));
        let reuse_blank = self.tabs.len() == 1
            && self
                .active_tab()
                .map(|tab| tab.url == "about:blank")
                .unwrap_or(false);
        if reuse_blank {
            self.load_in_active(&target);
        } else {
            self.new_tab(Some(target));
        }
    }

    /// Switch to the next (`step` = 1) or previous (`step` = -1) tab.
    fn cycle_tab(&mut self, step: i32) {
        let Some(current) = self.active_index() else {
            return;
        };
        let Some(next) = cycle_tab_index(current, self.tabs.len(), step) else {
            return;
        };
        let id = self.tabs[next].id;
        self.activate(id);
    }

    /// Select a tab by its 1-based shortcut number (9 = last tab).
    fn select_tab_by_number(&mut self, number: usize) {
        let Some(index) = tab_index_for_number(number, self.tabs.len()) else {
            return;
        };
        let id = self.tabs[index].id;
        self.activate(id);
    }

    fn go_home(&mut self) {
        let home = resolve_input(&self.settings.home_url, self.settings.search_engine)
            .unwrap_or_else(|| "about:blank".to_string());
        self.load_in_active(&home);
    }

    fn focus_address(&self) {
        if let Some(chrome) = &self.chrome {
            let _ = chrome.focus();
            let _ = chrome.evaluate_script("window.__rondone && window.__rondone.focusAddress()");
        }
    }

    fn focus_content(&self) {
        if let Some(index) = self.active_index() {
            if let Some(webview) = &self.tabs[index].webview {
                let _ = webview.focus();
            }
        }
        // Leaving the address bar focused in the chrome document would make it
        // keep showing a stale (full) URL after a tab switch.
        if let Some(chrome) = &self.chrome {
            let _ = chrome.evaluate_script("window.__rondone && window.__rondone.blurAddress()");
        }
    }

    fn apply_window_title(&self) {
        let Some(window) = &self.window else { return };
        match self.active_tab().map(|tab| tab.title.as_str()) {
            Some(title) if !title.is_empty() => {
                window.set_title(&format!("{title} \u{2014} Rondone"));
            }
            _ => window.set_title("Rondone"),
        }
    }

    fn chrome_view(&self) -> ChromeView {
        let tabs = self
            .tabs
            .iter()
            .map(|tab| TabView {
                id: tab.id,
                title: tab.label(),
                url: tab.url.clone(),
                loading: tab.loading,
                private: tab.private,
            })
            .collect();
        let active = self.active_tab();
        ChromeView {
            tabs,
            active_id: self.active.unwrap_or(0),
            url: active.map(|tab| tab.url.clone()).unwrap_or_default(),
            title: active.map(|tab| tab.title.clone()).unwrap_or_default(),
            loading: active.map(|tab| tab.loading).unwrap_or(false),
            can_back: active.map(|tab| tab.can_back).unwrap_or(false),
            can_forward: active.map(|tab| tab.can_forward).unwrap_or(false),
            bookmarked: active
                .map(|tab| self.bookmarks.contains(&tab.url))
                .unwrap_or(false),
            credential_prompt: self.pending_credential.as_ref().map(|pending| {
                CredentialPromptView {
                    origin: pending.origin.clone(),
                    username: pending.username.clone(),
                }
            }),
            zoom: active
                .map(|tab| (tab.zoom * 100.0).round() as u32)
                .unwrap_or(100),
            find_open: self.find_open,
            find_query: self.find_query.clone(),
            find_status: self.find_status.clone(),
            load_failed: active.map(|tab| tab.load_failed).unwrap_or(false),
        }
    }

    fn push_state(&mut self) {
        let Some(chrome) = &self.chrome else { return };
        let Ok(json) = serde_json::to_string(&self.chrome_view()) else {
            return;
        };
        // Skip redundant updates (title/load events often repeat the same state).
        // Before the chrome page reports "ready" nothing is cached: the first
        // evaluation may be queued instead of executed.
        if self.chrome_ready && json == self.last_state_json {
            return;
        }
        let script = format!("window.__rondone && window.__rondone.update({json})");
        if chrome.evaluate_script(&script).is_ok() && self.chrome_ready {
            self.last_state_json = json;
        }
    }

    fn refresh_navigation_state(&mut self, index: usize) {
        let (can_back, can_forward) =
            match self.tabs.get(index).and_then(|tab| tab.webview.as_ref()) {
                Some(webview) => (
                    webview.can_go_back().unwrap_or(false),
                    webview.can_go_forward().unwrap_or(false),
                ),
                None => (false, false),
            };
        if let Some(tab) = self.tabs.get_mut(index) {
            tab.can_back = can_back;
            tab.can_forward = can_forward;
        }
    }

    fn record_history(&mut self, url: &str, title: &str) {
        if !self.persist {
            return;
        }
        if self.history.record(url, title, unix_now()) {
            if let Err(err) = self.history.save(&self.history_path) {
                eprintln!("rondone: cannot save history: {err}");
            }
        }
    }

    fn ensure_overlay(&mut self, kind: OverlayKind) -> Result<(), Box<dyn std::error::Error>> {
        if self.overlay.is_some() && self.overlay_kind == Some(kind) {
            return Ok(());
        }
        // Switching panel type: drop the old view (and its web process) first.
        self.overlay = None;
        self.overlay_kind = Some(kind);

        let window = self
            .window
            .clone()
            .ok_or("cannot open a panel before the window")?;
        let (_, content_bounds) =
            layout_bounds_for(window.inner_size(), window.scale_factor(), self.find_open);
        let html = match kind {
            OverlayKind::Settings => SETTINGS_HTML,
            OverlayKind::Bookmarks => BOOKMARKS_HTML,
            OverlayKind::History => HISTORY_HTML,
            OverlayKind::Downloads => DOWNLOADS_HTML,
            OverlayKind::Credentials => CREDENTIALS_HTML,
        };
        let proxy = self.proxy.clone();
        let overlay = WebViewBuilder::new()
            .with_html(html)
            .with_bounds(content_bounds)
            .with_visible(false)
            .with_ipc_handler(move |request| {
                let _ = proxy.send_event(UserEvent::OverlayIpc(request.body().clone()));
            })
            .build_as_child(window.as_ref())?;
        self.overlay = Some(overlay);
        Ok(())
    }

    fn open_overlay(&mut self, kind: OverlayKind) {
        if let Err(err) = self.ensure_overlay(kind) {
            eprintln!("rondone: cannot open panel: {err}");
            return;
        }
        self.overlay_open = true;
        if let Some(overlay) = &self.overlay {
            if let Some(bounds) = self.content_bounds() {
                let _ = overlay.set_bounds(bounds);
            }
            let _ = overlay.set_visible(true);
            let _ = overlay.focus();
        }
        self.push_overlay_data();
        self.log(format_args!("panel opened: {kind:?}"));
    }

    /// Drop the overlay webview entirely when it is no longer needed: keeping
    /// it alive would hold a whole web process in memory for a panel that is
    /// rarely open.
    fn discard_overlay(&mut self) {
        self.overlay = None;
        self.overlay_kind = None;
        self.overlay_open = false;
    }

    fn close_overlay(&mut self) {
        if self.overlay_open {
            self.discard_overlay();
            self.focus_content();
            self.log(format_args!("panel closed"));
        }
    }

    fn push_overlay_data(&self) {
        let Some(overlay) = &self.overlay else { return };
        match self.overlay_kind {
            Some(OverlayKind::Settings) => {
                if let Ok(json) = serde_json::to_string(&self.settings) {
                    let script = format!(
                        "window.__rondoneSettings && window.__rondoneSettings.load({json})"
                    );
                    let _ = overlay.evaluate_script(&script);
                }
            }
            Some(OverlayKind::Bookmarks) => {
                if let Ok(json) = serde_json::to_string(self.bookmarks.entries()) {
                    let script = format!(
                        "window.__rondoneBookmarks && window.__rondoneBookmarks.load({json})"
                    );
                    let _ = overlay.evaluate_script(&script);
                }
            }
            Some(OverlayKind::History) => {
                // Newest first, bounded so a large history never bloats the
                // script sent to the panel.
                let items: Vec<serde_json::Value> = self
                    .history
                    .entries()
                    .iter()
                    .rev()
                    .take(HISTORY_PANEL_LIMIT)
                    .map(|entry| {
                        serde_json::json!({
                            "url": entry.url,
                            "title": entry.title,
                            "visited_at": entry.visited_at,
                        })
                    })
                    .collect();
                if let Ok(json) = serde_json::to_string(&items) {
                    let script =
                        format!("window.__rondoneHistory && window.__rondoneHistory.load({json})");
                    let _ = overlay.evaluate_script(&script);
                }
            }
            Some(OverlayKind::Downloads) => {
                if let Ok(json) = serde_json::to_string(&self.downloads) {
                    let script = format!(
                        "window.__rondoneDownloads && window.__rondoneDownloads.load({json})"
                    );
                    let _ = overlay.evaluate_script(&script);
                }
            }
            Some(OverlayKind::Credentials) => {
                // Only origins and usernames leave the vault, never passwords.
                let items: Vec<serde_json::Value> = self
                    .vault
                    .as_ref()
                    .map(|vault| {
                        vault
                            .list()
                            .into_iter()
                            .map(|(origin, username)| {
                                serde_json::json!({ "origin": origin, "username": username })
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                if let Ok(json) = serde_json::to_string(&items) {
                    let script = format!(
                        "window.__rondoneCredentials && window.__rondoneCredentials.load({json})"
                    );
                    let _ = overlay.evaluate_script(&script);
                }
            }
            None => {}
        }
    }

    fn toggle_bookmark(&mut self) {
        let Some(tab) = self.active_tab() else { return };
        let url = tab.url.clone();
        let title = tab.label();
        if !rondone_core::bookmarks::is_bookmarkable(&url) {
            return;
        }
        let added = self.bookmarks.toggle(&url, &title);
        if let Err(err) = self.bookmarks.save(&self.bookmarks_path) {
            eprintln!("rondone: cannot save bookmarks: {err}");
        }
        self.log(format_args!(
            "bookmark {} url={url}",
            if added { "added" } else { "removed" }
        ));
        self.push_state();
    }

    /// Ask the active page to stop loading and clear the loading state.
    fn stop_active(&mut self) {
        if let Some(index) = self.active_index() {
            if let Some(webview) = &self.tabs[index].webview {
                let _ = webview.evaluate_script("window.stop()");
            }
            self.tabs[index].loading = false;
        }
        self.loading_deadline = None;
        self.push_state();
    }

    fn reload_active(&mut self) {
        if let Some(index) = self.active_index() {
            self.ensure_webview(index);
            if let Some(webview) = &self.tabs[index].webview {
                let _ = webview.reload();
            }
            let tab = &mut self.tabs[index];
            tab.loading = true;
            tab.load_failed = false;
        }
        self.arm_loading_deadline();
        self.focus_content();
        self.push_state();
    }

    fn dismiss_load_failed(&mut self) {
        if let Some(index) = self.active_index() {
            if self.tabs[index].load_failed {
                self.tabs[index].load_failed = false;
                self.push_state();
            }
        }
    }

    /// Change the zoom of the active page (`direction`: +1 in, -1 out, 0 reset).
    fn zoom_by(&mut self, direction: i32) {
        let Some(index) = self.active_index() else {
            return;
        };
        let zoom = zoom_step(self.tabs[index].zoom, direction);
        self.tabs[index].zoom = zoom;
        if let Some(webview) = &self.tabs[index].webview {
            let _ = webview.zoom(zoom);
        }
        self.log(format_args!("zoom={:.0}%", zoom * 100.0));
        self.push_state();
    }

    fn print_active(&mut self) {
        if let Some(webview) = self.active_webview() {
            if let Err(err) = webview.print() {
                eprintln!("rondone: cannot print: {err}");
            }
        }
        self.focus_content();
    }

    fn active_webview(&self) -> Option<&WebView> {
        let index = self.active_index()?;
        self.tabs[index].webview.as_ref()
    }

    fn focus_chrome_find(&self) {
        if let Some(chrome) = &self.chrome {
            let _ = chrome.focus();
            let _ = chrome.evaluate_script("window.__rondone && window.__rondone.focusFind()");
        }
    }

    fn open_find(&mut self) {
        if self.find_open {
            self.focus_chrome_find();
            return;
        }
        self.find_open = true;
        self.find_query.clear();
        self.find_status.clear();
        self.set_page_find_flag(true);
        self.relayout_current();
        self.push_state();
        self.focus_chrome_find();
        self.log(format_args!("find bar opened"));
    }

    /// Tell the active page whether its find bar is open, so Escape in the
    /// page closes the bar without swallowing Escape presses for the site.
    fn set_page_find_flag(&self, open: bool) {
        let Some(index) = self.active_index() else {
            return;
        };
        if let Some(webview) = &self.tabs[index].webview {
            let _ = webview.evaluate_script(&format!("window.__rondoneFindOpen = {open}"));
        }
    }

    /// Close the find bar. The caller decides where focus goes next; the
    /// chrome layout is restored to its normal height.
    fn close_find(&mut self) {
        if !self.find_open {
            return;
        }
        self.find_open = false;
        self.find_query.clear();
        self.find_status.clear();
        self.set_page_find_flag(false);
        self.relayout_current();
        self.push_state();
        self.log(format_args!("find bar closed"));
    }

    fn set_find_query(&mut self, query: &str) {
        self.find_query = query.to_string();
        if self.find_query.is_empty() {
            self.find_status.clear();
            self.find_seq += 1;
            self.push_state();
            return;
        }
        self.run_find(false);
    }

    fn run_find(&mut self, backwards: bool) {
        if !self.find_open || self.find_query.is_empty() {
            return;
        }
        let Some(index) = self.active_index() else {
            return;
        };
        let Some(webview) = self.tabs[index].webview.as_ref() else {
            return;
        };
        let Ok(query_json) = serde_json::to_string(&self.find_query) else {
            return;
        };
        self.find_seq += 1;
        let seq = self.find_seq;
        let script = format!(
            "(function(){{ window.__rondoneFindOpen = true; try{{return window.__rondoneFind ? window.__rondoneFind({query_json}, {backwards}) : null;}}catch(_){{return null;}}}})()"
        );
        let proxy = self.proxy.clone();
        let _ = webview.evaluate_script_with_callback(&script, move |value| {
            let _ = proxy.send_event(UserEvent::FindResult { seq, value });
        });
    }

    fn apply_find_result(&mut self, seq: u64, raw: &str) {
        if seq != self.find_seq || !self.find_open || self.find_query.is_empty() {
            return;
        }
        self.find_status = find_status_from_result(raw);
        self.push_state();
    }

    fn reply_suggestions(&self, query: &str) {
        let Some(chrome) = &self.chrome else {
            return;
        };
        if !self.chrome_ready {
            return;
        }
        let empty = History::default();
        let private = self.active_tab().map(|tab| tab.private).unwrap_or(false);
        let history = if private { &empty } else { &self.history };
        let list = suggest(
            query,
            history,
            &self.bookmarks,
            rondone_core::suggest::MAX_SUGGESTIONS,
        );
        let (Ok(query_json), Ok(list_json)) =
            (serde_json::to_string(query), serde_json::to_string(&list))
        else {
            return;
        };
        let script =
            format!("window.__rondone && window.__rondone.suggestions({query_json}, {list_json})");
        let _ = chrome.evaluate_script(&script);
    }

    fn remove_history_entry(&mut self, url: &str) {
        let url = url.trim();
        if self.history.remove(url) {
            if let Err(err) = self.history.save(&self.history_path) {
                eprintln!("rondone: cannot save history: {err}");
            }
            self.log(format_args!("history entry removed url={url}"));
            self.push_overlay_data();
        }
    }

    fn clear_history(&mut self) {
        if !self.history.is_empty() {
            self.history.clear();
            if let Err(err) = self.history.save(&self.history_path) {
                eprintln!("rondone: cannot save history: {err}");
            }
            self.log(format_args!("history cleared"));
        }
        self.push_overlay_data();
    }

    fn clear_site_data(&mut self) {
        // Ask every live view: the chrome and the default tabs share the
        // persistent data store, private tabs hold an ephemeral one.
        let mut cleared = false;
        for tab in &self.tabs {
            if let Some(webview) = &tab.webview {
                cleared |= webview.clear_all_browsing_data().is_ok();
            }
        }
        if let Some(chrome) = &self.chrome {
            cleared |= chrome.clear_all_browsing_data().is_ok();
        }
        if cleared {
            self.log(format_args!("cookies and site data cleared"));
        } else {
            eprintln!("rondone: cannot clear cookies and site data");
        }
    }

    fn reopen_closed_tab(&mut self) {
        let Some(url) = self.closed_tabs.pop() else {
            return;
        };
        self.log(format_args!("reopen closed tab url={url}"));
        self.new_tab(Some(url));
    }

    fn open_path(&self, path: &Path) {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(windows) {
            "explorer"
        } else {
            "xdg-open"
        };
        if let Err(err) = std::process::Command::new(program).arg(path).spawn() {
            eprintln!("rondone: cannot open {}: {err}", path.display());
        }
    }

    fn open_downloads_folder(&self) {
        self.open_path(&self.downloads_dir);
    }

    /// Open a completed download. Only paths that belong to a finished record
    /// are accepted, never an arbitrary path sent by a panel.
    fn open_download(&self, path: &str) {
        let target = self
            .downloads
            .iter()
            .rev()
            .find(|record| {
                record.status == DownloadStatus::Done && record.path.as_deref() == Some(path)
            })
            .and_then(|record| record.path.as_deref())
            .map(PathBuf::from);
        if let Some(target) = target {
            if target.exists() {
                self.open_path(&target);
            }
        }
    }

    fn record_download_started(&mut self, url: String, path: &Path) {
        let name = path
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| file_name_from_url(&url));
        self.log(format_args!("download started: {name} <- {url}"));
        self.downloads.push(DownloadRecord {
            name,
            url,
            status: DownloadStatus::Pending,
            path: Some(path.to_string_lossy().into_owned()),
        });
        if self.downloads.len() > MAX_DOWNLOAD_RECORDS {
            let excess = self.downloads.len() - MAX_DOWNLOAD_RECORDS;
            self.downloads.drain(0..excess);
        }
        self.push_downloads_if_open();
    }

    fn record_download_finished(&mut self, url: &str, ok: bool) {
        let status = if ok {
            DownloadStatus::Done
        } else {
            DownloadStatus::Failed
        };
        let existing = self
            .downloads
            .iter_mut()
            .rev()
            .find(|record| record.url == url && record.status == DownloadStatus::Pending);
        match existing {
            Some(record) => record.status = status,
            None => {
                self.downloads.push(DownloadRecord {
                    name: file_name_from_url(url),
                    url: url.to_string(),
                    status,
                    path: None,
                });
            }
        }
        if ok {
            self.log(format_args!("download finished: {url}"));
        } else {
            eprintln!("rondone: download failed: {url}");
        }
        self.push_downloads_if_open();
    }

    fn push_downloads_if_open(&self) {
        if self.overlay_open && self.overlay_kind == Some(OverlayKind::Downloads) {
            self.push_overlay_data();
        }
    }

    fn remove_bookmark(&mut self, url: &str) {
        let url = url.trim();
        if self.bookmarks.remove(url) {
            if let Err(err) = self.bookmarks.save(&self.bookmarks_path) {
                eprintln!("rondone: cannot save bookmarks: {err}");
            }
            self.log(format_args!("bookmark removed url={url}"));
            self.push_state();
            self.push_overlay_data();
        }
    }

    fn save_settings(&mut self, value: &str) {
        let payload: SettingsPayload = match serde_json::from_str(value) {
            Ok(payload) => payload,
            Err(err) => {
                eprintln!("rondone: invalid settings payload: {err}");
                return;
            }
        };
        self.settings = payload.apply(&self.settings);
        if let Err(err) = self.settings.save(&self.settings_path) {
            eprintln!("rondone: cannot save settings: {err}");
        }
        self.log(format_args!("settings saved: {:?}", self.settings));
    }

    fn toggle_fullscreen(&self) {
        let Some(window) = &self.window else { return };
        if window.fullscreen().is_some() {
            window.set_fullscreen(None);
        } else {
            window.set_fullscreen(Some(Fullscreen::Borderless(None)));
        }
    }

    /// Current window geometry in logical pixels, clamped to sane bounds.
    fn current_window_state(&self) -> Option<WindowState> {
        let window = self.window.as_ref()?;
        let scale = window.scale_factor();
        let size = window.inner_size();
        let width = (size.width as f64 / scale).round().max(1.0) as u32;
        let height = (size.height as f64 / scale).round().max(1.0) as u32;
        let position = window
            .outer_position()
            .ok()
            .map(|pos| WindowPosition { x: pos.x, y: pos.y });
        Some(
            WindowState {
                width,
                height,
                maximized: window.is_maximized(),
                position,
            }
            .sanitized(),
        )
    }

    /// Persist the URLs of the open tabs and the window geometry so the next
    /// launch can restore them. Only written when something actually changed.
    fn save_session(&mut self) {
        if !self.persist {
            return;
        }
        let urls: Vec<String> = self
            .tabs
            .iter()
            .filter(|tab| !tab.private)
            .map(|tab| tab.pending_url.clone().unwrap_or_else(|| tab.url.clone()))
            .collect();
        let mut session = Session::from_tabs(urls.iter().map(String::as_str));
        session.window = self.current_window_state();
        if session == self.session {
            return;
        }
        if let Err(err) = session.save(&self.session_path) {
            eprintln!("rondone: cannot save session: {err}");
        }
        self.session = session;
    }

    fn handle_credential_lookup(&mut self, tab: TabId, value: &str) {
        #[derive(Deserialize)]
        struct Lookup {
            origin: String,
            #[serde(default)]
            username: String,
        }
        // Older callers sent the bare origin string; accept both shapes.
        let lookup: Lookup = match serde_json::from_str(value) {
            Ok(lookup) => lookup,
            Err(_) => Lookup {
                origin: value.to_string(),
                username: String::new(),
            },
        };
        let origin = lookup.origin.trim();
        if !is_allowed_origin(origin) {
            return;
        }
        let typed_user = lookup.username.trim();
        let matched = {
            let Some(vault) = &self.vault else { return };
            if typed_user.is_empty() {
                vault.lookup(origin)
            } else {
                // A username is already in the form: only fill when it matches
                // a saved account (never mix two accounts).
                vault.lookup_user(origin, typed_user)
            }
        };
        let Some((username, password)) = matched.map(|(u, p)| (u.to_string(), p.to_string()))
        else {
            return;
        };
        let payload = serde_json::json!({ "username": username, "password": password }).to_string();
        if let Some(index) = self.tab_index(tab) {
            if let Some(webview) = &self.tabs[index].webview {
                let script =
                    format!("window.__rondoneVault && window.__rondoneVault.fill({payload})");
                let _ = webview.evaluate_script(&script);
            }
        }
        if let Some(vault) = &mut self.vault {
            if vault.touch(origin, &username) {
                self.save_vault();
            }
        }
        self.log(format_args!(
            "credential autofilled for {origin} as {username}"
        ));
    }

    fn handle_credential_capture(&mut self, value: &str) {
        let Ok(captured) = serde_json::from_str::<CapturedCredential>(value) else {
            return;
        };
        if !is_allowed_origin(&captured.origin)
            || captured.password.is_empty()
            || captured.password.len() > MAX_PASSWORD_LEN
            || captured.username.len() > MAX_USERNAME_LEN
        {
            return;
        }
        if self.vault.is_none() {
            return;
        }
        // Nothing to ask when the exact same credential is already stored.
        if let Some(vault) = &self.vault {
            if let Some((saved_user, saved_pass)) = vault.lookup(&captured.origin) {
                if saved_user == captured.username && saved_pass == captured.password {
                    return;
                }
            }
        }
        self.log(format_args!("credential captured for {}", captured.origin));
        self.pending_credential = Some(captured);
        self.push_state();
    }

    fn save_pending_credential(&mut self) {
        let Some(pending) = self.pending_credential.take() else {
            return;
        };
        let added = match &mut self.vault {
            Some(vault) => vault.add(&pending.origin, &pending.username, &pending.password),
            None => false,
        };
        if added {
            self.save_vault();
            self.log(format_args!("credential saved for {}", pending.origin));
        }
        self.push_state();
    }

    fn use_saved_credential(&mut self, value: &str) {
        #[derive(Deserialize)]
        struct Pick {
            origin: String,
            #[serde(default)]
            username: String,
        }
        let Ok(pick) = serde_json::from_str::<Pick>(value) else {
            return;
        };
        let origin = pick.origin.trim();
        let username = pick.username.trim();
        if !is_allowed_origin(origin) {
            return;
        }
        let matched = {
            let Some(vault) = &self.vault else { return };
            vault
                .lookup_user(origin, username)
                .map(|(u, p)| (u.to_string(), p.to_string()))
        };
        let Some((username, password)) = matched else {
            return;
        };
        if let Some(vault) = &mut self.vault {
            vault.touch(origin, &username);
            self.save_vault();
        }
        self.close_overlay();
        if let Some(index) = self.active_index() {
            if let Some(webview) = &self.tabs[index].webview {
                let payload =
                    serde_json::json!({ "username": username, "password": password }).to_string();
                let script =
                    format!("window.__rondoneVault && window.__rondoneVault.fill({payload})");
                let _ = webview.evaluate_script(&script);
            }
        }
        self.log(format_args!("credential chosen for {origin}: {username}"));
        self.push_state();
    }

    fn remove_saved_credential(&mut self, value: &str) {
        #[derive(Deserialize)]
        struct Pick {
            origin: String,
            #[serde(default)]
            username: String,
        }
        let Ok(pick) = serde_json::from_str::<Pick>(value) else {
            return;
        };
        let origin = pick.origin.trim();
        let username = pick.username.trim();
        let changed = match &mut self.vault {
            Some(vault) => vault.remove(origin, Some(username)),
            None => false,
        };
        if changed {
            self.save_vault();
            self.log(format_args!("credential removed for {origin}: {username}"));
            self.push_overlay_data();
            self.push_state();
        }
    }

    fn dismiss_pending_credential(&mut self) {
        if self.pending_credential.take().is_some() {
            self.push_state();
        }
    }

    fn save_vault(&self) {
        let (Some(vault), Some(key)) = (&self.vault, &self.vault_key) else {
            return;
        };
        match rondone_core::vault::seal(vault, key) {
            Ok(sealed) => {
                if let Err(err) = rondone_core::fsutil::write_atomic(&self.vault_path, &sealed) {
                    eprintln!("rondone: cannot save credential vault: {err}");
                }
            }
            Err(err) => eprintln!("rondone: cannot seal credential vault: {err}"),
        }
    }

    fn handle_chrome_ipc(&mut self, event_loop: &ActiveEventLoop, raw: &str) {
        let Ok(message) = serde_json::from_str::<IpcMessage>(raw) else {
            return;
        };
        self.log(format_args!("ipc from=chrome action={}", message.action));

        match message.action.as_str() {
            "ready" => {
                self.chrome_ready = true;
                self.last_state_json.clear();
                self.push_state();
                let blank = self
                    .active_tab()
                    .map(|tab| tab.url == "about:blank")
                    .unwrap_or(false);
                if blank && self.smoke.is_none() {
                    self.focus_address();
                }
            }
            "navigate" => {
                if let Some(url) = resolve_input(&message.value, self.settings.search_engine) {
                    self.load_in_active(&url);
                }
            }
            "back" => {
                if let Some(webview) = self.active_webview() {
                    let _ = webview.go_back();
                }
                self.focus_content();
            }
            "forward" => {
                if let Some(webview) = self.active_webview() {
                    let _ = webview.go_forward();
                }
                self.focus_content();
            }
            "reload" => self.reload_active(),
            "home" => self.go_home(),
            "new_tab" => self.new_tab(None),
            "new_private_tab" => self.new_private_tab(),
            "next_tab" => self.cycle_tab(1),
            "prev_tab" => self.cycle_tab(-1),
            "select_tab_index" => {
                if let Ok(number) = message.value.trim().parse::<usize>() {
                    self.select_tab_by_number(number);
                }
            }
            "close_tab" => {
                let id = message
                    .value
                    .trim()
                    .parse::<TabId>()
                    .ok()
                    .or(self.active)
                    .unwrap_or(0);
                self.close_tab(event_loop, id);
            }
            "select_tab" => {
                if let Ok(id) = message.value.trim().parse::<TabId>() {
                    self.activate(id);
                }
            }
            "focus_address" => self.focus_address(),
            "open_settings" => self.open_overlay(OverlayKind::Settings),
            "open_bookmarks" => self.open_overlay(OverlayKind::Bookmarks),
            "open_history" => self.open_overlay(OverlayKind::History),
            "open_downloads" => self.open_overlay(OverlayKind::Downloads),
            "open_credentials" => self.open_overlay(OverlayKind::Credentials),
            "toggle_bookmark" => self.toggle_bookmark(),
            "toggle_fullscreen" => self.toggle_fullscreen(),
            "stop" => self.stop_active(),
            "reopen_tab" => self.reopen_closed_tab(),
            "credential_save" => self.save_pending_credential(),
            "credential_dismiss" => self.dismiss_pending_credential(),
            "zoom_in" => self.zoom_by(1),
            "zoom_out" => self.zoom_by(-1),
            "zoom_reset" => self.zoom_by(0),
            "print" => self.print_active(),
            "suggest" => self.reply_suggestions(&message.value),
            "find_open" => self.open_find(),
            "find_close" => {
                self.close_find();
                self.focus_content();
            }
            "find_query" => self.set_find_query(&message.value),
            "find_next" => {
                if !message.value.is_empty() {
                    self.find_query = message.value.clone();
                }
                self.run_find(false);
            }
            "find_prev" => {
                if !message.value.is_empty() {
                    self.find_query = message.value.clone();
                }
                self.run_find(true);
            }
            "load_failed_dismiss" => self.dismiss_load_failed(),
            _ => {}
        }
    }

    fn handle_content_ipc(&mut self, event_loop: &ActiveEventLoop, tab: TabId, raw: &str) {
        let Ok(message) = serde_json::from_str::<IpcMessage>(raw) else {
            return;
        };
        self.log(format_args!("ipc from=content action={}", message.action));

        // A web page can call `window.ipc` too: only accept the injected
        // shortcut script, identified by the per-session token.
        if message.token != self.content_token
            || !CONTENT_ACTIONS.contains(&message.action.as_str())
        {
            self.log(format_args!("ignored untrusted content ipc"));
            return;
        }

        // Private tabs never read from or write to the credential vault.
        let private_tab = self
            .tab_index(tab)
            .map(|index| self.tabs[index].private)
            .unwrap_or(false);
        if private_tab
            && matches!(
                message.action.as_str(),
                "credentials_lookup" | "credentials_capture"
            )
        {
            self.log(format_args!("ignored credential ipc from private tab"));
            return;
        }

        match message.action.as_str() {
            "focus_address" => self.focus_address(),
            "reload" => self.reload_active(),
            "back" => {
                if let Some(webview) = self.active_webview() {
                    let _ = webview.go_back();
                }
                self.focus_content();
            }
            "forward" => {
                if let Some(webview) = self.active_webview() {
                    let _ = webview.go_forward();
                }
                self.focus_content();
            }
            "close_tab" => {
                if let Some(id) = self.active {
                    self.close_tab(event_loop, id);
                }
            }
            "new_tab" => {
                let url = if message.value.trim().is_empty() {
                    None
                } else {
                    resolve_input(&message.value, self.settings.search_engine)
                };
                // A link opened from a private tab stays private.
                if private_tab {
                    let url = url.unwrap_or_else(|| "about:blank".to_string());
                    if let Err(err) = self.create_tab_with(&url, true, true) {
                        eprintln!("rondone: cannot open private tab: {err}");
                    }
                } else {
                    self.new_tab(url);
                }
            }
            "new_private_tab" => self.new_private_tab(),
            "next_tab" => self.cycle_tab(1),
            "prev_tab" => self.cycle_tab(-1),
            "select_tab_index" => {
                if let Ok(number) = message.value.trim().parse::<usize>() {
                    self.select_tab_by_number(number);
                }
            }
            "toggle_fullscreen" => self.toggle_fullscreen(),
            "toggle_bookmark" => self.toggle_bookmark(),
            "stop" => self.stop_active(),
            "reopen_tab" => self.reopen_closed_tab(),
            "credentials_lookup" => self.handle_credential_lookup(tab, &message.value),
            "credentials_capture" => self.handle_credential_capture(&message.value),
            "zoom_in" => self.zoom_by(1),
            "zoom_out" => self.zoom_by(-1),
            "zoom_reset" => self.zoom_by(0),
            "print" => self.print_active(),
            "find_open" => self.open_find(),
            "find_close" => {
                self.close_find();
                self.focus_content();
            }
            "open_history" => self.open_overlay(OverlayKind::History),
            _ => {}
        }
    }

    fn handle_overlay_ipc(&mut self, raw: &str) {
        let Ok(message) = serde_json::from_str::<IpcMessage>(raw) else {
            return;
        };
        self.log(format_args!("ipc from=overlay action={}", message.action));

        match message.action.as_str() {
            "ready" if self.overlay_open => self.push_overlay_data(),
            "settings_save" => {
                self.save_settings(&message.value);
                self.close_overlay();
            }
            "settings_close" | "bookmarks_close" | "history_close" | "downloads_close"
            | "credentials_close" => self.close_overlay(),
            "downloads_open_folder" => self.open_downloads_folder(),
            "download_open" => self.open_download(&message.value),
            "clear_history" => self.clear_history(),
            "clear_site_data" => self.clear_site_data(),
            "credential_use" => self.use_saved_credential(&message.value),
            "credential_remove" => self.remove_saved_credential(&message.value),
            "bookmark_open" | "history_visit" => {
                self.close_overlay();
                if let Some(url) = resolve_input(&message.value, self.settings.search_engine) {
                    self.load_in_active(&url);
                }
            }
            "bookmark_remove" => self.remove_bookmark(&message.value),
            "history_remove" => self.remove_history_entry(&message.value),
            "history_clear" => self.clear_history(),
            _ => {}
        }
    }

    fn relayout(&mut self, size: PhysicalSize<u32>) {
        let Some(window) = &self.window else { return };
        let (chrome_bounds, content_bounds) =
            layout_bounds_for(size, window.scale_factor(), self.find_open);
        if let Some(chrome) = &self.chrome {
            let _ = chrome.set_bounds(chrome_bounds);
        }
        for tab in &self.tabs {
            if let Some(webview) = &tab.webview {
                let _ = webview.set_bounds(content_bounds);
            }
        }
        if let Some(overlay) = &self.overlay {
            let _ = overlay.set_bounds(content_bounds);
        }
    }

    fn relayout_current(&mut self) {
        let Some(size) = self.window.as_ref().map(|window| window.inner_size()) else {
            return;
        };
        self.relayout(size);
    }

    /// Background tabs whose webview has been idle long enough to be
    /// discarded. Active, loading, already-discarded and non-web tabs are
    /// never candidates.
    fn memory_saver_candidates(&self) -> impl Iterator<Item = (usize, Instant)> + '_ {
        let active = self.active;
        self.tabs
            .iter()
            .enumerate()
            .filter_map(move |(index, tab)| {
                let eligible = is_memory_saver_candidate(
                    Some(tab.id) == active,
                    tab.webview.is_some(),
                    tab.pending_url.is_some(),
                    tab.loading,
                    &tab.url,
                );
                eligible.then_some((index, tab.last_active))
            })
    }

    fn memory_saver_deadline(&self) -> Option<Instant> {
        if !self.settings.memory_saver {
            return None;
        }
        self.memory_saver_candidates()
            .map(|(_, last_active)| last_active + MEMORY_SAVER_IDLE)
            .min()
    }

    fn run_memory_saver(&mut self, now: Instant) {
        if !self.settings.memory_saver {
            return;
        }
        let candidates: Vec<(usize, Instant)> = self.memory_saver_candidates().collect();
        let mut discarded: Vec<(TabId, String)> = Vec::new();
        for (index, last_active) in candidates {
            if now.saturating_duration_since(last_active) < MEMORY_SAVER_IDLE {
                continue;
            }
            let tab = &mut self.tabs[index];
            tab.webview = None;
            tab.pending_url = Some(tab.url.clone());
            tab.can_back = false;
            tab.can_forward = false;
            tab.loading = false;
            discarded.push((tab.id, tab.url.clone()));
        }
        if discarded.is_empty() {
            return;
        }
        for (id, url) in discarded {
            self.log(format_args!("memory saver discarded tab {id} url={url}"));
        }
        self.push_state();
    }

    fn schedule_smoke_tick(&self, delay: Duration) {
        let proxy = self.proxy.clone();
        std::thread::spawn(move || {
            std::thread::sleep(delay);
            let _ = proxy.send_event(UserEvent::SmokeTick);
        });
    }

    fn eval_chrome_probe(&self) {
        let Some(chrome) = &self.chrome else { return };
        let proxy = self.proxy.clone();
        let sent = chrome
            .evaluate_script_with_callback(smoke::CHROME_PROBE_JS, move |value| {
                let _ = proxy.send_event(UserEvent::SmokeChromeProbe(value));
            })
            .is_ok();
        if !sent {
            let _ = self
                .proxy
                .send_event(UserEvent::SmokeChromeProbe(String::new()));
        }
    }

    fn eval_content_probe(&self) {
        let Some(index) = self.active_index() else {
            let _ = self
                .proxy
                .send_event(UserEvent::SmokeContentProbe(String::new()));
            return;
        };
        let Some(webview) = self.tabs[index].webview.as_ref() else {
            let _ = self
                .proxy
                .send_event(UserEvent::SmokeContentProbe(String::new()));
            return;
        };
        let proxy = self.proxy.clone();
        let sent = webview
            .evaluate_script_with_callback(smoke::CONTENT_PROBE_JS, move |value| {
                let _ = proxy.send_event(UserEvent::SmokeContentProbe(value));
            })
            .is_ok();
        if !sent {
            let _ = self
                .proxy
                .send_event(UserEvent::SmokeContentProbe(String::new()));
        }
    }

    fn finish_smoke(
        &mut self,
        event_loop: &ActiveEventLoop,
        result: Result<smoke::Report, String>,
    ) {
        match result {
            Ok(report) => {
                let title = self
                    .active_tab()
                    .map(|tab| tab.title.clone())
                    .unwrap_or_default();
                eprintln!("[rondone] smoke: url={}", report.url);
                eprintln!("[rondone] smoke: title={title}");
                eprintln!("[rondone] smoke: content viewport={}", report.content);
                println!(
                    "SMOKE OK url={} title={:?} content={} tabs={} elapsed_ms={}",
                    report.url,
                    title,
                    report.content,
                    self.tabs.len(),
                    report.elapsed_ms
                );
            }
            Err(reason) => {
                eprintln!("[rondone] smoke: {reason}");
                println!("SMOKE FAIL {reason}");
                self.exit_code = 1;
            }
        }
        event_loop.exit();
    }

    fn dispatch_smoke(&mut self, event_loop: &ActiveEventLoop, action: smoke::Action) {
        use smoke::Action;
        match action {
            Action::None => {}
            Action::ProbeMain => {
                self.eval_chrome_probe();
                self.eval_content_probe();
            }
            Action::ProbeChrome => self.eval_chrome_probe(),
            Action::ClickNewTab => {
                if let Some(chrome) = &self.chrome {
                    let _ = chrome.evaluate_script(smoke::CLICK_NEW_TAB_JS);
                }
                self.schedule_smoke_tick(smoke::TICK_AFTER_CLICK);
            }
            Action::ClickCloseActiveTab => {
                if let Some(chrome) = &self.chrome {
                    let _ = chrome.evaluate_script(smoke::CLICK_CLOSE_ACTIVE_TAB_JS);
                }
                self.schedule_smoke_tick(smoke::TICK_AFTER_CLICK);
            }
            Action::Finished(result) => self.finish_smoke(event_loop, result),
        }
    }
}

impl ApplicationHandler<UserEvent> for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        if let Err(err) = self.create_ui(event_loop) {
            eprintln!("rondone: failed to create the window: {err}");
            self.exit_code = 1;
            event_loop.exit();
        }
    }

    fn window_event(
        &mut self,
        event_loop: &ActiveEventLoop,
        _window_id: WindowId,
        event: WindowEvent,
    ) {
        match event {
            WindowEvent::CloseRequested => {
                self.save_session();
                event_loop.exit();
            }
            WindowEvent::Resized(size) => self.relayout(size),
            _ => {}
        }
    }

    fn new_events(&mut self, _event_loop: &ActiveEventLoop, cause: StartCause) {
        if matches!(cause, StartCause::ResumeTimeReached { .. }) {
            let now = Instant::now();
            if let Some(deadline) = self.loading_deadline {
                if now >= deadline {
                    self.loading_deadline = None;
                    let mut failed = false;
                    for tab in &mut self.tabs {
                        if tab.loading {
                            tab.loading = false;
                            tab.load_failed = true;
                            failed = true;
                        }
                    }
                    if failed {
                        self.push_state();
                        self.log(format_args!("load did not commit within timeout"));
                    }
                }
            }
            if let Some(deadline) = self.memory_saver_deadline() {
                if now >= deadline {
                    self.run_memory_saver(now);
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        let now = Instant::now();
        if let Some(deadline) = self.memory_saver_deadline() {
            if deadline <= now {
                self.run_memory_saver(now);
            }
        }
        let memory_deadline = self.memory_saver_deadline();
        let deadline = match (self.loading_deadline, memory_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        };
        match deadline {
            Some(deadline) => event_loop.set_control_flow(ControlFlow::WaitUntil(deadline)),
            None => event_loop.set_control_flow(ControlFlow::Wait),
        }
    }

    fn user_event(&mut self, event_loop: &ActiveEventLoop, event: UserEvent) {
        match event {
            UserEvent::ChromeIpc(raw) => self.handle_chrome_ipc(event_loop, &raw),
            UserEvent::OverlayIpc(raw) => self.handle_overlay_ipc(&raw),
            UserEvent::ContentIpc { tab, raw } => {
                // Only the page the user is looking at may use shortcuts.
                if self.active == Some(tab) {
                    self.handle_content_ipc(event_loop, tab, &raw);
                }
            }
            UserEvent::TitleChanged { tab, title } => {
                let Some(index) = self.tab_index(tab) else {
                    return;
                };
                if self.tabs[index].pending_url.is_some() {
                    return;
                }
                self.tabs[index].title = title.clone();
                if self.active == Some(tab) {
                    self.log(format_args!("title={title}"));
                    self.apply_window_title();
                }
                self.push_state();
                if !self.tabs[index].private {
                    let url = self.tabs[index].url.clone();
                    self.record_history(&url, &title);
                }
            }
            UserEvent::LoadStarted { tab, url } => {
                self.log(format_args!("load started tab={tab} url={url}"));
                self.loading_deadline = None;
                let Some(index) = self.tab_index(tab) else {
                    return;
                };
                if self.tabs[index].pending_url.is_some() && url == "about:blank" {
                    return;
                }
                self.tabs[index].loading = true;
                self.tabs[index].load_failed = false;
                self.tabs[index].url = url;
                self.tabs[index].title.clear();
                self.refresh_navigation_state(index);
                if self.active == Some(tab) {
                    self.apply_window_title();
                    if self.find_open {
                        self.find_status.clear();
                    }
                }
                self.push_state();
                self.save_session();
            }
            UserEvent::LoadFinished { tab, url } => {
                self.log(format_args!("load finished tab={tab} url={url}"));
                self.loading_deadline = None;
                if let Some(index) = self.tab_index(tab) {
                    if self.tabs[index].pending_url.is_some() && url == "about:blank" {
                        return;
                    }
                    self.tabs[index].loading = false;
                    self.tabs[index].load_failed = false;
                    self.refresh_navigation_state(index);
                    self.push_state();
                    if !self.tabs[index].private {
                        let title = self.tabs[index].title.clone();
                        self.record_history(&url, &title);
                    }
                    if self.find_open && self.active == Some(tab) && !self.find_query.is_empty() {
                        self.run_find(false);
                    }
                }
                let first_load = self
                    .smoke
                    .as_mut()
                    .map(|smoke| smoke.on_load_finished(&url))
                    .unwrap_or(false);
                if first_load {
                    self.schedule_smoke_tick(smoke::TICK_AFTER_LOAD);
                }
            }
            UserEvent::SmokeTick => {
                let action = match &mut self.smoke {
                    Some(smoke) => smoke.on_tick(),
                    None => smoke::Action::None,
                };
                self.dispatch_smoke(event_loop, action);
            }
            UserEvent::SmokeChromeProbe(value) => {
                let action = match &mut self.smoke {
                    Some(smoke) => smoke.on_chrome_probe(&value),
                    None => smoke::Action::None,
                };
                self.dispatch_smoke(event_loop, action);
            }
            UserEvent::SmokeContentProbe(value) => {
                let action = match &mut self.smoke {
                    Some(smoke) => smoke.on_content_probe(&value),
                    None => smoke::Action::None,
                };
                self.dispatch_smoke(event_loop, action);
            }
            UserEvent::DownloadStarted { url, path } => {
                self.record_download_started(url, &path);
            }
            UserEvent::DownloadFinished { url, ok, .. } => {
                self.record_download_finished(&url, ok);
            }
            UserEvent::ExternalUrl(url) => match navigation::open_external(&url) {
                Ok(()) => self.log(format_args!("external url handed to the OS: {url}")),
                Err(err) => eprintln!("rondone: cannot open external url: {err}"),
            },
            UserEvent::NewWindowRequested { tab, url } => {
                if navigation::should_open_in_tab(&url) {
                    let private = self
                        .tab_index(tab)
                        .map(|index| self.tabs[index].private)
                        .unwrap_or(false);
                    if private {
                        if let Err(err) = self.create_tab_with(&url, true, true) {
                            eprintln!("rondone: cannot open private tab: {err}");
                        }
                    } else {
                        self.new_tab(Some(url));
                    }
                }
            }
            UserEvent::FindResult { seq, value } => self.apply_find_result(seq, &value),
            #[cfg(target_os = "macos")]
            UserEvent::OpenUrl(url) => self.open_url_from_os(url),
            UserEvent::SmokeTimeout => {
                let outcome = self.smoke.as_mut().and_then(|smoke| smoke.on_timeout());
                if let Some(result) = outcome {
                    self.finish_smoke(event_loop, result);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn logical(rect: &Rect) -> (f64, f64, f64, f64) {
        let position = rect.position.to_logical::<f64>(1.0);
        let size = rect.size.to_logical::<f64>(1.0);
        (position.x, position.y, size.width, size.height)
    }

    #[test]
    fn layout_splits_chrome_and_content() {
        let (chrome, content) = layout_bounds(PhysicalSize::new(1200, 800), 1.0);
        assert_eq!(logical(&chrome), (0.0, 0.0, 1200.0, 72.0));
        assert_eq!(logical(&content), (0.0, 72.0, 1200.0, 728.0));
    }

    #[test]
    fn layout_respects_scale_factor() {
        let (chrome, content) = layout_bounds(PhysicalSize::new(2400, 1600), 2.0);
        assert_eq!(logical(&chrome), (0.0, 0.0, 1200.0, 72.0));
        assert_eq!(logical(&content), (0.0, 72.0, 1200.0, 728.0));
    }

    #[test]
    fn layout_handles_tiny_windows() {
        let (chrome, content) = layout_bounds(PhysicalSize::new(400, 20), 1.0);
        assert_eq!(logical(&chrome).3, 20.0);
        assert!(logical(&content).3 >= 1.0);
    }

    #[test]
    fn layout_ignores_invalid_scale_factor() {
        let (chrome, _) = layout_bounds(PhysicalSize::new(800, 600), 0.0);
        assert_eq!(logical(&chrome).2, 800.0);
    }

    #[test]
    fn find_bar_shrinks_the_page_area() {
        let (chrome, content) = layout_bounds_for(PhysicalSize::new(1200, 800), 1.0, true);
        assert_eq!(logical(&chrome), (0.0, 0.0, 1200.0, 104.0));
        assert_eq!(logical(&content), (0.0, 104.0, 1200.0, 696.0));
    }

    #[test]
    fn zoom_step_zooms_clamps_and_resets() {
        assert_eq!(zoom_step(1.0, 1), 1.1);
        assert_eq!(zoom_step(1.1, 1), 1.21);
        assert_eq!(zoom_step(1.0, -1), 0.91);
        assert_eq!(zoom_step(1.0, 0), 1.0);
        assert_eq!(zoom_step(2.9, 1), MAX_ZOOM);
        assert_eq!(zoom_step(0.55, -1), MIN_ZOOM);
        assert_eq!(zoom_step(2.9, 0), 1.0);
    }

    #[test]
    fn find_status_maps_probe_results() {
        assert_eq!(
            find_status_from_result(r#"{"found":true,"count":3}"#),
            "3 matches"
        );
        assert_eq!(
            find_status_from_result(r#"{"found":true,"count":1}"#),
            "1 match"
        );
        assert_eq!(
            find_status_from_result(r#"{"found":true,"count":0}"#),
            "Match found"
        );
        assert_eq!(
            find_status_from_result(r#"{"found":false,"count":0}"#),
            "No matches"
        );
        assert_eq!(
            find_status_from_result(r#""{\"found\":true,\"count\":2}""#),
            "2 matches"
        );
        assert_eq!(find_status_from_result("null"), "");
        assert_eq!(find_status_from_result("garbage"), "");
    }

    #[test]
    fn cycle_tab_wraps_around() {
        assert_eq!(cycle_tab_index(0, 3, 1), Some(1));
        assert_eq!(cycle_tab_index(2, 3, 1), Some(0));
        assert_eq!(cycle_tab_index(0, 3, -1), Some(2));
        assert_eq!(cycle_tab_index(1, 1, 1), None);
        assert_eq!(cycle_tab_index(5, 3, 1), None);
    }

    #[test]
    fn tab_numbers_follow_shortcut_rules() {
        assert_eq!(tab_index_for_number(1, 4), Some(0));
        assert_eq!(tab_index_for_number(4, 4), Some(3));
        assert_eq!(tab_index_for_number(5, 4), None);
        assert_eq!(tab_index_for_number(9, 4), Some(3));
        assert_eq!(tab_index_for_number(9, 1), Some(0));
        assert_eq!(tab_index_for_number(0, 4), None);
        assert_eq!(tab_index_for_number(1, 0), None);
    }

    #[test]
    fn memory_saver_candidate_rules() {
        assert!(is_memory_saver_candidate(
            false,
            true,
            false,
            false,
            "https://a.example"
        ));
        assert!(!is_memory_saver_candidate(
            true,
            true,
            false,
            false,
            "https://a.example"
        ));
        assert!(!is_memory_saver_candidate(
            false,
            false,
            false,
            false,
            "https://a.example"
        ));
        assert!(!is_memory_saver_candidate(
            false,
            true,
            true,
            false,
            "https://a.example"
        ));
        assert!(!is_memory_saver_candidate(
            false,
            true,
            false,
            true,
            "https://a.example"
        ));
        assert!(!is_memory_saver_candidate(
            false,
            true,
            false,
            false,
            "about:blank"
        ));
        assert!(is_memory_saver_candidate(
            false,
            true,
            false,
            false,
            "file:///tmp/x.html"
        ));
    }

    #[test]
    fn session_tokens_are_fresh() {
        let first = session_token();
        let second = session_token();
        assert_eq!(first.len(), 16);
        assert_eq!(second.len(), 16);
        assert_ne!(first, second);
    }

    #[test]
    fn settings_payload_applies_known_values() {
        let current = Settings::default();
        let payload = SettingsPayload {
            home_url: "  example.com ".into(),
            search_engine: "brave".into(),
            memory_saver: false,
        };
        let next = payload.apply(&current);
        assert_eq!(next.home_url, "example.com");
        assert_eq!(next.search_engine, SearchEngine::Brave);
        assert!(!next.memory_saver);
    }

    #[test]
    fn settings_payload_defaults_memory_saver_to_on() {
        let payload: SettingsPayload =
            serde_json::from_str(r#"{"home_url":"","search_engine":"duckduckgo"}"#).unwrap();
        assert!(payload.memory_saver);
    }

    #[test]
    fn settings_payload_falls_back_on_empty_or_unknown_values() {
        let current = Settings {
            home_url: "https://start.example".into(),
            search_engine: SearchEngine::Bing,
            memory_saver: true,
        };
        let payload = SettingsPayload {
            home_url: "   ".into(),
            search_engine: "nope".into(),
            memory_saver: true,
        };
        let next = payload.apply(&current);
        assert_eq!(next.home_url, DEFAULT_HOME);
        assert_eq!(next.search_engine, SearchEngine::Bing);
        assert!(next.memory_saver);
    }

    #[test]
    fn closed_tab_stack_is_bounded_and_filtered() {
        let mut closed = Vec::new();
        remember_closed_tab(&mut closed, "about:blank");
        remember_closed_tab(&mut closed, "https://a.example");
        remember_closed_tab(&mut closed, "https://a.example");
        assert_eq!(closed, vec!["https://a.example"]);
        for i in 0..20 {
            remember_closed_tab(&mut closed, &format!("https://e{i}.example"));
        }
        assert_eq!(closed.len(), MAX_CLOSED_TABS);
        assert_eq!(closed.last().unwrap(), "https://e19.example");
        assert!(!closed.contains(&"https://a.example".to_string()));
    }

    #[test]
    fn init_script_carries_the_token() {
        let script = content_init_script("deadbeefcafebabe");
        assert!(script.contains("'deadbeefcafebabe'"));
        assert!(!script.contains("__RONDONE_TOKEN__"));
    }
}
