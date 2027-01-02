# TotalMix Remote — master note

Living note, 2026-11-29. This is the single entry point for TotalMix Remote
work: the working setup, how it was established, how to reproduce it, the
packaging plan and the open work. The protocol model is authoritative in
[`../spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](../spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md);
this note keeps the operational knowledge around it.

## 1. What works

TotalControl's server (`totalcontrol-server --core fireface`) serves a
connected Fireface UC to TotalMix Remote 2.0 running under Wine.

Verified on 2026-11-29 with the UC on the PC interrupt transport, firmware
127, 48 kHz:

- the client lists the device and fetches the state;
- the UDP session registers (`1e 00 00 b0` echoed in a delta) and stays
  connected;
- meter frames stream at about 30 per second;
- a client fader write reaches the unit; a linked pair moves both sides and
  keeps its balance;
- the Control Room block-3 keys run the shared actions;
- the client renders the output row in TotalMix display order with the
  factory names.

Remote daemon state:

- The device poll is restored: a front-panel change reaches the client. The
  poll excludes the sequence record and absorbs the client's own writes into
  its baseline, so a client write is not echoed back.
- The daemon restores a per-unit state at open and autosaves it; the fader
  and the unit agree from the first frame.
- A daemon restart under a live client still requires quitting and restarting
  the client; a new device id alone does not restart the UDP session.

### 1.1 Server apply and the device journal

The operator reference is the TotalMix FX 2.1 Windows binary. Its Remote set
path updates the model only: `apply_set_body` and `model_setter` write model
fields, change bits and the change log, and contain no device call. The model
notification slots are no-ops. The served state and the deltas are built from
the model. The device write is a separate downstream consumer; the exact
consumer is still open (`docs/rme/.../remote_server_model_device_boundary_law.c`
marks it OPEN).

TCS follows that boundary. The UDP receive path acknowledges a set and queues
it for one ordered apply worker. The worker updates the model and returns; it
does not wait for a device write. The shared control-I/O worker owns the
device drain as an ordered journal:

- a word state write coalesces by register address;
- a vendor state write coalesces by `(request, index)`;
- a payload request, a control read and a flush are ordered barriers, so
  state before the barrier is sent before it;
- state writes never wait for pacing, and the journal is bounded by the
  device key set rather than by the number of sets.

The state fetch reads the model, so it does not wait while the device
drains. A fetch raises a gate; the apply worker finishes the set in hand and
waits for the fetch to read the model before it takes the next set. The
worker tests cover the slow sink, coalescing and barrier order.

The mock-backend acceptance used the full 1100-trial reset capture at
ACK-limited speed, with the real TotalMix Remote client live and no cached
per-host state for the test host:

- the replay completed in 6.65 s with no set-ack timeout;
- a concurrent observer made 267 `?t=all` requests, and all returned
  `HTTP 200` with the full state; maximum 74.6 ms, p95 13.6 ms;
- the immediate post-run `?t=all` returned `HTTP 200` in 5 ms;
- the client stayed live with zero page faults, while meters and `0e`
  acknowledgements continued;
- the server log carried no error, warning or delta-size close.

The real-UCX acceptance ran at 48 kHz with the full 1100-trial reset replay
at ACK-limited speed:

- the immediate post-replay `?t=all` returned the full state in 0.96 s, and
  the next fetch returned in 4 ms;
- the server log carried no warning or error.

Before the fetch gate, a `?t=all` waited for the whole apply backlog: 2.5 s
after 100 trials and up to 23 s after the full replay, while individual
applies stayed below 100 ms.

## 2. The working setup

### 2.1 Hardware

- One Fireface at a time. The UC and UCX are both connected on Linux; the
  daemon serves one of them.
- If a unit is captured by a Windows VM, detach it from the VM before the
  Linux driver can own it. The card list then shows the Fireface card.
- Do not power-cycle or reset the unit during a client session unless the
  client is restarted afterwards.

### 2.2 Software

| Item | Value |
|---|---|
| Wine | 11.21 staging |
| Wine prefix | `~/.wine`, `win64` |
| Client | `~/.wine/drive_c/Program Files/RME/TotalMixRemote/TotalMixRemote.exe` |
| Client build | TotalMix Remote 2.0, 64-bit (`PE32+`) |
| Graphics | Wine built-in `dxgi.dll` + built-in `d3d12.dll` (launcher `d3d12=b`); on Fedora select the `wine-dxgi` alternatives provider |
| MFC runtime | `mfc42.dll` + `mfc42u.dll` in `syswow64` via `winetricks -q mfc42` |
| Server | `ui/totalcontrol/target/debug/totalcontrol-server`, built with `--features alsa` |
| Shim | `scripts/tm-remote-bind.c`, built to a `.so` and preloaded |
| Hosts shim | `bwrap` with a generated `/etc/hosts` |

The 2.0 release-candidate installer does not complete under Wine: it leaves a
non-PE file at the install path and exits without the completion message, and
the result fails with `Bad format`. The failure is not a missing DLL. The
installer decompresses its payload with Windows compression format 4 (XPRESS
Huffman); Wine 11.21 reports `RtlGetCompressionWorkSpaceSize format 4 not
implemented` and the installer exits. The license page is an RTF document
that Wine's `richedit` renders with `ReadStyleSheet` errors, so its text is
scrambled. A native `cabinet.dll` does not change either failure.

The working method installs the client on the Windows VM (or a Windows
machine) and copies the installed 64-bit executable:

```sh
DEST="$HOME/.wine/drive_c/Program Files/RME/TotalMixRemote"
mkdir -p "$DEST"
cp <staged>/TotalMixRemote.exe "$DEST/TotalMixRemote.exe"
chmod 755 "$DEST/TotalMixRemote.exe"
file "$DEST/TotalMixRemote.exe"    # must report PE32+
```

The client needs Direct3D 12. The working stack is Wine's built-in
`dxgi.dll` plus built-in `d3d12.dll`, forced by the launcher (`d3d12=b`).
The built-in dxgi must be Wine's own build; DXVK's adapters fail the
builtin d3d12 loader's adapter check and the client stops with the
adapter-not-suitable warning. Native vkd3d-proton crashes the client after
swapchain creation once the configured host answers. Do not install
vkd3d-proton or DXVK for this client. On Fedora, select Wine's dxgi
provider as documented in `../DEVELOPMENT-TOOLS.md`.

`mfc42`/`mfc42u` are also present in `syswow64`. They are 32-bit, while the
2.0 client is 64-bit and imports no MFC; they belong to the installer attempt
or to the older 1.43 client. The 2.0 client itself runs without them.

The client, Wine, the installer and every Microsoft binary come from the
user. We do not redistribute them. The full desktop procedure is in
[`../DEVELOPMENT-TOOLS.md`](../DEVELOPMENT-TOOLS.md).

### 2.3 Start order

1. Start the daemon:

   ```sh
   scripts/tm-remote-host.sh
   ```

   It serves `Fireface UC (1)` on `127.0.0.2:7010` (HTTP and UDP) and binds a
   new device id each start.

2. Verify the HTTP surface:

   ```sh
   curl -s 'http://127.0.0.2:7010/?t=deviceList'
   curl -s 'http://127.0.0.2:7010/totalmix/Fireface-UC-(1)?t=all' | wc -c
   ```

3. Start the client:

   ```sh
   scripts/tm-remote-client-20.sh
   ```

4. In the client, Host Connection 1 is `127.0.0.2`, port `7010`, enabled.
   Remove or disable the other host entries; an unreachable entry blocks the
   host menu on a connect timeout.

5. The server log shows `set 1e 00 00 b0 = 0`, then `meters`. If `set 1e` is
   absent, the client is not in a device session; see §7.

For a captured block-5 profile (labels and layout), add
`--extra <captured-state-blob>` to the server command. The blob is a capture
kept with the bench data outside the repository; the committed specification
carries the decoded values.

### 2.4 Device name gate

A Remote client registers only for the device name it saved. A different
name fetches the state but sends no UDP registration. The UC is served as
`Fireface UC (1)` and the client is configured for that name. Changing the
name requires a matching change in the client's saved device list.

### 2.5 Device id and restarts

The server id is the device id in `?t=deviceList`. A new id makes the client
refetch the state. The client's TCP control session is recognised by the
command byte and its session nonce, and the server echoes the registration
record.

A daemon process restart breaks the client's registration: the client keeps
polling the state over HTTP but sends no further UDP datagrams, and it shows
offline. Quit the client fully from the tray and start it again; closing the
window only hides it.

A unit switch does not restart the daemon. The settings socket replaces the
device under the live listeners, the process and ports stay, and the server
closes every UDP session with `0x11`. The client then refetches the device
list and state and registers against the new unit. TotalControl discards sets
that were accepted for the previous unit, so they never reach the new one.

### 2.6 Known state and autosave

TCS keeps TCS-state per unit under `<data>/state/state-<unit-key>.tcstate`.

- `--state <blob>` seeds that file once and applies it at open; later starts
  use the per-unit file without a flag.
- At open the daemon loads the state, skips the Control Room actions that
  move a level (Recall and Dim), and writes the complete UC mixer to the
  unit.
- Autosave runs at most once a minute while the state is dirty, immediately
  when a client session disconnects, and on SIGTERM/SIGINT.
- The saved blob preserves every key from the seed that the serializer does
  not emit: channel-status records, block-3 Control Room fields and
  out-of-range cells are kept opaquely. Measured against the captured client
  seed: 2,541 keys in the seed, 4,929 in the saved state, 0 missing.
- The intermediate 32 keys the model recognized but did not serialize were
  block-3 `0x0010`, `0x0011`, `0x0012`, `0x0019`, `0x001b`, `0x0020`,
  `0x0022`, `0x0024`, `0x0025`, `0x0026`, and matrix cells with property
  `0x1200`/`0x1201` (block 18, which the UC profile does not expose) for
  sources 0..10. They are preserved now.
- The seed is the Remote client state, not a decoded TotalMix FX workspace
  file. The TotalMix FX workspace XML carries layout and window state; the
  mixer state is the captured Remote state. The protocol open items list the
  fields that remain undecoded. The saved file keeps them opaquely so the
  client view survives, while the device write covers the model's full
  matrix.

## 3. The single-port problem

TotalMix Remote uses one configured port for two sockets: it binds that port
locally and sends to the host on the same port. On one machine the daemon
and the client cannot both bind the wildcard address.

Use two loopback addresses:

| Side | Address | Role |
|---|---|---|
| Daemon | `127.0.0.2:<port>` | HTTP and UDP |
| Client | `127.0.0.1:<port>` | local bind; connects to `127.0.0.2` |

The client's sending socket has `127.0.0.1` as its source address. The
daemon must reply to the client's address at the host port, not to the
datagram source, because the client sends from a different socket than it
reads.

Different ports on the two sides do not help: the client binds the same
number it sends to.

### 3.1 Bind shim

`scripts/tm-remote-bind.c` rewrites a wildcard bind on the configured port to
`127.0.0.1`. It handles IPv4 and IPv6. Build and preload:

```sh
gcc -shared -fPIC -O2 -o "$XDG_RUNTIME_DIR/tm-remote-bind.so" \
    scripts/tm-remote-bind.c -ldl
TOTALMIX_PORT=7010 TOTALMIX_BIND_ADDR=127.0.0.1 \
LD_PRELOAD="$XDG_RUNTIME_DIR/tm-remote-bind.so" wine "$APP"
```

`scripts/tm-remote-client.sh` does this, compiles the shim when the source is
newer, and selects the 2.0 prefix and executable. The shim must match the
Wine process architecture: a 64-bit Wine needs a 64-bit `.so`, a 32-bit
prefix needs a 32-bit `.so`.

### 3.2 Reverse DNS

Wine's reverse lookup for the host address can fail and leave the client on
"Searching for configured host". The launcher runs the client inside a
`bwrap` mount namespace with a generated `/etc/hosts` that maps the host
address and the machine name. A numeric `HostName0` avoids the lookup; keep
`bwrap` as the fallback.

### 3.3 Client preferences

The client stores the connection in:

`~/.wine/drive_c/users/$USER/AppData/Local/TotalMixFX/rme.totalmixremote.preferences.xml`

Relevant keys: `HostName0`, `HostPort`, `Enabled0`. They must be
`127.0.0.2`, `7010`, `1`. The launcher warns when they differ; a robust
launcher will update them atomically.

## 4. Wine and DLLs

### 4.1 Verified import set

`TotalMixRemote.exe` imports only Windows system DLLs:

`ADVAPI32`, `COMCTL32`, `COMDLG32`, `dwmapi`, `dxgi`, `GDI32`, `KERNEL32`,
`SHELL32`, `SHLWAPI`, `USER32`, `WINMM`, `WS2_32`.

There is no VC++ runtime import and no CLR header, so the 2.0 client is not a
.NET application.

In the working prefix the system DLLs are Wine built-ins. No native pair is
used by the launcher:

| Pair | Origin | Role |
|---|---|---|
| `d3d12.dll`, `d3d12core.dll` (system32) | vkd3d-proton, `winetricks -q vkd3d` | Not used; the launcher forces builtin `d3d12`, and a manual launch without the override can crash |
| `mfc42.dll`, `mfc42u.dll` (syswow64) | Microsoft, `winetricks -q mfc42` | 32-bit MFC runtime; the 2.0 client is 64-bit and imports no MFC, so this pair belongs to the installer attempt or the 1.43 client |

A prefix may carry `*d3d12` = native and `*d3d12core` = native overrides
from winetricks. The launcher's environment override takes precedence over
them.

The 2.0 client's own import set needs no Microsoft DLLs. The prefix still
contains the Microsoft MFC pair from the setup. Do not copy a Windows
`System32` into the prefix.

### 4.2 If a DLL is missing

Measure first:

```sh
WINEDEBUG=+loaddll wine "$APP" 2>&1 | grep -i 'not found'
```

Prefer, in order:

1. the official redistributable (VC++ runtime, .NET) installed by its own
   installer or by `winetricks`;
2. the redistributable's CAB extracted with `cabextract` or `7z`;
3. a file from the user's own Windows ISO, extracted without installing:

   ```sh
   wimlib-imagex extract install.wim 1 --path=Windows/System32/<dll>
   ```

   For 32-bit DLLs use `Windows/SysWOW64`. `install.esd` is read by a recent
   `wimlib-imagex`.

Copy only the needed DLL and set that DLL to native. Never replace the whole
system directory.

### 4.3 Why the installer fails under Wine

The 2.0 RC installer is a custom 64-bit `TMInstaller 2.03`. It has no standard
archive wrapper: no `MSCF`, ZIP or 7z payload was found, and no silent switch
was found. It calls `Cabinet.dll` and the Windows compression API.

On Wine 11.21 the license page is an RTF rendered by `richedit`; the log shows
`err:richedit:ReadStyleSheet skipping ...` and the text is scrambled. Clicking
Install continues to the payload extraction, which fails:

```text
fixme:ntdll:RtlGetCompressionWorkSpaceSize 0x0004 ...: semi-stub
fixme:ntdll:RtlGetCompressionWorkSpaceSize format 4 not implemented
```

Format 4 is XPRESS Huffman. Wine's `ntdll` does not implement it, so the
installer creates the target directory and exits without writing the client.
A native x64 `cabinet.dll` from a Windows 11 image was tried in a clean win64
prefix; it does not change the failure, because the failing call is in
`ntdll`, not `Cabinet.dll`.

Consequences:

- static extraction from the installer is not a supported path; the payload
  is not a standard archive and the compressed stream is not identified;
- the working installation is the Windows VM or a Windows machine;
- a future Wine release may implement format 4; re-test after a Wine upgrade;
- an RME portable/ZIP build would remove the barrier.

Do not spend user support time on "run the installer under Wine" until Wine
implements compression format 4.

### 4.4 Can it be unpacked on Linux?

The compression is standard XPRESS Huffman (Windows format 4), so decoders
exist:

- `ms-compress` (C++) implements XPRESS Huffman;
- `dissect.util.compression.lzxpress_huffman` (Python) decodes the same
  stream layout.

The missing piece is RME's container: the stream offset, the chunking and the
metadata. The installer has no standard archive wrapper and the stream is not
at a known offset. A `totalcontrol-remote-unpack` tool would have to locate
the stream, decode it, verify the `PE32+` client and handle each installer
version. That is possible but fragile and must be tested per release.

Rules if such a tool ships:

- it operates only on the user's own installer;
- it never downloads or bundles RME or Microsoft files;
- it verifies the output (`PE32+`, expected size or version) and refuses a
  bad extraction;
- it is versioned per installer and documented as best-effort.

The durable alternatives are a Wine `ntdll` implementation of format 4 or an
RME portable/ZIP build. The Cabinet proxy in §4.5 is the working path: it
lets the installer decode its own payload, so no stream offset is needed.

### 4.5 Cabinet proxy (implemented and verified 2026-11-29)

The installer imports three functions from `Cabinet.dll` by ordinal:

| Ordinal | Function |
|---|---|
| 40 | `CreateDecompressor` |
| 43 | `Decompress` |
| 45 | `CloseDecompressor` |

These are the Windows Compression API. Wine's built-in `cabinet.dll`
forwards them to `ntdll`, which does not implement format 4. The installer
does not use the cabinet archive functions (`FDICreate`, `FDICopy`).

A proxy `Cabinet.dll` implements the three functions for
`COMPRESSION_FORMAT_XPRESS_HUFF` (4). The installer keeps parsing its own
container and writing its own files; the proxy only supplies the codec.

Verified behaviour:

- `CreateDecompressor(4, NULL, &handle)`: the handle is the **third**
  argument. The second is the allocator.
- The first `Decompress` call receives 8,651,908 bytes and asks for
  29,622,560 bytes. The buffer starts with a 28-byte header
  (`0a 51 e5 c0 ...`), followed by the XPRESS Huffman stream.
- The decoded client is byte-identical to the known installed
  `TotalMixRemote.exe`; the second call decodes the 35,326-byte CHM from
  27,631 bytes.
- Placement: `drive_c/windows/system32/Cabinet.dll` in the prefix, with
  `WINEDLLOVERRIDES=Cabinet=n`. The installer's worker loads the system
  copy; a proxy only beside the setup executable is not enough.
- The installer completes a current-user install and writes
  `TotalMixRemote.exe` and `TotalMixRemote.chm`.
- Verified in the working `~/.wine` prefix: the installed client is
  byte-identical to the known client, and the prefix's original
  `cabinet.dll` is restored afterwards. The prefix stores the built-in
  under the lowercase name; the wrapper finds it by name and restores the
  same path.

Distribution shape:

- `tools/tmremote-cabinet/` builds our x86-64 `Cabinet.dll`;
- `scripts/tm-remote-install.sh` backs up the prefix's `Cabinet.dll`,
  installs the proxy, runs the official installer with
  `WINEDLLOVERRIDES=Cabinet=n`, restores the backup and verifies the
  installed `TotalMixRemote.exe` is `PE32+`;
- after the installer, the wrapper removes the host entries that Wine's
  `winemenubuilder` creates:
  `~/.local/share/applications/wine/Programs/RME/RME TotalMix Remote.desktop`,
  `~/Desktop/RME TotalMix Remote.desktop` and
  `~/Desktop/RME TotalMix Remote.lnk`. They launch Wine directly, without
  the bind shim or the bwrap hosts file, so the client cannot resolve or
  bind the host port. The wrapper reinstalls the shim launcher entry.
- no RME or Microsoft binary is shipped.

Build: `x86_64-w64-mingw32-gcc -shared -O2 -o Cabinet.dll cabinet.c
cabinet.def -lkernel32`. The `.def` supplies ordinals 40, 43 and 45.

The decoder is our implementation of the XPRESS Huffman format (MS-XCA);
it uses no AGPL code. Long-term, implement format 4 in Wine's `ntdll` and
upstream it; the proxy is the immediate bridge.

### 4.6 Distribution boundary

We cannot distribute Microsoft or RME binaries. The package ships our
launcher, our shim and our documentation. The user supplies Wine, the RME
installer and any Microsoft file. A checker may report what is missing; it
must not download or bundle those files. vkd3d-proton is open source and can
be a dependency or a bundled component with its licence.

## 5. Installation and packaging plan

The current scripts are developer tools. A distribution needs a hardened
launcher and a package.

### 5.1 Package contents

- `/usr/bin/totalcontrol-remote` — launcher and `--check`;
- `/usr/libexec/totalcontrol/tm-remote-bind-<arch>.so` — the shim, built at
  package build time for x86_64 and i686;
- a desktop entry and icon;
- a systemd user unit for the server, or a documented manual start;
- the manual chapter.

Dependencies: `wine`; `bubblewrap` optional. No `gcc` at runtime.

### 5.2 Robust launcher rules

- detect the client's PE architecture and preload the matching shim;
- update `HostName0`, `HostPort`, `Enabled0` atomically before start;
- choose a free port pair from 7010 upward and pass the same port to the
  server and the client;
- hold a single-instance lock per port;
- use the numeric host address so reverse DNS is not required; keep `bwrap`
  as a fallback;
- handle IPv4 and IPv6 wildcard binds;
- `--check` reports missing Wine, missing client, missing native DLLs, port
  conflicts, shim architecture and preference mismatch;
- clean up the shim and the generated hosts file on exit.

### 5.3 Packaging

Add an RPM and a deb subpackage for the launcher, shim, desktop entry, user
unit and docs. The server and driver packages are separate. The Remote
subpackage must not contain Microsoft or RME files. Test it against a 64-bit
and a 32-bit Wine prefix before release.

## 6. Protocol and decode state

The authoritative model is
[`../spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](../spec/TOTALMIX-REMOTE-PROTOCOL-SPEC.md).
The verified points that matter for the setup:

