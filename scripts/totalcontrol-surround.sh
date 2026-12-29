#!/usr/bin/env bash
# Create the TotalControl 5.1 PipeWire sink.
#
# The Fireface/MR18 Pro Audio nodes expose 18 playback channels as AUX0..17.
# Desktop players send a surround stream, which WirePlumber cannot map onto
# those AUX ports, so only FL/FR reach the device.  This loopback sink gives
# the players a real 5.1 layout and forwards the channels to the first
# surround SW playback channels.
set -euo pipefail

RUN_DIR="${XDG_RUNTIME_DIR:-/tmp}/totalcontrol-surround"
mkdir -p "$RUN_DIR"

usage() {
    cat <<'EOF'
Usage: totalcontrol-surround.sh COMMAND [target-sink]

Commands:
  start        create the 5.1 sink
  stop         remove the sink
  restart      remove and recreate the sink
  start51      alias of start
  stop51       alias of stop
  restart51    alias of restart
  status       show the sink and its target

If target-sink is omitted, the default sink is used when it is a
Fireface/MR18 Pro Audio node; otherwise the first matching Pro Audio node
is selected.
EOF
}

target_sink() {
    local explicit="${1:-}"
    if [[ -n "$explicit" ]]; then
        printf '%s\n' "$explicit"
        return 0
    fi
    local default
    default="$(pactl get-default-sink 2>/dev/null || true)"
    if [[ "$default" =~ (Fireface|MR18).*pro-output-0 ]]; then
        printf '%s\n' "$default"
        return 0
    fi
    pactl list short sinks 2>/dev/null |
        awk '{print $2}' |
        grep -E '(Fireface|MR18).*pro-output-0' |
        head -n 1
}

NODE=totalcontrol-surround51
CHANNELS='FL FR FC LFE SL SR'

pid_file() { printf '%s/%s.pid\n' "$RUN_DIR" "$NODE"; }
target_file() { printf '%s/%s.target\n' "$RUN_DIR" "$NODE"; }

stop_one() {
    local pfile tfile pid
    pfile="$(pid_file)"
    tfile="$(target_file)"
    if [[ -f "$pfile" ]]; then
        read -r pid <"$pfile" || true
        if [[ -n "${pid:-}" ]]; then
            kill "$pid" 2>/dev/null || true
        fi
        rm -f "$pfile"
    fi
    rm -f "$tfile"
    local _i
    for _i in $(seq 1 20); do
        pactl list short sinks 2>/dev/null | awk '{print $2}' | grep -qx "$NODE" || break
        sleep 0.1
    done
}

wait_for_output() {
    local channel="$1"
    local _i
    for _i in $(seq 1 50); do
        if pw-link -o 2>/dev/null | grep -qx "output.${NODE}:output_${channel}"; then
            return 0
        fi
        sleep 0.1
    done
    return 1
}

start_one() {
    local target="$1"
    local channel idx address pid
    read -r -a channel_list <<<"$CHANNELS"
    local count="${#channel_list[@]}"

    if ! pactl list short sinks 2>/dev/null | awk '{print $2}' | grep -qx "$target"; then
        echo "Sink not found: $target" >&2
        exit 1
    fi
    stop_one
    pw-loopback -n "$NODE" -c "$count" \
        -m "[ ${channel_list[*]} ]" \
        -i "media.class=Audio/Sink node.name=$NODE node.description=\"TotalControl Surround 5.1\"" \
        -P 0 -o 'node.autoconnect=false' &
    pid=$!
    printf '%s\n' "$pid" >"$(pid_file)"

    sleep 0.5
    if ! kill -0 "$pid" 2>/dev/null; then
        echo "The 5.1 sink failed to start" >&2
        stop_one
        exit 1
    fi

    idx=0
    for channel in "${channel_list[@]}"; do
        wait_for_output "$channel" || {
            echo "The 5.1 sink did not create its ports" >&2
            stop_one
            exit 1
        }
        address="playback_AUX$idx"
        pw-link "output.$NODE:output_$channel" "$target:$address" 2>/dev/null || true
        idx=$((idx + 1))
    done
    printf '%s\n' "$target" >"$(target_file)"
}

start_all() {
    local target
    target="$(target_sink "${1:-}")"
    if [[ -z "$target" ]]; then
        echo "No Fireface/MR18 Pro Audio sink found" >&2
        exit 1
    fi
    if ! pactl list short sinks 2>/dev/null | awk '{print $2}' | grep -qx "$target"; then
        echo "Sink not found: $target" >&2
        exit 1
    fi
    start_one "$target"
    echo "TotalControl surround sink is ready on $target"
    echo "  TotalControl Surround 5.1"
}

stop_all() {
    stop_one
}

status() {
    local tfile
    tfile="$(target_file)"
    if [[ -f "$tfile" ]]; then
        echo "Target 51: $(cat "$tfile")"
    fi
    pactl list short sinks 2>/dev/null | grep 'totalcontrol-surround' || true
}

cmd="${1:-start}"
case "$cmd" in
    start|start51)
        start_all "${2:-}"
        ;;
    stop|stop51)
        stop_all
        echo "TotalControl surround sink stopped"
        ;;
    restart|restart51)
        stop_all
        start_all "${2:-}"
        ;;
    status)
        status
        ;;
    -h|--help|help)
        usage
        ;;
    *)
        usage >&2
        exit 2
        ;;
esac