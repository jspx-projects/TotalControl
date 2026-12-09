#!/bin/sh
# Build the out-of-tree Fireface kernel module against the running kernel.
#
# The project path is space-free, so M= can point straight at kernel/.  The
# running kernel needs the exact kernel-devel package; if it is missing,
# install kernel-devel-$(uname -r).
#
# The build is rejected unless the module image carries the same hwdep ABI as
# kernel/ff-uapi.h, so a stale object cannot masquerade as the current build.
set -eu
cd "$(dirname "$0")/.."
SRC="$PWD/kernel"
. "$PWD/scripts/lib/ff-abi.sh"

if [ ! -d "/lib/modules/$(uname -r)/build" ]; then
	echo "missing kernel headers for $(uname -r)" >&2
	echo "install kernel-devel-$(uname -r) (the exact running version)" >&2
	exit 1
fi

want=$(ff_abi_header "$SRC/ff-uapi.h")
[ -n "$want" ] || { echo "cannot read FF_ABI_VERSION from $SRC/ff-uapi.h" >&2; exit 1; }

make -C "/lib/modules/$(uname -r)/build" M="$SRC" modules
ff_abi_require_module "$SRC/snd-fireface-uc.ko" "$want"
echo "built $SRC/snd-fireface-uc.ko for $(uname -r), hwdep ABI $want"
