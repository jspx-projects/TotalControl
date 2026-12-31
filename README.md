# TotalControl and the Fireface driver for Linux

TotalControl gives Linux users total control over their RME Fireface devices.

Native Linux support for the RME Fireface UC and UCX in normal RME vendor
mode, with experimental Babyface-classic support. A native Linux kernel
driver provides device communication and device-generated peak meters.

TotalControl also serves the RME TotalMix Remote client; that server is in
development.

The project is driven by our own Fireface UC and UCX. Development of other
devices depends on contributors who can decode, integrate and test their own
hardware.

![TotalControl mixer and Control Room driving a Fireface UCX, with the EQ and dynamics panels, sends, and the reverb and echo panels open](ui/totalcontrol/docs/screenshots/mixer-ucx-2026-11.png)

## Functionality

- **Fireface UC and Fireface UCX support**, with experimental Babyface-classic
  support.
- **Complete mixer with Control Room.** Channel strips slide their panels in
  and out; EQ and dynamics are available on the UCX.
- **MIDI in and out over USB.**
- **MIDI control surfaces.** Mackie Control works today; the RME ARC USB is
  implemented and awaiting live-unit verification. A JSON definition file
  lets you add or change a surface without recompiling.
- **Full OSC support.** OSC 1.96 and Global OSC each control the complete
  mixer.
- **Surround made easy.** TotalControl creates a virtual output device;
  select it in your player and the surround routing is configured for you.
- **TotalMix Remote server, in development.** The TotalControl daemon can
  serve the RME TotalMix Remote client.
- **Completely documented.** End-user manual, installation and build notes,
  architecture and protocol specifications — the material you and your AI
  tools need to add support for your own device.

## Quick start

```sh
./scripts/build-kernel.sh
./scripts/reload-kernel.sh

cd ui/totalcontrol
cargo run -p totalcontrol-core --example fireface-scan --features alsa
cargo run -p totalcontrol-gui
```

`aplay -l` lists the cards and `ls -l /dev/snd/hwC*D*` lists the control nodes.
The kernel exposes no ALSA mixer controls; TotalControl uses the hwdep node.

The WirePlumber rule in `ui/totalcontrol/tools/alsa/wireplumber-uc.conf` selects the
18-channel Pro Audio profile and disables timer-based scheduling, so the graph
wakes on the device's period interrupts. Install it as
`~/.config/wireplumber/wireplumber.conf.d/60-fireface-uc.conf`
and restart WirePlumber.

## Documentation

- [Architecture](docs/TOTALCONTROL-ARCHITECTURE.md) — runtime layers, device
  service, control surfaces, driver and latency model.
- [GUI specification](docs/spec/TOTALCONTROL-GUI-SPEC.md) — layout, controls,
  panels, gestures and motion.
- [Channel template schema](docs/spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md) —
  shared channel templates, layout configuration, invariants and preview.
- [Device profile specification](docs/spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md) —
  profile table, selection, host operations and scene compatibility.
- [UC protocol specification](docs/spec/FIREFFACE-UC-PROTOCOL-SPEC.md).
- [UCX protocol specification](docs/spec/FIREFFACE-UCX-PROTOCOL-SPEC.md).
- [Babyface-classic protocol specification](docs/spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md).
- [OSC 1.96 and Global OSC specification](docs/spec/TOTALCONTROL-OSC-SPEC.md).
- [MIDI transport specification](docs/spec/TOTALCONTROL-MIDI-SPEC.md) and
  [controller specification](docs/spec/TOTALCONTROL-CONTROLLER-SPEC.md).
- [TotalMix Remote protocol specification](docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md)
  — the Remote server wire protocol.
- [State specification](docs/spec/TOTALCONTROL-STATE-SPEC.md) — TCS-state, TCS
  settings and GUI config, autosave and restore.
- [Scene specification](docs/spec/TOTALCONTROL-SCENE-SPEC.md) — the mixer
  scene, its default, ownership and persistence.
- [User manual](docs/TOTALCONTROL-Manual.md).
- [Development tools](docs/DEVELOPMENT-TOOLS.md) — non-user-facing backends,
  capture and probe helpers.
- [Documentation index](docs/README.md).

## Architecture

The kernel module is a transport core:

- USB enumeration and per-device descriptors;
- alternate-setting and sample-rate selection;
- interrupt and isochronous URB engines;
- the ALSA PCM device;
- one `snd-hwdep` control node per card.

TCS owns the device model: matrix routing, faders, preamps, EQ/dynamics,
meters, clock/options and scenes. The TCS process owns the device and TCS-state
and serves the GUI, the Remote client and the settings tools.

- `kernel/` — the kernel transport module.
- `ui/totalcontrol/` — TotalControl core, GUI, TUI, Remote server, settings
  tools and the TCS server.
- `docs/spec/` — authoritative specifications.

## Devices

| Device | USB ID | Audio transport |
|---|---|---|
| Fireface UC PC | `0424:3fc5`, `2a39:3fc5`, `2a39:3fce` | interrupt IF0 |
| Fireface UC AP | `0424:3fc6`, `2a39:3fc6` | isochronous IF0 |
| Fireface UCX | `0424:3fc9`, `2a39:3fc9` | interrupt IF5 (default) or isochronous IF0 |

