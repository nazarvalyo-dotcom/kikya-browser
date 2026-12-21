# Kikya Browser v1.0.0

Windows x64 is the tested platform. The Linux, macOS, Windows ARM64 and Android
builds are new: they compile, but **have not been tried on real devices yet**.

## Changes

- Premium Violet redesign of the browser UI and start page.
- Fixed: session lost when the last tab or window was closed.
- Fixed: downloads losing their file extension.
- Fixed: popups were requested twice; a custom User-Agent now also covers their
  first request. `user_agent = auto` keeps the engine's native User-Agent.
- Fixed: the Linux build crashed on start on desktops with transparent windows
  (also affected 0.7.0).
- Removed WebView2 flags that caused lag and instability.
- The updater never offers a build for another architecture.
- New: Linux AppImage instead of the tarball.
- New: Android port (system WebView), Linux ARM64, Windows ARM64 and macOS
  builds.

## Downloads

| Platform | File |
| --- | --- |
| Windows x64 | `KikyaBrowser-Setup.exe` or `kikya-browser.exe` |
| Windows ARM64 | `KikyaBrowser-1.0.0-windows-arm64.exe` |
| Linux x86_64 | `KikyaBrowser-1.0.0-linux-x86_64.AppImage` |
| Linux ARM64 | `KikyaBrowser-1.0.0-linux-aarch64.AppImage` |
| macOS Apple Silicon / Intel | `KikyaBrowser-1.0.0-macos-arm64.zip` / `-x86_64.zip` |
| Android 10+ (ARM64) | `KikyaBrowser-1.0.0-android-arm64-debug.apk` |

## Known limitations

- Page loading on Windows may be slower than in Edge; the cause is under
  investigation.
- macOS builds are not notarized. Popups open as ordinary tabs there.
- The Android APK is debug-signed: a later build cannot update it in place,
  uninstall it first. No find in page, zoom menu, downloads panel, sync,
  profiles, extensions or popup windows.
- Linux needs WebKitGTK 4.1 (`libwebkit2gtk-4.1-0`),
  `libxkbcommon-x11-0` and X11 or XWayland; the AppImage does not bundle them. Make it executable: `chmod +x *.AppImage`.
