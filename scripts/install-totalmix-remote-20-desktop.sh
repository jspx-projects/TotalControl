#!/usr/bin/env bash
set -euo pipefail
# Install the TotalMix Remote 2.0 menu entry and desktop icon for this checkout.
# Re-run after moving the checkout.  The entry runs scripts/tm-remote-client-20.sh.
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APPS="$HOME/.local/share/applications"
DESK="$HOME/Desktop"
mkdir -p "$APPS" "$DESK"
write() {
    cat > "$1" <<DESKTOP
[Desktop Entry]
Type=Application
Name=TotalMix Remote 2.0
GenericName=TotalMix Remote
Comment=TotalMix Remote 2.0 against the TotalControl daemon
Exec=$ROOT/scripts/tm-remote-client-20.sh
Path=$ROOT
Icon=AD37_TotalMixRemote.0
Terminal=false
StartupNotify=true
StartupWMClass=totalmixremote.exe
Categories=AudioVideo;Audio;Mixer;
Keywords=RME;TotalMix;Fireface;UCX;
DESKTOP
    chmod +x "$1"
}
write "$APPS/totalmix-remote-20.desktop"
write "$DESK/TotalMix Remote 2.0.desktop"
command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 2>/dev/null || true
echo "installed TotalMix Remote 2.0 for $ROOT"
