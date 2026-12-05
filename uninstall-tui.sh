#!/usr/bin/env bash
set -euo pipefail

PREFIX="${PREFIX:-$HOME/.local}"
BIN_PATH="$PREFIX/bin/fastide-tui"

rm -f "$BIN_PATH"

echo "fastide-tui uninstalled from $PREFIX."
