## What's new in v0.5.0

- **Linux build (new).** Kikya now ships for Linux x86_64 as a portable tarball (`KikyaBrowser-0.5.0-linux-x86_64.tar.gz`): unpack, run `./install.sh` for a user install (binary + `.desktop` entry + icon, no root), or run the binary directly. The engine is WebKitGTK via the same wry shell; profile/data live in `~/.local/share/kikya-browser` (XDG), downloads go to your XDG Downloads folder.
- **One codebase, two desktop builds.** Windows keeps its Setup exe + portable exe; Linux gets the tarball. Both are built by the same GitHub Actions workflow (`.github/workflows/release.yml`), and CI now builds and tests both platforms on every push/PR.
- **Native window chrome on Linux.** Linux (and macOS) use the window manager's own decorations — move/resize/min/max/close come from the WM instead of the frameless Windows caption buttons, which the tab strip hides automatically on those platforms.
- **Platform-aware updater.** The built-in updater picks the right release asset per OS: the Setup exe on Windows, the Linux tarball/AppImage on Linux (AppImages are launched in place after download).
- **Platform-correct defaults.** Desktop Chrome user-agent per OS, system font defaults (Cantarell on Linux, SF Pro Text on macOS, Segoe UI on Windows) and a matching theme font list.

No changes to existing Windows profiles: cookies and logins stay where they were.
