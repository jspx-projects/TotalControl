#!/usr/bin/env bash
set -euo pipefail

# Install the official RME TotalMix Remote 2.0 client under Wine.
#
# The RME installer decompresses its payload through Cabinet.dll ordinals
# 40/43/45 (the Windows Compression API) with compression format 4. Wine's
# built-in cabinet forwards to ntdll, which does not implement format 4.
# This wrapper places our proxy in the prefix's system32, runs the official
# installer, restores the original DLL and verifies the installed client.

ROOT=$(cd "$(dirname "$0")/.." && pwd)
INSTALLER=${1:?usage: tm-remote-install.sh <SetupTotalMixRemote.exe>}
PREFIX=${WINEPREFIX:-$HOME/.wine}
SYS="$PREFIX/drive_c/windows/system32"
PROXY="$ROOT/tools/tmremote-cabinet/Cabinet.dll"
CAB=$(find "$SYS" -maxdepth 1 -iname cabinet.dll -print -quit 2>/dev/null || true)
CAB=${CAB:-$SYS/Cabinet.dll}
BACKUP="$CAB.totalcontrol-backup"

[ -f "$INSTALLER" ] || { echo "installer not found: $INSTALLER" >&2; exit 1; }
if [ ! -f "$PROXY" ]; then
    make -C "$ROOT/tools/tmremote-cabinet" >/dev/null
fi
if [ ! -d "$SYS" ]; then
    echo "not a Wine prefix: $PREFIX" >&2
    exit 1
fi

restore() {
    if [ -f "$BACKUP" ]; then
        mv -f "$BACKUP" "$CAB"
    else
        rm -f "$CAB"
    fi
}
if [ -f "$CAB" ] && [ ! -f "$BACKUP" ]; then
    cp -a "$CAB" "$BACKUP"
fi
trap restore EXIT

cp -f "$PROXY" "$CAB"
echo "Starting the RME installer with the Cabinet proxy. Finish the installer window."
WINEPREFIX="$PREFIX" WINEDLLOVERRIDES="Cabinet=n;mscoree,mshtml=" wine "$INSTALLER"

APP="$PREFIX/drive_c/Program Files/RME/TotalMixRemote/TotalMixRemote.exe"
[ -f "$APP" ] || { echo "installer did not write $APP" >&2; exit 1; }
file "$APP" | grep -q "PE32+" || { echo "not a PE32+ client: $APP" >&2; exit 1; }
echo "installed: $APP"

# The installer's winemenubuilder writes host entries that launch Wine
# directly, without the single-port bind shim or the bwrap hosts file.
# Remove them and install the shim launcher entry instead.
fix_desktop_entries() {
    rm -f "$HOME/.local/share/applications/wine/Programs/RME/RME TotalMix Remote.desktop"
    rm -f "$HOME/Desktop/RME TotalMix Remote.desktop"
    rm -f "$HOME/Desktop/RME TotalMix Remote.lnk"
    "$ROOT/scripts/install-totalmix-remote-20-desktop.sh"
}
fix_desktop_entries
sleep 1
fix_desktop_entries
