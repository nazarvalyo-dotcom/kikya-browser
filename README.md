# Kikya Browser

A real desktop browser written in Rust: a custom shell over Chromium via **WebView2** (Microsoft Edge's engine, shipped with Windows 11), driven by [wry](https://github.com/tauri-apps/wry) + [winit](https://github.com/rust-windowing/winit).

It has a minimal Chrome-like UI written in HTML/CSS/JS (`src/chrome.html`, Material 3 style with blur and smooth animations), multi-tab browsing, and a New Tab page.

> **Honest positioning:** this is not a rewrite of Chromium/Blink. The rendering engine is still Microsoft's WebView2 (Blink). What is ours: the browser shell — window, tabs, address bar, bookmarks, history, downloads, zoom, find-in-page — plus small WebView2 tuning flags that lower memory use. If you fork Blink, you lose the embeddable WebView2. If you use WebView2, you get a working browser today, but with its limits. That trade-off is deliberate (see [Why not Servo](#why-not-servo)).

## Run

```powershell
cargo run
```

Open a specific URL:

```powershell
cargo run -- https://example.com
```

Release build (GUI subsystem, no console window):

```powershell
cargo build --release
# -> target\release\chromium-rust.exe
```

If no URL is given, a **New Tab page** opens (search box + quick-access tiles from bookmarks/history). The **Home** button (`Ctrl+H`) goes to google.com.

## Architecture

| Chromium component | Here |
| --- | --- |
| Browser process (UI, tabs) | Rust process (`src/main.rs`, winit) |
| Renderer (Blink) | WebView2 content webviews (one per tab) |
| V8 | WebView2's built-in JS engine |
| Browser UI (Chrome UI) | A separate WebView hosting `src/chrome.html` |
| Navigation / IPC | JSON messages: `window.ipc.postMessage` → `EventLoopProxy<AppEvent>` in Rust |
| Profile / cookies | Shared `wry::WebContext`, storage in `%LOCALAPPDATA%\chromium-rust\webview2` |
| Download manager | `with_download_started_handler` / `with_download_completed_handler`, writes to `%USERPROFILE%\Downloads` |
| Zoom | wry `WebView::zoom` per tab, restored from saved session |

Notes:

- Inactive tabs are **frozen, not destroyed**: their WebView stays alive but hidden (`set_visible(false)`), so scroll position, forms and page state survive a tab switch. Only the active tab's WebView occupies the content area.
- On startup, saved tabs are restored **lazily**: only the active tab mounts its WebView immediately; the rest mount on first activation, so a restored session doesn't spike memory.
- The chrome UI lives in its own WebView above the content one. Rust pushes state to it with `window.__rustSetState({...})`.
- The `BrowserEngine` trait (`load`, `reload`, `back`, `forward`, `set_zoom`, bounds, visibility, focus) is the seam where another engine could plug in later.
- Stopping a page load uses JS `window.stop()` injected into the page, since wry/WebView2 exposes no native stop API.

## Why not Servo?

Servo is impressive, but for a Windows desktop browser today:

- It builds via `mach`, not as an embeddable Cargo crate — there is no stable "drop-in renderer" API.
- Windows builds need a heavy, sometimes flaky toolchain setup.
- Web compatibility is still far behind Blink: most real sites won't render correctly.

WebView2 ships with Windows 11 and renders the modern web correctly today. Servo would be a research project, not a usable browser.

## What works

1. **Omnibox** — type a URL or a search query. A bare host (`google.com`, `localhost:3000`, `127.0.0.1`) opens directly; anything else goes to a DuckDuckGo search. While you browse, the address bar reliably shows the **current site** (e.g. `google.com`); focus it to see/edit the full URL.
2. **Back / Forward / Reload / Stop** — buttons and hotkeys; disabled state follows navigation history, and Reload turns into Stop while a page is loading.
3. **Multi-tab** — new tab (`Ctrl+T`), close (`Ctrl+W` or the × on the tab), middle-click to close, `Ctrl+Tab` / `Ctrl+1..9` to switch, animated open/close.
4. **Freeze/thaw** — inactive tabs keep their page state; the active tab is the only visible WebView.
5. **Reopen closed tab** — `Ctrl+Shift+T` restores the last closed tab (URL, title, zoom).
6. **New Tab page** — search box + quick-access tiles (bookmarks, else history) with favicons and a letter fallback.
7. **"Sign in with Google"** — pages get a regular desktop Chrome user-agent, so Google doesn't reject the embedded WebView as "insecure".
8. **Bookmarks & history panels** — bookmark the current page with the star (locked while on insecure http pages), browse history from the toolbar; stored as JSON in the profile.
9. **Downloads panel** — downloads go to `%USERPROFILE%\Downloads`, with a progress queue, completion state and a toolbar badge.
10. **⋮ menu** — zoom controls, Bookmarks / History / Downloads, and update status ("Check for updates" / "Update to vX.Y.Z" with one-click install).
11. **Zoom per tab** — `Ctrl+=` / `Ctrl+-` / `Ctrl+0`, or `Ctrl` + mouse wheel; the level sticks to the tab and is saved with the session.
12. **Find in page** — `Ctrl+F`, `Enter` / `Shift+Enter`, live match count, `Esc` closes.
13. **Favicons** — fetched via `google.com/s2/favicons`; a spinner shows while loading, a letter tile otherwise.
14. **Real JS/HTML** — actual Blink renderer: forms, videos, WebGL, etc. all work.
15. **Persistent cookies/storage** — shared WebView2 profile between the chrome UI and all tabs.
16. **Session restore** — tabs (and zoom) are saved and restored on restart; NTP/`data:` tabs are never saved.
17. **GPU acceleration** — WebView2 hardware rendering.
18. **Material 3 UI** — translucent blurred surfaces, emphasized easing, smooth animations (respects `prefers-reduced-motion`).

### Hotkeys

| Keys | Action |
| --- | --- |
| `Ctrl+L` | Focus address bar |
| `Ctrl+T` / `Ctrl+W` | New / close tab |
| `Ctrl+Shift+T` | Reopen closed tab |
| `Ctrl+R` | Reload |
| `Ctrl+D` | Bookmark this page |
| `Ctrl+H` | Home (google.com) |
| `Ctrl+F` | Find in page (`Esc` closes) |
| `Ctrl+=` / `Ctrl+-` / `Ctrl+0` | Zoom in / out / reset (also `Ctrl` + wheel) |
| `Ctrl+Tab` / `Ctrl+1..9` | Next tab / go to tab N |
| `Alt+←` / `Alt+→` | Back / forward |

## RAM optimization

Goal: as light as possible without breaking the web.

- **Freeze/thaw + lazy restore** (above): only the active tab renders; restored tabs cost nothing until opened.
- **WebView2 tuning flags** (`with_additional_browser_args`): disables Translate, MediaRouter, SmartScreen UI, background networking, component update, breakpad, field-trial config, sync, default apps, extensions; small disk/media caches (8 MB); caps the JS heap (`--max-old-space-size=512`); limits renderer processes (`--renderer-process-limit=3`); trims pings, device discovery, print preview and speech API. Deliberately non-aggressive: tabs are frozen, never unloaded or muted.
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

```powershell
cargo test
```

6 unit tests: address-bar normalization (empty → home, phrase → search, host → https, scheme/localhost kept), download filename sanitizing/uniqueness, and version comparison for the updater.

## Honest limitations

- **Shell, not a Blink rewrite.** The renderer is WebView2 (Edge). There is no custom layout/paint engine.
- **Lazy-restored tabs reload.** Tabs that were never mounted in this session load fresh on first activation (scroll/forms/history position are lost for those); mounted tabs keep state via freeze/thaw.
- **Loading indicator is approximate.** wry/WebView2 has no page-load-started event, so the spinner is driven by navigation/title changes.
- **Windows first.** The current engine impl is WebView2; Linux/macOS would need WebKitGTK/WKWebView impls of `BrowserEngine`.
- **Not full Chrome.** No extensions, sync, profiles, or built-in PDF viewer UI (WebView2's is disabled by the tuning flags).
- **Favicons via Google's service** — a network fetch per host; offline you get letter tiles.
- **`--renderer-process-limit` / JS heap cap caveats.** The renderer limit is a hint WebView2 may or may not honor; the heap cap trades memory for possible GC pressure on very heavy pages.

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

## Download

Grab `KikyaBrowser-Setup.exe` from the [v0.3.2 release](https://github.com/nazarvalyo-dotcom/kikya-browser/releases/tag/v0.3.2) and run it — it installs per-user to `%LOCALAPPDATA%\Programs\KikyaBrowser`, adds Desktop/Start Menu shortcuts and a standard uninstall entry (Settings → Apps). A portable `kikya-browser.exe` (single self-contained executable, no install) is also attached to each release. Requires Windows 10/11 with the WebView2 Runtime (preinstalled on Windows 11).

**Updates:** the browser checks GitHub releases on startup (and on demand from the ⋮ menu → "Check for updates"). When a newer version exists, the menu offers "Update to vX.Y.Z" — it downloads the setup exe, restarts into the installer, and preserves your profile (history, bookmarks, cookies) in `%LOCALAPPDATA%\chromium-rust`.

Building the installer: the setup stub embeds the browser exe, so `./build_installer.ps1` builds the browser first, then `installer/` (a tiny dependency-free Rust crate), producing `KikyaBrowser-Setup.exe`.
