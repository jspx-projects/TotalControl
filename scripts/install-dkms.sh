#!/bin/sh
# Install the Fireface UC transport module through DKMS.
#
# Fedora runs /usr/lib/kernel/install.d/40-dkms.install when a new kernel is
# installed.  Once this module is registered, that hook rebuilds it for the
# new kernel automatically.  The systemd unit installed here loads it after
# DKMS at boot.
set -eu

ROOT=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
DKMS_CONF="$ROOT/kernel/dkms.conf"
UNIT="$ROOT/packaging/systemd/snd-fireface-uc-load.service"
KVER=$(uname -r)
. "$ROOT/scripts/lib/ff-abi.sh"

want=$(ff_abi_header "$ROOT/kernel/ff-uapi.h")
[ -n "$want" ] || {
	echo "cannot read FF_ABI_VERSION from kernel/ff-uapi.h" >&2
	exit 1
}

PKG=$(sed -n 's/^PACKAGE_NAME="\([^"]*\)"$/\1/p' "$DKMS_CONF")
VER=$(sed -n 's/^PACKAGE_VERSION="\([^"]*\)"$/\1/p' "$DKMS_CONF")
[ -n "$PKG" ] && [ -n "$VER" ] || {
	echo "could not read PACKAGE_NAME/PACKAGE_VERSION from $DKMS_CONF" >&2
	exit 1
}
SRC="/usr/src/$PKG-$VER"

if [ ! -d "/lib/modules/$KVER/build" ]; then
	echo "missing kernel headers for $KVER" >&2
	echo "install kernel-devel-$KVER first" >&2
	exit 1
fi

if [ "$(id -u)" -eq 0 ]; then
	SUDO=
else
	SUDO=sudo
fi

echo "Installing $PKG/$VER for $KVER"

# Refresh the registered source tree.  Build products are not source.
$SUDO dkms remove -m "$PKG" -v "$VER" --all >/dev/null 2>&1 || true
$SUDO rm -rf "$SRC"
$SUDO mkdir -p "$SRC"
$SUDO cp -a "$ROOT/kernel/." "$SRC/"
$SUDO find "$SRC" -maxdepth 1 -type f \
	\( -name '*.o' -o -name '*.ko' -o -name '*.mod' \
	   -o -name '*.mod.c' -o -name '.*.cmd' -o -name 'modules.order' \
	   -o -name 'Module.symvers' \) -delete
$SUDO rm -rf "$SRC/.tmp_versions"
copied=$(ff_abi_header "$SRC/ff-uapi.h") || true
[ "$copied" = "$want" ] || {
	echo "copied source header reports hwdep ABI '${copied:-unknown}', expected $want" >&2
	exit 1
}

$SUDO dkms add -m "$PKG" -v "$VER"
$SUDO dkms build -m "$PKG" -v "$VER" -k "$KVER"
$SUDO dkms install -m "$PKG" -v "$VER" -k "$KVER" --force
installed=$(modinfo -k "$KVER" -n snd_fireface_uc 2>/dev/null | head -n 1 || true)
[ -n "$installed" ] || {
	echo "no installed snd_fireface_uc module after dkms install" >&2
	exit 1
}
ff_abi_require_module "$installed" "$want" || exit 1
echo "installed $installed with hwdep ABI $want"
$SUDO modprobe snd-fireface-uc || true
loaded=$(ff_abi_loaded)
if [ -n "$loaded" ] && [ "$loaded" != "$want" ]; then
	echo "warning: the loaded module still reports hwdep ABI $loaded" >&2
	echo "reload it with scripts/bench-reload.sh --restore to use $want" >&2
fi

if [ -f "$UNIT" ]; then
	$SUDO install -m 0644 "$UNIT" \
		/etc/systemd/system/snd-fireface-uc-load.service
	$SUDO systemctl daemon-reload
	$SUDO systemctl enable snd-fireface-uc-load.service
fi

# Keep Fedora's DKMS boot service enabled; it retries a build when the
# kernel-install hook ran before the matching headers were available.
if $SUDO systemctl list-unit-files dkms.service >/dev/null 2>&1; then
	$SUDO systemctl enable dkms.service
fi

echo
$SUDO dkms status
echo
echo "DKMS is active for $KVER."
echo "The boot loader unit is enabled; the installed module takes effect on"
echo "the next boot, or after stopping PipeWire/TotalControl and running modprobe."
