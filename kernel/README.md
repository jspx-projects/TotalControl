# `snd-fireface-uc` — Fireface UC/UCX and Babyface-classic transport module

The kernel module is a transport core:

- USB enumeration and a per-device descriptor table;
- alternate-setting and sample-rate selection;
- interrupt and isochronous URB engines;
- the ALSA PCM device;
- one `snd-hwdep` control node per card;
- the UC output-latch watchdog and engine recovery.

Mixer state, routing, preamps, EQ, meters and scenes live in TotalControl
userspace.  See
[`../docs/TOTALCONTROL-ARCHITECTURE.md`](../docs/TOTALCONTROL-ARCHITECTURE.md)
for the host/device/buffer picture and the latency model. The older protocol
notes are in the archive (`docs/archive/`).

## Devices

| Model | USB ID | Transport | Interface |
|---|---|---|---|
| Fireface UC PC | `0424:3fc5` / `2a39:3fc5` / `2a39:3fce` | interrupt IF0 | 0 |
| Fireface UC AP | `0424:3fc6` / `2a39:3fc6` | isochronous IF0 | 0 |
| Fireface UCX | `0424:3fc9` / `2a39:3fc9` | isochronous IF0 | 0 |
| Fireface UCX | `0424:3fc9` / `2a39:3fc9` | interrupt IF5 (default) | 5 |
| Babyface-classic | `0424:3fc7` / `2a39:3fc7` | isochronous IF0 | 0 |

One module instance handles several physical devices; each gets its own card,
PCM device and hwdep node.  The Babyface-classic ALSA card ID is `Babyface`;
the longer model name is used for the card and PCM names.

## Build

The project directory is space-free, so the module builds in place:

```sh
./scripts/build-kernel.sh
```

The script uses the `kernel-devel-$(uname -r)` package matching the running
kernel.

The result is `kernel/snd-fireface-uc.ko`.

## Load

```sh
sudo modprobe snd-pcm
sudo insmod kernel/snd-fireface-uc.ko
dmesg | tail
aplay -l
ls -l /dev/snd/hwC*D*
```

Unload with `sudo rmmod snd_fireface_uc`, or use
`./scripts/reload-kernel.sh`.

Module parameters:

| Parameter | Default | Meaning |
|---|---|---|
| `index[]`, `id[]`, `enable[]` | ALSA defaults | card slot, id and enable |
| `iso_packets` | 4 | ISO microframes per URB (0.5 ms at every rate) |
| `nurbs` | 2 | URBs in flight per endpoint |
| `uc_pc_frames` | 16 | frames per URB at 1× on the UC PC interrupt path; doubled at 2× and quadrupled at 4× (16/32/64) |
| `ucx_if5` | 1 | UCX audio interface: 1 = interrupt IF5 (default), 0 = isochronous IF0 |
| `ucx_if5_frames` | 16 | frames per URB at 1× on the UCX interrupt path; doubled at 2× and quadrupled at 4× (16/32/64) |
| `fixed_rate` | 0 | restrict the PCM rate |

The ALSA ring minimums are per rate and transport; the `ENVELOPE` hwdep
ioctl reports them (see `docs/spec/DRIVER-DESIGN.md` §4.1.1). At the
defaults they are 192 frames at 1× on UCX ISO and 64 frames on the
UC PC/UCX IF5 interrupt path (16-frame URB).

## Userspace

```sh
cd ../ui/totalcontrol
cargo run -p totalcontrol-core --example fireface-scan --features alsa
cargo run -p totalcontrol-gui
```

The hwdep ABI is versioned (`FF_ABI_VERSION`); the Rust binding checks it
at open.

## DKMS

```sh
./scripts/install-dkms.sh
```

This registers `kernel/` with DKMS, builds it for the running kernel, and
installs the boot loader unit.  Fedora's
`/usr/lib/kernel/install.d/40-dkms.install` hook then rebuilds it for each
new kernel.  Keep `kernel-devel` installed so the matching headers are
available for the update.

The build embeds `FF_ABI_VERSION` in the module image as `hwdep_abi` and
exposes the same value as the read-only `hwdep_abi` parameter of the loaded
module.  The installer and the bench reload helpers compare it with
`kernel/ff-uapi.h` and refuse a stale build.

`scripts/install-kernel.sh` is a compatibility wrapper for this installer.

## Current scope

- UC interrupt and isochronous transports.
- UCX isochronous and interrupt transports.
- Babyface-classic isochronous transport (12 capture / 14 playback words at
  1×) and the IF1 `0x85` DSP meter stream.
- USB-MIDI on interface 2 (bulk OUT `0x07` / IN `0x86`) for the UC, UCX and
  Babyface-classic.  The UC and UCX carry two logical MIDI ports on the pair.
  The port count comes from the class descriptor, or from the device profile
  when the interface is vendor-specific.  Both directions use USB-MIDI code
  index numbers on every model.
- UC EP0 vendor requests, UCX IF1 register words, and raw meter/state/status
  events.
- UC output-latch detection and engine restart.
- Suspend, resume and hotplug.
