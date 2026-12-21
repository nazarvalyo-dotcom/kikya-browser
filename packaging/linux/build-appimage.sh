#!/usr/bin/env bash
# Build KikyaBrowser-<version>-linux-<arch>.AppImage.
# Only the browser is inside: WebKitGTK 4.1, GTK and GPU drivers come from the
# host, so no stray system libraries are bundled. Run on Linux.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
ARCH="$(uname -m)" # x86_64 or aarch64

cargo build --release --locked

WORK="$(mktemp -d)"
APPDIR="$WORK/KikyaBrowser.AppDir"
install -Dm755 target/release/chromium-rust "$APPDIR/usr/bin/kikya-browser"
install -Dm644 assets/icon.png "$APPDIR/usr/share/icons/hicolor/512x512/apps/kikya-browser.png"
cp assets/icon.png "$APPDIR/kikya-browser.png"
# TryExec would hide the menu entry: the binary is not on the host PATH.
sed '/^TryExec=/d' packaging/linux/kikya-browser.desktop > "$APPDIR/kikya-browser.desktop"
install -Dm644 "$APPDIR/kikya-browser.desktop" "$APPDIR/usr/share/applications/kikya-browser.desktop"
ln -s usr/bin/kikya-browser "$APPDIR/AppRun"

curl -fsSL -o "$WORK/appimagetool" \
  "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-$ARCH.AppImage"
chmod +x "$WORK/appimagetool"
ARCH="$ARCH" APPIMAGE_EXTRACT_AND_RUN=1 "$WORK/appimagetool" "$APPDIR" \
  "KikyaBrowser-$VERSION-linux-$ARCH.AppImage"
rm -rf "$WORK"
