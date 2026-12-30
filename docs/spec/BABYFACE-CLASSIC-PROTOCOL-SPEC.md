# Babyface-classic protocol specification

Support status: supported, experimental.
The backend is hardware-tested on firmware 226.
A verification decode confirms the remaining write paths and the server
driver rows.
Serving this device from TCS waits on that decode.
The GUI standalone path serves it meanwhile.

This document defines the native-mode USB transport, PCM streams, channel
model, mixer writes, preamps, metering and hwdep ABI of the Babyface-classic as
implemented by `snd-fireface-uc` and the `BabyfaceClassic` backend.

## Contents

- [1. Device model](#1-device-model)
- [2. USB transport](#2-usb-transport)
- [3. PCM streams](#3-pcm-streams)
- [4. EP0 requests](#4-ep0-requests)
- [5. Metering](#5-metering)
- [6. hwdep ABI](#6-hwdep-abi)
- [7. Capabilities](#7-capabilities)
- [8. Code map](#8-code-map)
- [9. Channel model](#9-channel-model)
- [10. Mixer writes](#10-mixer-writes)
- [11. Preamps and settings](#11-preamps-and-settings)
- [12. State ownership](#12-state-ownership)

## 1. Device model

| Property | Value |
|---|---|
| Settings class | `UcBf`, product `0x05` |
| Native USB IDs | `0424:3fc7`, `2a39:3fc7` |
| Tested firmware | 226 |
| Default transport | interrupt interface 5 (isochronous interface 0 with `ucx_if5=0`) |
| 1× rates | 32, 44.1, 48 kHz |
| 2× rates | 64, 88.2, 96 kHz |
| 4× rates | 128, 176.4, 192 kHz |
| Capture words per frame | 12 / 8 / 6 at 1× / 2× / 4× |
| Playback words per frame | 14 / 10 / 8 at 1× / 2× / 4× |
| ALSA capture channels | 12 at every rate |
| ALSA playback channels | 14 at every rate |
| ALSA card ID | `Babyface` |

The ALSA card ID stays within the 15-character card-ID limit. The longer
`Babyface-classic` name is used for the card and PCM names.

Input, playback and output parameters have no device readback.
The host model holds every mic gain, output master and mixer cell.
Mixer cells have no wire readback.
The kernel exposes the transport and raw EP0 vendor requests.
TotalControl owns the mixer model and writes it through the hwdep node.

## 2. USB transport

| Interface | Endpoints | Type | Use |
|---|---|---|---|
| 0 | `0x03` OUT, `0x84` IN | isochronous | audio, UCX packet format |
| 1 | `0x85` IN | bulk | DSP meter packets (§5) |
| 1 | `0x0a` OUT | bulk | 64-byte cell pipe (Windows driver IOCTL `0x226054`); not used by the kernel; the parameter profile for this product contains no EQ parameter (§13) |
| 2 | `0x07` OUT, `0x86` IN | bulk | USB-MIDI |
| 3 | `0x09` OUT, `0x88` IN | bulk | firmware-style raw bulk channel; the Windows driver drives it for this model with no model gate (§2.2); firmware answering is open |
| 4 | `0x8b` IN | bulk | status packets (Windows driver model-1 parser §2.2); not claimed by the kernel |
| 5 | `0x01` OUT, `0x02` IN | interrupt | audio, S32 words (§2.3) |

The kernel binds interface 5 by default and interface 0 with `ucx_if5=0`.
The reference Windows driver (device model 1) selects interface 5.

The ISO audio interface uses the UCX packet format and the UCX stream open/close
words. The alternate settings are:

| Rate family | Alternate setting | Capture words | Playback words |
|---|---|---|---|
| 1× | 1 | 12 | 14 |
| 2× | 2 | 8 | 10 |
| 4× | 3 | 6 | 8 |

At 2× and 4× the USB packet carries fewer words than the ALSA stream. The
kernel maps the words that are present and leaves the remaining ALSA channels
silent, so the logical channel count stays constant across rates.

The ISO header uses the kernel AP-mode layout (`ff_iso_layouts` in
`kernel/ff.c`): bits 0..4 frame count; position at bits 5..17 at 1x
(13-bit, modulus 8192), bits 5..18 at 2x (14-bit, modulus 16384) and
bits 5..19 at 4x (15-bit, modulus 32768); phase fixed at bits 21..31
(11-bit) at every band. The phase value wraps at 60000000/rate: a
60 MHz tick, so phase/tps is band-independent. OUT frames use the UCX
per-frame lead-word format.

The widening law and the fixed phase position match the vendor Mac
kext (v335) format code for this device family. Firmware below
revision `0xb4` is the exception in that code: it uses modulus 3072
at every band. The kernel implements the widening family.

Open item: hardware verification of the raw header at 2x and 4x is
outstanding. Support for firmware below `0xb4` is not implemented.

### 2.1 MIDI

Interface 2 carries one logical MIDI port on bulk OUT `0x07` and bulk IN
`0x86` (one MIDI in and one MIDI out on the breakout cable). The manual
states one MIDI I/O. Firmware V176 removed a second class-compliant
MIDI port. No table states a per-product MIDI port count.
The kernel device profile for this model sets one port
(`.midi_ports = 1`). The port count comes from the CS_ENDPOINT
descriptor when the interface declares one, else from the profile.
The driver exposes one ALSA rawmidi device per port.

Open item: the normal-mode interface class and jack descriptors are not
captured.

The unit has no stand-alone MIDI control: its stand-alone mode is a
fixed-routing AD/DA converter mode. In class-compliant mode (firmware 200 and
later, Select+Recall at power-on) the whole unit belongs to the class driver
and the MIDI port is class compliant and SysEx-capable. The manual
states that RME's iPad app then controls the mixer over SysEx on the
MIDI port. No SysEx register protocol for this product is stated.
Whether the unit accepts
SysEx register writes in class-compliant mode is not verified.

The MIDI transport is in
[`TOTALCONTROL-MIDI-SPEC.md`](TOTALCONTROL-MIDI-SPEC.md); the Mackie Control
host is in [`midi-controllers/MACKIE_MIDI.md`](midi-controllers/MACKIE_MIDI.md).
The Babyface differences (one port, cue phones 1–2, input gain CC9 up to 60
in steps of at least 3 dB) are in its §13.

### 2.2 Status endpoint

Interface 4 bulk IN `0x8b` carries two-dword status packets. The Windows
driver's model-1 parser reads the second dword as sign-extended fields:

| Bits | Field |
|---|---|
| 0..8 | 9-bit value A |
| 9..17 | 9-bit value B |
| 17 | flag |
| 19..23 | mic gain 1 shadow (feeds the `0x1a` flush, §11) |
| 24..28 | mic gain 2 shadow (feeds the `0x1a` flush, §11) |

The first dword carries the shared tick/error semantics of the driver
family. The packet therefore reports hardware-originated state,
including front-panel mic-gain changes, back to the host.

The driver completion routine tests first-dword bit 29 first.
Bit 29 set marks a rate-word packet.
The rate word is the low 16 bits of the second dword.
Bits 31..30 equal to 00 select the status-packet path above.
No distinct clock-lock bit exists in the model-1 status parser.
Lock and rate state are the composed fields
above and the request `0x11` IN dword.
That dword sits at query output `+0xc0`.
Bits 24..27 of that dword are extracted.
Those bits map to codes 0..8.
The rate family code is 6 above sample rate 100000.
The rate family code is 8 above sample rate 50000.
The rate family code is 12 otherwise.

The transfer size for this model is 8 bytes. The driver model table
assigns model 1 the 8-byte class. The two mic-gain fields carry the
raw `0x1a` index. The driver copies the mic-gain shadows verbatim in
both directions and applies no clamp. The sent index is bounded
(0..18, §11).

The kernel does not claim interface 4. Hardware confirmation of the
field map is outstanding.

Interface 3 (`0x09`/`0x88`) is a firmware-style raw bulk channel in the
Windows driver (256-byte tagged pages). The driver dispatch and pipe
helpers carry no model gate. The driver opens the pipes lazily by
endpoint number for this model as well. Whether the firmware exposes
interface 3 and answers the tagged pages is open. The kernel does not
claim interface 3.

### 2.3 Audio interface 5

Interface 5 carries one interrupt endpoint pair: `0x01` OUT and `0x02` IN.
The alternate settings are 1, 2 and 3 for the 1x, 2x and 4x rate bands.
One frame carries the §1 word counts: capture 12/8/6 and playback 14/10/8
words at 1x/2x/4x. One max packet carries 8, 16 and 32 frames at 1x, 2x
and 4x. The wire format is S32 with no header and no lead word.

The kernel binds this interface by default. The module parameter
`ucx_if5=0` binds interface 0 instead. One card binds at most one of the
two interfaces.

The connect sequence is the device-family interrupt sequence: a 60-slot
channel init (requests `0x16`, wValue 0, wIndex 0..29 and 0x20..0x20+29),
the four-word DDS quad (`0x1b`), the settings group (`0x10` words ending
in `0x3000`), and the stream-start words (`0x10` `0x8000`/`0x8000`, then
`0x1d`). The playback mute law is the 18-bit mask form (§4, requests
`0x13`/`0x14`). The options and level words are device settings owned by
the host application, following the family split in
`DRIVER-DESIGN.md` §3.

Open item: hardware verification of the interface-5 stream on the unit
is outstanding. The word counts and the connect sequence are decoded
from the reference Windows driver for model 1.

## 3. PCM streams

The ALSA PCM device is duplex:

- capture exposes 12 channels;
- playback exposes 14 channels.

Capture carries 12 words at 1×, 8 at 2× and 6 at 4×. Playback sends 14, 10 and
8 words respectively. The additional logical playback channels are the two
host-reverb returns; the additional logical capture channels are the FX send
bus.

The kernel does not create ALSA mixer controls. Mixer writes are EP0 vendor
requests sent through the hwdep vendor ioctl.

The hwdep ENVELOPE ioctl reports the wire channel counts of the rate
band (capture 12/8/6 and playback 14/10/8 at 1x/2x/4x). The ALSA
logical counts stay 12 capture and 14 playback at every rate.

## 4. EP0 requests

The control writes in this section use `bmRequestType 0x40` with no data
stage.

| Request | Direction | Use |
|---|---|---|
| `0x10` | OUT | Settings, rate family and stream open/close words (options+family word, mask `0x5ff`) |
| `0x12` | OUT | Matrix crosspoints and output masters (§10) |
| `0x13` | OUT | Playback mute mask |
| `0x14` | OUT | Playback unmute mask |
| `0x16` | OUT | Channel initialization (§4.1) |
| `0x17` | OUT | Settings word flush (48 V here, §11) |
| `0x19` | IN | Readiness poll and sync-status readback (model 1) |
| `0x1a` | OUT | Mic-gain flush (§11) |
| `0x1b` | OUT | DDS rate words (four, one per base-rate family) |
| `0x1c` | IN | Firmware revision read |
| `0x1d` | OUT | Stream start word |
| `0x20` | OUT | Global enable (Mac/kernel form only; the Windows driver never sends it) |

The kernel originates the stream words, the mute masks, the rate-family
word, the channel-initialization writes and the DDS word. The backend
originates `0x12`, `0x17` and `0x1a`, and the clock bits of `0x10`, through
the vendor ioctl. Request `0x1c` is an IN read; no `0x1c` OUT clock write
exists.

The flash guard is set for this device (`FF_TCAP_FLASH_GUARD`). Vendor-ioctl
OUT requests `0x18` and `0x19` are refused with `EPERM`.

### 4.1 Initialization

At init the kernel sends the `0x16` channel-initialization writes for
slots 0..17 and 32..49 (`wValue` 1 for this float32 ISO transport), then
`0x10` `wValue 0x0800` / `wIndex 0xb800`, then `0x20` `wValue 0x0001` /
`wIndex 0x0000`. This is the vendor init sequence for this device group.
The `wValue` follows the resolved wire format. The Windows driver
sends 60 writes (`wValue` 0 with its S32 wire format, slots 0..29 and
32..61) on this model. The Mac kext sends the 36-write form the kernel
uses.

The Windows driver init sequence for this model runs in this order:
the 60 `0x16` writes, a four-word DDS quad (`0x1b`), the `0x1c`
firmware-revision read, then the composed `0x10` options word
(commit mask `0x5cf`, family bits from the selected rate), then a
further `0x10` word with `wValue 0` and `wIndex 0x3000`.
No fixed `0x0800` / `0xb800` init pair exists in the Windows stack.
That pair is the Mac/kernel form above.

The classic firmware blob carries no identifiable EP0 request
handler.
Its structure identifies no instruction set.
Necessity of the `0x16` writes for the firmware is not statically
determinable from the blob.
Request `0x16` is sent during device bring-up paths in the Windows
driver.
Request `0x20` is sent from several initialization-adjacent paths in
the Windows driver.

Open item: whether the unit requires the `0x16` writes, and which
`wValue` form (Windows 0, Mac/kernel 1) the firmware needs.
The kernel previously ran without them. Hardware confirmation is
outstanding.

### 4.2 Rate

The rate family is written with request `0x10`, `wIndex 0x0030`; bits 7..4 of
`wValue` carry the family:

| Family | Rates |
|---|---|
| 0 | 32, 64, 128 kHz |
| 1 | 44.1, 88.2, 176.4 kHz |
| 2 | 48, 96, 192 kHz |

The Windows driver additionally writes a DDS quad (request `0x1b`) and a
combined options+family word (request `0x10`, mask `0x5ff`). The clock
source is a field of that options word (§11).
For driver model 1 the driver also reads a sync-status word with
request `0x19` IN.
The status bits 4..7 carry the monitored sync nibble.
The rate itself comes from the host shadow, never from `0x19`.

The Linux kernel writes the DDS word (request `0x1b`, the active
family's word) and the rate-family word (request `0x10`, `wIndex
0x0030`) on every engine start and resume, and on the idle-rate ioctl.
The family write's mask covers only the family bits, so the clock field
is preserved. The backend writes the clock field separately (§11).
Userspace `0x1b` writes are clamped to the active family's band
ceiling.

### 4.3 Stream start and stop

Stream start sends:

1. `0x10` `wValue 0x8000` / `wIndex 0x8000`;
2. `0x1d` `wValue 0x0000` / `wIndex 0x0000`;
3. `0x14` with the playback unmute mask.

Stream stop sends `0x13` with the playback mute mask.

The kernel also mutes at probe time. At engine start it mutes again
before the first stable delivery (the prefill gate) and unmutes once
delivery is stable. It repeats the stop mute after stream stop.

### 4.4 Playback mute mask

Requests `0x13` and `0x14` take an 18-bit mask packed like a `0x12` level:

```text
wValue = mask >> 2
wIndex = (mask & 3) << 14
```

Channel *n* is bit *n*. The driver sends all 18 bits at stream start and stop:
`wValue 0xffff`, `wIndex 0xc000`.

This packing differs from the UC/UCX mask, where channel *n* is bit *n* + 2.

## 5. Metering

The unit streams meter packets on bulk IN `0x85` without a request. The kernel
delivers each packet as an `FF_EV_METER` hwdep event. A packet is 456 bytes:

| Bytes | Contents |
|---|---|
| 0..303 | 38 little-endian `u64` mean-square values |
| 304..455 | 38 little-endian `u32` peak values |

| Slot | Channel |
|---|---|
| 0..9 | hardware inputs |
| 10..23 | playback 1..14 |
| 24..37 | outputs 0..13 |

Peak and power use the same scaling as the other Fireface meter streams:

```text
peak  dBFS = 20 · log10(peak  / 2^27)
power dBFS = 10 · log10(power / 2^55)
```

The kernel meter buffer is 512 bytes; each event carries the actual packet
length.

A raw value of 31 or below marks the channel below range. The backend
decodes such a value as silence, for peak and power alike. The backend
exposes power as RMS (`sqrt(power / 2^55)`) and peak as `peak / 2^27`,
with no over flag. It exposes the 12 matrix playback channels and the
12 DSP outputs; the reverb-return playback slots and the FX-send output
slots have no backend meters.

## 6. hwdep ABI

The hwdep INFO block carries no model field. The backend selects this
device by the USB product ID in INFO (`0x3fc7`); the kernel maps that
product ID to the device entry. The transport is isochronous
(`FF_XPORT_ISO`). INFO also reports caps, rate, firmware, card, vendor,
product, bcd and serial.

| Field | Value |
|---|---|
| `channels` | 12 |
| `inputs` | 12 |
| `outputs` | 14 |
| `playback` | 14 |
| `matrix_sources` | 26 |
| `meter_bytes` | 512 |
| `state_ep` | 0 |
| `meter_ep` | `0x85` |
| `status_ep` | 0 |

`inputs` and `channels` include the two FX-send capture channels. `outputs` and
`playback` include the two host-reverb returns. `outputs` mirrors
`playback` in the kernel fill. `outputs` is the ALSA-logical count (14),
not the hardware output count (12). The value is constant across rate
bands. The per-band wire counts are reported only by ENVELOPE (§3). The hwdep node exposes the
vendor-request ioctl, the meter event queue, the transport counters, and
the ENVELOPE, SET_RATE, SNAPSHOT and DIAGNOSTICS ioctls.

`matrix_sources` 26 is the ALSA-logical count (12 capture + 14 playback).
The DSP matrix source total at 1x is 22 (10 inputs + 12 playback).
The two numbers belong to different domains.

## 7. Capabilities

| Feature | Babyface-classic |
|---|---|
| Native-mode isochronous PCM | yes |
| Capture channels | 12 |
| Playback channels | 14 |
| USB-MIDI | yes, 1 port (§2.1) |
| DSP meters on `0x85` | yes |
| State endpoint | no |
| Status endpoint | no |
| ALSA mixer controls | no |
| Raw EP0 vendor requests through hwdep | yes |
| Matrix pair routing, faders, mute, solo | yes |
| Channel trim | yes (host-side, folded into every send) |
| Per-cell mono matrix | no |
| Mic gain, 0 dB and 9–60 dB in 3 dB steps | inputs 1/2 |
| 48 V | inputs 1/2 |
| Hi-Z instrument | input 2 (§11) |
| PAD, Level, AutoSet | no |
| Phase | no |
| Output balance | yes (host-derived from the output masters; no register) |
| Stereo split | no |
| Loopback | no |
| EQ, Low Cut, dynamics, AutoLevel, FX | no |
| Dim, Mono, Speaker B, Cue | no |
| Clock source | yes (§11) |

The kernel does not interpret mixer, preamp or scene writes. They are raw EP0
requests from userspace. The flash guard refuses vendor-ioctl OUT requests
`0x18` and `0x19` (§4).

## 8. Code map

| Concern | Source |
|---|---|
| Device entry, modes, stream engine and mute packing | `kernel/ff.c` |
| hwdep INFO, events and vendor ioctl | `kernel/ff-hwdep.c` |
| USB-MIDI | `kernel/ff-midi.c` |
| Model enum and product ID | `kernel/ff-uapi.h`, `kernel/ff.h` |
| Mixer model, EP0 writes, preamps and meters | `ui/totalcontrol/totalcontrol-core/src/babyface_classic.rs` |
| Channel topology | `ui/totalcontrol/totalcontrol-core/src/profiles/babyface_classic.rs` |
| Device menu and backend selection | `ui/totalcontrol/totalcontrol-gui/src/app.rs` |

## 9. Channel model

| Index | Inputs | Outputs |
|---|---|---|
| 0, 1 | AN 1, AN 2 (mic/line) | AN 1, AN 2 (XLR) |
| 2, 3 | AS 1, AS 2 (optical ADAT 1/2 or S/PDIF) | PH 3, PH 4 (phones) |
| 4, 5 | ADAT 3, ADAT 4 | AS 1, AS 2 |
| 6..9 | ADAT 5..ADAT 8 | ADAT 3..ADAT 6 |
| 10, 11 | — | ADAT 7, ADAT 8 |
| 12, 13 | — | FX send bus L/R |

The factory output-name table ends at index 11.
Indices 12 and 13 carry no factory output name.

Playback channels 1..12 feed the matrix. Playback 13/14 are the return of the
host-side reverb; they do not enter the DSP, and the crosspoints `src` 22/23
have no effect. Capture channels 0..9 carry the inputs; capture 10/11 carry the
FX send bus.

The profile groups the 10 inputs and 12 outputs into the stereo pairs AN1/2,
PH3/4, AS1/2, ADAT3/4, ADAT5/6 and ADAT7/8.

## 10. Mixer writes

Request `0x12` writes one matrix crosspoint or one output master.

| Target | Wire address (backend) |
|---|---|
| crosspoint `src` → output `out` | `24 · out + src` |
| output master `out` | `0x3e0 + out` |

The Windows driver model for this device (model 1) does not write that
address directly. `{level, n, master_flag}` is passed to the
driver, with `n = source + (family + 2·dest) · 18` for a crosspoint
(family 0 = hardware inputs, 1 = playback) and `n = dest` for a master.
The driver packer takes `n = 18q + s` and emits the wire address
`s + 24·floor(q/2) + (q odd ? 10 : 0)`, plus `0x3e0` for a master.
Composed, a hardware-input crosspoint is `24·dest + source` and a
playback crosspoint is `24·dest + 10 + source`. That is the backend's
wire law. The backend writes the wire address directly.

| `src` | Source |
|---|---|
| 0..9 | hardware inputs (§9) |
| 10..21 | playback 1..12 |

The level is an 18-bit linear gain, `level = gain · 0x8000` (`0x8000` =
0 dB, `0x10000` = +6 dB, 0 = off):

```text
wValue = level >> 2
wIndex = ((level & 3) << 14) | address
```

The backend clamps the linear gain to 0..2 (+6 dB) before encoding.

The unit powers up with no playback routed. The backend writes nothing when
it opens the device. The first full write covers the whole matrix, all output
masters, both mic gains and both 48 V bits. It happens when the saved scene is
applied, or when metering starts if there is no saved scene. If a saved scene
cannot be applied, the backend writes a silent model instead of a default mix.
If a matrix write fails during a sync, the backend stops that sync and
writes no preamp values in it. The preamp writes run on the next sync
whose matrix writes succeed.
The saved scene includes 48 V, so a scene saved with 48 V on switches it on at
connect.

Without a saved scene, the model is:

- playback pair *n* → output pair *n* at 0 dB, centred;
- every input crosspoint at off;
- every output master at 0 dB;
- mic gain 0 dB, 48 V off, Hi-Z off.

Mic inputs are mono sources panned into both sides of a pair. ADAT inputs and
playback channels feed only their own side; their pan acts as a balance. Mute,
solo and the output masters are applied host-side by writing 0 or the scaled
level.

Loopback is not a Babyface capability.
The loopback request `0x15` row in the address map is UC-only.
The backend exposes no loopback operation for this model.

### Open items

- Hardware routing confirmation of the composed law is outstanding.
  The law is settled by the decodes
  above; a routing test on playback 9..12 crosspoints confirms it on
  a unit.

## 11. Preamps and settings

| Control | Request | `wValue` | `wIndex` |
|---|---|---|---|
| Mic gain AN1/AN2 | `0x1a` | 0..18 | 0, 1 |
| 48 V | `0x17` | bit mask to set | bit mask to change |
| Hi-Z instrument, input 2 only | `0x17` | bit mask to set | bit mask to change |

- Mic gain: `wValue` 0 = 0 dB; `wValue` 1..18 = `6 + 3 · wValue` dB
  (9..60 dB).
  Conversion uses the inverse law `(raw + 2) · 3`.
  The raw value is written verbatim through the driver flush.
  The flush computes `raw = round(dB / 3) - 2`.
  A cell value at or below 0.1 leaves `raw = 0`.
  Rounding is integer truncation after ±0.5.
  The display formatter shows the cell float with `"%1.1f dB"`.
  The displayed text is therefore exactly the cell float rounded to
  one decimal.
  No Hi-Z term appears in the formatter for this descriptor.
  No Hi-Z term appears in the gain-range law.
  No Hi-Z term appears in the flush branch.
  No Hi-Z term appears in the cell-value adjustment switch.
  The grid above holds identically for input 1 and input 2.
  The Babyface manual states the same grid.
  The manual range is 9 to 60 dB in steps of 3 dB plus a 0 dB setting.
  The manual states that smaller gain steps are not possible from
  the Babyface hardware.
  The Windows flush sends `0x1a` at `wIndex` 0 and 1 only on this
  model.
  Request `0x1a` carries
  mic gain only, at `wIndex` 0 and 1. The backend has no gain readback.
  The status endpoint carries front-panel gain state (§2.2); the kernel
  does not claim it. The backend snaps the model to the 3 dB grid on
  every path that can change it (setters, scene apply, polled direct
  edits) and writes the gain at the first full write and on every change.
- 48 V: bit 0 = AN1, bit 1 = AN2. The register is write-only. The backend
  writes one bit at a time with the matching mask, so the other bits are
  unchanged, at the first full write and on every change.
- Hi-Z instrument: bit 5, input 2 only. It switches that input between
  the XLR microphone input and the TRS instrument input. The backend
  writes that one bit with mask `0x0020` at the first full write and on
  every change.
- The device has no pad, level or AutoSet control. Bits 2..3 of the
  `0x17` word (pad) and bit 4 (instrument, input 1) are not driven. The
  hardware has one instrument input, on channel 2.
- No gain-range change is shown when Hi-Z is on. The mic-gain
  grid above applies in both modes.
- Trim: host-side, -65..0 dB. It folds into every send of the channel
  (§10). There is no trim register.
- Sample rate: set by the host stream. The running-stream backend path
  writes no rate word and shows the rate from the hwdep INFO block,
  re-read on poll. The model never stores a requested rate the driver
  is not running. The idle-rate write goes through the hwdep SET_RATE
  ioctl; the kernel then writes the DDS and family words (§4.2).
  The Windows driver writes the DDS `0x1b` words and the combined
  options+family `0x10` word in its rate path (§4.2).
- Clock source: Internal and Optical In. The Windows Settings applet
  offers exactly these two entries for this device type.
  The field is bits 1..2 of the `0x10` options word:
  `wValue = field << 1`, `wIndex` mask `0x0006`.
  Field values: Internal 0, Optical In 2.
  The profile lists Internal and Optical In.
  The backend writes that word and stores the source in the host model.
  The unit has no clock-source readback. Request `0x1c` is the
  firmware-revision IN read and carries no clock write.
  The Windows driver clock consumer maps the applet SyncRef index
  through a fixed OR table into request `0x10` with mask `0x5ff`.
  SyncRef 2 (Optical In) ORs value 4, which is field 2.
  SyncRef 8 (Internal) ORs value 1 for this model, which sets bit 0
  and leaves the clock field at 0.
  The driver table also carries SyncRef 1 at OR value 2 (field 1).
  The applet never offers SyncRef 1 for this device type.
  The backend still resolves the legacy stored names SPDIF In
  (field 1) and ADAT In (field 2) so older settings keep working.
  The backend writes only the clock bits (mask `0x0006`).
- Settings fields: register `0x10` bit 10 is Optical Out (set =
  SPDIF output), bit 7 is Output Format (set = Professional) and
  bit 6 is Div Wclk (set = single-speed word clock). Each write
  sends one bit under its own mask (`0x0400`, `0x0080`, `0x0040`);
  the host model adopts the value only on a confirmed send.
  A scene change to one field sends the same field; a failed send
  keeps the device value. No termination or reference field stands
  for this device ([FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5).

Open item: hardware verification of the clock field on this device is
outstanding.
- Controls the backend does not implement (Dim, Mono, Speaker B, Cue,
  EQ and others) return an error.

## 12. State ownership

Input, playback and output parameters have no device readback.
Output Volume is served from the host model like every other parameter.
The host owns the mix: the scene model holds
every fader, pan, mute, solo and master, and the backend sends only the `0x12`
addresses whose level changed since the last write.
The same diff rule covers mic gain, 48 V and Hi-Z.
A forced full write clears the sent caches and re-sends the whole model.
A forced full write also arms the backend: no `0x12` write happens before
the first scene apply, the first full write, or metering begin.

TCS serves this backend in the server process. Its startup is the
dump-less load in
[`TOTALCONTROL-SERVER-SPEC.md`](TOTALCONTROL-SERVER-SPEC.md): there is no
pre-connect capture and no comparison for this device. The server's
driver rows for the classic mark the implemented fields (mic gain,
+48 V, Hi-Z, matrix cells, output masters) as device-owned and every
other channel field unsupported.

## 13. Open items

- EQ cell pipe: 64-byte `0x226054` cells exist for this
  settings class through a product-blind shared path, and its
  capability table returns valid at the low analog channels. The
  parameter profile for this product contains no EQ, Low
  Cut, dynamics or FX parameter, so the backend implements none for
  this device. The Babyface Pro (product `0x1b`) input masks carry
  the EQ-field bit at channels 0..3.
  This class defines no DSP-loop descriptors.
  The UcBf flush writes no EQ, low-cut or dynamics register.
  No EQ operation is therefore gated in for the Babyface Pro.
- Clock consumer decoded: the Windows driver consumes the applet
  SyncRef index in its `0x10` options-word builder (mask `0x5ff`,
  fixed OR table). The applet offers Optical In (SyncRef 2, field 2)
  and Internal (SyncRef 8, bit 0 set, field 0) for this device.
  The `0x17` flush clock encoding separately skips models 1 and
  `0xd`. Hardware lock confirmation is Q14 in the work note.
- Interface 3: the Windows driver dispatch and pipe helpers carry no
  model gate. The driver sends 256-byte futp pages on `0x09` and
  receives futr pages on `0x88` for this model.
  Whether the firmware exposes interface 3 and answers those pages
  is open. A descriptor dump or a firmware-update capture on the
  unit decides it. The kernel claims neither interface 3 nor
  interface 4.
- Interface 4: the Windows driver opens `0x8b` with 8-byte transfers
  on this model and parses the mic-gain shadows verbatim, without
  clamping. Hardware confirmation of the field map is open.
  A capture while turning the front-panel gain knob decides it.
- Verification decode: confirm the profile output
  pair kinds and ports derived in
  [`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md) §2.
- Analog output level at `0x1a` `wIndex` 2..5: the flush path never
  drives these indices on this model (loop count 2, mic gains only),
  and the flush gates its output-level indices 6 and 7
  out for this product before any write.
  Indices 6 and 7 encode as `round(float)` unchanged.
  Indices below 6 encode as `round(2 · float + 243)`.
  The IOCTL sender emits only when the record index is below 4.
  The threshold rises to 8 only for product `0x1b`.
  Indices 6 and 7 therefore produce no IOCTL on this path.
  Their only effects are the encoded local record and the
  mixer-side stored integers.
  The driver IOCTL `0x226048` handler never receives indices 6 or 7
  from this path.
  The driver IOCTL `0x226048` does reach wire indices 2..5
  (logical 0..3) at the driver-API level, with a
  `2 · float + 243` encoding.
  The flush builds the float for its indices 6 and 7 from a
  dB value through its curve and the factor `0.15652`, truncated toward
  zero to an integer first.
  The packer passes that float unchanged at indices 6 and above.
  Whether wire indices 2..5 are analog output reference levels, and
  their scale, is open. Driving logical 0..3 on a unit and
  measuring the output level decides it.
- Request `0x20` necessity: the encoding is the Mac/kernel global
  enable word (§4). The Windows flush never sends it.
  Whether classic firmware needs it is open.
  A boot test omitting and sending it decides it.
- Hardware re-measurement: confirm the mic gain scale
  `gain = 6 + 3 · wValue` with a clean source at a known level.
  The encoding law is closed (§11).
  Per-step measured gain, including raw 0 and the Hi-Z input-2
  floor, remains hardware-only.
