#!/usr/bin/env bash
set -euo pipefail
# Install the TotalMix Remote 2.0 menu entries for this checkout.
#
# The first entry connects to the local TotalControl daemon.  If
# TOTALMIX_VM_HOST is set, a second entry connects to that TotalMix FX host
# (the VM).  The VM address stays in the generated desktop file and is never
# written to the repository.  Re-run after moving the checkout.
ROOT=$(cd "$(dirname "$0")/.." && pwd)
APPS="$HOME/.local/share/applications"
DESK="$HOME/Desktop"
mkdir -p "$APPS" "$DESK"

write_entry() {
    local path="$1" name="$2" comment="$3" exec="$4"
    cat > "$path" <<DESKTOP
[Desktop Entry]
Type=Application
Name=$name
GenericName=TotalMix Remote
Comment=$comment
Exec=$exec
Path=$ROOT
Icon=AD37_TotalMixRemote.0
Terminal=false
StartupNotify=true
StartupWMClass=totalmixremote.exe
Categories=AudioVideo;Audio;Mixer;
Keywords=RME;TotalMix;Fireface;UCX;
DESKTOP
    chmod +x "$path"
}

write_entry "$APPS/totalmix-remote-20.desktop" \
    "TotalMix Remote - TotalControl" \
    "TotalMix Remote 2.0 against the TotalControl daemon" \
    "\"$ROOT/scripts/tm-remote-client-20.sh\""
write_entry "$DESK/TotalMix Remote - TotalControl.desktop" \
    "TotalMix Remote - TotalControl" \
    "TotalMix Remote 2.0 against the TotalControl daemon" \
    "\"$ROOT/scripts/tm-remote-client-20.sh\""

if [ -n "${TOTALMIX_VM_HOST:-}" ]; then
    VM_PORT="${TOTALMIX_VM_PORT:-7020}"
    VM_EXEC="env TOTALMIX_VM_HOST=$TOTALMIX_VM_HOST TOTALMIX_VM_PORT=$VM_PORT \"$ROOT/scripts/tm-remote-client-20-vm.sh\""
    write_entry "$APPS/totalmix-remote-vm.desktop" \
        "TotalMix Remote - VM" \
        "TotalMix Remote 2.0 against the TotalMix FX host on the VM" \
        "$VM_EXEC"
    write_entry "$DESK/TotalMix Remote - VM.desktop" \
        "TotalMix Remote - VM" \
        "TotalMix Remote 2.0 against the TotalMix FX host on the VM" \
        "$VM_EXEC"
fi

command -v update-desktop-database >/dev/null && update-desktop-database "$APPS" 2>/dev/null || true
command -v kbuildsycoca6 >/dev/null && kbuildsycoca6 2>/dev/null || true
echo "installed TotalMix Remote entries for $ROOT"