- meter word `[RMS12][peak12][over8]`, `dB = (code - 2048) * 0.1`,
  `0x030 = -200 dB`, RMS bar sine-normalised;
- the client registers only for the saved device name;
- output row in TotalMix display order, model in DSP order;
- factory name records empty; the client draws its own table;
- output fader matched by channel with the selected submix;
- a linked pair fader applies one dB offset to both sides and rebuilds both
  from the stored balance after silence;
- Control Room block-3 keys run the shared actions;
- UDP: `01` heartbeat → `03` meter, `05` set → `09` ack and `0b` delta,
  `0e` delta ack; replies go to the client's host port;
- a `?t=all` fetch allocates one of ten state sessions and one of thirty UDP
  entries; the nonce is the low 16 bits of the session id, and a frame is
  accepted only for a live client IPv4 and nonce;
- a `?t=all` fetch waits for the apply barrier, so a set accepted before the
  fetch is in the returned state and is not replayed as a delta;
- a session that falls behind the 4096-entry change-log ring receives the
  complete served state as one `0b` delta and continues from the end of the
  log, instead of being closed;
- several clients share the model; each session has its own change-log cursor
  and receives the other sessions' changes, not its own.

The open-items table in the specification tracks what remains undecoded.

`tools/tm-meter-decode.c` is the reference decoder for a captured meter
frame. Captures and state blobs are kept outside the repository; the
specification records the verified results.

