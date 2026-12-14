# Kikya Browser v0.3.1

Hotfix on top of v0.3.0: rounded window corners and animation polish.

## What's fixed / new

- **Rounded window corners** — the frameless window is now properly rounded, including over the page content. Windows 11 uses native DWM rounding (`DWMWA_WINDOW_CORNER_PREFERENCE`), which also un-rounds automatically when maximized; Windows 10 falls back to a rounded-rectangle window clip that reapplies on resize.
- **Animations** — the find bar now slides in when opened; toolbar buttons, caption controls, the bookmark star and tab-close buttons give tactile press feedback; tab activation smoothly animates shadow and border. Everything respects `prefers-reduced-motion`.

## Assets

- `KikyaBrowser-Setup.exe` — installer (per-user, shortcuts + uninstall entry)
- `kikya-browser.exe` — portable build, no install needed

## Requirements

Windows 10/11 with the WebView2 Runtime (preinstalled on Windows 11).
