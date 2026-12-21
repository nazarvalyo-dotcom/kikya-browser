# Kikya Browser

A real desktop browser written in Rust: a custom shell driven by [wry](https://github.com/tauri-apps/wry) + [winit](https://github.com/rust-windowing/winit), over the OS web engine — **WebView2** (Blink) on Windows, **WebKitGTK** on Linux, WKWebView on macOS. One codebase, two desktop builds (Windows + Linux); Android is the planned third target (see [Platforms](docs/PLATFORMS.md)).

It has a minimal Chrome-like UI (`src/chrome.html`, Material 3 style with blur and smooth animations), multi-tab browsing, and a New Tab page. The UI logic lives mostly in Rust: panels, menus, downloads, theme CSS and tab display data (host, monogram letter, favicon URL, formatted address, download counts) are rendered/derived in Rust and pushed to the chrome WebView as ready HTML/JSON. The inline script in `chrome.html` is only a thin renderer — it reuses tab elements, delegates panel clicks/inputs to Rust via `data-ipc` / `data-theme` attributes, and swaps theme CSS on lightweight `__rustTheme(...)` patches, so no theme mathematics, URL parsing or panel builders run in JS.

> **Honest positioning:** this is not a rewrite of Blink/WebKit. The rendering engine is the OS's embedded webview. What is ours: the browser shell — window, tabs, address bar, bookmarks, history, downloads, zoom, find-in-page — plus small engine tuning that lowers memory use. If you fork Blink, you lose the embeddable webview. If you embed the OS webview, you get a working browser today, but with its limits. That trade-off is deliberate (see [Why not Servo](#why-not-servo)).

## Run

Windows:

```powershell
cargo run
cargo run -- https://example.com
cargo build --release   # -> target\release\chromium-rust.exe (GUI subsystem, no console)
```

Linux (needs the WebKitGTK 4.1 dev libraries, e.g. on Debian/Ubuntu:
`sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev pkg-config`):

```bash
cargo run
cargo run -- https://example.com
cargo build --release   # -> target/release/chromium-rust
# or build the portable release tarball (binary + .desktop + icon + installer):
./packaging/linux/build-tarball.sh
```

If no URL is given, a **New Tab page** opens (search box + quick-access tiles from bookmarks/history). The **Home** button (`Ctrl+H`) opens the built-in start page (`kikya://home`; change `home_page` in `config.txt` to use any URL). Linux builds need X11 or XWayland because the chrome container uses an X11 RGBA visual.

## Architecture

| Chromium component | Here |
| --- | --- |
| Browser process (UI, tabs) | Rust process (`src/main.rs`, winit) |
| Renderer | OS webview via wry, one per tab: WebView2 (Blink) on Windows, WebKitGTK on Linux |
| JS engine | The embedded engine's (V8 on Windows, JavaScriptCore on Linux) |
| Browser UI (Chrome UI) | A separate WebView hosting `src/chrome.html`; all panels/theme CSS are rendered in Rust (`src/app.rs`, `src/theme.rs`) and pushed ready-made, JS only renders/delegates events |
| Navigation / IPC | JSON messages: `window.ipc.postMessage` → `EventLoopProxy<AppEvent>` in Rust |
| Profile / cookies | Shared `wry::WebContext`; Windows `%LOCALAPPDATA%\chromium-rust\webview2`, Linux `$XDG_DATA_HOME/kikya-browser/webkitgtk` |
| Download manager | `with_download_started_handler` / `with_download_completed_handler`; Windows `%USERPROFILE%\Downloads`, Linux `$XDG_DOWNLOAD_DIR` or `~/Downloads` |
| Zoom | wry `WebView::zoom` per tab, restored from saved session |

Notes:

- Inactive tabs are **frozen, not destroyed**: their WebView stays alive but hidden (`set_visible(false)`), so scroll position, forms and page state survive a tab switch. Only the active tab's WebView occupies the content area.
- On startup, saved tabs are restored **lazily**: only the active tab mounts its WebView immediately; the rest mount on first activation, so a restored session doesn't spike memory.
- The chrome UI lives in its own WebView above the content one. Rust pushes state to it with `window.__rustSetState({...})` and lightweight theme patches with `window.__rustTheme({...})`. The derived theme CSS + serialized theme key are cached in Rust (keyed by the theme value) and the full CSS is delivered to each window only once per theme — later state pushes send `themeCss: null`, keeping them tiny while sliders are dragged.
- The `BrowserEngine` trait (`load`, `reload`, `back`, `forward`, `set_zoom`, bounds, visibility, focus) is the seam where another engine could plug in later (Android WebView is the intended third backend — see [docs/PLATFORMS.md](docs/PLATFORMS.md)).
- Stopping a page load uses JS `window.stop()` injected into the page, since wry exposes no native stop API on these backends.
- Windows gets the frameless window with custom caption buttons (DWM acrylic + rounded corners); Linux/macOS use native window decorations, and the chrome UI hides its caption buttons there (driven by a Rust-provided flag, independent of the User-Agent). Platform-specific code lives in `src/platform.rs`, `src/engine.rs`, `src/popup.rs` and `src/storage.rs` behind `#[cfg(...)]` gates.

## Why not Servo?

Servo is impressive, but for a desktop browser today:

- It builds via `mach`, not as an embeddable Cargo crate — there is no stable "drop-in renderer" API.
- Windows builds need a heavy, sometimes flaky toolchain setup.
- Web compatibility is still far behind Blink: most real sites won't render correctly.

The OS webviews (WebView2 on Windows, WebKitGTK on Linux) ship with the OS and render the modern web correctly today. Servo would be a research project, not a usable browser.

## What works

1. **Omnibox** — type a URL or a search query. A bare host (`google.com`, `localhost:3000`, `127.0.0.1`) opens directly; anything else uses the configured search engine (Google by default; `duckduckgo`, `bing`, `brave`, `startpage`, `wikipedia`, `yandex` or a custom `{query}` template in `config.txt`). While you browse, the address bar reliably shows the **current site** (e.g. `google.com`); focus it to see/edit the full URL.
2. **Back / Forward / Reload / Stop** — buttons and hotkeys; disabled state follows navigation history, and Reload turns into Stop while a page is loading.
3. **Multi-tab** — new tab (`Ctrl+T`), close (`Ctrl+W` or the × on the tab), middle-click to close, `Ctrl+Tab` / `Ctrl+1..9` to switch, animated open/close.
4. **Freeze/thaw** — inactive tabs keep their page state; the active tab is the only visible WebView.
5. **Reopen closed tab** — `Ctrl+Shift+T` restores the last closed tab (URL, title, zoom).
6. **New Tab page** — search box + quick-access tiles (bookmarks, else history) with favicons and a letter fallback.
7. **"Sign in with Google"** — pages get a regular desktop Chrome user-agent, so Google doesn't reject the embedded WebView as "insecure".
8. **Bookmarks & history panels** — bookmark the current page with the star (locked while on insecure http pages), browse history from the toolbar; stored as JSON in the profile.
9. **Downloads panel** — downloads go to your Downloads folder (`%USERPROFILE%\Downloads` on Windows, XDG Downloads on Linux), with a progress queue, completion state and a toolbar badge.
10. **⋮ menu** — zoom controls, Bookmarks / History / Downloads, and update status ("Check for updates" / "Update to vX.Y.Z" with one-click install).
11. **Zoom per tab** — `Ctrl+=` / `Ctrl+-` / `Ctrl+0`, or `Ctrl` + mouse wheel; the level sticks to the tab and is saved with the session.
12. **Find in page** — `Ctrl+F`, `Enter` / `Shift+Enter`, live match count, `Esc` closes.
13. **Favicons** — fetched via `google.com/s2/favicons`; a spinner shows while loading, a letter tile otherwise.
14. **Real JS/HTML** — actual OS webview renderer: forms, videos, WebGL, etc. all work.
15. **Persistent cookies/storage** — shared webview profile between the chrome UI and all tabs.
16. **Session restore** — tabs (and zoom) are saved and restored on restart; NTP/`data:` tabs are never saved.
17. **GPU acceleration** — hardware rendering by the embedded engine.
18. **Material 3 UI** — translucent blurred surfaces, emphasized easing, smooth animations (respects `prefers-reduced-motion`).

### Hotkeys

| Keys | Action |
| --- | --- |
| `Ctrl+L` | Focus address bar |
| `Ctrl+T` / `Ctrl+W` | New / close tab |
| `Ctrl+Shift+T` | Reopen closed tab |
| `Ctrl+R` | Reload |
| `Ctrl+D` | Bookmark this page |
| `Ctrl+H` | Home / start page |
| `Ctrl+F` | Find in page (`Esc` closes) |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset (also `Ctrl` + wheel) |
| `Ctrl+Tab` / `Ctrl+1..9` | Next tab / go to tab N |
| `Alt+←` / `Alt+→` | Back / forward |

## RAM optimization

Goal: as light as possible without breaking the web.

- **Freeze/thaw + lazy restore** (above): only the active tab renders; restored tabs cost nothing until opened.
- **Rust-driven chrome UI**: panels/menus/downloads/extensions/sync/profiles/config/security and the Customize panel are rendered to HTML in Rust; the chrome script is a small keyed renderer (tab element reuse + FLIP reorder, event delegation, no per-row handlers). Theme CSS is derived once in Rust and cached; state pushes are deduplicated per window. The New Tab and security-warning pages likewise use a single delegated click listener instead of per-element closures.
- **WebView2 tuning flags** (`with_additional_browser_args`, Windows only — WebKitGTK has no equivalent flag surface): disables Translate, MediaRouter, background networking, domain reliability, component updates, breakpad, field-trial config, default apps; 512 MB disk / 32 MB media cache; caps the JS heap (`--max-old-space-size=384`); optional `--process-per-site` when `memory_saver` is on (config.txt); trims pings, device discovery, print preview, speech API and hang monitor. It deliberately keeps WebView2's SmartScreen (also enforced via `ICoreWebView2Settings8`), extensions and sync enabled; no `--renderer-process-limit` is used (it made pages crawl). Tabs are frozen, never unloaded or muted.
- **Release profile**: `opt-level=3`, LTO, `codegen-units=1`, stripped binary.

Honest floor: WebView2 still spawns its own browser/renderer/GPU/network processes — that fixed cost is inside Edge's runtime and can't be removed from Rust. Expect roughly 250–300 MB total for one tab, growing moderately per additional tab. Measurements (private bytes, summed over the process tree):

| Scenario | Processes | Total private | Working set |
| --- | ---: | ---: | ---: |
| chromium-rust, 1 tab | 9 | 287.4 MB | — |
| chromium-rust, 2 tabs (1 frozen) | — | 540.7 MB* | 251.3 MB |
| Chrome 158, 1 tab | — | 261.2 MB | — |
| Chrome 158, 4 tabs | — | 490.7 MB | 178.8 MB |

\* The 2-tab screenshot sum double-counted shared pages; the working-set figure (≈251 MB, screenshot-confirmed) is the trustworthy one — private bytes overstate shared Chromium pages. Conclusion: on a single tab we're in Chrome's ballpark; freeze/thaw should keep growth gentler than a fully-live multi-tab Chrome, but the WebView2 floor is real.

Startup comparison (cold, first frame): Kikya ≈ 474 ms vs Chrome 158 ≈ 758 ms on the same machine.

## Tests

```bash
cargo test   # Windows (PowerShell) or Linux — same command
```

19 unit tests covering address-bar normalization, host/IPv6 parsing, download filename sanitizing/uniqueness, version comparison, config parsing, anti-phishing heuristics (including lookalike domains and raw-IP logins), sync merging, theme sanitization/patching/CSS tokens/presets, legacy theme compatibility, and Rust-generated browser UI pages.

## Honest limitations

- **Shell, not a Blink rewrite.** The renderer is the OS webview — WebView2 (Edge) on Windows, WebKitGTK on Linux. There is no custom layout/paint engine.
- **Lazy-restored tabs reload.** Tabs that were never mounted in this session load fresh on first activation (scroll/forms/history position are lost for those); mounted tabs keep state via freeze/thaw.
- **Loading indicator is approximate.** wry's backends have no reliable page-load-started event, so the spinner is driven by navigation/title changes.
- **Two desktop platforms, three planned.** Windows (WebView2) and Linux (WebKitGTK) build from the same tree and are covered by CI; macOS code paths exist but are untested, and Android (WebView backend) is documented future work — see [docs/PLATFORMS.md](docs/PLATFORMS.md).
- **Not full Chrome.** Extensions, sync and profiles are Kikya's own lightweight implementations (not Chrome Web Store / Chrome Sync); there is no built-in PDF viewer UI.
- **Favicons via Google's service** — a network fetch per host; offline you get letter tiles.
- **Memory-tuner caveats.** `--renderer-process-limit` is not used (it throttled pages); `memory_saver` enables `--process-per-site` in WebView2, and the JS heap cap (`--max-old-space-size=384`) trades memory for possible GC pressure on very heavy pages. Background suspension is only available on WebView2; on WebKitGTK tabs stay mounted but hidden.

## What's new in v1.0.0

Premium Violet redesign, session/download/popup fixes, a Linux AppImage, ARM64
and macOS builds, and an Android port. See
[RELEASE_NOTES_v1.0.0.md](RELEASE_NOTES_v1.0.0.md) for what is still untested.

## What's new in v0.7.0

- **Rust-driven UI**: panels (menu, bookmarks, history, downloads, customize, extensions, sync, profiles, config, security) are rendered in Rust (`src/app.rs`, `src/theme.rs`); `src/chrome.html` is a thin renderer/delegator. Theme CSS is computed and cached in Rust.
- **Customization engine**: 9 presets, per-field incremental theme patches, glass/blur/surface/radius/typography/motion/background controls, custom CSS, legacy `settings.json` theme compatibility.
- **Extensions, sync & profiles**: lightweight extension installer (Windows/WebView2 only; Linux shows a clear unsupported notice), shared-folder sync for bookmarks/history/settings, multiple browser profiles (`--profile`).
- **Security**: local anti-phishing heuristics/blocklist feed and SmartScreen reputation checking on Windows; local warning interstitial with per-tab continue tokens, popup navigation checks, explicit official-domain allowlist, atomic JSON saves and corrupt-file quarantine.
- **Windows chrome**: frameless window with custom caption buttons, DWM acrylic, rounded corners and state-preserving tab tear-off.
- **Linux**: portable tarball release + per-user `install.sh`; in-app updates now also install the `.tar.gz` release automatically (same as Windows Setup).

## What's new in v0.5.0

- **Linux build**: a portable `KikyaBrowser-<v>-linux-x86_64.tar.gz` (binary + `.desktop` entry + icon + per-user `install.sh`, no root) attaches to every release alongside the Windows Setup/portable exe. Same codebase, same UI — WebKitGTK under the hood instead of WebView2.
- **One tree, two desktop builds**: GitHub Actions CI builds and tests on both Windows and Linux for every push; a `vX.Y.Z` tag builds both release assets automatically (`.github/workflows/`).
- **Native window chrome on Linux**: on Linux/macOS the window uses the WM's own decorations (move/resize/maximize handled by your window manager); the custom Windows caption buttons hide there.
- **Platform-aware updater**: the in-app updater picks the right asset for your OS and keeps your profile (history, bookmarks, cookies) — Windows profiles are untouched by this change.
- **Android is next** (documented, not shipped yet): the planned Android WebView backend and the steps to get there are described in [docs/PLATFORMS.md](docs/PLATFORMS.md).

## What's new in v0.3.2

- **Animated panels**: opening the ⋮ menu, Bookmarks, History or Downloads now slides/fades in with a staggered cascade of items, the panel title slides in, and closing animates out instead of vanishing instantly. Switching sections inside the menu (⋮ → Downloads/Bookmarks/History) replays the motion in place.
- **Panel section-switch fix**: going from the ⋮ menu to Downloads/Bookmarks/History no longer collapses the chrome height mid-render (the panel used to appear clipped); it now switches in place at full height.

## What's new in v0.3.1

- **Rounded window corners**: the frameless window now has smooth rounded corners (native DWM rounding on Windows 11; a rounded-rectangle clip on Windows 10), including over the page content.
- **Motion polish**: find bar slides in, buttons/caption controls/star/tab-close give a tactile press feedback, and tab activation animates shadow/border — all disabled under `prefers-reduced-motion`.

## What's new in v0.3.0

- **Liquid Glass Material 3 UI**: the chrome is now real frosted glass — heavy blur + saturation over a rich gradient mesh, specular highlights, light 1px borders and layered elevation shadows on tabs, the address bar and panels.
- **Gentle RAM tuning**: renderer-process limit (3), no pings, no device discovery / print preview / speech API — on top of the existing freeze/thaw and lazy restore. Nothing is unloaded or muted.
- **Tab indicator fix**: background tabs are now correctly shown dimmed ("frozen") in the tab strip.

## Platforms

| | Windows | Linux |
| --- | --- | --- |
| Engine | WebView2 (Blink) | WebKitGTK (WebKit) |
| Release assets | `KikyaBrowser-Setup.exe`, portable `kikya-browser.exe` | `KikyaBrowser-<v>-linux-<arch>.AppImage` |
| Profile | `%LOCALAPPDATA%\chromium-rust` | `~/.local/share/kikya-browser` (XDG) |

Releases also carry Windows ARM64, macOS (Apple Silicon and Intel, not notarized) and Android (arm64, debug-signed) builds; see [docs/PLATFORMS.md](docs/PLATFORMS.md).

## Download

**Windows** — grab `KikyaBrowser-Setup.exe` from the [latest release](https://github.com/nazarvalyo-dotcom/kikya-browser/releases/latest) and run it — it installs per-user to `%LOCALAPPDATA%\Programs\KikyaBrowser`, adds Desktop/Start Menu shortcuts and a standard uninstall entry (Settings → Apps). A portable `kikya-browser.exe` (single self-contained executable, no install) is also attached to each release. Requires Windows 10/11 with the WebView2 Runtime (preinstalled on Windows 11).

**Linux** — download `KikyaBrowser-<v>-linux-x86_64.AppImage` (or `-aarch64`), then `chmod +x KikyaBrowser-*.AppImage` and run it. Requires `libwebkit2gtk-4.1-0`, `libgtk-3-0`, `libxkbcommon-x11-0` and an X11 session or XWayland (`DISPLAY` set).

**Updates:** the browser checks GitHub releases on startup (and on demand from the ⋮ menu → "Check for updates"). When a newer version exists, the menu offers "Update to vX.Y.Z" — it downloads the right asset for your OS (Setup exe on Windows; tarball or AppImage on Linux — AppImages launch in place, tarballs unpack and install via `install.sh` or replace the portable binary) and preserves your profile (history, bookmarks, cookies).

Building releases: `./build_installer.ps1` builds the browser first, then `installer/` (a tiny dependency-free Rust crate), producing `KikyaBrowser-Setup.exe` + `kikya-browser.exe`; `./packaging/linux/build-appimage.sh` produces the Linux AppImage. Pushing a `vX.Y.Z` tag builds and attaches both platforms' assets via `.github/workflows/release.yml`.
