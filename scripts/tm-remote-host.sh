#!/usr/bin/env bash
set -euo pipefail

# Serve the host Fireface to TotalMix Remote.
#
# The local client binds 127.0.0.1:PORT and connects to 127.0.0.2:PORT; the
# daemon therefore binds 127.0.0.2, not the wildcard address.  Set
# TOTALMIX_HOST_IP to serve a different address to another machine.
#
# TCS keeps TCS-state per unit under <data>/state/state-<unit-key>.tcstate
# and saves it every minute, on client disconnect, on USB removal, on a
# unit switch and on SIGTERM/SIGINT. TOTALMIX_STATE seeds that file once;
# later starts need no seed. TOTALMIX_EXTRA adds the static block 5
# records (labels and layout).

ROOT=$(cd "$(dirname "$0")/.." && pwd)
BIN=${TOTALCONTROL_SERVER:-"$ROOT/ui/totalcontrol/target/debug/totalcontrol"}
MODEL=${TOTALMIX_MODEL:-uc}
PORT=${TOTALMIX_PORT:-7010}
HOST_IP=${TOTALMIX_HOST_IP:-127.0.0.2}
# A new id each start makes the client refetch the state and start a fresh
# UDP session; the backend also starts a new state sequence generation.
ID=${TOTALMIX_DEVICE_ID:-$(date +%s)}

case "$MODEL" in
    uc) DEVICE="Fireface UC (1)" ;;
    ucx) DEVICE="Fireface UCX (1)" ;;
    *)
        echo "TOTALMIX_MODEL must be uc or ucx, not '$MODEL'" >&2
        exit 1
        ;;
esac

if [ ! -x "$BIN" ]; then
    echo "server binary not found: $BIN" >&2
    echo "build it with: cargo build -p totalcontrol (in ui/totalcontrol)" >&2
    exit 1
fi

STATE_ARGS=()
if [ -n "${TOTALMIX_STATE:-}" ]; then
    STATE_ARGS=(--state "$TOTALMIX_STATE")
fi
EXTRA_ARGS=()
if [ -n "${TOTALMIX_EXTRA:-}" ]; then
    EXTRA_ARGS=(--extra "$TOTALMIX_EXTRA")
fi

echo "serving $DEVICE on $HOST_IP:$PORT (TCP and UDP)" >&2
exec "$BIN" \
    --no-tray \
    --core fireface --model "$MODEL" \
    --device "$DEVICE" --id "$ID" \
    --http "$HOST_IP:$PORT" \
    --udp "$HOST_IP:$PORT" \
    "${STATE_ARGS[@]}" "${EXTRA_ARGS[@]}" "$@"
