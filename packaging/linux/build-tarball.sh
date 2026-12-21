#!/usr/bin/env bash
# Build the portable Linux release tarball:
#   KikyaBrowser-<version>-linux-x86_64.tar.gz
# containing the binary, .desktop entry, icon and install.sh.
# Run on Linux (CI does):  ./packaging/linux/build-tarball.sh
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/../.." && pwd)"
cd "$ROOT"

VERSION="$(sed -n 's/^version[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' Cargo.toml | head -n1)"
[ -n "$VERSION" ] || { echo "could not read version from Cargo.toml" >&2; exit 1; }

echo "==> cargo build --release --locked"
cargo build --release --locked

ARCH="$(uname -m)" # x86_64 or aarch64
STAGE="release/kikya-browser-$VERSION-linux-$ARCH"
rm -rf "$STAGE"
mkdir -p "$STAGE"
cp -f target/release/chromium-rust "$STAGE/kikya-browser"
chmod +x "$STAGE/kikya-browser"
cp -f packaging/linux/kikya-browser.desktop "$STAGE/"
cp -f packaging/linux/install.sh "$STAGE/"
chmod +x "$STAGE/install.sh"
cp -f assets/icon.png "$STAGE/icon.png"
cat > "$STAGE/README.txt" <<EOF
Kikya Browser $VERSION (Linux $ARCH)

Install for your user (no root):
  ./install.sh
then launch "Kikya Browser" from your application menu, or run:
  kikya-browser [URL]

Requirements: WebKitGTK 4.1 runtime libraries (libwebkit2gtk-4.1-0),
GTK 3, and an X11 display (Wayland sessions need XWayland). Most distros
ship them; on Debian/Ubuntu:
  sudo apt install libwebkit2gtk-4.1-0 libgtk-3-0

Profile & data: \$XDG_DATA_HOME/kikya-browser (default ~/.local/share/kikya-browser)
Downloads:      \$XDG_DOWNLOAD_DIR or ~/Downloads
EOF

tar -czf "KikyaBrowser-$VERSION-linux-$ARCH.tar.gz" -C release "kikya-browser-$VERSION-linux-$ARCH"
rm -rf "$STAGE"
echo "==> built KikyaBrowser-$VERSION-linux-$ARCH.tar.gz"
