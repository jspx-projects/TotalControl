#!/bin/bash
# Capture the TotalMix Remote TCP control stream and UDP channel.
#
# TM_TRACE_HOST is required.  UDP port 9001 is the Global OSC meter feedback
# and is excluded; the Remote server's dynamic port is kept.
set -euo pipefail
host=${TM_TRACE_HOST:?set TM_TRACE_HOST to the TotalMix host}
out=${1:-/tmp/tmremote-$(date +%Y%m%dT%H%M%S).pcap}
exec tcpdump -i any -tt -s 0 -w "$out" \
    "host $host and (tcp port 7009 or (udp and not port 9001))"
