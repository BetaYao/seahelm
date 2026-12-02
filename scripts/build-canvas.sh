#!/usr/bin/env bash
# Build the Excalidraw page (clients/canvas) and install it at <dest>.
#
# The build is kept in ~/.cache/seahelm/canvas/<hash of its sources>, so only
# a change to clients/canvas costs an npm build (and, the first time, network
# for `npm ci`). Without npm the app is still built: <dest> gets a page that
# says the canvas is missing, and .excalidraw files show that.
set -euo pipefail

# Xcode runs build phases with a bare PATH.
export PATH="/opt/homebrew/bin:/usr/local/bin:$PATH"

DEST="${1:?usage: build-canvas.sh <dest>}"
ROOT="$(cd "$(dirname "$0")/.." && pwd)"
SRC="${ROOT}/clients/canvas"

HASH="$(cd "${SRC}" && cat package.json package-lock.json index.html vite.config.js \
  scripts/*.mjs src/* | shasum -a 256 | cut -c1-16)"
CACHE="${HOME}/.cache/seahelm/canvas/${HASH}"

if [ ! -f "${CACHE}/index.html" ]; then
  if ! command -v npm >/dev/null 2>&1; then
    echo "warning: npm not found; .excalidraw files will not open as a canvas" >&2
    rm -rf "${DEST}"
    mkdir -p "${DEST}"
    cat > "${DEST}/index.html" <<'HTML'
<!doctype html><meta charset="utf-8"><body style="font:13px -apple-system;color:#888;padding:24px">
This build of Seahelm has no canvas: it was built without npm (see scripts/build-canvas.sh).
<script>window.webkit?.messageHandlers?.seahelmCanvas?.postMessage({type:"missing"})</script>
HTML
    exit 0
  fi
  (
    cd "${SRC}"
    # --include=optional: rolldown's native binding is an optional dependency.
    npm ci --no-audit --no-fund --include=optional
    npm run build
  )
  mkdir -p "$(dirname "${CACHE}")"
  rm -rf "${CACHE}.tmp"
  cp -R "${SRC}/dist" "${CACHE}.tmp"
  rm -rf "${CACHE}"
  mv "${CACHE}.tmp" "${CACHE}"
fi

mkdir -p "${DEST}"
rsync -a --delete "${CACHE}/" "${DEST}/"
