#!/bin/bash
set -euo pipefail

BUILD_DIR="$(pwd)/.build"
CLEAN_RESTART=0

usage() {
  echo "Usage: $0 [--clean-restart]"
  echo "  --clean-restart    Remove local build cache before rebuilding"
}

while [[ $# -gt 0 ]]; do
  case "$1" in
    --clean-restart)
      CLEAN_RESTART=1
      shift
      ;;
    -h|--help)
      usage
      exit 0
      ;;
    *)
      echo "Unknown option: $1" >&2
      usage >&2
      exit 1
      ;;
  esac
done

if [[ "$CLEAN_RESTART" -eq 1 ]]; then
  echo "==> Performing clean restart (clearing .build)..."
  rm -rf "$BUILD_DIR"
fi

echo "==> Building Seahelm..."

# The project defaults to Developer ID signing so Keychain grants (the Gmail
# credentials) survive rebuilds. Contributors without that cert can still build
# locally — ad-hoc works for UI work; expect a Keychain prompt after each
# rebuild if you use the Gmail channel.
SIGN_ARGS=()
if ! security find-identity -v -p codesigning 2>/dev/null | grep -q 'Developer ID Application'; then
  echo "    (no Developer ID cert — using ad-hoc signing for this build)"
  SIGN_ARGS+=(CODE_SIGN_IDENTITY="-" DEVELOPMENT_TEAM="")
fi

if [[ ! -f GhosttyKit.xcframework/macos-arm64_x86_64/ghostty-internal.a ]]; then
  echo "==> GhosttyKit missing — running scripts/setup.sh (first-time setup)..."
  scripts/setup.sh
fi

xcodebuild -project seahelm.xcodeproj -scheme seahelm -configuration Debug \
  -derivedDataPath "$BUILD_DIR" \
  -skipPackagePluginValidation \
  "${SIGN_ARGS[@]+"${SIGN_ARGS[@]}"}" \
  build

# PRODUCT_NAME is Seahelm; on case-insensitive APFS seahelm.app resolves to the same bundle.
APP="$BUILD_DIR/Build/Products/Debug/Seahelm.app"
if [[ ! -d "$APP" ]]; then
  APP="$BUILD_DIR/Build/Products/Debug/seahelm.app"
fi

echo "==> Killing existing Seahelm..."
# PRODUCT_NAME is Seahelm; kill both casings.
# Do NOT pkill `seahelmd attach` processes here: SIGTERM to an attach client kills
# its session daemon (and the agent running inside) — that was the "restart
# loses all pane content" bug.
#
# The clients left behind are NOT harmless, as this comment used to claim. They
# never exit; launchd adopts them and they spin at 20-70% CPU forever, so every
# restart adds a few more (20 were found holding ~4.3 cores after a day of
# restarts). They cannot be reaped from here either — this script has no way to
# tell an orphan from the attach client of a session that is still in use.
# `SessionManager.cleanupOrphanSeahelmdClients` does it at app startup instead, where
# `seahelmd list` identifies the session daemons that must survive. See #44.
killall Seahelm seahelm 2>/dev/null || true
# `open` would only bring a still-quitting instance forward, so wait it out.
for _ in $(seq 1 50); do
  pgrep -x Seahelm >/dev/null || pgrep -x seahelm >/dev/null || break
  sleep 0.1
done

# Launch through LaunchServices, not as a child of this shell. Run from a
# terminal, the app's responsible process would be the terminal: macOS would
# apply the terminal's TCC grants (Screen Recording, Accessibility) instead of
# Seahelm's own, and memory views that sum by responsible process would count
# Seahelm and every pane's agent tree (tsc, rustc, …) under the terminal too.
# `open` hands the app this shell's environment, as the direct launch did;
# main.swift scrubs the pane context it may carry (SEAHELM_PANE_ID, …).
#
# The log stays off the checkout: launchd opens it, and `open` fails with
# -10810 when that path is on an external volume (no TCC grant there).
LOG="$HOME/Library/Logs/Seahelm/run.log"
mkdir -p "$(dirname "$LOG")"
: > "$LOG"

echo "==> Launching Seahelm (log: $LOG)..."
open "$APP" --stdout "$LOG" --stderr "$LOG"
