# Lab helpers

Source copies of the root-owned bench helpers installed in `/usr/local/sbin`.
They run password-free through scoped `NOPASSWD` sudoers rules. See
`docs/DEVELOPMENT-TOOLS.md` ("Lab helpers") for usage and the recovery
sequence.

| Script | Installed as | Purpose |
|---|---|---|
| `reset-fireface-usb` | `/usr/local/sbin/reset-fireface-usb` | USB port reset without unplugging; waits for the card to reappear. |
| `reload-fireface-uc` | `/usr/local/sbin/reload-fireface-uc` | Discover the newest module build, reject one whose `hwdep_abi` is missing or does not match its checkout header, unbind, `rmmod` + `insmod`, verify the loaded ABI. |
| `install-fireface-module` | `/usr/local/sbin/install-fireface-module` | Reinstall the module through DKMS from the checkout in `/etc/totalcontrol/checkout`; the installed image must match `kernel/ff-uapi.h`. |
| `ff-lab` | `/usr/local/sbin/ff-lab` | Driver debugfs surface: read-only `stats`/`ringtrace`/`clock`, meter probes `pause`/`double`/`kill`. |

## Install

Run once from the checkout:

```sh
sudo scripts/lab/install-sudoers
```

It installs the helpers root-owned and not group/world-writable, records the
checkout path in `/etc/totalcontrol/checkout`, and writes a validated
`/etc/sudoers.d/ff-bench` from `ff-bench.sudoers.in`. Rerun it after changing
the checkout or the rules.

The sudoers file covers the four helpers, the raw bench commands pinned to the
checkout module, and the helper copy commands. It grants no general root. The
`insmod` lines are pinned to the absolute checkout module path; the checkout
itself is trusted because the bench user can already load a module built
there. Do not commit personal paths or device serials.

An older helper file such as `/etc/sudoers.d/ff-lab` is superseded by
`/etc/sudoers.d/ff-bench`; remove it after the first run.

A stable copy in `/usr/local/lib/ff-lab/` is checked against
`/usr/local/lib/ff-lab/hwdep-abi` when that file exists. Write the value from
`kernel/ff-uapi.h` beside the copy so the helper can reject a stale image.