## 7. Troubleshooting

### Reading the client's connection state

The client title is a sampled display, not a reliable state probe. An
offline client alternates the last live title with `(offline)` about once
per second. A single screenshot or one title sample can catch the live
frame and look healthy. Do not judge the connection from one image or one
sample.

Use server-side evidence for the session state:

- a `?t=all` fetch;
- a `05` registration carrying `1e 00 00 b0`;
- heartbeats and meter frames;
- deltas and `0e` acknowledgements.

The client keeps polling `?t=deviceList` while it is offline, so a
device-list request alone does not prove a live session. When a title is
used, sample it for at least three seconds and require the live suffix in
every sample.

| Symptom | Cause | Fix |
|---|---|---|
| Client stays on "Searching for configured host" | Host name or port in the preferences; reverse DNS | Set `HostName0=127.0.0.2`, `HostPort=7010`, `Enabled0=1`; start through the launcher so `bwrap` provides `/etc/hosts` |
| State loads, but no registration and no meters | Device name mismatch | Serve the exact saved name; check the client's device list |
| Client offline after a daemon restart | Control session not re-registered | Quit the client from the tray and start it again; the server accepts the new session |
| Client crashes at `0x14002abbf` / null channel DSP after a scene or host change | Stale per-host client state in `last.<device>@<host>.xml` (host is the last octet of the host IP) | Back up and rename that file, or connect on a fresh host address; the client rebuilds from the served state |
| No `set 1e` in the server log | No device session | Check the device name, id and client start order |
| `?t=all` returns an empty body | All ten state sessions are held | Wait one allocation countdown (15 s at the nominal tick); `?t=deviceList` keeps answering |
| Port already in use | Both sides bound the same address | Daemon on `127.0.0.2`, client on `127.0.0.1`; keep the shim loaded; never bind the wildcard |
| `LD_PRELOAD` ignored | Shim architecture does not match Wine | Build/use the shim for the client's PE architecture |
| Wrong meter levels or over flags | Meter law or bank order | Use the verified law and output display order |
| No audio from the phones | Fader level, linked pair, Control Room main out | Check the fader, the pair link, and the main output assignment |
| Client window disappears | It minimizes to the tray | Restore it from the tray |
| Two client windows | Normal: the mixer and the matrix view of one client process | No action |
| Wine reports a missing DLL | Missing native runtime | Read `+loaddll`, install the redistributable; ISO extraction is the last resort |

