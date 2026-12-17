# Kikya Browser v0.7.0

## Highlights

- **Rust-driven browser UI** — menus, panels (bookmarks, history, downloads,
  customize, extensions, sync, profiles, config, security), theme CSS and tab
  display data are rendered/derived in Rust (`src/app.rs`, `src/theme.rs`) and
  pushed to the chrome WebView as ready HTML/JSON. `src/chrome.html` is a thin
  keyed renderer/event delegator; the derived theme stylesheet is cached in
  Rust and delivered once per theme per window.
- **Customization engine** — 9 presets, incremental theme patches, glass/blur/
  surface/radius/typography/density/motion/background controls, custom CSS,
  and legacy `settings.json` theme compatibility. Chrome height now follows
  the selected density (`compact` 84px / `normal` 96px / `spacious` 112px)
  consistently across WebView bounds, popups and Linux RGBA containers.
- **Extensions, sync and profiles** — unpacked extension installer (Windows
  WebView2), shared-folder sync for bookmarks/history/settings with
  millisecond timestamps and startup-sync persistence, and multiple profiles
  (`--profile <id>`).
- **Browsing protection** — local anti-phishing heuristics, blocklist and
  cached OpenPhish feed plus WebView2 SmartScreen reputation checking;
  local warning interstitial with per-tab continue tokens. Popups and restored
  tabs are checked too, and the official-domain allowlist only lists explicit
  verified domains.
- **Windows chrome** — frameless window with custom caption buttons, DWM
  acrylic, rounded corners and state-preserving tab tear-off.
- **Linux** — portable tarball release + per-user `install.sh`; in-app updates
  handle both AppImage and `.tar.gz` releases (the archive is validated and
  unpacked before exit to surface errors). GTK events are pumped regularly for
  responsive WebKitGTK rendering. Linux builds require X11 or XWayland.

## Fixes and hardening

- Blocked third-party pages can no longer spoof `security_continue` to bypass
  the anti-phishing interstitial; popup navigations are also checked.
- Atomic JSON saves (temp file + fsync + rename, Windows replace fallback),
  corrupt-file quarantine, and config read errors no longer overwrite the file.
- Startup sync now persists pulled bookmarks/history; background/manual sync
  applies language and theme changes to live pages consistently.
- WebView2 environment options (language, extensions, `--process-per-site`)
  are frozen at startup so all WebViews share identical options.
- Case-insensitive security scheme checks, backward find-in-page fixed with
  case-insensitive match counts, strict localhost/127.0.0.0/8/`[::1]` parsing,
  sanitized/reserved download filenames and race-safe download path
  reservation, Rust-provided native-decoration flag (no UA sniffing).
- Hidden tabs use `set_visible(false)`; background suspension only marks tabs
  suspended on backends that actually support it (Windows/WebView2).
- Fixed detach fallback handling spawn failures, session active-index mapping,
  Linux X11 fallback resource cleanup, Windows GDI brush leak, updater asset
  selection without arbitrary fallback, and extension UI gating on Linux.
- Build scripts use `cargo build --release --locked`; docs and platform notes
  updated to match actual behavior.

## Linux build

Asset: `KikyaBrowser-0.7.0-linux-x86_64.tar.gz`

Unpack and run `./install.sh` for a per-user install, or run
`./kikya-browser` directly. Requirements: WebKitGTK 4.1 runtime, GTK 3 and
X11/XWayland.
