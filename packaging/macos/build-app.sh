#!/usr/bin/env bash
# Build "Kikya Browser.app" for the host architecture and zip it.
# The app is ad-hoc signed, not notarized: Gatekeeper asks the user to
# confirm the first launch. Run on macOS.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }
ARCH="$(uname -m)" # arm64 or x86_64

cargo build --release --locked

WORK="$(mktemp -d)"
APP="$WORK/Kikya Browser.app"
mkdir -p "$APP/Contents/MacOS" "$APP/Contents/Resources" "$WORK/icon.iconset"
cp target/release/chromium-rust "$APP/Contents/MacOS/kikya-browser"
for s in 16 32 128 256 512; do
  sips -z $s $s assets/icon.png --out "$WORK/icon.iconset/icon_${s}x${s}.png" >/dev/null
done
iconutil -c icns "$WORK/icon.iconset" -o "$APP/Contents/Resources/icon.icns"
cat > "$APP/Contents/Info.plist" <<PLIST
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
  <key>CFBundleName</key><string>Kikya Browser</string>
  <key>CFBundleIdentifier</key><string>io.github.nazarvalyo-dotcom.kikya-browser</string>
  <key>CFBundleExecutable</key><string>kikya-browser</string>
  <key>CFBundleIconFile</key><string>icon</string>
  <key>CFBundlePackageType</key><string>APPL</string>
  <key>CFBundleShortVersionString</key><string>$VERSION</string>
  <key>CFBundleVersion</key><string>$VERSION</string>
  <key>NSHighResolutionCapable</key><true/>
</dict></plist>
PLIST
codesign --force --sign - "$APP"
ditto -c -k --keepParent "$APP" "KikyaBrowser-$VERSION-macos-$ARCH.zip"
rm -rf "$WORK"