Babyface-classic is supported experimentally on its isochronous transport.

The UCX uses the interrupt IF5 interface by default. Set `ucx_if5=0` to
bind the isochronous IF0 interface instead. IF5 carries the full state dump
and the S/PDIF input channel status; ISO remains available as the fallback.

One module instance handles several units.  TotalControl identifies each unit by
its serial number, remembers the selected unit across restarts, and opens that
exact unit again after a reconnect.  Scene files are kept per unit, including
two units of the same model.

## Kernel updates

Install the module through DKMS once:

```sh
./scripts/install-dkms.sh
```

The installer registers the source in `/usr/src/snd-fireface-uc-0.1`, builds
it for the running kernel, and installs and enables
`snd-fireface-uc-load.service`. On Fedora, the DKMS install hook
(`/usr/lib/kernel/install.d/40-dkms.install`) rebuilds the module for each
new kernel. No dnf plugin or path watcher is needed. Keep `kernel-devel`
installed; the boot unit loads the module after DKMS at the next boot.

Check the result with:

```sh
dkms status
modinfo -k "$(uname -r)" snd-fireface-uc
```

If a new kernel was installed without matching headers:

```sh
sudo dnf install kernel-devel-"$(uname -r)"
sudo dkms autoinstall -k "$(uname -r)"
sudo modprobe snd-fireface-uc
```

`scripts/install-kernel.sh` is a compatibility wrapper for the DKMS installer.

Before a sample-rate, channel-count or transport change, run the 48 kHz gate:

```sh
cd ui/totalcontrol
cargo build -p totalcontrol-core --example fireface-ctl --features alsa
cd ../..
scripts/uc-48k-gate.sh all
```

## License

The repository contains separate works under different licenses:

- `kernel/` — the Fireface kernel module, **GPL-2.0-only**, matching the
  kernel and the GPL-2.0 sources it builds on.
- Tools, scripts and documentation — **GPL-3.0-or-later**.  See
  [LICENSE](LICENSE).
- `ui/totalcontrol/totalcontrol-core` — **MIT**.
- `ui/totalcontrol/totalcontrol-gui` and `ui/totalcontrol/totalcontrol-tui` — **GPL-3.0-only**.
- `ui/totalcontrol/totalcontrol-server`, `TotalControl-tray`,
  `totalcontrol-settings` and `totalcontrol-layout` — **GPL-3.0-only**.

The UI notices are in [ui/totalcontrol/LICENSE](ui/totalcontrol/LICENSE) and
[ui/totalcontrol/COPYING](ui/totalcontrol/COPYING).

The module and the mixer meet at the kernel's hwdep ioctl interface; they are
not combined into a single work.

## Credits and attribution

This project is built on prior work, and we are grateful to its authors.

- [TuxMix](https://github.com/ismail-bahloul/TuxMix) by Ismaïl Bahloul
  (MIT core, GPL-3.0-only GUI/TUI) is the base of the mixer application: its
  device model, the TUI and the scene system. His
  commit history is archived on the `archive/tuxmix-upstream` branch, and the
  license and copyright notice stay in [`ui/totalcontrol/LICENSE`](ui/totalcontrol/LICENSE)
  and [`ui/totalcontrol/COPYING`](ui/totalcontrol/COPYING).
- [snd-fireface-uc](https://github.com/berndie/snd-fireface-uc) by Bernd Accou
  (MIT) is the earlier Fireface UC kernel driver; our UC transport follows its
  device modes, packet layout and status path.
- [rme-fireface-ucx-linux-driver](https://github.com/OroboroModular/rme-fireface-ucx-linux-driver)
  (GPL-2.0-or-later) is the Fireface UCX driver; our UCX transport, register
  model and meter decoding build on it.
- [realbogart/fireface-ucx-linux](https://github.com/realbogart/fireface-ucx-linux)
  informed recent driver optimisations.

The Fireface kernel module, the OSC layer and the GUI's mixer and
Control Room extensions were developed in this tree.  All Fireface protocol
knowledge comes from our own USB captures; no RME documentation or code is
included.  Full notices are in [`THIRD-PARTY.md`](THIRD-PARTY.md).

## How to contribute

Contributions are welcome through pull requests. We integrate accepted
work, keep `main` safe and own the project documentation. Device contributors
own the protocol decode, device integration and testing: the model, firmware,
transport, sample rate and quantum, and confirmation that the user scene and
`~/.config/totalcontrol/gui.json` are preserved. Contributors should also be
willing to maintain the devices they contribute so the support stays at a
good quality level.

We may merge a minimal, device-specific implementation without waiting for full
support. Full support requires the contributor to test the integrated tree and
resolve or report the follow-up issue. After integration, sync `main`, build
against your kernel, test, and close your original pull requests yourself once
verified.

Missing protocol details and hardware follow-ups belong in a tracking issue.
They do not block maintainer progress on other devices. Do not include personal
data or captured device state in a pull request or issue.

For a new device, start with
[`docs/CONTRIBUTING-NEW-DEVICE.md`](docs/CONTRIBUTING-NEW-DEVICE.md): it
describes the minimum first integration, the protocol evidence we need, the
registration steps and the hardware test matrix.

See [`AGENTS.md`](AGENTS.md) and the
[pull request template](.github/pull_request_template.md) for the repository
rules.

