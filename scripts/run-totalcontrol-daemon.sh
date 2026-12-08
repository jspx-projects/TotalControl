#!/usr/bin/env bash
# Build the current TotalControl sources and start TotalControl Server (TCS).
#
# The desktop entry points here so a menu launch never starts a stale
# development build.  The release profile is the default; set
# TOTALCONTROL_BUILD_PROFILE=dev for the fast-to-build development binary.
#
# TCS serves the opened RME unit to TotalMix Remote on the local
# Remote address (TCP and UDP 127.0.0.2:7010).  It keeps its live state per
# unit under the user data directory and saves on client disconnect and on
# SIGTERM/SIGINT.  TOTALCONTROL_MODEL selects uc, ucx or auto; the default
# auto scans the hwdep units and opens the first supported one.
set -euo pipefail

ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
WORKSPACE="$ROOT/ui/totalcontrol"
PROFILE="${TOTALCONTROL_BUILD_PROFILE:-release}"
case "$PROFILE" in
    dev) OUT_DIR="debug" ;;
    *) OUT_DIR="$PROFILE" ;;
esac
BIN="$WORKSPACE/target/$OUT_DIR/totalcontrol-server"

CARGO="${CARGO:-}"
if [ -z "$CARGO" ]; then
    CARGO="$(command -v cargo || true)"
fi
if [ -z "$CARGO" ] && [ -x "$HOME/.cargo/bin/cargo" ]; then
    CARGO="$HOME/.cargo/bin/cargo"
fi
if [ -z "$CARGO" ]; then
    "${NOTIFY_SEND:-notify-send}" "TotalControl" "cargo was not found" 2>/dev/null || true
    exit 1
fi

cd "$WORKSPACE"
if ! "$CARGO" build -p totalcontrol-server --profile "$PROFILE" --quiet; then
    "${NOTIFY_SEND:-notify-send}" "TotalControl Server" "TotalControl Server build failed; see the terminal" 2>/dev/null || true
    exit 1
fi

MODEL="${TOTALCONTROL_MODEL:-auto}"
HOST_IP="${TOTALCONTROL_HOST_IP:-127.0.0.2}"
PORT="${TOTALCONTROL_PORT:-7010}"
# A fresh id on every start makes the client reload the state and take the
# new session nonce, even when a bail-out and restart share one second.
ID="${TOTALCONTROL_DEVICE_ID:-$(( ( $(date +%s%N) / 1000 ^ $$ ) & 0x7fffffff ))}"
exec "$BIN" --core fireface --model "$MODEL" \
    --id "$ID" --http "$HOST_IP:$PORT" --udp "$HOST_IP:$PORT" "$@"
