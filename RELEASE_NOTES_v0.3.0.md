## Kikya Browser v0.3.0

Liquid-glass Material 3 redesign, gentle RAM tuning and bug fixes.

### What's new
- **Liquid Glass UI**: frosted-glass chrome — heavy backdrop blur + saturation over a rich gradient mesh, specular highlights, 1px light borders and layered elevation shadows on tabs, the address bar and panels.
- **Gentle RAM tuning**: renderer-process limit (3), no pings, no device discovery / print preview / speech API — on top of the existing freeze/thaw and lazy restore. Nothing is unloaded or muted.
- **Tab indicator fix**: background tabs are now correctly shown dimmed ("frozen") in the tab strip.
- **README** claims corrected to match the actual browser flags.

### Assets
- `KikyaBrowser-Setup.exe` — installer (per-user install, shortcuts, uninstall entry)
- `kikya-browser.exe` — portable build, no installation needed

Requirements: Windows 10/11 with the WebView2 Runtime (preinstalled on current Windows).
