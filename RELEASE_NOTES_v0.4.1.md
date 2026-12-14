# Kikya Browser v0.4.1

Hotfix for v0.4.0.

## Fixed
- **Windowed mode was broken**: in a non-maximized window the tab strip, address bar and caption buttons were clipped away (only the page content was visible). Root cause: the rounded-corner window region was built from `GetWindowRect` *screen* coordinates instead of window-relative ones, so the clipping region was shifted by the window's position on screen. Maximized mode was unaffected. The region is now built in window coordinates, and the tab WebView mount bounds respect the frame inset like the rest of the layout. Verified in both windowed and maximized modes.
- **Popup panels (Downloads, Bookmarks, History, menu) didn't open**: the chrome WebView was raised in the z-order with `HWND_TOPMOST` (-1), which silently does nothing for child windows, so the panels were painted underneath the page content. Now raised with `HWND_TOP` (0), so panels appear as true overlays on top of the page.
- **No more empty half-screen background when a panel opens**: the expanded chrome viewport no longer paints the toolbar gradient over the whole popup area — the gradient is confined to the top strip, and the area below the panel is transparent, showing the page underneath.
- **Smooth window corners**: window corners are now rounded by DWM (`DWMWCP_ROUND`, anti-aliased, drop shadow preserved) instead of a GDI `CreateRoundRectRgn` region, whose hard staircase edge looked pixelated. The GDI region remains only as a pre-Windows-11 fallback.
- **Dragged tab no longer disappears behind other tabs**: while dragging, a tab is pinned above its siblings (`z-index`) with a solid opaque fill, so it stays fully visible sliding over neighboring tabs (e.g. the google.com tab) instead of sinking underneath them.

## Release files
- `KikyaBrowser-Setup.exe` — installer
- `kikya-browser.exe` — portable build

Website: https://nazarvalyo-dotcom.github.io/kikya-site/
