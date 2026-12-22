# Rondone

**The smallest, fastest cross-platform web browser shell.**

Rondone is a native desktop browser written in Rust. It renders pages with the
web engine already shipped by the operating system — WebKit on macOS, WebView2
on Windows, WebKitGTK on Linux — so the entire browser is a **~895 KB** binary
with no bundled engine to download or update.

> Named after the *rondone* (the common swift), the fastest bird in level
> flight: tiny, built to fly, and always in the air.

## Status

Version 0.6.0:

- Minimal, theme-aware browser chrome (light/dark follows the system)
- Tabs: tab strip with new / select / close, per-tab history navigation state;
  `target="_blank"` links and `window.open` open in a new tab
- Session restore: open tabs and window geometry (size, maximized) are saved to
  `session.json`; on restart the first tab loads and the others stay blank and
  hidden until you pick them (no page load, no network)
- Address bar: accepts URLs, bare host names (`example.com`), `localhost`
  addresses, and search queries
- Back / Forward / Reload / Home, Fullscreen (`F11` / `Ctrl+Cmd+F`); the reload
  button becomes Stop while loading (also `Esc` on a loading page)
- Reopen the last closed tab with `Cmd/Ctrl + Shift + T` (bounded in-memory
  stack of 10)
- Downloads saved automatically to `~/Downloads` with sanitised, collision-free
  names, listed in a downloads panel (pending / done / failed) with an
  "Open folder" action
- Bookmarks: star toggle in the toolbar (`Cmd/Ctrl + D`) and a bookmarks panel
  to open or remove entries, saved to `bookmarks.json`
- Settings panel (search engine, home page) saved to `settings.json`; both
  panels share one lazily created overlay webview that is dropped when closed
- App icon rendered by `scripts/make-icon.py` (no binary assets): embedded as
  raw RGBA for the Windows/X11 window icon and turned into `AppIcon.icns` for
  the macOS bundle
- Keyboard shortcuts that work while a page has focus
- Browsing history persisted as JSON; all state files are written atomically
- Hardened IPC bridge: pages cannot drive the browser through `window.ipc`
- Scripted `--smoke` mode that drives the real chrome DOM end-to-end (for CI)

## Measured on the development machine

| Metric | Value |
|---|---|
| Release binary (macOS x86_64, LTO + strip) | 895 KB |
| Universal `.app` bundle (x86_64 + arm64, with icon) | 1.9 MB |
| Clean build from scratch (4 cores) | ~3 min |

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Cmd/Ctrl + L` | Focus the address bar |
| `Cmd/Ctrl + R` | Reload |
| `Cmd/Ctrl + D` | Bookmark / unbookmark the current page |
| `Cmd/Ctrl + T` | New tab |
| `Cmd/Ctrl + Shift + T` | Reopen the last closed tab |
| `Cmd/Ctrl + W` | Close the active tab (closes the window on the last tab) |
| `Cmd/Ctrl + [` / `Alt + ←` | Back |
| `Cmd/Ctrl + ]` / `Alt + →` | Forward |
| `F11` / `Ctrl+Cmd+F` | Toggle fullscreen |
| `Esc` | Leave the address bar, stop a loading page, or close a panel |

## Build and run

Requirements: a recent stable Rust toolchain (`rustc >= 1.85`).

```sh
cargo run --release                       # opens about:blank
cargo run --release -- example.com        # opens https://example.com
cargo run --release -- "rust browser"     # searches the web
```

### Platform dependencies

- **macOS**: none (Xcode Command Line Tools are enough; WebKit is part of the OS)
- **Windows**: the WebView2 Runtime (preinstalled on Windows 11 and most Windows 10 machines)
- **Linux**: `libwebkit2gtk-4.1-dev`, `libgtk-3-dev`, `libsoup-3.0-dev` (Debian/Ubuntu names) at build time,
  and WebKitGTK 4.1 at runtime. On Wayland sessions Rondone runs through XWayland.

### Tests

```sh
cargo test --workspace
cargo clippy --workspace --all-targets
```

### End-to-end smoke test

`--smoke` loads a URL, waits for the page to finish loading, probes the chrome
and the page viewport, then clicks the real "new tab" button, checks that a
second tab appeared, clicks its close button and checks that the original tab
is active again. Every step travels through the same DOM and IPC paths real
input uses.

```sh
./target/release/rondone --smoke https://example.com
# SMOKE OK url=https://example.com/ title="Example Domain" content=1200x605 tabs=1 elapsed_ms=812
```

Exit code is `0` on success and `1` on timeout, state-sync mismatch or tab
bookkeeping failure.

### macOS universal bundle

```sh
./scripts/package-macos.sh
# dist/Rondone.app — universal (x86_64 arm64)
```

## Configuration and data

| File | Location |
|---|---|
| `settings.json` | macOS `~/Library/Application Support/rondone/` · Windows `%APPDATA%\rondone\` · Linux `$XDG_CONFIG_HOME/rondone/` (or `~/.config/rondone/`) |
| `history.json` | same directory |
| `session.json` | same directory — URLs of the open tabs (max 16) and window size/maximized state, restored on the next launch |
| `bookmarks.json` | same directory — bookmarks (max 500), toggled with the star or `Cmd/Ctrl + D` |

`settings.json` is written by the settings overlay (sliders button in the
toolbar):

```json
{
  "home_url": "about:blank",
  "search_engine": "duckduckgo"
}
```

Supported search engines: `duckduckgo` (default), `google`, `bing`, `brave`, `startpage`.

Set `RONDONE_LOG=1` to print lifecycle events to stderr.

## Architecture

```
crates/
  rondone-core/   Pure logic, no platform code: address resolution, search
                  engines, settings, history, config paths, tab labels.
                  Fully unit tested.
  rondone/        Desktop shell:
                    app.rs      winit event loop, tabs, chrome, overlay, IPC
                    smoke.rs    pure state machine driving the --smoke run
                    chrome.html     tab strip + toolbar (72 px total)
                    settings.html   settings panel
                    bookmarks.html  bookmarks panel
                    downloads.html  downloads panel
                    icon.rs         embedded window icon (raw RGBA)
                    shortcuts.rs    script injected into pages (token)
