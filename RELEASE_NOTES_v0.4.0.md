# Kikya Browser v0.4.0

## What's new
- **Customize appearance** (Menu → Customize appearance): light/dark scheme, accent and gradient colours, surface colour, glass opacity and blur, window/tab corner radius, density (compact/normal/spacious), tab style, UI font and size, animation mode (full/reduced/off), plus advanced custom CSS. Settings are stored in `settings.json`; the default is the "Midnight" preset.
- **Window backdrop fix**: the window is now opaque with the documented DWM system backdrop (acrylic) instead of the old transparent-window hack — no more black corners/frame; the perimeter frame is painted in the theme surface colour and corner radius follows the Customize setting.
- **Tab discarding (LRU)**: at most 4 tab renderers stay alive (active + most recently used). Older background tabs unload their renderer but keep title/URL/zoom in the tab strip and reload on activation — RAM stays bounded with many tabs open, nothing is closed behind your back.
- **Performance**: coalesced UI state pushes (~16 ms bursts collapse into one), debounced disk saves (~250 ms, flushed synchronously on quit), and keyed tab rendering — tab elements are created once and reused, with FLIP/WAAPI compositor animations instead of full DOM rebuilds.

## Release files
- `KikyaBrowser-Setup.exe` — installer
- `kikya-browser.exe` — portable build
