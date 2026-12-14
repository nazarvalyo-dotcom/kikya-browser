# Kikya Browser v0.4.0

## What's new
- **Customize appearance** (Menu → Customize appearance): light/dark scheme, accent and gradient colours, surface colour, glass opacity and blur, window/tab corner radius, density (compact/normal/spacious), tab style, UI font and size, animation mode (full/reduced/off), plus advanced custom CSS. Settings are stored in `settings.json`; the default is the "Midnight" preset.
- **Window backdrop fix**: the window is now opaque with the documented DWM system backdrop (acrylic) instead of the old transparent-window hack — no more black corners/frame; the perimeter frame is painted in the theme surface colour and corner radius follows the Customize setting.
- **Tab discarding (LRU)**: at most 4 tab renderers stay alive (active + most recently used). Older background tabs unload their renderer but keep title/URL/zoom in the tab strip and reload on activation — RAM stays bounded with many tabs open, nothing is closed behind your back.
- **Performance**: coalesced UI state pushes (~16 ms bursts collapse into one), debounced disk saves (~250 ms, flushed synchronously on quit), and keyed tab rendering — tab elements are created once and reused, with FLIP/WAAPI compositor animations instead of full DOM rebuilds.
- **Downloads panel reworked** (Chrome-style popup): header with a close button, a file-type icon per download (archives, images, media, apps, documents), filename with a `size • Done / time ago` subline, and an "All downloads" footer that opens the downloads folder.
- **All tabs are frosted glass**: every tab — idle, hovered and active — has its own translucent fill with backdrop blur, so the whole tab strip looks like glass. The Customize glass opacity/blur sliders control it.
- **Popup panels animate their background**: downloads, bookmarks, history, menu and customize now open as small Chrome-style popup windows anchored under the toolbar instead of a full-width inline block, and the panel container itself scales/fades from the anchor corner on both open and close (no more wooden snap).
- **Chrome-sized tabs**: tab height and width now match Google Chrome's proportions (36 px tall, up to 240 px wide, min 80 px).

## Fixed
- **Windowed mode was broken**: in a non-maximized window the tab strip, address bar and caption buttons were clipped away (only the page content was visible). Root cause: the rounded-corner window region was built from `GetWindowRect` *screen* coordinates instead of window-relative ones, so the clipping region was shifted by the window's position on screen. Maximized mode was unaffected. The region is now built in window coordinates, and the tab WebView mount bounds respect the frame inset like the rest of the layout. Verified in both windowed and maximized modes.
- **Downloads no longer saved as `.bin`**: files downloaded from URLs without an extension used to get a `.bin` suffix. They are now saved under their real (percent-decoded) name with no invented extension.
- **Popup panels reworked as true overlays**: an earlier 0.4.0 build expanded the chrome area and pushed the page down, leaving an empty gradient window and a panel that vanished on reopen. Panels are now transparent overlays floating above the unmoved page, close with a CSS scale/fade animation, and close on click-outside.

## Release files
- `KikyaBrowser-Setup.exe` — installer
- `kikya-browser.exe` — portable build
