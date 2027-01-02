# Development tools

This note describes the tools that are not part of the supported user
installation. The supported path is the kernel driver plus hwdep; everything
else here is for development, reverse engineering, comparison and hardware
testing.

## Contents

- [Support status](#support-status)
- [Mock modes](#mock-modes)
- [Environment variables](#environment-variables)
- [Capture and probe tools](#capture-and-probe-tools)
- [Bench verification tooling](#bench-verification-tooling)
- [Build and test helpers](#build-and-test-helpers)
- [Kernel module and DKMS](#kernel-module-and-dkms)
- [Licensing](#licensing)

## Support status

| Path | Status |
|---|---|
| Kernel driver + hwdep | supported user path |
| Probe and capture programs | development only |
| Mock backends | development and tests |

The manual does not describe these as installation options. They are kept
because they are useful for protocol work, capture sessions and comparisons.

## Mock modes

The mock backends run the complete UI without hardware:

```sh
totalcontrol --mock       # Fireface UCX
totalcontrol --mock-ucx   # Fireface UCX
totalcontrol --mock-uc    # Fireface UC
totalcontrol --mock-classic  # Babyface-classic
```

The mocks are used by the unit tests and by headless UI checks.

## Environment variables

All development switches use the `TOTALCONTROL_` prefix:

| Variable | Effect |
|---|---|
| `TOTALCONTROL_DEVICE_SERVICE=0` | Keep the device on the UI thread |
| `TOTALCONTROL_MOCK_MODEL=ucx\|uc` | Select the mock model |
| `TOTALCONTROL_MOCK_CC=1` | Simulate class-compliant mode |
| `TOTALCONTROL_MOCK_DISCONNECT=1` | Simulate an unplugged unit |
| `TOTALCONTROL_NO_CAPTURE=1` | Do not open the capture PCM |
| `TOTALCONTROL_DEFER_METER_TAP=1` | Defer the input meter tap |
| `TOTALCONTROL_METER_DEBUG=1` | Print meter values once per second |
| `TOTALCONTROL_CAPTURE_DUMP=<path>` | Dump captured samples |
| `TOTALCONTROL_MULTIPLE_INSTANCES=1` | Bypass the single-instance guard |
| `TOTALCONTROL_PROBE_STREAM=1` | Enable the stream probe |
| `TOTALCONTROL_PROBE_PLAYER=1` | Enable the probe player |
| `TOTALCONTROL_PROBE_SCENE_ONLY=1` | Apply the probe scene only |

## Capture and probe tools

| Tool | Purpose |
|---|---|
| `scripts/capture-usbmon.sh` | Capture USB traffic |
| `tools/parse_capture.py` | Parse a captured stream |
| `tools/decode-totalmix-capture.py` | Decode host application captures |
| `tools/rme-probe.c` | Direct vendor-request probe |
| `tools/ff-counters.c` | Read driver transport counters |
| `tools/uc-loopback-phase-probe.sh` | UC loopback phase probe |
| `tools/uc-rate-probe.sh` | UC rate probe |
| `scripts/uc-latency-stress.py` | UC latency stress run |
| `scripts/uc-48k-gate.sh` | 48 kHz transport gate |
| `scripts/mixer-demo.sh` | Legacy mixer demonstration |
| `ucx-state-watch` example | Print changed UCX state words |
| `ucx-dump-diff` example | Request the full dump, change one control, print the changed words |
| `fireface-meterdump` example | Dump raw UC `0x85` meter pages (`fireface-meterdump <card> <seconds>`) |
| `fireface-rawdecode` example | Replay a `fireface-meterdump` capture through the UC parsers (`fireface-rawdecode <capture-file>`) |
| `uc-route-out` example | Route a playback pair to one matrix output pair (`uc-route-out <source> <matrix_channel> [gain_db]`) |
| `uc-loopback` example | Write the UC loopback bank (`uc-loopback <card> <index> [more]`) |
| `ucx-dump-compare` example | Request the full dump and compare it with a saved scene |
| `tools/fireface-hwdep.c` | Unified hwdep access: counters, words, `dump`, `loopback`, `loopback-setup` |
| `tools/fireface-spdif-cs.c` | Read and decode the UCX IF5 S/PDIF input channel status (`fireface-spdif-cs <card>`; needs an open capture stream and a locked input) |
| `tools/alsa-latency-probe.c` | PCM loopback measurement: impulse latency + `pattern` sample-exact mode |
| `tools/alsa-cushion-probe.c` | Direct duplex ring-fill/stall probe; separate periods exercise the duplex gate |
| `scripts/rate-sequence-verify.sh` | ISO start/rate verifier: one DDS + family per start, no options, actual `rate_meas`; `FIREFFACE_HWDEP`/`ALSA_PROBE` select the binaries |
| `scripts/int-rate-verify.sh` | UCX interrupt (IF5) rate verifier: family word only, state-word rate index, short-URB period per band; load the module with `ucx_if5=Y` first |

Protocol captures and measurements are evidence, not specifications. Record
the device model, transport, firmware and rate with every capture.

The TotalMix Remote protocol is specified in
`docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`. The Remote server serves the
full parameter set from `GET /totalmix/<device>?t=all` and accepts framed
writes on the same TCP connection, which gives exact readback for mixer
experiments without a USB capture.

The same binary also has a client mode that drives a running TotalMix FX:

```text
totalcontrol-server --connect HOST --device "Fireface UCX (1)" --get 02000000
totalcontrol-server --connect HOST --device "Fireface UCX (1)" --set 02000000 1
totalcontrol-server --connect HOST --dump-state state.bin
```

The client fetches the state, reads the sequence record, and binds UDP port
`7009`. Stop the Remote client before using it, because that client owns the
same port. `--local-address <ip>` binds the client's HTTP state fetch and UDP
host port on a distinct loopback address, so the tool can run next to another
Remote client. `--set` waits for the state to reach the written value and
reports `confirmed` or `not confirmed`.

### TotalMix Remote against the local Fireface

Two scripts reproduce the local arrangement. The client and the daemon use
the same port on **different loopback addresses**, so neither a network
namespace nor a port translator is needed.

| Side | Address | Role |
|---|---|---|
| Daemon | `127.0.0.2:7010` | HTTP and UDP |
| Client | `127.0.0.1:7010` | local bind; connects to `127.0.0.2` |

```sh
# Terminal 1: serve the connected UC, HTTP and UDP on 127.0.0.2:7010.
scripts/tm-remote-host.sh
# Terminal 2: launch the Wine client, bound to 127.0.0.1:7010.
scripts/tm-remote-client.sh
```

The client uses one configured port for both its local bind and the host
destination. The client's sending socket therefore has `127.0.0.1` as its
source address, and the daemon's reply to the host port reaches the socket the
client reads. A small preload shim, `scripts/tm-remote-bind.c`, rewrites the
client's wildcard `0.0.0.0:7010` bind to `127.0.0.1:7010`; the script builds
and loads it automatically.

`TOTALMIX_HOST_IP` selects the daemon and client address (default
`127.0.0.2`). `TOTALMIX_BIND_ADDR` selects the client's bind address (default
`127.0.0.1`). `TOTALMIX_PORT` selects the port (default `7010`).
`TOTALMIX_MODEL` is `uc` (default) or `ucx`.

In TotalMix Remote, set Host Connection 1 to `127.0.0.2`, port `7010`, and
enable it. Set the other host entries to `127.0.0.2` as well or remove them;
an unreachable saved host makes the host menu block on a connect timeout. The
client script warns when the saved preferences differ.

The launcher is single-shot. Closing the client leaves it closed; a restart
is a normal rerun of `scripts/tm-remote-client.sh`. Wine runs under bubblewrap
only for the `/etc/hosts` reverse-DNS workaround. The hosts file also maps
`127.0.0.1` and `::1` to the local host name, so a menu that resolves the
machine name does not fall through to a resolver with no DNS.

Verification:

```sh
ss -lntu | grep 7010
# udp 127.0.0.1:7010   client bind
# udp 127.0.0.2:7010   daemon
# tcp 127.0.0.2:7010   daemon
curl -s http://127.0.0.2:7010/?t=deviceList
```

A heartbeat returns a 264-byte meter frame. A UDP set produces a `09` ack and
a `0b` delta; a TCP set on a fresh connection is applied and acknowledged with
`09` and does not wait for an HTTP header. The registration key
`1e 00 00 b0` must appear in the `0b` delta; a session without that echo ends
after a few seconds and the client keeps re-registering. A fresh `?t=all`
fetch confirms a written parameter. The client title shows the device without
a pasta host name, and there is no service warning.

The daemon must bind `127.0.0.2`, not the wildcard address. A wildcard bind
would collide with the client's `127.0.0.1` bind and the client would fall
back to an ephemeral UDP port.

### Detach the unit from the VM

A running VM can hand the unit to Linux without a shutdown. Detaching the USB
device at runtime re-enumerates it on the host, and the host driver binds it
automatically:

```sh
VBoxManage list runningvms
VBoxManage list usbhost                 # find the RME entry and its UUID
VBoxManage controlvm <vm> usbdetach <uuid>
cat /proc/asound/cards                  # the Fireface card appears
```

Return it to the VM with `usbattach`:

```sh
VBoxManage controlvm <vm> usbattach <uuid>
```

The device keeps its state across a detach. If the host card does not appear
after the detach, the unit is already unbound at the USB level: run
`sudo -n reload-fireface-uc`, then `sudo -n reset-fireface-usb` if the card is
still missing.

A host card can appear on an older installed module whose hwdep ABI is below
the checkout build. The tools then report an incompatible driver even though
the card is present. The module image and the loaded module both report their
hwdep ABI (`modinfo -F hwdep_abi snd_fireface_uc` and
`/sys/module/snd_fireface_uc/parameters/hwdep_abi`); `reload-fireface-uc`
refuses an image without the marker or with a marker that differs from its
checkout header. Rebuild and reinstall the module with
`./scripts/install-dkms.sh`, or with `sudo -n install-fireface-module` once
`scripts/lab/install-sudoers` has run, then reload it with
`sudo -n reload-fireface-uc` (or `scripts/bench-reload.sh --build --restore`
while the audio graph holds it). This is a module swap, not a USB problem.

The default lab rule preserves the unit scene across a hardware test. When
the operator explicitly waives preservation, record the waiver with the test
and leave the tested scene in place; do not spend time restoring it.

### Start and reconnect

Start the daemon first and wait for `?t=deviceList`; then start the client.
The client begins its UDP session when it connects to a device: it fetches
`?t=deviceList` and `?t=all`, then sends the `01` heartbeat and `05`
registration. The server logs `set 1e 00 00 b0 = 0`, then meter frames.

A daemon restart closes the live UDP sessions before it exits. A heartbeat
or registration that reaches the new daemon with a stale nonce receives
`11`. The client fetches the state and registers under the new nonce. The
client therefore attaches to the restarted daemon by itself.

Therefore:

- Restart the daemon freely. Do not restart the client for a daemon
  restart.
- Verify after a daemon restart: within about ten seconds the debug server
  log shows `set 1e 00 00 b0 = 0` and repeated `meters` lines for the
  existing client.
- If the client is still offline after that, quit it **gracefully**. A
  graceful quit saves its window and zoom; a forced kill loses them. Then
  start the daemon, then the client.

Verification after a start:

```sh
ss -lntu | grep 7010
# udp 127.0.0.1:7010   client bind
# udp/tcp 127.0.0.2:7010  daemon
```

The server log must show `set 1e 00 00 b0 = 0` and repeated `meters` lines.
Without them the client is not in a UDP session, regardless of what the title
shows.

### TotalMix Remote against the VM host

When the unit under test is attached to the VM, the VM's TotalMix FX is the
host and the Wine client is a Remote client of it. The client runs without the
bind shim.

Host and client must be the same generation:

| Host TotalMix FX | Remote client | Host port |
|---|---|---|
| 1.x | 1.43 | `7009` |
| 2.x | 2.0 | `7020` |

A 1.43 client against a 2.x host keeps the whole mixer state and every fader
correct and puts the level meters on the wrong channels, with false over
indicators. TotalMix FX 2.x changed the channel map of the mixer rows (the
input row of a 2.x host carries `PH 7/8` and `AS 1/2` and a mono `SPDIF C`).
The pair is not a meter reference while the generations differ. TotalMix
Remote cannot run on the host machine itself, so the two generations cannot be
compared on the VM.

#### Install the 2.0 client into the Wine prefix

The 2.0 release-candidate installer does not complete under Wine: it leaves a
non-PE file at the install path and exits without the completion message, and
the resulting client fails with `Bad format`. The failure is not a missing
DLL. The installer is a custom 64-bit `TMInstaller 2.03` that decompresses
its payload with Windows compression format 4 (XPRESS Huffman); Wine 11.21
logs `RtlGetCompressionWorkSpaceSize format 4 not implemented` and the
installer exits. The license page is RTF that Wine's `richedit` scrambles. A
native `cabinet.dll` does not change the failure. Install it on the Windows
VM instead and copy the installed executable through the shared folder:

```sh
DEST="$HOME/.wine/drive_c/Program Files/RME/TotalMixRemote"
mkdir -p "$DEST"
cp <staged>/TotalMixRemote.exe "$DEST/TotalMixRemote.exe"
chmod 755 "$DEST/TotalMixRemote.exe"
```

`file` must report `PE32+ executable` for the copied file. The 2.x client is
64-bit and belongs in a `win64` prefix.

The working prefix also contains `mfc42.dll` and `mfc42u.dll` in `syswow64`
from `winetricks -q mfc42`. They are 32-bit; the 2.0 client is 64-bit and
imports no MFC, so they belong to the installer attempt or the 1.43 client.

#### DirectX 12 requirement

TotalMix Remote 2.x renders through Direct3D 12. The working combination on
Wine 11.23 with Mesa 26.3.3 is Wine's built-in `dxgi.dll` plus Wine's
built-in `d3d12.dll`, verified 2027-01-02 in three consecutive launches
against the local daemon. The launcher script forces the built-in `d3d12`
(`WINEDLLOVERRIDES` `d3d12=b` in `scripts/tm-remote-client.sh`); an
environment override takes precedence over any native `DllOverrides` a
prefix carries.

The built-in `dxgi.dll` must be Wine's own build. Wine's builtin d3d12
loader rejects DXGI adapters that do not implement Wine's internal adapter
interface, which DXVK's adapters do not; the client then stops with the
adapter-not-suitable DirectX 12 warning. On Fedora, `dxgi.dll` resolves
through `/etc/alternatives`, and the DXVK provider wins by default when the
`wine-dxvk-dxgi` package is installed. Select Wine's provider instead:

```sh
sudo alternatives --set 'wine-dxgi(x86-64)' /usr/lib64/wine-wow64/wine/x86_64-windows/wine-dxgi.dll
```

A vanilla Wine install already defaults to Wine's own dxgi. A DXVK
`dxgi.dll` copy inside the prefix does not change the builtin load.

The other combinations do not work. With DXVK's dxgi providing the builtin
adapters, device creation fails and the client exits with `The Graphics
Adapter of this machine is not suitable for requested DirectX 12 feature
level`. Loading the native
vkd3d-proton `d3d12` makes the client crash as soon as the configured host
answers: page fault on read access to `0xAC` on the main thread, right after
swapchain creation, with both the Intel and the llvmpipe Vulkan drivers.

Installing vkd3d-proton into the prefix (`winetricks -q vkd3d`, writing
`d3d12.dll`/`d3d12core.dll` into `system32` and `syswow64` plus native
overrides) is not needed by the launcher any more. A manual launch inside
such a prefix without the launcher's override still takes the native path
and can crash the same way; delete those two files and the `DllOverrides`
entries, or launch through the script.

#### Launch and preferences

```sh
TOTALMIX_WINEPREFIX=$HOME/.wine \
TOTALMIX_APP="$HOME/.wine/drive_c/Program Files/RME/TotalMixRemote/TotalMixRemote.exe" \
TOTALMIX_SHIM=0 TOTALMIX_HOST_IP=192.168.56.101 TOTALMIX_PORT=7020 \
scripts/tm-remote-client.sh
```

The saved host entry holds `HostPort` `7020`, the VM address enabled and the
other entries disabled. The client binds that port locally and connects to the
host, so the legacy `7009` entry is disabled while the 2.x host runs.

Verification:

```sh
ss -lun | grep 7020                  # client bind
curl -s http://192.168.56.101:7020/?t=deviceList
```

The client title reads `RME TotalMix Remote: <device> @101 - <rate>`. Its
hardware-input row carries the same channel names as the host window,
including `PH 7/8`, `AS 1/2` and `ADAT 3/4`. A row labelled `AN 7/8` with
separate `ADAT 3` and `ADAT 4` channels means the 1.43 client is running
against a 2.x host.

An input-row fader is a send into the selected submix. The submix selection is
a local view choice on each side, so an input fader moved on the host follows
in the client only while both windows select the same submix. Monitor and
output faders are not submix-dependent and always follow. Both directions are
verified on the wire: each client `0x05` write is acked by the host, and each
host `0x0b` delta is acked by the client.

#### Capture the host's meter stream

The host serves the meter stream on the same port. Set the capture filter to
the port in use; a filter left on `7009` captures nothing from a 2.x host.

```powershell
# On the VM, as administrator:
pktmon filter remove
pktmon filter add -p 7020
pktmon start --capture --pkt-size 0 --file C:\Users\<user>\tm.etl --file-size 64
# ... reproduce the traffic ...
pktmon stop
pktmon etl2pcap C:\Users\<user>\tm.etl --out C:\Users\<user>\tm.pcap
```

pktmon records every datagram once per stack layer; the copies are
byte-identical, so one copy of each payload is what the host transmitted. A
receive-side trace loaded into the Wine process shows what the client actually
read; match the two streams by payload, not by timestamp, because the VM clock
and the host clock are independent. The meter frame itself is decoded per
`docs/spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md` §6.4.

The VM must expose only the unit under test. A stale UCX state file in
`%LOCALAPPDATA%\TotalMixFX` (for example `last.FirefaceUCX1*.xml`) makes
TotalMix FX list a UCX device even when the UCX is not attached. The client
exposes only the first device in that list. Move the stale UCX state files to
a backup folder and restart TotalMix FX, then select the UC. The files are
preserved, not deleted.

The unit is attached to one host at a time: this host for the local daemon
mode, or the VM for the VM host mode. The UCX stays in the VM.

## Bench verification tooling

`tools/bench/` holds the reusable verification and measurement set for the
driver and the host audio path: the PipeWire graph lab (`pw-lab.py`
run/matrix/watch), device-clock writes (`clock-write.c`), hwdep diagnostics,
host/ALSA fill and latency probes, soak/load/recovery tests, and the RTL /
loopback measurement tools. The generic layer is device-agnostic (`--card N` /
`CARD=N`); the protocol layer dispatches per model. See `tools/bench/README.md`
for the tool list, build flags and runtime dependencies, and
`tools/bench/RTL-MEASUREMENT.md` / `CHANNEL-NUMBERING.md` for the measurement
method. Measurement data is not committed; the tools write to a directory you
choose.

### UCX startup mismatch matrix

`tools/bench/ucx-state-prepare` loads a typed TCS-state into the UCX and then
applies one prepared difference through the real server action path. It keeps
the unit in that state so the startup card can be reproduced from a clean TCS
start. `prepare_state` loads the state; `prepare_spec` loads it and applies a
JSON list of link, cell and mute steps; `restore_state` writes the typed state
back with no prepared difference.

`tools/bench/ucx-mismatch-matrix/run.sh <state.tcstate> [card] [filter]` runs
the prepared specs. Each trial stops TCS, prepares the unit, starts TCS,
answers TotalControl for every pending group, and checks the final state. It
leaves TCS running on the user state after a clean final start.

Both tools write the unit deliberately. Capture the user scene and the
TCS-state first, run one Fireface at a time, and leave the unit on the user
state. The state passed to the matrix is the state TCS uses for the trial.
Specs are synthetic examples under
`tools/bench/ucx-mismatch-matrix/specs/`; measurement data and backups stay
outside the repository.

### Matrix differential (`tm-diff`)

`ui/totalcontrol/totalcontrol-server/examples/tm-diff.rs` applies one action
script to two Remote endpoints and compares them. It links the real
`remote_client::Client`, so the transport under test is the one the server
uses. Every run starts and ends with a Total Reset on both endpoints.

```text
cargo run -p totalcontrol-server --example tm-diff -- \
    --a <reference-host>:<port> --a-bind <port> \
    --b <model-host>:<port> --b-bind <port> \
    --random 100 --seed 7 --report run.json
```

| Flag | Meaning |
|---|---|
| `--a`, `--b` | `<host>:<port>` of the reference and the model |
| `--a-bind`, `--b-bind` | local UDP ports; they must differ |
| `--a-device`, `--b-device` | device name; the only offered device is the default |
| `--script` | JSON action script instead of a random campaign |
| `--random`, `--seed` | generate actions; the seed reproduces the campaign |
| `--settle-ms` | wait after each set before the fetch; default 100 |
| `--reset-settle-ms` | wait after a Total Reset; default 1000 |
| `--no-reset` | keep the current state |
| `--report` | write the JSON report |
| `--show` | rows per action in the summary; default 8 |

A script holds actions only; endpoint addresses stay on the command line so a
script carries no bench address:

```json
{"actions": [
  {"label": "input 1 fader", "set": [["000000c1", -6.0]]},
  {"label": "object form",   "set": [{"key": "00004000", "value": 1.0}]},
  {"label": "raw bytes",     "set": [["0000c020", "00000000"]]}
]}
```

A key is eight hex digits. A value is a number (binary32) or eight hex digits
(the raw bytes). One action is one set frame, so a multi-record action is a
list. A random action addresses only keys present on both endpoints and uses
the reference endpoint's wire key, so both endpoints receive the same frame.

The comparison has two parts. For each action, the records the reference
changed and the records the model changed must agree, and any cell difference
the action introduced or changed is reported. At a Total Reset, the absolute
values of the cell, fader, link and mute records must agree. Sequence and
clock/status records are ignored. The report keeps every record written and
every difference with both values.

Exit status is 0 when the endpoints agree, 1 when they differ, and 2 on an
error. The tool leaves both endpoints in a Total Reset.

### Cushion and gate probe

`tools/alsa-cushion-probe.c` opens playback and capture directly, controls
the playback **ring fill** (`appl_ptr - hw_ptr`), and injects a phase-
controlled write stall. The ring fill cycles between `H` and `H + P`, so the
worst-case cushion is `H`. Separate playback and capture periods exercise the
driver's duplex gate. The tool prints the granted periods and the fill at the
stall; the driver counters come from `ff-lab stats`.

Build: `cc -O2 -o tools/alsa-cushion-probe tools/alsa-cushion-probe.c -lasound`.

`scripts/cushion-matrix.sh [out.csv]` runs the stall-duration x write-phase x
target-fill matrix and writes a CSV. It stops no server; stop PipeWire or let
the Pro Audio nodes suspend before running.

## Loopback measurement (UCX)

Reproducible procedure for routing a playback pair to an output and capturing
it back, either through the device's internal loopback or an external cable.
`fireface-hwdep loopback-setup` performs the device configuration in one call;
`alsa-latency-probe` performs the measurement.

Build: `gcc -O2 -Ikernel -o fireface-hwdep tools/fireface-hwdep.c` and
`gcc -O2 -o alsa-latency-probe tools/alsa-latency-probe.c -lasound -lm -lpthread`.

| Step | Command | Why |
|---|---|---|
| 1. Close the GUI | stop `TotalControl-GUI` | One shared hwdep event FIFO: a second reader steals dump/state events, and the GUI's scene reapply overwrites routing and mutes mid-measurement. |
| 2. Free the PCM | `pactl set-card-profile <card> off` | A direct-ALSA tool needs `hw:` open; IF1 writes are bulk transfers with a 100 ms timeout that race ISO audio traffic, so they land only while the PCM is idle. |
| 3. Configure | `fireface-hwdep loopback-setup AN5/6 pb1` | Zeroes the output submix, writes unity matrix coefficients, sets output volume 0 dB, **unmutes the capture inputs**, enables internal loopback. Add `--cable` for an external cable (loopback flag off). |
| 4a. Internal, sample-exact | `alsa-latency-probe pattern hw:0,0 48000 2 1 2 5 6 18` | Digital tap: bit-exact comparison is meaningful. Reports exact / Q23-truncated / zero / other per channel. |
| 4b. Cable, latency | `alsa-latency-probe hw:0,0 48000 1024 48 0 4 -1 18 0.5` | Impulse-train phase gives the analog round-trip latency. |
| 5. Restore | `pactl set-card-profile <card> pro-audio` | Returns the card to the graph. |

`loopback-setup <out> <src>`: `<out>` is `AN1/2 AN3/4 AN5/6 PH7/8 SPDIF
ADAT1/2 ADAT3/4 ADAT5/6 ADAT7/8`; `<src>` is `pb1..pb17` or `in1..in7`
(N feeds the left side, N+1 the right).

Channel ordering: TotalControl's internal output pairs are Phones-first
(pair 0 = Phones 7/8); the UCX DSP channels are AN-first (dsp 0 = AN1/2,
dsp 6 = Phones 7/8). `loopback-setup` works in DSP/hardware numbers, not the
internal pair index. The loopback capture input mirrors the DSP channel for
the analog outputs only (AN1/2 → in1/2, AN5/6 → in5/6, verified); for
Phones/SPDIF/ADAT the capture channel is unverified — scan the capture
channels rather than assuming a number.

Verified failure causes, each baked into the procedure above:

- **Muted capture input** is the usual silent-capture cause. The input word
  `NN00` bit 0 is mute; `loopback-setup` clears it. A silent capture otherwise
  looks identical to an absent cable.
- **Matrix coefficients are write-only live DSP** (`0x4000 + dsp*0x40 + src`,
  unity coarse `0x9000`). The state dump's `NNa0` words are fader-derived and
  do not reflect them; verify routing by audio, not by the dump.
- **Internal loopback quantizes to Q23** (23 fractional bits, truncation toward
  zero, max error 2^-23 ≈ −138 dBFS). About half of full-scale F32 samples lose
  one mantissa bit; this is a device property, present on every output pair.
  The host path (ALSA FLOAT_LE ↔ driver ↔ wire) is a bit-exact word copy.
- **A cable path is not sample-exact.** The converters add fractional-sample
  group delay and noise; use the impulse mode, not the pattern mode, for it.
- **The startup gate mutes the first ≤256 ms.** The pattern mode skips that
  window and aligns on several anchor frames.

## Build and test helpers

From `ui/totalcontrol`:

```sh
cargo test -p totalcontrol-core --lib --features alsa
cargo test -p totalcontrol-gui
cargo test -p totalcontrol-layout
cargo build --workspace
```

## Kernel module and DKMS

The transport module is a standard out-of-tree Kbuild module. It builds on any
distribution that has the kernel build tree for the running kernel:

```sh
make -C kernel          # against /lib/modules/$(uname -r)/build
make -C kernel test     # host tests of the pure logic
```

Distro packages: `kernel-devel` (Fedora) or `linux-headers-$(uname -r)` /
the matching `linux-headers-<flavour>` (Debian, Ubuntu).

**DKMS.** `kernel/dkms.conf` registers the module with DKMS, which is the
cross-distribution mechanism for surviving kernel upgrades. It carries
nothing distro-specific: `make KVER=${kernelver}` uses the distribution's
kernel build tree, and `AUTOINSTALL="yes"` lets each distribution's hook
rebuild the module for every newly installed kernel (Fedora: the
`kernel-install` hook plus `dkms.service`; Debian/Ubuntu:
`/etc/kernel/postinst.d/dkms`). Registration and install:

```sh
sudo dkms add /usr/src/snd-fireface-uc-<version>
sudo dkms install snd-fireface-uc/<version> -k "$(uname -r)"
```

A package installs the source under `/usr/src/snd-fireface-uc-<version>/`
and runs those steps from `postinst` (Debian's `dh_dkms`, or the Fedora
spec), with `prerm` calling `dkms remove`. Bump `PACKAGE_VERSION` with the
package version so an upgrade replaces the older build cleanly.

The module carries its hwdep ABI in the image (`.modinfo`, read with
`modinfo -F hwdep_abi`) and exposes it as the read-only `hwdep_abi` parameter
of the loaded module. `scripts/install-dkms.sh` compares both against
`FF_ABI_VERSION` in `kernel/ff-uapi.h`. A missing marker or a different value
fails the install, so a stale source tree cannot replace a working module
silently. The Fedora kmod package provides `snd-fireface-uc-abi = 9` and the
application package requires that capability, so updating the application
also selects a matching module package.

Upgrade survival depends on three things outside `dkms.conf`:

- **Headers for the new kernel** — the package depends on the distribution's
  header package so `dkms autoinstall` can build.
- **Secure Boot** — DKMS signs with the distribution's Machine Owner Key;
  enrol it once (`mokutil --import`) if Secure Boot is enabled.
- **Source compatibility** — a new kernel can deprecate or remove APIs (the
  7.3 workqueue warning is an example). Building against a current kernel
  in CI catches this before a user upgrade does.

`DEST_MODULE_LOCATION[0]="/updates/dkms"` is the upstream convention;
Fedora places the module under `extra/` automatically and `depmod` searches
both. A module loaded for bench work through `reload-fireface-uc` (an
`insmod` from a checkout) lives only until the next boot; `modprobe`
thereafter loads the DKMS-installed copy.

**Other distributions.** The driver itself is distribution-neutral: the
module needs only the kernel build tree, and the WirePlumber rule reads
`/etc/wireplumber/wireplumber.conf.d/` on both Fedora and Debian-family
systems. A Debian-family *package* still needs its own packaging — a
`debian/` directory with `Depends: dkms`, a `linux-headers` recommendation
(the kernel header package for the flavour: Debian's `linux-headers-amd64`,
Ubuntu's `linux-headers-generic`), the source installed under `/usr/src`,
`postinst`/`prerm` DKMS hooks, the udev rule and the desktop entry. That is
a packaging addition, not a code change; the repository ships the Fedora
packaging today.

## Channel layout preview

`totalcontrol-layout` owns the shared channel template schema. The
previewer binary lives in `totalcontrol-gui` because its sample names
reuse the device profiles in `totalcontrol-core` (the UCX factory names
for now); it reviews channel layout changes without launching the GUI:

```sh
cd ui/totalcontrol
cargo run -p totalcontrol-gui --bin channel-preview -- /tmp/channel-preview.svg 2
```

The second argument is the zoom.  Open the SVG directly or convert it for a
quick raster review:

```sh
magick /tmp/channel-preview.svg /tmp/channel-preview.png
```

Render a candidate configuration without rebuilding:

```sh
cargo run -p totalcontrol-gui --bin channel-preview -- \
    --config ~/.config/totalcontrol/gui-layout.json \
    /tmp/my-layout.svg 2
```

Write the current built-in defaults as a starting example:

```sh
cargo run -p totalcontrol-gui --bin channel-preview -- \
    --example /tmp/gui-layout.json
```

Render one template on its own with an element state:

```sh
cargo run -p totalcontrol-gui --bin channel-preview -- \
    --focus InputMono --state hover /tmp/focus.svg 2
```

`--state` accepts `rest`, `hover`, `open` or `active`.  The open state draws a
labelled placeholder beside the card, because a panel body is not part of the
layout document.  `--device <model>` resolves the document's per-device
override for that model before rendering, for example
`--device "Fireface UC"`.

The command writes `/tmp/gui-layout.json` and the matching
`gui-layout.schema.json` beside it; the document references that sibling file
through `$schema` for editor validation and completion.  The checked-in files
are [`examples/gui-layout.json`](examples/gui-layout.json) and
[`schema/gui-layout.schema.json`](schema/gui-layout.schema.json).  See
[`spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md`](spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md)
for the field reference, the validation rules and the change workflow.

`scripts/audio-health.sh` and `scripts/reload-kernel.sh` are transport and
driver helpers. `scripts/bench-reload.sh` is the bench module swap: it stops
the user audio graph, asserts no `/dev/snd` holder, rejects a built module
whose `hwdep_abi` does not match `kernel/ff-uapi.h`, reloads the built module
(unbinding the USB interface if the card holds a reference), verifies the
loaded ABI, and restores the graph with `--restore`; `--build` builds first.
`reload-kernel.sh` delegates to it. `scripts/install-dkms.sh` is the
supported driver installer; `scripts/install-kernel.sh` is its compatibility
wrapper.

## Lab helpers (installed, password-free)

The bench has three root-owned helpers in `/usr/local/sbin`, each with a
scoped `NOPASSWD` sudoers rule so they run without a password prompt. They
are the preferred way to recover or reload the unit; reach for them before
raw `sudo rmmod`/`insmod`. Source copies live in [`scripts/lab/`](../scripts/lab/).

| Helper | Usage | Purpose |
|---|---|---|
| `reset-fireface-usb` | `sudo -n reset-fireface-usb` | USB port reset (`usbreset`) without unplugging. Finds the unit by product string, waits for the card to reappear in `/proc/asound/cards`. Use when the card vanished or the interface will not re-bind. |
| `reload-fireface-uc` | `sudo -n reload-fireface-uc` | Full module reload: discovers the newest `snd-fireface-uc.ko` (prefers `/usr/local/lib/ff-lab/`, else the newest build under any checkout), refuses a world-writable module, refuses an image without the `hwdep_abi` marker or with a marker that differs from its checkout header, unbinds interfaces, `rmmod` + `insmod`, verifies the loaded module reports the same ABI, prints cards and hwdep nodes. If `rmmod` fails (the module is still referenced), it re-binds the interfaces it unbound, reports the holders (`refcnt`, `fuser`) and exits non-zero — the unit keeps working on the loaded module. A true swap while the audio graph holds the device needs `scripts/bench-reload.sh`, which stops the graph first. |
| `install-fireface-module` | `sudo -n install-fireface-module` | Reinstall the module through DKMS from the checkout recorded in `/etc/totalcontrol/checkout`. Runs `scripts/install-dkms.sh`, so the installed image is refused unless its `hwdep_abi` matches `kernel/ff-uapi.h`. |
| `ff-lab` | `sudo -n ff-lab stats` / `ringtrace` / `pause <ms>` / `double <0\|1>` / `kill` | Driver debugfs surface. `stats` reads the transport counters; `ringtrace` reads the playback ring-fill trace (one record per URB completion). `pause`/`double`/`kill` probe the meter pump. Fixed subcommands only; `stats` and `ringtrace` are read-only. |

Recovery sequence when the card disappears or a reload fails: stop the user
audio graph (`systemctl --user stop wireplumber pipewire-pulse pipewire
pipewire.socket pipewire-pulse.socket`), then `sudo -n reset-fireface-usb`,
then `sudo -n reload-fireface-uc`. The ALSA card can hold a module reference
until the USB interface disconnects, so a reset is often needed before
`rmmod` succeeds.

`scripts/bench-reload.sh` automates the stop/assert/reload/restore sequence
for a checkout build and prefers `sudo -n` when the scoped rule is present.

### Scoped sudoers rule

Install the helpers and their rules once from the checkout:

```sh
sudo scripts/lab/install-sudoers
```

The installer copies the four helpers to `/usr/local/sbin`, records the
checkout path in `/etc/totalcontrol/checkout`, and writes a validated
`/etc/sudoers.d/ff-bench` (0440 root:root) for the invoking user. The
template is [`scripts/lab/ff-bench.sudoers.in`](../scripts/lab/ff-bench.sudoers.in);
edit the template and rerun the installer to change the checkout or the
rules.

The file grants **no general root**. It covers three command groups:

| Alias | Commands |
|---|---|
| `FF_LAB` | the four `/usr/local/sbin` helpers |
| `FF_BENCH` | `rmmod snd_fireface_uc`, `modprobe snd-pcm`, `dmesg`, the unbind `tee`, and `insmod` of the checkout module with and without parameters |
| `FF_HELPERS` | refresh the installed helper copies from the checkout |

`<checkout>` is the absolute checkout path and `<user>` the bench user; the
`insmod` lines are pinned to that module so it cannot load arbitrary modules.
The first `insmod` line covers a reload with default module parameters; the
second covers explicit parameters. The template trusts the checkout: the
bench user can already load a module built from it, so the password-free
module install adds no capability beyond that.
`bench-reload.sh` probes with `sudo -n dmesg` (a covered command) to decide
whether to use plain `sudo` or the `ksshaskpass` GUI fallback.

After the bootstrap, a module reinstall needs no password:

```sh
sudo -n install-fireface-module
```

An older helper file such as `/etc/sudoers.d/ff-lab` is superseded by the
generated `/etc/sudoers.d/ff-bench`; remove it after the first run.

`scripts/run-totalcontrol.sh` builds the current GUI sources in the release
profile, stops a running instance of any profile and starts the freshly built
binary. `TOTALCONTROL_BUILD_PROFILE=dev` builds the development binary instead.
A local development desktop entry can point at it so a menu launch never starts
a stale build.

## Licensing

The application license split is described in `ui/totalcontrol/LICENSE`:

- `totalcontrol-core`: MIT
- `totalcontrol-gui`, `totalcontrol-layout` and `totalcontrol-tui`: GPL-3.0-only

The kernel module is GPL-2.0-only. Tools and scripts follow the repository
license unless their own notice says otherwise.
