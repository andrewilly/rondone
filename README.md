# Rondone

[![CI](https://github.com/andrewilly/rondone/actions/workflows/ci.yml/badge.svg)](https://github.com/andrewilly/rondone/actions/workflows/ci.yml)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)
![Rust](https://img.shields.io/badge/rust-1.85%2B-orange)

**The smallest, fastest cross-platform web browser shell.**

Rondone is a native desktop browser written in Rust. It renders pages with the
web engine already shipped by the operating system — WebKit on macOS, WebView2
on Windows, WebKitGTK on Linux — so the whole browser is a **~1 MB** binary
with no bundled engine to download, patch or update. See
[CHANGELOG.md](CHANGELOG.md) for what changed in each release.

> Named after the *rondone* (the common swift), the fastest bird in level
> flight: tiny, built to fly, and always in the air.

---

## Why Rondone

- **Tiny** — a single ~1 MB executable; the `.app` bundle is about 1.2 MB
  on Intel macOS. No Chromium, no Electron, no runtime to ship.
- **Fast** — the engine is the OS web engine, already in memory on most
  machines; the browser adds a 72 px HTML chrome on top of it.
- **Native everywhere** — one Rust codebase for macOS (Intel + Apple Silicon),
  Windows and Linux.
- **Lean by design** — restored tabs create no webview until picked, Memory
  Saver discards idle background tabs, panel webviews are destroyed when
  closed, and state updates are de-duplicated.
- **Private by default** — no telemetry, no accounts, no background services.

---

## Features

| Area | What you get |
|---|---|
| **Tabs** | Tab strip with new / select / close; per-tab history navigation; `Ctrl+Tab` / `Ctrl+Shift+Tab` and `Cmd/Ctrl+1…8` / `Cmd/Ctrl+9` switching; middle-click closes a tab; `target="_blank"` and `window.open` open a new tab; reopen closed tab (`Cmd/Ctrl+Shift+T`); private tabs (`Cmd/Ctrl+Shift+N`) |
| **Memory Saver** | Background tabs idle for 10 minutes drop their webview and reload when selected again (toggle in Settings, on by default) |
| **Navigation** | Address bar with URL, host name, `localhost` and search-query resolution, inline autocomplete from history and bookmarks; `Cmd/Ctrl+click` and middle-click on links open a new tab; Back / Forward / Reload / Home / Stop; 5 search engines |
| **Tools** | Find in page with match count (`Cmd/Ctrl+F`, `Esc` closes it from the page too), page zoom (`Cmd/Ctrl` + `+`/`-`/`0`), print (`Cmd/Ctrl+P`), back/forward swipe gestures |
| **Session** | Open tabs and window geometry (size, position, maximized) restored on the next launch; restored tabs create no webview until first activation |
| **History** | Every `http`/`https` visit is recorded; history panel (`Cmd/Ctrl+Y` / `Ctrl+H`) opens, removes single entries or clears everything |
| **Bookmarks** | Star toggle in the toolbar (`Cmd/Ctrl+D`) and a bookmarks panel to open or remove entries |
| **Downloads** | Automatic save to `~/Downloads` with sanitised, collision-free file names; session download list with "Open" and "Open folder" actions |
| **Credentials** | Encrypted password vault (AES-256-GCM): a toolbar prompt offers to save logins, forms are filled automatically (most recent account, or the account matching a typed username), and a saved-logins panel fills or removes entries |
| **Hardening** | Every page permission request is denied (camera, microphone, geolocation, notifications, clipboard read); non-web schemes are blocked and `mailto:` / `tel:` / `sms:` links are handed to the OS; private tabs never touch history, the vault, the closed-tab stack or the session file |
| **Desktop integration** | Window icon and geometry restored on launch; the Windows `.exe` embeds the app icon and version metadata; the macOS bundle ships `AppIcon.icns`, declares `http`/`https` URL schemes and HTML document types, and handles the Apple Events macOS uses to hand over links clicked in other apps and *Open With* documents; on macOS the page user agent mirrors the installed Safari so sites that sniff the browser (e.g. Gmail) keep working |
| **Panels** | Settings (search engine, home page, Memory Saver, clear history / site data), bookmarks, history (both with a search box), downloads and saved-logins panels share one lazily-created overlay webview |
| **Look & feel** | Minimal, theme-aware chrome that follows the system light/dark setting and DPI scaling |
| **Data** | JSON files written atomically (temp file + rename); settings, history, bookmarks, session and window geometry persist across restarts |

---

## Measurements

| Metric | Value |
|---|---|
| Release binary, macOS x86_64 (LTO + strip) | 1.05 MB (1,098 KB) |
| Intel-only `.app` bundle | 1.2 MB (zip: 603 KB) |
| Universal `.app` bundle (x86_64 + arm64) | `lipo` of both slices, built by CI |
| Unit tests | 121 (76 core + 45 shell) |
| Clean build from scratch (4 cores) | ~3 minutes |

### Compared with Safari and Firefox

Measured on an Intel MacBook Pro (Core i5-3210M, 4 cores, 16 GB, macOS 26.7.4)
with local HTTP pages only: `blank` (empty page) and `page` (169 KB of HTML:
900 paragraphs, a 300-row table, 3 images). Values 15 s after launch, summing
resident memory of the main process plus web-content and network helper
processes (attributed by diffing `ps` snapshots taken before/after launch).
Chrome was not installed on the test machine. The table was measured with
Rondone 0.7.2; 0.8.0 keeps the same process model and adds Memory Saver, which
releases idle background tabs instead of keeping them resident.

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

### Default browser on macOS

The bundle's `Info.plist` declares `http` and `https` in `CFBundleURLTypes`
(`LSHandlerRank = Default`) and the `public.html` / `public.xhtml` document
types, so LaunchServices lists Rondone among the browsers that can open web
links. Copy `Rondone.app` to `/Applications` and pick it under
**System Settings → Desktop & Dock → Default web browser** (if it is not listed
yet, launch it once or run
`/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister -f /Applications/Rondone.app`).

Links clicked in other apps arrive as `kAEGetURL` Apple Events and Finder
*Open With* documents as `application:openURLs:`; Rondone opens them in the
active blank tab or in a new tab. Only `http`, `https` and `file` URLs are
accepted from the operating system.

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
| `Cmd/Ctrl + Shift + N` | New private tab |
| `Ctrl + Tab` / `Ctrl + Shift + Tab` | Next / previous tab |
| `Cmd/Ctrl + 1…8` / `Cmd/Ctrl + 9` | Select tab N / the last tab |
| `Cmd/Ctrl + click` or middle-click a link | Open the link in a new tab |
| Middle-click a tab | Close that tab |
| `Cmd/Ctrl + W` | Close the active tab (closes the window on the last tab) |
| `Cmd/Ctrl + D` | Bookmark / unbookmark the current page |
| `Cmd/Ctrl + F` | Find in page (`Enter` / `Shift+Enter` next / previous, `Esc` closes it from the page too) |
| `Cmd/Ctrl + P` | Print the current page |
| `Cmd/Ctrl + +` / `-` / `0` | Zoom in / out / reset |
| `Cmd/Ctrl + Y` (macOS) / `Ctrl + H` | History panel |
| `Cmd/Ctrl + [` / `Alt + ←` | Back |
| `Cmd/Ctrl + ]` / `Alt + →` | Forward |
| `F11` / `Ctrl+Cmd+F` | Toggle fullscreen |
| `Esc` | Leave the address bar, stop a loading page, or close a panel |

While typing in the address bar, `↑` / `↓` cycle through the suggestions and
`Esc` restores the typed text before leaving the field.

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
| `settings.json` | `home_url`, `search_engine` and `memory_saver` (edited from the settings panel) |
| `history.json` | visited `http`/`https` pages, de-duplicated by URL, max 5 000 entries |
| `bookmarks.json` | bookmarked pages, max 500 entries |
| `session.json` | open tab URLs (max 16) and window geometry (size, position, maximized) |
| `vault.json` | credential vault sealed with AES-256-GCM (contains no plaintext) |
| `vault.key` | 32-byte vault key, hex-encoded, mode 0600 (same directory) |

```json
{
  "home_url": "about:blank",
  "search_engine": "duckduckgo",
  "memory_saver": true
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
- **Page permissions** — every permission request (camera, microphone,
  geolocation, notifications, clipboard read, sensors, …) is answered with
  *deny*; pages never receive clipboard read access either.
- **Navigation policy** — only `http`, `https`, `file`, `about`, `data`, `blob`
  and `javascript` navigations are allowed inside a page. `mailto:`, `tel:` and
  `sms:` links are handed to the operating system (length- and control-character
  checked); every other scheme is blocked. New-window requests never spawn
  engine windows: they reopen as tabs only for web URLs.
- **Private tabs** — built on an incognito webview; they never record history,
  never exchange credentials with the vault, never enter the closed-tab stack or
  the saved session, and links opened from them stay private.
- **Memory Saver** — idle background tabs are discarded by dropping their
  webview (the web process exits); the tab reloads from its URL when picked.
- **No network code of our own** — all HTTP(S), cookies, TLS and certificate
  handling is delegated to the OS web engine.

---

## Architecture

```
crates/
  rondone-core/       Pure logic, no platform code, fully unit tested
    search.rs           address resolution, search engines, tab labels
    suggest.rs          address bar suggestions from history and bookmarks
    settings.rs         settings.json
    history.rs          history.json
    bookmarks.rs        bookmarks.json
    session.rs          session.json (tabs + window geometry + position)
    vault.rs            credential vault: model, origin policy, AES-256-GCM seal/open
    downloads.rs        file-name sanitising, unique download paths
    paths.rs            per-OS config and downloads directories (no dirs crate)
    fsutil.rs           atomic file writes
  rondone/            Desktop shell
    app.rs              winit event loop, tabs, chrome, panels, IPC, Memory Saver
    navigation.rs       navigation policy: allowed schemes, OS hand-off, new-window rule
    apple_events.rs     macOS: kAEGetURL links and application:openURLs: documents
    smoke.rs            pure state machine driving the --smoke run
    chrome.html         tab strip + toolbar + find bar (72 px, 104 px with find bar)
    settings.html       settings panel (engine, home, Memory Saver, privacy actions)
    bookmarks.html      bookmarks panel
    history.html        history panel
    downloads.html      downloads panel
    credentials.html    saved-logins panel
    shortcuts.rs        script injected into pages (token-authenticated),
                        shortcuts, find-in-page, login form detection, autofill and capture
    secrets.rs          vault.key creation (0600) and key loading
    icon.rs             window icon embedded as raw RGBA
    build.rs            Windows resource embedding (icon.ico, version metadata)
    console.rs          Windows console attach for GUI-subsystem release builds
    cli.rs              argument parsing
scripts/
  package-macos.sh      macOS .app + zip builder (universal or single-arch)
  make-icon.py          procedural icon renderer (RGBA / PNG, no image libraries)
packaging/
  rondone.desktop       freedesktop launcher entry for Linux desktops
CHANGELOG.md            release notes
```

Design notes:

- **One webview per tab**, added as a child of the window content view
  (`build_as_child`); inactive tabs are hidden with `set_visible(false)`;
  closing or discarding a tab drops its webview, which removes it from the
  window and lets the web process exit.
- **Memory Saver** — a single wake-up timer is scheduled for the earliest idle
  background tab; when it fires the tab webview is dropped and its URL kept as
  the pending load for the next activation. No polling while nothing is due.
- **Chrome overlays inside the chrome view** — the find bar appears as a third
  chrome row (the page viewport shrinks by 32 px while it is open); the load
  failure notice and the save-password prompt float inside the toolbar row.
- **Chrome as HTML** — the tab strip and toolbar are ordinary HTML/CSS/JS in a
  dedicated webview: no extra binary size, automatic theme and DPI handling.
- **Panel overlay** — one lazily created webview hosts settings, bookmarks or
  downloads; it is destroyed when closed so no web process is kept alive.
- **Lazy restore** — tabs restored from `session.json` create no webview at
  all until first activation: no process, no page load and no network until
  you pick them.
- **Loading watchdog** — a 15 s timer clears the loading indicator and shows a
  retry notice when a navigation never commits (DNS or TLS failures produce no
  load events).
- **State push caching** — the chrome receives one JSON blob; identical blobs
  are not re-sent until the chrome page reports ready after a reload.
- **Icon without assets** — `scripts/make-icon.py` draws the icon with signed
  distance fields and writes raw RGBA (embedded with `include_bytes!`) or PNGs
  for the macOS iconset.

---

## Testing

```sh
cargo test --workspace                    # 119 unit tests
cargo clippy --workspace --all-targets -- -D warnings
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

- One window per process; no tab reordering, dragging or tear-off; launching the
  app twice opens two independent windows (no single-instance handoff)
- No extensions and no ad/tracker blocking
- Memory Saver cannot tell whether a hidden tab is playing audio: an idle
  background tab that is producing sound is discarded like any other
- Saved credentials: autofill picks the most recent account for an origin, or
  the saved account whose username is already typed in the form; the panel does
  not add or edit credentials (saving happens from the toolbar prompt)
- The vault key is a 0600 file in the config directory (no OS keychain
  integration), so anyone who can read your user profile can decrypt the vault
- No master password and no credential sync
- No import of history/bookmarks from other browsers
- Bookmarks and history panels filter by title/URL; history covers the most
  recent 500 entries in the panel
- Downloads panel has no progress indicator (the engine does not report bytes
  through `wry`) and covers the current session only; downloads from a private
  tab still appear in that in-memory list
- The load-failure notice triggers only when a requested navigation does not
  commit within 15 s; it is not a full error page with diagnostics
- macOS bundles are ad-hoc signed, not notarized; Windows binaries embed the
  `.exe` icon and version metadata in the CI build
- Linux: only X11/XWayland is supported (wry child webviews); a desktop entry is
  provided in `packaging/rondone.desktop` but no AppImage is built yet
- The Apple Silicon slice of the universal bundle is cross-compiled on Intel
  hardware and exercised only by the CI build, not by an interactive session

## Roadmap

- Native chrome process to drop the second WebContent process (~50 MB)
- Ad/tracker blocking through native WebKit content blockers (opt-in)
- Download progress and persisted download list
- Single-instance handoff and import from Safari/Chrome/Firefox
- Master password or OS keychain for the vault key
- History and bookmarks panel search; middle-click tab close
- Linux AppImage, Windows installer and macOS notarization

## Contributing

Issues and pull requests are welcome. Before opening a PR run:

```sh
cargo fmt --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

## License

MIT — see [LICENSE](LICENSE).
