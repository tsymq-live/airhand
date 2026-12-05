#!/bin/bash
set -euo pipefail

HERE="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
CLIENT="$HERE/../client"
XTERM="$CLIENT/node_modules/@xterm"
OUT="${1:-${TARGET_BUILD_DIR:?}/${UNLOCALIZED_RESOURCES_FOLDER_PATH:?}/terminal}"

for f in "$XTERM/xterm/lib/xterm.js" "$XTERM/xterm/css/xterm.css" "$XTERM/addon-unicode11/lib/addon-unicode11.js"; do
  if [ ! -f "$f" ]; then
    echo "error: the remote terminal page needs xterm.js from client/node_modules: run \`npm ci\` in client/ first (missing $f)" >&2
    exit 1
  fi
done

rm -rf "$OUT"
mkdir -p "$OUT"
cp "$CLIENT/mobile-terminal/"*.html "$CLIENT/mobile-terminal/"*.js "$OUT/"
cp "$XTERM/xterm/css/xterm.css" "$OUT/"
for f in "$XTERM/xterm/lib/xterm.js" "$XTERM/addon-unicode11/lib/addon-unicode11.js"; do
  sed '/^\/\/# sourceMappingURL=/d' "$f" > "$OUT/$(basename "$f")"
done
