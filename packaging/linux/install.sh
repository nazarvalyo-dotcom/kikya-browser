#!/usr/bin/env bash
# Install Kikya Browser for the current user (no root needed).
# Honors XDG_DATA_HOME / XDG_BIN_HOME, defaults to ~/.local.
set -euo pipefail

SRC_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DATA_HOME="${XDG_DATA_HOME:-$HOME/.local/share}"
BIN_HOME="${XDG_BIN_HOME:-$HOME/.local/bin}"
APP_DIR="$DATA_HOME/kikya-browser"
ICON_DIR="$DATA_HOME/icons/hicolor/512x512/apps"
DESKTOP_DIR="$DATA_HOME/applications"

mkdir -p "$BIN_HOME" "$APP_DIR" "$ICON_DIR" "$DESKTOP_DIR"

cp -f "$SRC_DIR/kikya-browser" "$APP_DIR/kikya-browser"
chmod +x "$APP_DIR/kikya-browser"

# Stable entry point on PATH (falls back to a symlink to the app dir).
ln -sf "$APP_DIR/kikya-browser" "$BIN_HOME/kikya-browser"

if [ -f "$SRC_DIR/icon.png" ]; then
  cp -f "$SRC_DIR/icon.png" "$ICON_DIR/kikya-browser.png"
fi
if [ -f "$SRC_DIR/kikya-browser.desktop" ]; then
  cp -f "$SRC_DIR/kikya-browser.desktop" "$DESKTOP_DIR/kikya-browser.desktop"
fi

# Refresh desktop/icon caches when the tools are available (not fatal).
command -v update-desktop-database >/dev/null 2>&1 && update-desktop-database "$DESKTOP_DIR" || true
command -v gtk-update-icon-cache >/dev/null 2>&1 && gtk-update-icon-cache -q -t "$DATA_HOME/icons/hicolor" || true

echo "Kikya Browser installed:"
echo "  binary : $BIN_HOME/kikya-browser"
echo "  app    : $APP_DIR/kikya-browser"
echo "  desktop: $DESKTOP_DIR/kikya-browser.desktop"
case ":$PATH:" in
  *":$BIN_HOME:"*) ;;
  *) echo "NOTE: $BIN_HOME is not on your PATH — add it or launch via the desktop entry." ;;
esac