## 8. Reproduction checklist

From a clean machine:

1. Install Wine (the working setup uses 11.21 staging).
2. Create a 64-bit prefix: `WINEARCH=win64 WINEPREFIX=$HOME/.wine wineboot`.
3. DirectX 12 comes from Wine itself: built-in `dxgi.dll` (Wine's own
   provider; see section 2.2) plus built-in `d3d12.dll` via the launcher's
   `d3d12=b`. Do not install vkd3d-proton or DXVK for this client.
4. Build the Cabinet proxy and install the official client in the prefix:

   ```sh
   make -C tools/tmremote-cabinet
   scripts/tm-remote-install.sh <SetupTotalMixRemote.exe>
   ```

   The wrapper places the proxy in the prefix's `system32`, runs the
   official installer, restores the original DLL and verifies the
   `PE32+` client. The Windows VM/machine route is only a fallback.
5. Optional: `WINEPREFIX=$HOME/.wine winetricks -q mfc42` only when running
   the 32-bit installer or the 1.43 client. The 2.0 client does not import it.
6. Build the server: `cargo build -p totalcontrol-server --features alsa`.
7. Connect the UC in Win mode and confirm the Fireface card.
8. Start `scripts/tm-remote-host.sh`; verify `?t=deviceList` and `?t=all`.
9. Start `scripts/tm-remote-client-20.sh`; verify `set 1e` and meter frames.
10. Move a fader, verify the unit and the VU; move a linked pair, verify both
    sides and the balance.
