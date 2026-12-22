# Rondone

**The smallest, fastest cross-platform web browser shell.**

Rondone is a native desktop browser written in Rust. It renders pages with the
web engine already shipped by the operating system — WebKit on macOS, WebView2
on Windows, WebKitGTK on Linux — so the entire browser is a **~810 KB** binary
with no bundled engine to download or update.

> Named after the *rondone* (the common swift), the fastest bird in level
> flight: tiny, built to fly, and always in the air.

## Status

Version 0.2.0:

- Minimal, theme-aware browser chrome (light/dark follows the system)
- Tabs: tab strip with new / select / close, per-tab history navigation state;
  `target="_blank"` links and `window.open` open in a new tab
- Address bar: accepts URLs, bare host names (`example.com`), `localhost`
  addresses, and search queries
- Back / Forward / Reload / Home
- Settings overlay (search engine, home page) saved to `settings.json`
- Keyboard shortcuts that work while a page has focus
- Browsing history persisted as JSON
- Hardened IPC bridge: pages cannot drive the browser through `window.ipc`
- Scripted `--smoke` mode that drives the real chrome DOM end-to-end (for CI)

## Measured on the development machine

| Metric | Value |
|---|---|
| Release binary (macOS x86_64, LTO + strip) | 813 KB |
| Universal `.app` bundle (x86_64 + arm64) | 1.6 MB |
| Clean build from scratch (4 cores) | ~3 min |

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Cmd/Ctrl + L` | Focus the address bar |
| `Cmd/Ctrl + R` | Reload |
| `Cmd/Ctrl + T` | New tab |
| `Cmd/Ctrl + W` | Close the active tab (closes the window on the last tab) |
| `Cmd/Ctrl + [` / `Alt + ←` | Back |
| `Cmd/Ctrl + ]` / `Alt + →` | Forward |
| `Esc` | Leave the address bar (or close settings) |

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
                    settings.html   settings overlay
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

## Known limitations

- One window; no session restore, tab reordering or tab dragging
- No download manager, bookmarks UI or autofill
- On Linux only X11/XWayland is supported (wry child webviews)
- On Windows the release binary opens a console window (GUI subsystem switch is
  planned with the installer)
- arm64 builds of the macOS bundle are cross-compiled: CI will run them

## License

MIT — see [LICENSE](LICENSE).
