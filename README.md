# Rondone

[![CI](https://github.com/andrewilly/rondone/actions/workflows/ci.yml/badge.svg)](https://github.com/andrewilly/rondone/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.85%2B-orange)

**The smallest, fastest cross-platform web browser shell.**

Rondone is a native desktop browser written in Rust. It renders pages with the
web engine already shipped by the operating system — WebKit on macOS, WebView2
on Windows, WebKitGTK on Linux — so the whole browser is a **~990 KB** binary
with no bundled engine to download, patch or update.

> Named after the *rondone* (the common swift), the fastest bird in level
> flight: tiny, built to fly, and always in the air.

---

## Why Rondone

- **Tiny** — a single ~990 KB executable; the `.app` bundle is about 1.1 MB
  on Intel macOS. No Chromium, no Electron, no runtime to ship.
- **Fast** — the engine is the OS web engine, already in memory on most
  machines; the browser adds a 72 px HTML chrome on top of it.
- **Native everywhere** — one Rust codebase for macOS (Intel + Apple Silicon),
  Windows and Linux.
- **Lean by design** — restored tabs stay empty and hidden until picked, panel
  webviews are destroyed when closed, and state updates are de-duplicated.
- **Private by default** — no telemetry, no accounts, no background services.

---

## Features

| Area | What you get |
|---|---|
| **Tabs** | Tab strip with new / select / close; per-tab history navigation; `target="_blank"` and `window.open` open a new tab; reopen closed tab (`Cmd/Ctrl+Shift+T`) |
| **Navigation** | Address bar with URL, host name, `localhost` and search-query resolution; Back / Forward / Reload / Home / Stop; 5 search engines |
| **Session** | Open tabs and window geometry (size, maximized) restored on the next launch; extra tabs load lazily on first activation |
| **Bookmarks** | Star toggle in the toolbar (`Cmd/Ctrl+D`) and a bookmarks panel to open or remove entries |
| **Downloads** | Automatic save to `~/Downloads` with sanitised, collision-free file names; session download list with an "Open folder" action |
| **Credentials** | Encrypted password vault (AES-256-GCM): a toolbar prompt offers to save logins, forms are filled automatically (most recent account, or the account matching a typed username), and a saved-logins panel fills or removes entries |
| **Desktop integration** | Window icon and geometry (size, position, maximized) restored on launch; the Windows `.exe` embeds the app icon and version metadata; the macOS bundle ships `AppIcon.icns`; on macOS the page user agent mirrors the installed Safari so sites that sniff the browser (e.g. Gmail) keep working |
| **Panels** | Settings (search engine, home page) and bookmarks and downloads panels share one lazily-created overlay webview |
| **Look & feel** | Minimal, theme-aware chrome that follows the system light/dark setting and DPI scaling |
| **Data** | JSON files written atomically (temp file + rename); settings, history, bookmarks, session and window geometry persist across restarts |

---

## Measurements

| Metric | Value |
|---|---|
| Release binary, macOS x86_64 (LTO + strip) | 996 KB |
| Intel-only `.app` bundle | 1.1 MB (zip: 570 KB) |
| Universal `.app` bundle (x86_64 + arm64) | 2.1 MB (zip: 1.0 MB) |
| Unit tests | 101 (69 core + 32 shell) |
| Clean build from scratch (4 cores) | ~3 minutes |

### Compared with Safari and Firefox

Measured on an Intel MacBook Pro (Core i5-3210M, 4 cores, 16 GB, macOS 26.7.4)
with local HTTP pages only: `blank` (empty page) and `page` (169 KB of HTML:
900 paragraphs, a 300-row table, 3 images). Values 15 s after launch, summing
resident memory of the main process plus web-content and network helper
processes (attributed by diffing `ps` snapshots taken before/after launch).
Chrome was not installed on the test machine.

| Browser | Version | Processes | RSS blank | RSS page | CPU first 15 s | Launch to page load |
|---|---|---|---|---|---|---|
| **Rondone** | 0.7.2 | **4** | **220 MB** | **230 MB** | **4.3 s** | **~3.1 s** |
| Safari | 27.3 | 12 | 627 MB | 667 MB | 22.2 s | ~9.5 s |
| Firefox | 160 | 11 | 1810 MB | 2046 MB | 24.3 s | not measured |

| Install size | |
|---|---|
| Rondone, universal `.app` (Intel-only) | **2.1 MB** (1.1 MB) |
| Safari app bundle (WebKit lives in the system shared cache) | 29 MB |
| Firefox | 526 MB |

How to read these numbers:

- Rondone renders with the same system WebKit as Safari — the engine is the one
  already in the OS — so Rondone only adds its shell (~82 MB), its HTML chrome
  (~50 MB), the page content process (~50 MB) and the network process (~37 MB):
  about **one third of Safari's resident memory** and **one fifth of Firefox's**
  for the same page, with **4 processes instead of 12 / 11**.
- The biggest part of Rondone's own cost is the HTML chrome running in a second
  WebContent process (~50 MB); a native chrome is the next optimisation target.
- Launch is *launch → page load finished* for Rondone (`--smoke`, median of 3
  runs) and *launch → URL visible via AppleScript* for Safari (polling
  resolution ~0.3 s): different definitions, indicative only.
- Summing RSS double-counts shared libraries, inflating multi-process browsers
  (especially Firefox with 8 content processes mapping the same libraries).
  Single session, local pages, no network: numbers are indicative, not a
  statistical benchmark.

---

## Getting started

Requirements: a recent stable Rust toolchain (`rustc >= 1.85`).

```sh
cargo run --release                       # opens about:blank
cargo run --release -- example.com        # opens https://example.com
cargo run --release -- "rust browser"     # searches the web
```

### Platform requirements

| OS | Build requirements | Runtime |
|---|---|---|
| **macOS** | Xcode Command Line Tools | WebKit (part of the OS) |
| **Windows** | MSVC toolchain | WebView2 Runtime (preinstalled on Windows 11 and most Windows 10) |
| **Linux** | `libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev` (Debian/Ubuntu) | WebKitGTK 4.1; runs through X11/XWayland (X11 backend is selected automatically) |

### macOS application bundle

```sh
./scripts/package-macos.sh                              # universal (x86_64 + arm64)
RONDONE_ARCHS="x86_64" ./scripts/package-macos.sh       # Intel only, faster build
RONDONE_ARCHS="arm64"  ./scripts/package-macos.sh       # Apple Silicon only
```

The script builds the release binary, generates the app icon from
`scripts/make-icon.py`, creates `dist/Rondone.app` with an ad-hoc signature and
packs `dist/rondone-<version>-macos-<arch>.zip`.

### CI artifacts

The GitHub Actions workflow runs on every push:

- **ubuntu-22.04** and **windows-latest** (GitHub-hosted): unit tests, release
  build, CLI check; Linux also runs the smoke test under Xvfb.
- **macOS self-hosted** runner (label `macos-local`): unit tests, release build,
  universal binary via `lipo`, smoke test, and uploads the
  `rondone-macos-universal` artifact. It only runs on pushes and manual
  dispatches, never on `pull_request` events.

Build cache: cargo's incremental `target/` directory is kept both locally (the
packaging script reuses `target/release` for the host architecture and
`target/<triple>/release` for the other one) and on the self-hosted runner
(checkout keeps untracked files, so CI reuses its persistent `target/` instead
of uploading a cache every run).

---

## Keyboard shortcuts

| Shortcut | Action |
|---|---|
| `Cmd/Ctrl + L` | Focus the address bar |
| `Cmd/Ctrl + R` | Reload |
| `Cmd/Ctrl + T` | New tab |
| `Cmd/Ctrl + Shift + T` | Reopen the last closed tab |
| `Cmd/Ctrl + W` | Close the active tab (closes the window on the last tab) |
| `Cmd/Ctrl + D` | Bookmark / unbookmark the current page |
| `Cmd/Ctrl + [` / `Alt + ←` | Back |
| `Cmd/Ctrl + ]` / `Alt + →` | Forward |
| `F11` / `Ctrl+Cmd+F` | Toggle fullscreen |
| `Esc` | Leave the address bar, stop a loading page, or close a panel |

Shortcuts work both in the browser chrome and while a web page has focus.

---

## Configuration and data

All files live in one per-user directory:

| OS | Directory |
|---|---|
| macOS | `~/Library/Application Support/rondone/` |
| Windows | `%APPDATA%\rondone\` |
| Linux | `$XDG_CONFIG_HOME/rondone/` or `~/.config/rondone/` |

| File | Content |
|---|---|
| `settings.json` | `home_url` and `search_engine` (edited from the settings panel) |
| `history.json` | visited `http`/`https` pages, de-duplicated by URL, max 5 000 entries |
| `bookmarks.json` | bookmarked pages, max 500 entries |
| `session.json` | open tab URLs (max 16) and window geometry (size, position, maximized) |
| `vault.json` | credential vault sealed with AES-256-GCM (contains no plaintext) |
| `vault.key` | 32-byte vault key, hex-encoded, mode 0600 (same directory) |

```json
{
  "home_url": "about:blank",
  "search_engine": "duckduckgo"
}
```

Search engines: `duckduckgo` (default), `google`, `bing`, `brave`, `startpage`.

Environment variables:

- `RONDONE_LOG=1` — print lifecycle events to stderr.
- `RONDONE_USER_AGENT` — override the user agent used for pages (default: Safari-like on macOS, webview default elsewhere).

### Command line

```
rondone [OPTIONS] [URL]

  URL                        Address to open on startup (URL or search query)
  --smoke                    Load the URL, verify chrome and tabs, then exit (for CI)
  --smoke-timeout <SECONDS>  Timeout for --smoke (default: 20)
  -h, --help                 Print help
  -V, --version              Print version
```

Release builds on Windows use the GUI subsystem: double-clicking the executable
opens no console window, while `--help`, `--version` and `--smoke` still write to
the parent console when launched from a terminal.

---

## Security model

- **IPC from pages** — the injected shortcut script carries a per-session random
  token. `window.ipc` is reachable by every page, but the host ignores any
  message without the token, outside the shortcut action whitelist, or coming
  from a background tab.
- **Downloads** — destination file names are rebuilt inside the downloads
  directory from a sanitised name (path separators and control characters
  dropped, length bounded) and never overwrite an existing file.
- **Panels** — settings, bookmarks and downloads panels are local HTML built
  from embedded strings; page data (titles, URLs) is inserted with
  `textContent` only, so page content cannot inject markup.
- **Credentials** — passwords are stored only inside `vault.json`, encrypted
  with AES-256-GCM under a random 32-byte key kept in `vault.key` (mode 0600 on
  Unix, per-user profile ACLs on Windows). Only `https://` origins and loopback
  `http://localhost` / `127.0.0.1` / `[::1]` are accepted; the browser chrome
  never receives the password (the save prompt shows origin and username
  only); filled credentials are only sent back to the page that asked for its
  own origin; passwords are wiped from memory on drop (best effort).
- **Saved-logins panel** — receives only origins and usernames, never
  passwords; a fill request is resolved host-side and written straight into the
  active page form.
- **State files** — `settings.json`, `history.json`, `bookmarks.json`,
  `session.json` and `vault.json` are written through a temporary file plus
  rename, so a crash cannot leave a truncated file behind.
- **No network code of our own** — all HTTP(S), cookies, TLS and certificate
  handling is delegated to the OS web engine.

---

## Architecture

```
crates/
  rondone-core/       Pure logic, no platform code, fully unit tested
    search.rs           address resolution, search engines, tab labels
    settings.rs         settings.json
    history.rs          history.json
    bookmarks.rs        bookmarks.json
    session.rs          session.json (tabs + window geometry + position)
    vault.rs            credential vault: model, origin policy, AES-256-GCM seal/open
    downloads.rs        file-name sanitising, unique download paths
    paths.rs            per-OS config and downloads directories (no dirs crate)
    fsutil.rs           atomic file writes
  rondone/            Desktop shell
    app.rs              winit event loop, tabs, chrome, panel overlay, IPC
    smoke.rs            pure state machine driving the --smoke run
    chrome.html         tab strip + toolbar (72 px total)
    settings.html       settings panel
    bookmarks.html      bookmarks panel
    downloads.html      downloads panel
    credentials.html    saved-logins panel
    shortcuts.rs        script injected into pages (token-authenticated),
                        login form detection, autofill and capture
    secrets.rs          vault.key creation (0600) and key loading
    icon.rs             window icon embedded as raw RGBA
    build.rs            Windows resource embedding (icon.ico, version metadata)
    console.rs          Windows console attach for GUI-subsystem release builds
    cli.rs              argument parsing
scripts/
  package-macos.sh      macOS .app + zip builder (universal or single-arch)
  make-icon.py          procedural icon renderer (RGBA / PNG, no image libraries)
```

Design notes:

- **One webview per tab**, added as a child of the window content view
  (`build_as_child`); inactive tabs are hidden with `set_visible(false)`; closing
  a tab drops its webview, which removes it from the window.
- **Chrome as HTML** — the tab strip and toolbar are ordinary HTML/CSS/JS in a
  dedicated webview: no extra binary size, automatic theme and DPI handling.
- **Panel overlay** — one lazily created webview hosts settings, bookmarks or
  downloads; it is destroyed when closed so no web process is kept alive.
- **Lazy restore** — tabs restored from `session.json` stay hidden and empty
  until first activation: no page load and no network until you pick them.
- **Loading watchdog** — a 15 s timer clears the loading indicator when a
  navigation never commits (DNS or TLS failures produce no load events).
- **State push caching** — the chrome receives one JSON blob; identical blobs
  are not re-sent until the chrome page reports ready after a reload.
- **Icon without assets** — `scripts/make-icon.py` draws the icon with signed
  distance fields and writes raw RGBA (embedded with `include_bytes!`) or PNGs
  for the macOS iconset.

---

## Testing

```sh
cargo test --workspace                    # 80 unit tests
cargo clippy --workspace --all-targets
cargo fmt --check
```

End-to-end smoke test (`--smoke`) drives the real UI through DOM clicks and IPC:
loads a URL, probes the chrome state and the page viewport, clicks the "new
tab" button, checks that a second tab appears, closes it, and verifies the
original tab is active again.

```sh
./target/release/rondone --smoke http://localhost:8000/
# SMOKE OK url=http://localhost:8000/ title="Rondone Test Page" content=1200x605 tabs=1 elapsed_ms=812
```

Exit code `0` on success; `1` on timeout, state-sync mismatch or tab bookkeeping
failure.

The Windows-specific code (`windows_subsystem`, console attach) is type-checked
locally with `cargo check --release --target x86_64-pc-windows-msvc` and built
on the Windows runner in CI.

---

## Known limitations

- One window per process; no tab reordering, dragging or tear-off
- No extensions
- Saved credentials: autofill picks the most recent account for an origin, or
  the saved account whose username is already typed in the form; the panel does
  not add or edit credentials (saving happens from the toolbar prompt)
- The vault key is a 0600 file in the config directory (no OS keychain
  integration), so anyone who can read your user profile can decrypt the vault
- No master password and no credential sync
- Windows binaries embed the `.exe` icon and version metadata in the CI build;
  Linux executables have no icon metadata (desktop files are not shipped yet)
- Bookmarks panel only opens/removes entries (no search, rename or folders)
- Downloads panel has no progress indicator and covers the current session only
- On Linux only X11/XWayland is supported (wry child webviews)
- The Apple Silicon slice of the universal bundle is cross-compiled on Intel
  hardware and exercised only by the CI build, not by an interactive session

## Roadmap

- History panel with search
- Download progress and persisted download list
- Master password or OS keychain for the vault key
- Address bar suggestions from history and bookmarks
- Tabs: session-wide closed-tab stack, middle-click close

## Contributing

Issues and pull requests are welcome. Before opening a PR run:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License

MIT — see [LICENSE](LICENSE).
