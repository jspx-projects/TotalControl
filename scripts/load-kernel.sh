#!/bin/sh
# Load the locally built module on the running kernel.
set -eu
cd "$(dirname "$0")/.."
. "$PWD/scripts/lib/ff-abi.sh"

KO="$PWD/kernel/snd-fireface-uc.ko"
want=$(ff_abi_header "$PWD/kernel/ff-uapi.h")
[ -n "$want" ] || { echo "cannot read FF_ABI_VERSION from kernel/ff-uapi.h" >&2; exit 1; }
ff_abi_require_module "$KO" "$want"

sudo modprobe snd-pcm
sudo insmod "$KO"
i=0
while [ "$i" -lt 20 ] && [ -z "$(ff_abi_loaded)" ]; do
	i=$((i + 1))
	sleep 0.1
done
ff_abi_require_loaded "$want"
echo "loaded hwdep ABI $want"
echo '--- dmesg ---'
sudo dmesg | tail -25
echo '--- aplay ---'
aplay -l || true
