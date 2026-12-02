#!/usr/bin/env bash
set -euo pipefail

# Launch the TotalMix Remote 2.0 client against the local TotalControl daemon.
#
# The 2.0 build lives in ~/.wine (the 1.43 build lives in ~/.wine-totalmix).
# The daemon binds 127.0.0.2:7010 and the client binds 127.0.0.1:7010, so the
# bind shim is required.  Override any value for another host, for example
# the VM TotalMix FX 2.x host:
#
#   TOTALMIX_HOST_IP=<vm-host> TOTALMIX_PORT=7020 TOTALMIX_SHIM=0 \
#       scripts/tm-remote-client-20.sh
#
# The script itself is scripts/tm-remote-client.sh; this wrapper only selects
# the 2.0 prefix, executable and local-daemon defaults.

HERE=$(cd "$(dirname "$0")" && pwd)

export TOTALMIX_WINEPREFIX="${TOTALMIX_WINEPREFIX:-$HOME/.wine}"
export TOTALMIX_APP="${TOTALMIX_APP:-$TOTALMIX_WINEPREFIX/drive_c/Program Files/RME/TotalMixRemote/TotalMixRemote.exe}"
export TOTALMIX_HOST_IP="${TOTALMIX_HOST_IP:-127.0.0.2}"
export TOTALMIX_PORT="${TOTALMIX_PORT:-7010}"
export TOTALMIX_SHIM="${TOTALMIX_SHIM:-1}"

# The client keeps one HostPort for every host entry, so select the host in
# the preferences before the client reads them.  This is what makes this
# launcher mean "the TotalControl daemon" rather than whatever host was used
# last.  The VM launcher sets the same values to the VM host.
if [ -f "$TOTALMIX_WINEPREFIX/drive_c/users/$(id -un)/AppData/Local/TotalMixFX/rme.totalmixremote.preferences.xml" ]; then
    python3 "$HERE/tm-remote-set-host.py" \
        "$TOTALMIX_WINEPREFIX" "$TOTALMIX_HOST_IP" "$TOTALMIX_PORT" || true
fi

if [ ! -x "$TOTALMIX_APP" ]; then
    echo "TotalMix Remote 2.0 not found at:" >&2
    echo "  $TOTALMIX_APP" >&2
    echo "Install it in ~/.wine or set TOTALMIX_APP." >&2
    exit 1
fi

exec "$HERE/tm-remote-client.sh" "$@"
