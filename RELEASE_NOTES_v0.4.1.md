# Kikya Browser v0.4.1

Hotfix for v0.4.0.

## Fixed
- **Windowed mode was broken**: in a non-maximized window the tab strip, address bar and caption buttons were clipped away (only the page content was visible). Root cause: the rounded-corner window region was built from `GetWindowRect` *screen* coordinates instead of window-relative ones, so the clipping region was shifted by the window's position on screen. Maximized mode was unaffected. The region is now built in window coordinates, and the tab WebView mount bounds respect the frame inset like the rest of the layout. Verified in both windowed and maximized modes.

## Release files
- `KikyaBrowser-Setup.exe` — installer
- `kikya-browser.exe` — portable build
