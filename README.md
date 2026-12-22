# Rondone

**The smallest, fastest cross-platform web browser shell.**

Rondone is a native desktop browser written in Rust. It renders pages with the
web engine already shipped by the operating system — WebKit on macOS, WebView2
on Windows, WebKitGTK on Linux — so the entire browser is a **~790 KB** binary
with no bundled engine to download or update.

> Named after the *rondone* (the common swift), the fastest bird in level
> flight: tiny, built to fly, and always in the air.

## Status

Version 0.1.0 — first working milestone (single-window browser):

- Minimal, theme-aware browser chrome (light/dark follows the system)
- Address bar: accepts URLs, bare host names (`example.com`), `localhost`
  addresses, and search queries
- Back / Forward / Reload / Home
- Keyboard shortcuts that work while a page has focus
- Browsing history and settings persisted as JSON
- Hardened IPC bridge: pages cannot drive the browser through `window.ipc`
- `--smoke` mode used to verify the browser end-to-end in CI

## Measured on the development machine

| Metric | Value |
|---|---|
| Release binary (macOS x86_64, LTO + strip) | 789 KB |
| Universal `.app` bundle (x86_64 + arm64) | 1.6 MB |
| Clean build from scratch (4 cores) | ~3 min |
| Resident memory after first page load | ~87 MB (WebKit content process excluded) |

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Cmd/Ctrl + L` | Focus the address bar |
| `Cmd/Ctrl + R` | Reload |
| `Cmd/Ctrl + [` / `Alt + ←` | Back |
| `Cmd/Ctrl + ]` / `Alt + →` | Forward |
| `Cmd/Ctrl + W` | Close the window |
| `Esc` | Leave the address bar |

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

`--smoke` loads a URL, waits for the page to finish loading, inspects the chrome
through the same IPC bridge real input uses, prints the result and exits.

```sh
./target/release/rondone --smoke https://example.com
# SMOKE OK url=https://example.com/ title="Example Domain" content=1200x637 elapsed_ms=812
```

Exit code is `0` on success and `1` on timeout or state-sync mismatch.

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

`settings.json`:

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
                  engines, settings, history, config paths. Fully unit tested.
  rondone/        Desktop shell: winit event loop, two wry webviews
                  (40 px chrome on top, page below), IPC, CLI, smoke test.
scripts/
  package-macos.sh
```

Design notes:

- The browser chrome is ordinary HTML/CSS/JS rendered in a second webview: it
  costs no extra binary size and adapts to system theme and DPI automatically.
- The page view is created with `build_as_child`, like the chrome: both stay
  attached to the window's content view on every platform.
- The injected page script carries a per-session random token. Pages can reach
  `window.ipc`, but the host ignores any message without that token or outside
  the shortcut action whitelist.
- A 15 s watchdog clears the loading indicator when a navigation never commits
  (DNS or TLS failures produce no load events in WebKit-based engines).

## Known limitations

- One window, one tab (no tab strip yet)
- No download manager, bookmarks UI, settings UI or autofill
- Links with `target="_blank"` and `window.open` open in the current view
- On Linux only X11/XWayland is supported (wry child webviews)
- On Windows the release binary opens a console window (GUI subsystem switch is
  planned with the installer)
- arm64 builds of the macOS bundle are cross-compiled: CI will run them

## License

MIT — see [LICENSE](LICENSE).
