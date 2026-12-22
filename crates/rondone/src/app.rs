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
    display_label, file_name_from_url, resolve_input, sanitize_filename, unique_path, Bookmarks,
    History, SearchEngine, Session, Settings, Vault, WindowPosition, WindowState,
};
use serde::{Deserialize, Serialize};
use winit::application::ApplicationHandler;
use winit::dpi::PhysicalSize;
use winit::event::{StartCause, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop, EventLoopProxy};
use winit::window::{Fullscreen, Window, WindowId};
use wry::dpi::{LogicalPosition, LogicalSize};
use wry::{Rect, WebView, WebViewBuilder};

use crate::chrome::{BOOKMARKS_HTML, CHROME_HTML, CREDENTIALS_HTML, DOWNLOADS_HTML, SETTINGS_HTML};
use crate::cli::Cli;
use crate::icon;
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
        }
    }
}

/// Actions a web page is allowed to trigger (keyboard shortcuts and
/// `target="_blank"`). Anything else is ignored.
const CONTENT_ACTIONS: [&str; 12] = [
    "focus_address",
    "reload",
    "stop",
    "back",
    "forward",
    "close_tab",
    "new_tab",
    "reopen_tab",
    "toggle_fullscreen",
    "toggle_bookmark",
    "credentials_lookup",
    "credentials_capture",
];

/// Which panel the overlay webview is currently showing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum OverlayKind {
    Settings,
    Bookmarks,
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
}

/// Events delivered to the winit event loop from webview callbacks.
#[derive(Debug, Clone)]
pub enum UserEvent {
    ChromeIpc(String),
    OverlayIpc(String),
    ContentIpc { tab: TabId, raw: String },
    TitleChanged { tab: TabId, title: String },
    LoadStarted { tab: TabId, url: String },
    LoadFinished { tab: TabId, url: String },
    SmokeTick,
    SmokeChromeProbe(String),
    SmokeContentProbe(String),
    SmokeTimeout,
    DownloadStarted { url: String, path: PathBuf },
    DownloadFinished { url: String, ok: bool },
}

struct Tab {
    id: TabId,
    webview: WebView,
    url: String,
    title: String,
    loading: bool,
    can_back: bool,
    can_forward: bool,
    /// URL restored from the last session, loaded the first time the tab is shown.
    pending_url: Option<String>,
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
    let scale = if scale_factor > 0.0 {
        scale_factor
    } else {
        1.0
    };
    let width = (size.width as f64 / scale).max(1.0);
    let height = (size.height as f64 / scale).max(1.0);
    let chrome_height = CHROME_HEIGHT.min(height);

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
        Some(layout_bounds(window.inner_size(), window.scale_factor()).1)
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
                if let Err(err) = self.create_lazy_tab(url) {
                    eprintln!("rondone: cannot restore tab {url}: {err}");
                }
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

