#!/usr/bin/env bash
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
BIN_PATH="$PREFIX/bin/fastide"
BIN_REAL_PATH="$PREFIX/bin/fastide-bin"
DESKTOP_PATH="$PREFIX/share/applications/fastide.desktop"
ICON_SVG="$PREFIX/share/icons/hicolor/scalable/apps/fastide.svg"
ICON_PNG="$PREFIX/share/icons/hicolor/256x256/apps/fastide.png"

rm -f "$BIN_PATH" "$BIN_REAL_PATH" "$DESKTOP_PATH" "$ICON_SVG" "$ICON_PNG"

if command -v update-desktop-database >/dev/null 2>&1; then
    update-desktop-database "$PREFIX/share/applications" >/dev/null 2>&1 || true
fi

echo "fastIde uninstalled from $PREFIX."
echo "User settings in ~/.config/fastide were preserved (remove manually if desired)."
