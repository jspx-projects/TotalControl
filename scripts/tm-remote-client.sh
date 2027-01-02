#!/usr/bin/env bash
set -euo pipefail

# Launch TotalMix Remote in Wine against the local TotalControl daemon.
#
# TotalMix Remote uses one configured port for two sockets: it sends to the
# host on that port and it binds the same port locally.  On one machine the
# daemon and the client cannot both bind the wildcard address.  The daemon
# binds 127.0.0.2 and the client binds 127.0.0.1; the client connects to
# 127.0.0.2, so its source address is 127.0.0.1 and the daemon's reply reaches
# the socket the client reads.  A small preload shim rewrites the client's
# wildcard bind to 127.0.0.1.
#
# Wine's reverse DNS for the host IP also fails in this environment and the
# client stays on "Searching for configured host".  A bubblewrap mount
# namespace with a custom /etc/hosts entry makes that lookup succeed.

SCRIPT_DIR=$(cd "$(dirname "$0")" && pwd)
HOST_IP=${TOTALMIX_HOST_IP:-127.0.0.2}
LOCAL_ADDR=${TOTALMIX_BIND_ADDR:-127.0.0.1}
PORT=${TOTALMIX_PORT:-7010}
WINEPREFIX=${TOTALMIX_WINEPREFIX:-${WINEPREFIX:-$HOME/.wine-totalmix}}
APP=${TOTALMIX_APP:-"$WINEPREFIX/drive_c/Program Files (x86)/RME/TotalMixRemote/TotalMixRemote.exe"}
APP_DIR=$(dirname "$APP")
PREF="$WINEPREFIX/drive_c/users/$(id -un)/AppData/Local/TotalMixFX/rme.totalmixremote.preferences.xml"
SHIM="${XDG_RUNTIME_DIR:-/tmp}/tm-remote-bind.so"

if [ ! -x "$APP" ]; then
    echo "TotalMix Remote is not installed at:" >&2
    echo "  $APP" >&2
    exit 1
fi

# The agent shell can have a stale XAUTHORITY pointing at a deleted file.
if [ -n "${XAUTHORITY:-}" ] && [ ! -r "$XAUTHORITY" ]; then
    for f in /run/user/"$(id -u)"/xauth_*; do
        if [ -r "$f" ]; then
            export XAUTHORITY="$f"
            break
        fi
    done
fi

if [ -z "${DISPLAY:-}" ] && [ -z "${WAYLAND_DISPLAY:-}" ]; then
    echo "No DISPLAY or WAYLAND_DISPLAY is set." >&2
    exit 1
fi

if [ -f "$PREF" ]; then
    if ! grep -q "HostName0\" v=\"$HOST_IP\"" "$PREF"; then
        echo "warning: HostName0 in $PREF is not $HOST_IP" >&2
        echo "         Change it in Host Connection Settings or edit the XML." >&2
    fi
    if ! grep -q "HostPort\" v=\"$PORT\"" "$PREF"; then
        echo "warning: HostPort in $PREF is not $PORT" >&2
    fi
    if ! grep -q "Enabled0\" v=\"1\"" "$PREF"; then
        echo "warning: host connection 0 is disabled in $PREF" >&2
    fi
fi

if [ "${TOTALMIX_SHIM:-1}" = 1 ]; then
    if [ ! -f "$SHIM" ] || [ "$SCRIPT_DIR/tm-remote-bind.c" -nt "$SHIM" ]; then
        gcc -shared -fPIC -O2 -o "$SHIM" "$SCRIPT_DIR/tm-remote-bind.c" -ldl
    fi
fi

HOSTS="${XDG_RUNTIME_DIR:-/tmp}/totalmixremote-hosts"
cp /etc/hosts "$HOSTS"
add_host() {
    local ip="$1"
    [ -n "$ip" ] || return 0
    case "$ip" in *[!0-9.]*) return 0 ;; esac
    if ! grep -qE "^[[:space:]]*${ip//./\\.}[[:space:]]" "$HOSTS"; then
        printf '%s totalmix-host\n' "$ip" >> "$HOSTS"
    fi
}
add_host "$HOST_IP"
add_host "$LOCAL_ADDR"
HOST_NAME=$(hostname)
if ! grep -qE "^[[:space:]]*127\.0\.0\.1[[:space:]].*\b${HOST_NAME}\b" "$HOSTS"; then
    printf '127.0.0.1 %s\n' "$HOST_NAME" >> "$HOSTS"
fi
if ! grep -qE "^[[:space:]]*::1[[:space:]].*\b${HOST_NAME}\b" "$HOSTS"; then
    printf '::1 %s\n' "$HOST_NAME" >> "$HOSTS"
fi
if [ -f "$PREF" ]; then
    sed -n 's/.*e="HostName[0-9]*" v="\([^"]*\)".*/\1/p' "$PREF" |
        while read -r saved; do add_host "$saved"; done
fi

export WINEPREFIX
# The working stack is Wine's builtin dxgi plus Wine's builtin d3d12.
# d3d12=b keeps the builtin loader/core and avoids the native vkd3d-proton
# d3d12, which crashes (page fault on read access to 0xAC, main thread) right
# after swapchain creation as soon as the configured host answers.  The
# builtin dxgi must be Wine's own: its adapters implement the internal
# interface the builtin d3d12 loader unwraps.  DXVK's dxgi adapters do not,
# and the client then stops with the adapter-not-suitable DirectX 12
# warning.  On Fedora the builtin dxgi resolves through alternatives; select
# the wine-dxgi provider (see docs/DEVELOPMENT-TOOLS.md).  Verified
# 2027-01-02 in three consecutive launches against the local daemon.
export WINEDLLOVERRIDES="mscoree,mshtml=;d3d12=b"
export WINEDEBUG="${WINEDEBUG:--all}"
if [ "${TOTALMIX_SHIM:-1}" = 1 ]; then
    export TOTALMIX_PORT="$PORT"
    export TOTALMIX_BIND_ADDR="$LOCAL_ADDR"
    export LD_PRELOAD="$SHIM${LD_PRELOAD:+:$LD_PRELOAD}"
fi

if command -v bwrap >/dev/null 2>&1; then
    exec bwrap \
        --dev-bind / / \
        --bind "$HOSTS" /etc/hosts \
        --chdir "$APP_DIR" \
        wine "$APP"
else
    echo "warning: bwrap not found; reverse DNS may fail." >&2
    cd "$APP_DIR"
    exec wine "$APP"
fi