        self.log(format_args!("ui ready"));
        Ok(())
    }

    fn build_webview(
        &self,
        start_url: Option<&str>,
        visible: bool,
        id: TabId,
    ) -> Result<WebView, Box<dyn std::error::Error>> {
        let window = self
            .window
            .clone()
            .ok_or("cannot create a tab before the window")?;
        let (_, content_bounds) = layout_bounds(window.inner_size(), window.scale_factor());

        let ipc_proxy = self.proxy.clone();
        let title_proxy = self.proxy.clone();
        let load_proxy = self.proxy.clone();
        let downloads_proxy = self.proxy.clone();
        let downloads_started_proxy = self.proxy.clone();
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
            });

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
        let id = self.next_tab_id;
        let webview = self.build_webview(Some(url), activate, id)?;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            webview,
            url: url.to_string(),
            title: String::new(),
            loading: true,
            can_back: false,
            can_forward: false,
            pending_url: None,
        });
        self.log(format_args!("tab {id} created url={url}"));

        if activate {
            self.activate(id);
        }
        self.save_session();
        Ok(id)
    }

    /// Create a hidden, empty tab that loads `url` only the first time it is
    /// shown: restored tabs cost no page load and no network until picked.
    fn create_lazy_tab(&mut self, url: &str) -> Result<TabId, Box<dyn std::error::Error>> {
        let id = self.next_tab_id;
        let webview = self.build_webview(None, false, id)?;
        self.next_tab_id += 1;
        self.tabs.push(Tab {
            id,
            webview,
            url: url.to_string(),
            title: String::new(),
            loading: false,
            can_back: false,
            can_forward: false,
            pending_url: Some(url.to_string()),
        });
        self.log(format_args!("tab {id} restored lazily url={url}"));
        self.save_session();
        Ok(id)
    }

    fn activate(&mut self, id: TabId) {
        let Some(index) = self.tab_index(id) else {
            return;
        };
        for (i, tab) in self.tabs.iter().enumerate() {
            let _ = tab.webview.set_visible(i == index);
        }
        self.active = Some(id);
        self.discard_overlay();
        let pending = self.tabs[index].pending_url.take();
        if let Some(url) = pending {
            self.tabs[index].url = url.clone();
            self.tabs[index].loading = true;
            if let Err(err) = self.tabs[index].webview.load_url(&url) {
                eprintln!("rondone: cannot load {url}: {err}");
            }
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
        // Dropping the webview removes it from the window.
        self.tabs.remove(index);
        remember_closed_tab(&mut self.closed_tabs, &url);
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
        match self.create_tab(&url, true) {
            Ok(_) => {
                if url == "about:blank" {
                    self.focus_address();
                }
            }
            Err(err) => eprintln!("rondone: cannot create tab: {err}"),
        }
    }

    fn load_in_active(&mut self, url: &str) {
        if let Some(index) = self.active_index() {
            if let Err(err) = self.tabs[index].webview.load_url(url) {
                eprintln!("rondone: cannot load {url}: {err}");
            }
            self.tabs[index].url = url.to_string();
            self.tabs[index].loading = true;
        }
        self.focus_content();
        self.arm_loading_deadline();
        self.push_state();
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
            let _ = self.tabs[index].webview.focus();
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
        let Some(tab) = self.tabs.get(index) else {
            return;
        };
        let can_back = tab.webview.can_go_back().unwrap_or(false);
        let can_forward = tab.webview.can_go_forward().unwrap_or(false);
        let tab = &mut self.tabs[index];
        tab.can_back = can_back;
        tab.can_forward = can_forward;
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
        let (_, content_bounds) = layout_bounds(window.inner_size(), window.scale_factor());
        let html = match kind {
            OverlayKind::Settings => SETTINGS_HTML,
            OverlayKind::Bookmarks => BOOKMARKS_HTML,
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
            let _ = self.tabs[index].webview.evaluate_script("window.stop()");
            self.tabs[index].loading = false;
        }
        self.loading_deadline = None;
        self.push_state();
    }

    fn reopen_closed_tab(&mut self) {
        let Some(url) = self.closed_tabs.pop() else {
            return;
        };
        self.log(format_args!("reopen closed tab url={url}"));
        self.new_tab(Some(url));
    }

    fn open_downloads_folder(&self) {
        let program = if cfg!(target_os = "macos") {
            "open"
        } else if cfg!(windows) {
            "explorer"
        } else {
            "xdg-open"
        };
        if let Err(err) = std::process::Command::new(program)
            .arg(&self.downloads_dir)
            .spawn()
        {
            eprintln!("rondone: cannot open the downloads folder: {err}");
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
            let script = format!("window.__rondoneVault && window.__rondoneVault.fill({payload})");
            let _ = self.tabs[index].webview.evaluate_script(&script);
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
            let payload =
                serde_json::json!({ "username": username, "password": password }).to_string();
            let script = format!("window.__rondoneVault && window.__rondoneVault.fill({payload})");
            let _ = self.tabs[index].webview.evaluate_script(&script);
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
                if let Some(index) = self.active_index() {
                    let _ = self.tabs[index].webview.go_back();
                }
                self.focus_content();
            }
            "forward" => {
                if let Some(index) = self.active_index() {
                    let _ = self.tabs[index].webview.go_forward();
                }
                self.focus_content();
            }
            "reload" => {
                if let Some(index) = self.active_index() {
                    let _ = self.tabs[index].webview.reload();
                }
                self.arm_loading_deadline();
                self.focus_content();
            }
            "home" => self.go_home(),
            "new_tab" => self.new_tab(None),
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
            "open_downloads" => self.open_overlay(OverlayKind::Downloads),
            "open_credentials" => self.open_overlay(OverlayKind::Credentials),
            "toggle_bookmark" => self.toggle_bookmark(),
            "toggle_fullscreen" => self.toggle_fullscreen(),
            "stop" => self.stop_active(),
            "reopen_tab" => self.reopen_closed_tab(),
            "credential_save" => self.save_pending_credential(),
            "credential_dismiss" => self.dismiss_pending_credential(),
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

        match message.action.as_str() {
            "focus_address" => self.focus_address(),
            "reload" => {
                if let Some(index) = self.active_index() {
                    let _ = self.tabs[index].webview.reload();
                }
                self.arm_loading_deadline();
                self.focus_content();
            }
            "back" => {
                if let Some(index) = self.active_index() {
                    let _ = self.tabs[index].webview.go_back();
                }
                self.focus_content();
            }
            "forward" => {
                if let Some(index) = self.active_index() {
                    let _ = self.tabs[index].webview.go_forward();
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
                self.new_tab(url);
            }
            "toggle_fullscreen" => self.toggle_fullscreen(),
            "toggle_bookmark" => self.toggle_bookmark(),
            "stop" => self.stop_active(),
            "reopen_tab" => self.reopen_closed_tab(),
            "credentials_lookup" => self.handle_credential_lookup(tab, &message.value),
            "credentials_capture" => self.handle_credential_capture(&message.value),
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
            "settings_close" | "bookmarks_close" | "downloads_close" | "credentials_close" => {
                self.close_overlay()
            }
            "downloads_open_folder" => self.open_downloads_folder(),
            "credential_use" => self.use_saved_credential(&message.value),
            "credential_remove" => self.remove_saved_credential(&message.value),
            "bookmark_open" => {
                self.close_overlay();
                if let Some(url) = resolve_input(&message.value, self.settings.search_engine) {
                    self.load_in_active(&url);
                }
            }
            "bookmark_remove" => self.remove_bookmark(&message.value),
            _ => {}
        }
    }

    fn relayout(&mut self, size: PhysicalSize<u32>) {
        let Some(window) = &self.window else { return };
        let (chrome_bounds, content_bounds) = layout_bounds(size, window.scale_factor());
        if let Some(chrome) = &self.chrome {
            let _ = chrome.set_bounds(chrome_bounds);
        }
        for tab in &self.tabs {
            let _ = tab.webview.set_bounds(content_bounds);
        }
        if let Some(overlay) = &self.overlay {
            let _ = overlay.set_bounds(content_bounds);
        }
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
        let proxy = self.proxy.clone();
        let sent = self.tabs[index]
            .webview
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
            if let Some(deadline) = self.loading_deadline {
                if Instant::now() >= deadline {
                    self.loading_deadline = None;
                    for tab in &mut self.tabs {
                        tab.loading = false;
                    }
                    self.push_state();
                    self.log(format_args!("load did not commit within timeout"));
                }
            }
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        #[cfg(target_os = "linux")]
        while gtk::events_pending() {
            gtk::main_iteration_do(false);
        }
        match self.loading_deadline {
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
                let url = self.tabs[index].url.clone();
                self.record_history(&url, &title);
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
                self.tabs[index].url = url;
                self.tabs[index].title.clear();
                self.refresh_navigation_state(index);
                if self.active == Some(tab) {
                    self.apply_window_title();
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
                    self.refresh_navigation_state(index);
                    self.push_state();
                    let title = self.tabs[index].title.clone();
                    self.record_history(&url, &title);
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
        };
        let next = payload.apply(&current);
        assert_eq!(next.home_url, "example.com");
        assert_eq!(next.search_engine, SearchEngine::Brave);
    }

    #[test]
    fn settings_payload_falls_back_on_empty_or_unknown_values() {
        let current = Settings {
            home_url: "https://start.example".into(),
            search_engine: SearchEngine::Bing,
        };
        let payload = SettingsPayload {
            home_url: "   ".into(),
            search_engine: "nope".into(),
        };
        let next = payload.apply(&current);
        assert_eq!(next.home_url, DEFAULT_HOME);
        assert_eq!(next.search_engine, SearchEngine::Bing);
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