scripts/
  package-macos.sh
```

Design notes:

- One wry webview per tab, added as a child of the window content view
  (`build_as_child`); inactive tabs are hidden with `set_visible(false)` and
  closing a tab drops its webview, which removes it from the window.
- The chrome is ordinary HTML/CSS/JS in its own webview above the tabs: it
  costs no extra binary size and adapts to system theme and DPI automatically.
  The settings overlay is a lazily created third webview covering the page area.
- The injected page script carries a per-session random token. Pages can reach
  `window.ipc`, but the host ignores any message without that token, outside
  the shortcut action whitelist, or coming from a background tab.
- A 15 s watchdog clears the loading indicator when a navigation never commits
  (DNS or TLS failures produce no load events in WebKit-based engines).
- Restored tabs are created hidden and empty with a pending URL and only load
  when first activated; the panel overlay webview is dropped when closed.
  Window size and maximized state are stored in `session.json` (clamped in
  `rondone-core`) and restored before the first tab is created.
  Idle footprint stays that of a single open page (measured: 86.7 MB RSS with
  three restored tabs vs 86.8 MB with one open page).
- Downloads: the destination is always rebuilt inside the downloads directory
  from a sanitised file name (`sanitize_filename` drops path separators and
  control characters, `unique_path` adds ` (n)` on collisions). Both helpers are
  pure and unit tested.
- `settings.json`, `history.json`, `session.json` and `bookmarks.json` are
  written through a temporary file plus rename (`fsutil::write_atomic`), so a
  crash cannot leave a truncated file behind.
- The bookmarks panel receives the list as JSON and builds rows with
  `textContent` only (page titles cannot inject markup). Bookmark toggling is
  pure logic in `rondone-core::bookmarks` (dedupe, http/https only, cap 500).
- Chrome state updates are cached (`last_state_json`) and skipped when nothing
  changed and the chrome page has already reported ready.
- The downloads panel lists the current session's downloads kept in memory
  (50 entries max); the files themselves are saved by the download handlers.
- `scripts/make-icon.py` draws the icon with signed distance fields and writes
  either raw RGBA (embedded with `include_bytes!`) or PNG files for the macOS
  iconset; `scripts/package-macos.sh` builds `AppIcon.icns` with `iconutil`.

## Known limitations

- One window; no tab reordering or tab dragging
- Downloads panel has no progress indicator and only covers the current
  session (files stay in `~/Downloads`)
- Bookmarks panel only opens/removes entries (no search, rename or folders)
- No autofill or password manager
- On Linux only X11/XWayland is supported (wry child webviews)
- On Windows the release build uses the GUI subsystem (no console window);
  `console.rs` attaches to the parent console for CLI modes or redirects
  stdio to `NUL`. This is type-checked with `cargo check --release --target
  x86_64-pc-windows-msvc` but has not been run on Windows yet.
- arm64 builds of the macOS bundle are cross-compiled: CI will run them

## License

MIT — see [LICENSE](LICENSE).
