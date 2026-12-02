#!/usr/bin/env bash
set -euo pipefail

# Prototype VM entry: launch TotalMix Remote 2.0 against a TotalMix FX host.
#
# The VM address is desk-local.  Pass it in the environment or let the
# generated desktop entry set it; it is never stored in the repository:
#
#   TOTALMIX_VM_HOST=<vm-address> TOTALMIX_VM_PORT=7020 \
#       scripts/tm-remote-client-20-vm.sh

HERE=$(cd "$(dirname "$0")" && pwd)

: "${TOTALMIX_VM_HOST:?set TOTALMIX_VM_HOST to the VM TotalMix FX host}"

export TOTALMIX_HOST_IP="$TOTALMIX_VM_HOST"
export TOTALMIX_PORT="${TOTALMIX_VM_PORT:-7020}"
export TOTALMIX_SHIM=0

exec "$HERE/tm-remote-client-20.sh" "$@"
