# Changelog

All notable changes to Rondone are documented in this file.
The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and
the project uses [Semantic Versioning](https://semver.org/).

## [0.8.2] - 2026-12-27

### Added

- **macOS default browser delivery**: incoming links (`kAEGetURL` Apple Events)
  and Finder *Open With* documents (`application:openURLs:`) are opened in the
  active blank tab or in a new tab. Only `http`, `https` and `file` URLs are
  accepted from the operating system.
- **Tab shortcuts**: `Ctrl+Tab` / `Ctrl+Shift+Tab` cycle tabs; `Cmd/Ctrl+1…8`
  select a tab and `Cmd/Ctrl+9` the last one.
- **Link clicks**: `Cmd/Ctrl+click` and middle-click on a web link open it in a
  new tab; middle-click on a tab closes it.
- **Panel search**: filter boxes in the History and Bookmarks panels.
- `Esc` in a page closes the Find bar while it is open.

### Changed

- Find bar: pages are told when the bar is open so `Esc` is only consumed for
  that purpose instead of every Escape press on the site.

## [0.8.1] - 2026-12-27

### Changed

- macOS bundle: `Info.plist` now declares `http` / `https` URL schemes
  (`CFBundleURLTypes`) and the `public.html` / `public.xhtml` document types
  (`CFBundleDocumentTypes`) plus `LSApplicationCategoryType`, so Rondone is
  listed in the *Default web browser* picker and in Finder *Open With*.

## [0.8.0] - 2026-12-26

### Added

- **Memory Saver**: background tabs idle for 10 minutes release their webview
  and reload when selected again. Configurable in Settings; on by default.
- **Private tabs** (`Cmd/Ctrl + Shift + N`): incognito webview, excluded from
  history, saved logins, the closed-tab stack and the saved session. Links
  opened from a private tab stay private.
- **Find in page** (`Cmd/Ctrl + F`) with match counter and previous/next
  navigation.
- **Page zoom** (`Cmd/Ctrl` + `+` / `-` / `0`) with a zoom badge in the toolbar.
- **Print** (`Cmd/Ctrl + P`).
- **History panel** (`Cmd/Ctrl + Y` on macOS, `Ctrl + H` elsewhere) with
  per-entry removal and clear-all.
- **Address bar inline autocomplete** from history and bookmarks.
- **Privacy actions** in Settings: *Clear history* and *Clear cookies & site
  data*.
- **Downloads panel**: *Open* button for completed downloads.
- **Load-failure notice** with Retry when a requested navigation does not
  commit.
- **Back/forward swipe gestures** on macOS trackpads.

### Changed

- Page webviews now **deny every permission request** (camera, microphone,
  geolocation, notifications, clipboard read, …).
- Page navigation is filtered: unknown and non-web schemes are blocked, and
  `mailto:`, `tel:` and `sms:` links are handed to the operating system.
- `window.open` / `target="_blank"` requests are always reopened as Rondone
  tabs instead of engine popup windows.
- Hidden tabs use the engine's background-throttling suspend policy.
- **Lazy session restore** creates no webview at all for restored tabs until
  they are selected for the first time.
- Chrome DOM updates skip re-rendering the tab strip when tabs did not change.

### Security

- New navigation policy module with unit tests.
- Private tabs never exchange credentials with the vault.
- Clearing site data asks every live webview (persistent and ephemeral stores).

## [0.7.2] - 2026-12-22

### Fixed

- macOS: the page user agent now mirrors the installed Safari so sites that
  sniff the browser (Gmail/Google) keep working.

## [0.7.1] - 2026-12-22

### Added

- Saved-logins panel (fill or remove entries), multi-account credential lookup
  by typed username, window position restore, and an icon embedded in the
  Windows executable.

## [0.7.0] - 2026-12-22

### Added

- Encrypted credential vault (AES-256-GCM): save prompt, login autofill and
  capture, saved-logins panel.

## [0.6.0] - 2026-12-22

### Added

- First public release: tabs with session restore, address bar with search
  engines, bookmarks, downloads, settings, fullscreen, history recording.

[0.8.2]: https://github.com/andrewilly/rondone/releases/tag/v0.8.2
[0.8.1]: https://github.com/andrewilly/rondone/releases/tag/v0.8.1
[0.8.0]: https://github.com/andrewilly/rondone/releases/tag/v0.8.0
[0.7.2]: https://github.com/andrewilly/rondone/releases/tag/v0.7.2
[0.7.1]: https://github.com/andrewilly/rondone/releases/tag/v0.7.1
[0.7.0]: https://github.com/andrewilly/rondone/releases/tag/v0.7.0
[0.6.0]: https://github.com/andrewilly/rondone/releases/tag/v0.6.0
