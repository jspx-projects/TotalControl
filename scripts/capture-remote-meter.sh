#!/usr/bin/env bash
# Capture the TotalMix Remote meter stream and the host Global OSC levels on
# one clock, for decoding the 0x03 frame against the host's own dB values.
#
# The meter stream needs a raw packet socket, so the capture itself runs as
# root.  The pcap is written through a user-owned redirect, so the output file
# stays owned by you.  The OSC logger runs unprivileged on the controller port.
#
# Usage:
#   scripts/capture-remote-meter.sh [seconds]
#
# Environment:
#   IFACE      interface to capture on            (default vboxnet0)
#   PORT       TotalMix Remote host port          (default 7020; 7009 for 1.x)
#   OSC_PORT   Global OSC feedback port           (default 9001)
#   OUT        output root                        (default docs/work/bench/data)
#   STAMP      output directory name              (default meter-<timestamp>)
#
# Output:
#   $OUT/$STAMP/meter.pcap   host<->client UDP on PORT
#   $OUT/$STAMP/osc.log      "<epoch> /level/<bus>/<n> <dB>" lines
#
# Password-free sudo for repeated use: add a drop-in such as
#   <user> ALL=(root) NOPASSWD: /usr/bin/tcpdump /usr/bin/timeout
# to /etc/sudoers.d/tm-capture with visudo.  Until then sudo asks once.
set -euo pipefail

SECS=${1:-30}
IFACE=${IFACE:-vboxnet0}
PORT=${PORT:-7020}
OSC_PORT=${OSC_PORT:-9001}
HERE=$(cd "$(dirname "$0")" && pwd)
ROOT=$(cd "$HERE/.." && pwd)
OUT=${OUT:-"$ROOT/docs/work/bench/data"}
STAMP=${STAMP:-meter-$(date +%Y%m%dT%H%M%S)}
DIR="$OUT/$STAMP"

mkdir -p "$DIR"

echo "capture: ${SECS}s on $IFACE udp/$PORT, osc $OSC_PORT -> $DIR" >&2

python3 "$HERE/tm-osc-levels.py" --port "$OSC_PORT" --seconds "$((SECS + 2))" \
    --out "$DIR/osc.log" &
OSC_PID=$!
sleep 1

# The redirect is opened by this shell, so the file is owned by the caller.
# -U flushes each packet; tcpdump exits on SIGTERM from timeout.
if [ "$(id -u)" -eq 0 ]; then
    timeout "$SECS" tcpdump -i "$IFACE" -nn -s 0 -U -w - "udp port $PORT" \
        > "$DIR/meter.pcap" || true
else
    echo "capture needs root; sudo may ask for your password" >&2
    timeout "$SECS" sudo tcpdump -i "$IFACE" -nn -s 0 -U -w - "udp port $PORT" \
        > "$DIR/meter.pcap" || true
fi

wait "$OSC_PID" 2>/dev/null || true

if [ ! -s "$DIR/meter.pcap" ]; then
    echo "no packets captured (wrong IFACE or PORT?)" >&2
    exit 1
fi

echo "wrote $DIR/meter.pcap ($(stat -c %s "$DIR/meter.pcap") bytes)" >&2
echo "wrote $DIR/osc.log ($(wc -l < "$DIR/osc.log") level lines)" >&2
