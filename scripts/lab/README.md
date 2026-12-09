# Lab helpers

Source copies of the root-owned bench helpers installed in `/usr/local/sbin`.
They run password-free through scoped `NOPASSWD` sudoers rules. See
`docs/DEVELOPMENT-TOOLS.md` ("Lab helpers") for usage and the recovery
sequence.

| Script | Installed as | Purpose |
|---|---|---|
| `reset-fireface-usb` | `/usr/local/sbin/reset-fireface-usb` | USB port reset without unplugging; waits for the card to reappear. |
| `reload-fireface-uc` | `/usr/local/sbin/reload-fireface-uc` | Discover the newest module build, reject one whose `hwdep_abi` is missing or does not match its checkout header, unbind, `rmmod` + `insmod`, verify the loaded ABI. |
| `ff-lab` | `/usr/local/sbin/ff-lab` | Driver debugfs surface: read-only `stats`/`ringtrace`/`clock`, meter probes `pause`/`double`/`kill`. |

## Install

Install root-owned and not group/world-writable, then add the sudoers rules:

```sh
sudo install -m 0755 -o root -g root reset-fireface-usb reload-fireface-uc ff-lab /usr/local/sbin/
sudo visudo -f /etc/sudoers.d/ff-lab-helpers
```

with:

```
<user> ALL=(root) NOPASSWD: /usr/local/sbin/reset-fireface-usb, \
    /usr/local/sbin/reload-fireface-uc, /usr/local/sbin/ff-lab
```

The raw bench commands used by `scripts/bench-reload.sh` are covered by a
separate `/etc/sudoers.d/ff-bench` rule (documented in
`docs/DEVELOPMENT-TOOLS.md`); its `insmod` line is pinned to the absolute
checkout module path. Substitute `<user>` and the checkout path locally;
do not commit personal paths or device serials.

A stable copy in `/usr/local/lib/ff-lab/` is checked against
`/usr/local/lib/ff-lab/hwdep-abi` when that file exists. Write the value from
`kernel/ff-uapi.h` beside the copy so the helper can reject a stale image.
