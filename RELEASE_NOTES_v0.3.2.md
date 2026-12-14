# Kikya Browser v0.3.2

Hotfix on top of v0.3.1: animated panels for the ⋮ menu, Downloads, Bookmarks and History.

## What's fixed / new

- **Animated panels** — opening the ⋮ menu, Downloads, Bookmarks (saved) or History now plays a slide/fade-in with a staggered cascade of items; the panel title slides in too. Closing the panel animates out smoothly instead of disappearing instantly, and the empty state ("Nothing here yet") fades up when a list is empty.
- **Section switching replays the motion** — jumping from the ⋮ menu to Downloads, Bookmarks or History restarts the panel animation in place, so every section feels consistently animated.
- **Panel height-collapse fix** — previously, switching from the ⋮ menu to Downloads/Bookmarks/History first collapsed the chrome bar to its compact height and then rendered the panel clipped inside it, which looked broken. The panel now stays at full height and switches section in place.
- Everything still respects `prefers-reduced-motion` — with reduced motion enabled, the panel opens/closes without animation.

## Assets

- `KikyaBrowser-Setup.exe` — installer (per-user, shortcuts + uninstall entry)
- `kikya-browser.exe` — portable build, no install needed

## Requirements

Windows 10/11 with the WebView2 Runtime (preinstalled on Windows 11).
