#!/usr/bin/env bash
# Build the current TotalControl sources and start the TotalControl Server tray.
#
# The tray owns TotalControl Server: starting it starts TCS, which serves the
# selected unit and waits while none is present.  TotalControl GUI keeps its
# own mixer icon.  Opening a settings dialog starts totaldaemon-settings,
# never the mixer.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE="$ROOT/ui/totalcontrol"
PROFILE="${TOTALCONTROL_BUILD_PROFILE:-release}"
case "$PROFILE" in
    dev) OUT_DIR="debug" ;;
    *) OUT_DIR="$PROFILE" ;;
esac
SETTINGS="$WORKSPACE/target/$OUT_DIR/totaldaemon-settings"
DAEMON="$WORKSPACE/target/$OUT_DIR/totaldaemon"

CARGO="${CARGO:-}"
if [ -z "$CARGO" ]; then
    CARGO="$(command -v cargo || true)"
fi
if [ -z "$CARGO" ] && [ -x "$HOME/.cargo/bin/cargo" ]; then
    CARGO="$HOME/.cargo/bin/cargo"
fi
if [ -z "$CARGO" ]; then
    "${NOTIFY_SEND:-notify-send}" "TotalControl Server" "cargo was not found" 2>/dev/null || true
    exit 1
fi

cd "$WORKSPACE"
if ! "$CARGO" build -p totalcontrol-server -p totalcontrol-settings -p totaldaemon --profile "$PROFILE" --quiet; then
    "${NOTIFY_SEND:-notify-send}" "TotalControl Server" "Build failed; see the terminal" 2>/dev/null || true
    exit 1
fi

export TOTALDAEMON_SETTINGS="$SETTINGS"
exec "$DAEMON" "$@"
