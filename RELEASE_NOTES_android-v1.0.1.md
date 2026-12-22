# Kikya Browser for Android 1.0.1

A fix release for Android only; desktop builds stay at 1.0.0.

- New phone layout: address bar and navigation at the bottom, menu, tabs and
  panels as bottom sheets, same Premium Violet theme and theme editor.
- Fixed: "choose photo/file" on websites (gallery, files, camera).
- Added: `window.open` popups, app links (`tel:`, `mailto:`, `intent:`), find in
  page, text size, share, copy link, long-press link menu, downloads list,
  fullscreen video, location permission, settings.
- Fixed: tabs duplicated when Android recreated the app; the UI is redrawn only
  when something changes.
- The app icon is shown in the browser.

**Install:** remove the previous test version first (this APK is signed with a
new temporary debug key), then install. Android 10+, ARM64.

**Not supported yet:** sync, profiles, extensions, camera/microphone inside web
pages, `blob:` downloads. Tested in an Android 14 emulator, not on real phones.
