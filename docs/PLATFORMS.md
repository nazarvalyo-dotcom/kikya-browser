# Platforms

Kikya Browser is **one codebase, two desktop builds** today, with Android
as the planned third target. Platform differences are isolated in the
dedicated modules (`src/platform.rs`, `src/engine.rs`, `src/popup.rs`,
`src/storage.rs`) with small `#[cfg(...)]` hooks in `src/main.rs` and
`src/app.rs`; everything else (tabs, omnibox, bookmarks, history, downloads,
zoom, find, panels, theme UI in `src/chrome.html`) is shared.

| | Windows | Linux | Android (planned) |
| --- | --- | --- | --- |
| Engine (via wry) | WebView2 (Blink) | WebKitGTK (WebKit) | Android WebView (Blink) |
| Window | frameless, custom caption buttons, DWM acrylic/rounded corners | native WM decorations (X11 / XWayland) | fullscreen activity |
| Profile dir | `%LOCALAPPDATA%\chromium-rust` | `$XDG_DATA_HOME/kikya-browser` (`~/.local/share/...`) | app-private storage |
| Downloads | `%USERPROFILE%\Downloads` | `$XDG_DOWNLOAD_DIR` or `~/Downloads` | MediaStore / SAF |
| File manager | Explorer | `xdg-open` | intents |
| Packaging | `KikyaBrowser-Setup.exe`, portable exe | `KikyaBrowser-<v>-linux-<arch>.AppImage` | APK/AAB |
| CI | `.github/workflows/release.yml` (windows job) | same workflow (linux job) | future `android.yml` |

**Linux display requirement:** the transparent chrome container uses an X11
RGBA visual and winit's X11 backend, so Linux builds need an X11 session or
XWayland (`DISPLAY` set). On a Wayland desktop XWayland is normally enabled
by the compositor; a pure Wayland session without XWayland is not supported
yet.

## Android port (in progress, builds, not yet run on a device)

`android/` holds a port on the system WebView (Chromium). `android/core` is a
Rust library compiled from the desktop `config`, `storage`, `util`, `theme` and
`security` modules and the same `chrome.html`; its unit tests run on any host
(`cargo test` in that folder). `MainActivity.java` is a thin shell, and
`.github/workflows/android.yml` builds a debug-signed arm64 APK.

Not ported: find in page, zoom menu, downloads panel (the system download
manager is used), sync, profiles, extensions, popup windows, updater.

## Android roadmap (original notes)

wry supports Android (it drives `android.webkit.WebView` through JNI), and
winit provides an Android activity, so the port is mostly glue, not a
rewrite:

1. Split the desktop binary crate: extract shared shell logic into a
   library crate, keep `src/main.rs` as the desktop frontend.
2. Add an `android/` Gradle host app: a Kotlin `Activity` that loads the
   Rust `.so` (built with `cargo-ndk`) and forwards lifecycle/touch/back
   events — wry needs a `WebView` created from Java/Kotlin and handed to Rust.
3. Implement the Android `BrowserEngine` backend: Android WebView instead
   of child desktop webviews; no tab-freeze via hidden views the same way —
   hidden tabs can be paused (`WebView.onPause()`) instead.
4. Touch-first chrome UI: bigger hit targets in `chrome.html`, hide
   desktop-only affordances (hover close buttons, `Ctrl+wheel` zoom),
   map the system Back button to page-back / omnibox-blur.
5. Storage & permissions: `MANAGE`/MediaStore download flow, runtime
   notification permission for completed downloads, scoped-storage rules.

Until that work starts, Android stays a documented target only — no stub
app ships in the repo, so nothing half-broken is presented as a build.
