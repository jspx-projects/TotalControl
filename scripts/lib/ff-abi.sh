# Shared hwdep ABI checks for the Fireface module tooling.
#
# The module image carries the ABI in its .modinfo section, and the loaded
# module reports it through a read-only parameter.  A build whose marker is
# missing predates the marker and must be rebuilt; a marker that differs from
# the checkout header is the wrong build.

# The ABI version declared by a kernel source header.
ff_abi_header()
{
	sed -n 's/^#define[[:space:]][[:space:]]*FF_ABI_VERSION[[:space:]][[:space:]]*\([0-9][0-9]*\).*$/\1/p' "$1" | head -n 1
}

# The ABI version embedded in a module image (empty when absent).
ff_abi_module()
{
	modinfo -F hwdep_abi "$1" 2>/dev/null || true
}

# The ABI version the loaded module reports (empty when not loaded).
ff_abi_loaded()
{
	cat /sys/module/snd_fireface_uc/parameters/hwdep_abi 2>/dev/null || true
}

# Fail unless the module image carries the expected ABI.
ff_abi_require_module()
{
	_ff_ko=$1
	_ff_want=$2
	_ff_got=$(ff_abi_module "$_ff_ko")
	if [ -z "$_ff_got" ]; then
		echo "refusing $_ff_ko: no hwdep ABI marker; rebuild it from this checkout" >&2
		return 1
	fi
	if [ "$_ff_got" != "$_ff_want" ]; then
		echo "refusing $_ff_ko: hwdep ABI $_ff_got, checkout requires $_ff_want" >&2
		return 1
	fi
	return 0
}

# Fail unless the loaded module reports the expected ABI.
ff_abi_require_loaded()
{
	_ff_want=$1
	_ff_got=$(ff_abi_loaded)
	if [ -z "$_ff_got" ]; then
		echo "loaded module does not report hwdep ABI; expected $_ff_want" >&2
		return 1
	fi
	if [ "$_ff_got" != "$_ff_want" ]; then
		echo "loaded module reports hwdep ABI $_ff_got; expected $_ff_want" >&2
		return 1
	fi
	return 0
}