11. Quit the client gracefully, then stop the daemon.

## 9. Open work

- TCS-owned scene: `scene-<unit>.tcscene`, autosave, `get_scene`/`apply_scene`,
  startup sync and the startup mismatch dialogs.
- Device-to-client deltas: re-enable the poll with a diff that excludes the
  sequence record and the client's own writes.
- UCX support and the per-model sync dialog.
- Remote install chapter and the hardened launcher (§5).
- RPM and deb subpackage (§5.3).
- TotalControl GUI cutover: the GUI keeps its direct device path until the
  TCS device service is complete; the switch is one change.

## 10. Evidence log

| Date | Check | Result |
|---|---|---|
| 2026-11-29 | UC connect capture, TotalMix FX on Windows | 666 `0x12` mixer writes, 22 `0x1a` levels, 30 loopback; EP0 IN only status/serial/firmware; no mixer readback |
| 2026-11-29 | Remote 2.0 under Wine, UC interrupt | session registered, meters at about 30/s, fader and linked pair writes reached the unit |
| 2026-11-29 | Client imports | 12 system DLLs, no VC++ runtime, no CLR, no MFC import |
| 2026-11-29 | Prefix native DLLs | `d3d12.dll`/`d3d12core.dll` from vkd3d-proton in system32; `mfc42.dll`/`mfc42u.dll` in syswow64; the 2.0 client is 64-bit and does not import MFC |
| 2026-11-29 | 2.0 RC installer | custom x64 `TMInstaller 2.03`; license RTF scrambled by Wine `richedit`; payload extraction fails on `ntdll` compression format 4 (XPRESS Huffman) |
| 2026-11-29 | Cabinet proxy | `CreateDecompressor(4, NULL, &handle)`; `Decompress` 8,651,908 → 29,622,560 bytes and 27,631 → 35,326 bytes; installed client byte-identical; original `cabinet.dll` restored |
| 2026-11-29 | DirectX 12 | Wine built-in `d3d12` fails the feature-level query; vkd3d-proton satisfies it |
| 2026-11-29 | Tests | core 389, server 58, GUI 539 |
| 2026-12-02 | Session pool and nonce model, mock UCX | state fetch allocated session id 1, client registered, meters streamed and a delta was acknowledged; no server warning or error |
| 2026-12-02 | Two-client differential, mock UCX | two sessions, 100 random actions, 0 state differences; no pool exhaustion |

The USB identity, serial numbers, host names, user names and home paths are
deliberately absent from this note.
