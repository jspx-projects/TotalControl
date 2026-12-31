# Fireface UC protocol specification

This specification defines the USB protocol, control registers and meter
pages of the Fireface UC in normal RME mode.  It is the device-level
reference: it describes what the unit does on the wire.  Host rendering,
persistence and orchestration are defined in the higher-level specifications.

## Contents

- [Terms](#terms)
- [1. Device modes and interfaces](#1-device-modes-and-interfaces)
- [2. EP0 request map](#2-ep0-request-map)
- [3. Matrix and channel words](#3-matrix-and-channel-words)
- [4. Output level and balance](#4-output-level-and-balance)
- [5. Routing controls](#5-routing-controls)
- [6. Switches and references](#6-switches-and-references)
- [7. Firmware programming channel](#7-firmware-programming-channel)
- [8. Page stream](#8-page-stream)
- [9. Sample rate and clock](#9-sample-rate-and-clock)
- [10. Host-side mixer operations](#10-host-side-mixer-operations)
- [11. Device model and USB transport](#11-device-model-and-usb-transport)
- [12. Metering](#12-metering)
- [13. Code map](#13-code-map)

## Terms

| Term | Address or shape | Meaning |
|---|---|---|
| Device mode | `PC` or `AP` | The USB variant.  It selects the audio transport.  Both modes use USB interface 0 for audio. |
| Transport | `INT` or `ISO` | The USB transfer type on interface 0.  `INT` is interrupt; `ISO` is isochronous. |
| Interface | number | A numbered USB interface in the active configuration.  Interface 0 is the audio interface in both device modes. |
| Alternate setting | number | A numbered setting of one interface; it selects an audio packet size. |
| Endpoint | address and direction | A USB endpoint address and direction. |
| Packet | — | One USB transfer unit on an endpoint. |
| Sample frame | — | One sample for every active channel at one instant. |
| Sample word | 4 bytes | One 32-bit little-endian audio value. |
| URB | — | A USB request block; one host transfer. |
| Meter page | 324 bytes | One meter packet. |
| Meter heartbeat | two pages | The RMS page followed by the peak page. |
| Status frame | 4 bytes | The frame on the status endpoint. |
| Control request | EP0 | A vendor request. |
| Host application | — | The vendor mixer application that drives the device. |
| Profile | — | The `uc_pc` or `uc_ap` entry in the profile table. |
| Settings class | — | `UcBf`, product `0x03`. |
| Playback endpoint 0 | OUT `0x01` | Carries software playback sample frames at every rate class. |
| Playback endpoint 1 | OUT `0x03`, interface 0 alt 3 | Carries the second half of the playback words at 4x in PC mode. |
| Capture endpoint 0 | IN `0x82` | Carries input sample frames at every rate class. |
| Capture endpoint 1 | IN `0x84`, interface 0 alt 3 | Carries the second half of the input words at 4x in PC mode. |
| Meter endpoint | interface 1 IN `0x85` | Carries meter pages. |
| Status endpoint | interface 5 IN `0x8b` on PC; interface 4 IN `0x8b` on AP | Carries status frames. |
| MIDI interface | interface 2 | The interface that carries MIDI packets in both directions. |
| MIDI endpoint pair | OUT `0x07`, IN `0x86` | The bulk endpoints of the MIDI interface. |
| MIDI port | byte 0 bits 7..4 | A logical MIDI port on the endpoint pair; 0 is port 1 and 1 is port 2. |
| MIDI packet | 4 bytes | One port, one packet code and up to three MIDI bytes. |

## 1. Device modes and interfaces

This section is the overview of the two device modes and their interfaces.
The transport detail follows in "Device model and USB transport".

The device mode is the USB variant: PC or AP.  The USB interface is a numbered
interface in the active configuration.  Both device modes use interface 0 for
audio; the mode selects the transport and the endpoint types on that
interface.  The device mode and the USB interface are separate concepts.

### 1.1 Device modes

| Device mode | USB IDs | Transport |
|---|---|---|
| PC | `0424:3fc5`, `2a39:3fc5`, `2a39:3fce` | `INT` transport, interface 0 |
| AP | `0424:3fc6`, `2a39:3fc6` | `ISO` transport, interface 0 |

The PC mode has three product variants.  They differ in the `INT` transport:

| PC product | Sample words | Engine start |
|---|---|---|
| `UC_PC`, `UC_PC_RME` | S32 | alt N; alt reselect only on a rate-band change |
| `UC_WIN_RME` | S32 | alt 0, then alt N, on every start |

The driver keys the wire sample format to the transport: the `INT`
transport (every PC product) carries S32, the Windows reference
pairing, and the `ISO` transport (AP mode) carries float32, the macOS
reference pairing.  The host imposes the format on the device through the
channel-init value (§2.2); the device powers up in a default that the init
overrides.  The device accepts either format when the init value matches;
a mismatch distorts.  The Windows host writes S32 in PC mode
with a 60-slot init block (§2.3).

On `UC_WIN_RME` the output latch clears only on the alt 0 → alt N reselect.
Every UC engine start follows the previous engine stop by at least
`FF_RESTART_SETTLE_MS` (250 ms); an immediate restart leaves `UC_WIN_RME`
silent in both directions.

The UC uses EP0 vendor requests for control. Two additional endpoints carry
live information:

| Endpoint | Direction | Contents |
|---|---|---|
| `0x8b` | `INT` IN on PC, bulk IN on interface 4 for AP | Front-panel encoder events and status-ticker frames |
| `0x85` | bulk IN | 324-byte hardware Peak/RMS meter pages |

Mixer state is write-only.  The host model is the authoritative copy and is
written to the device on connect and on each change.

### 1.2 Interface map

Interface 0 is the audio interface in both device modes.  The mode changes the
endpoint type on interface 0: `INT` in PC mode, `ISO` in AP mode.  The other
interface numbers are the same in both modes where the mode provides them.

| Interface | Purpose | PC mode endpoints | AP mode endpoints |
|---|---|---|---|
| 0 | audio | `0x01` OUT, `0x82` IN, `0x03` OUT, `0x84` IN | `0x01` OUT, `0x82` IN |
| 1 | meter | `0x85` IN bulk | `0x85` IN bulk |
| 2 | MIDI | `0x07` OUT, `0x86` IN bulk | `0x07` OUT, `0x86` IN bulk |
| 3 | firmware programming | `0x88` IN, `0x09` OUT bulk | `0x88` IN, `0x09` OUT bulk |
| 4 | page stream (PC), status (AP) | `0x8a` IN bulk | `0x8b` IN bulk |
| 5 | status | `0x8b` IN `INT` | absent in AP mode |

AP mode has no interface 5.  Its status endpoint is interface 4.

### 1.3 PC mode interface map

The PC mode enumerates as one vendor-specific configuration with six
interfaces.

| Property | Value |
|---|---|
| Device class | vendor-specific |
| Interface class | vendor-specific, class `0xff`, subclass `0`, protocol `0` |
| Configurations | 1 |
| Configuration descriptor | 251 bytes |
| Interfaces | 6 |
| EP0 maximum packet | 64 bytes |
| Power | self-powered, 100 mA |

The interface map is:

| Interface | Alt | Purpose | Endpoints |
|---|---|---|---|
| 0 | 0 | idle | `0x01` OUT `INT`, 64; `0x82` IN `INT`, 64; `0x03` OUT bulk, 512; `0x84` IN bulk, 512 |
| 0 | 1 | 1x audio | `0x01` OUT `INT`, 576; `0x82` IN `INT`, 576; `0x03` OUT bulk, 512; `0x84` IN bulk, 512 |
| 0 | 2 | 2x audio | `0x01` OUT `INT`, 896; `0x82` IN `INT`, 896; `0x03` OUT bulk, 512; `0x84` IN bulk, 512 |
| 0 | 3 | 4x audio | `0x01` OUT `INT`, 768; `0x82` IN `INT`, 768; `0x03` OUT `INT`, 768; `0x84` IN `INT`, 768 |
| 1 | 0 | meter | `0x85` IN bulk, 512 |
| 2 | 0 | MIDI | `0x86` IN bulk, 512; `0x07` OUT bulk, 512 |
| 3 | 0 | firmware programming | `0x88` IN bulk, 512; `0x09` OUT bulk, 512 |
| 4 | 0 | page stream | `0x8a` IN bulk, 512 |
| 5 | 0 | status | `0x8b` IN `INT`, 4 |

The captured configuration descriptor is 251 bytes with six interfaces and
self-powered 100 mA.  It matches the table: interface 0 has alt settings 0–3,
interfaces 1–5 each have alt setting 0, and every endpoint type and maximum
packet size is the value in the table.

### 1.4 AP mode interface map

The AP mode uses the `ISO` transport on interface 0 and the same meter
interface.  It uses playback endpoint 0 and capture endpoint 0 at every rate
class.  These rows are the mapping the driver uses.

| Interface | Alt | Purpose | Endpoints |
|---|---|---|---|
| 0 | 1 | 1x audio | `0x01` OUT `ISO`; `0x82` IN `ISO` |
| 0 | 2 | 2x audio | `0x01` OUT `ISO`; `0x82` IN `ISO` |
| 0 | 3 | 4x audio | `0x01` OUT `ISO`; `0x82` IN `ISO` |
| 1 | 0 | meter | `0x85` IN bulk |
| 2 | 0 | MIDI | `0x86` IN bulk; `0x07` OUT bulk |
| 4 | 0 | status | `0x8b` IN bulk |

AP mode enumerates five interfaces (0–4) against PC mode's six.  The
MIDI interface is interface 2, Audio class, MIDIStreaming
subclass, with the same endpoint addresses as PC mode.  The driver
exposes no MIDI on AP.  RME documents the AP mode MIDI ports as class
compliant.

## 2. EP0 request map

Every control request is a vendor request on EP0.  The device mode does not
change the request set.

| Direction | `bmRequestType` | Data stage |
|---|---|---|
| Host to device | `0x40` | none |
| Device to host | `0xC0` | 2 or 4 bytes |

| Request | Direction | Function |
|---|---|---|
| `0x10` | OUT/IN | Options word, clock source, rate family and rate commit |
| `0x11` | IN | State word: clock source and rate index (§9.1) |
| `0x12` | OUT | Mixer crosspoints, gain/phase values and output masters |
| `0x13` | OUT | Global mute |
| `0x14` | OUT | Global unmute |
| `0x15` | OUT | Loopback bank |
| `0x16` | OUT | Channel initialization |
| `0x17` | IN/OUT | Reference levels, 48 V, PAD, Inst |
| `0x18` | OUT | Input phase |
| `0x19` | IN | Fluctuating status word, low byte `0x04` (§9.1) |
| `0x1a` | OUT | Input gain and output-channel level |
| `0x1b` | OUT | Rate-generator/pitch coefficients |
| `0x1c` | IN | Hardware revision and firmware revision |
| `0x1d` | OUT | Stream-open word |
| `0x20` | OUT | Global enable |

The host reads `0x10`, `0x11`, `0x1c` and `0x17` as data.  The other three
carry four bytes.  The `0x17` data stage length is open (§11.10 item 9).
Every other request the host sends carries no data stage.

### 2.1 Firmware identification

Request `0x1c` returns four bytes:

| Byte | Contents |
|---|---|
| 0 | Hardware revision |
| 1 | Constant, `0x01` |
| 2 | Firmware revision |
| 3 | Constant, `0x00` |

| Hardware revision | Current firmware revision |
|---|---|
| 3 | 127 |
| 6 | 138 |

RME's Flash Update Tool reads this word to choose a firmware image.  The
running firmware reports its own revision, so the unit does not change
device mode to be identified.

### 2.2 Channel initialization

Request `0x16` initializes one channel slot.  The `wValue` is the channel
sample format:

| `wValue` | Sample format |
|---|---|
| `0x0000` | S32 |
| `0x0001` | float32 |

The value must equal the wire sample format (§1.1).  A mismatch passes only
the sample sign bit and distorts the audio.  The driver derives the value
from the resolved wire format, so the two always agree.

The slot ranges depend on the host:

| Host | Slots | `wValue` |
|---|---|---|
| Linux (this driver), PC mode | `0..17` and `32..49` (36) | `0x0000` (S32) |
| Linux (this driver), AP mode | `0..17` and `32..49` (36) | `0x0001` (float32) |
| macOS, AP mode | `0..17` and `32..49` (36) | `0x0001` (float32) |
| Windows | `0..29` and `32..61` (60) | `0x0000` (S32) |

The slot count does not affect the format pairing; both ranges play clean
when the value matches the wire format.

### 2.3 Probe and stream open

The shipped probe sequence, used by both UC modes on Linux, is:

| Order | Request | Value |
|---|---|---|
| 1 | `0x16` | `0x0000` (PC) or `0x0001` (AP), slots `0..17` and `32..49` |
| 2 | `0x10` | `0x0800 / 0xb800` |
| 3 | `0x20` | `0x0001 / 0x0000` |

The Windows-host PC probe sequence (reference) is:

| Order | Request | Value |
|---|---|---|
| 1 | `0x16` | `0x0000`, slots `0..29` and `32..61` |
| 2 | `0x1b` | the four DDS words (§9) |
| 3 | `0x10` | the masked settings group: `0x0000/0x3000` ×2, `0x0800/0x0800`, `0x0000/0x0800`, `0x2000/0x3000`, `0x0000/0x3000`, `0x0800/0x0800` ×5 |

The Windows PC block has no `0x20` and no `0x0800/0xb800`.  The settings
group carries a ~120 ms gap between its fifth and sixth writes.  The
initial stream opens directly after the probe sequence; the engine start
commits the rate (§9).

A rate change closes the stream with
`0x13 0x000f/0xc000`, writes a DDS divisor word, the new `0x10` rate family
and the `0x10 / 1487` options commit (§9), waits 200 ms, then opens with:

| Request | Value / index |
|---|---|
| `0x10` | `0x0000 / 0x8000` |
| `0x1d` | `0x0000 / 0x0000` |
| `0x14` | `0x000f / 0xc000` |

The WDM stream open in PC mode adds `0x10 0x8000/0x8000`, `0x1d`
and `0x14`.  No nonzero `0x16` restore follows the channel init; the wire
format paired with the matching init value is the complete configuration.

## 3. Matrix and channel words

A mixer cell is addressed by:

```text
wIndex = block * 36 + source
source = 0..17   hardware inputs
source = 18..35  software playback channels
block  = 0..17   hardware output blocks
```

A matrix write packs `wValue = level >> 2` and
`wIndex` bits 14:15 = `level & 3`, for cells and masters alike.
The effective level is the 12-bit `wValue`; `0x2000` is 0 dB.
Bits 14:15 carry the level's low two bits.  There is no
submix-bank selection in these writes.

For a stereo pair, source `N` writes the left cell in block `2p` and source
`N + 1` writes the right cell in block `2p + 1`; `p` is the output pair.

The output masters use `wIndex = 992 + block`.  The block order is the
reference mixer's display order: AN1/2 is `0`, and Phones 7/8 is `6`.

Input phase uses request `0x18`:

| State | `wValue` | `wIndex` |
|---|---:|---|
| Normal | `0x0156` | `0x4000 + code` |
| Inverted | `0xfea9` | `0xc000 + code` |

The low code is `0x00` for input 1 and `0x24 + (input - 1)` for inputs 2–4,
giving `0x25` for input 2 and `0x27` for input 4.  The value is a signed
coefficient; phase is not a `0x17` bit on the UC.

Hardware-output phase is carried in the `0x12` cells, not in `0x18`.  An
inverted cell writes the bitwise complement of the normal `wValue`; the
`wIndex` address is unchanged.  Toggling output phase rewrites every cell
routed to that output block.  For example, normal `0x16a0` becomes inverted
`0xe95f`, and normal `0x3fd9` becomes inverted `0xc026`.

### Factory channel names

The UC shares the factory name tables with the Fireface UCX.
The input names in mono order are Mic 1, Mic 2, AN 3, AN 4, AN 5, AN 6,
AN 7, AN 8, SPDIF L, SPDIF R, AS 1, AS 2, ADAT 3, ADAT 4, ADAT 5, ADAT 6,
ADAT 7 and ADAT 8.
The output names in mono order are AN 1, AN 2, AN 3, AN 4, AN 5, AN 6,
PH 7, PH 8, SPDIF L, SPDIF R, AS 1, AS 2, ADAT 3, ADAT 4, ADAT 5, ADAT 6,
ADAT 7 and ADAT 8.

## 4. Output level and balance

Hardware output level uses request `0x1a` with the 1 dB code:

```text
code = 6 - dB
0 = +6 dB, 6 = 0 dB, 63 = -57 dB, 64 = -58 dB
```

Code 64 is the lowest output step.  The output level has no separate mute
state; the host fader interprets code 64 as −inf.

Output channel indices are:

| Output pair | Channels |
|---|---|
| Phones 7/8 | 10, 11 |
| AN1/2 | 4, 5 |
| AN3/4 | 6, 7 |
| AN5/6 | 8, 9 |
| SPDIF | 12, 13 |
| ADAT 1/2 … 7/8 | 14 … 21 |

The `0x12` master for block `n` is `992 + n`.

An output pair carries balance as two distinct channel levels.  The linked
fader is the pair level: moving it applies one common dB offset to both
channels.  The two channel levels are the persistent state; the balance
position follows from their difference.

An unlinked front-panel change moves one channel level.  The two levels are
the balance; the device sends no separate balance value.  A linked change
sets both levels to the same value, so the derived balance returns to centre.

A balance change writes:

- the two `0x1a` output codes, and
- the corresponding left/right `0x12` output masters, one write per side.

The mixer represents input and playback pan/balance with the two source
levels for the selected output pair.

### 4.1 Front-panel operation

The front panel has one rotary encoder with a push action.  There are no other
buttons.  All selection and value changes use this encoder.

The encoder has two modes.  A short push changes the mode.  A green LED shows
the active mode.

| Mode | Rotate | Push |
|---|---|---|
| CHANNEL | select the display entry | change to LEVEL |
| LEVEL | change the selected value | change to CHANNEL |

A long press (more than one second) on an output entry toggles the link state
of that output pair.  The display shows the new state (`on` or `off`) for one
second, then returns to the entry.  After a long press that unlinks a pair,
the entry is the left channel.  Rotating right then selects the right channel.

The device stores the front-panel link state per output pair.  It is
device-local and separate from the mixer's output-pair link.  The mixer does
not control it.  It has no separate frame or code.  A later value change
reports the applied value and the link state in byte 2 bit 7.

The front panel exposes four mono input channels.  `i1` and `i2` are the
microphone inputs 1 and 2.  `i3` and `i4` are the instrument inputs 3 and
4, with their own gain preamp and PAD/INST switches.  Each input has its own gain and its own display entry.  They are four
distinct mono inputs, not a stereo pair, so the front panel has one entry per
input and no left/right pair entry.  A long press on them has no effect.  A
linked input pair in the mixer is host state; it does not change the unit's
input events.

`i1` and `i2` change in 1 dB steps.  `i3` and `i4` change in 0.5 dB steps.

### 4.2 Front-panel display

The display has two characters and a dot position to the right.  It shows
one entry at a time.

In CHANNEL mode the encoder cycles through these entries:

| Display | Entry | Value | Range | Step |
|---|---|---|---|---|
| `i1`, `i2` | inputs 1–2 | input gain | 0 dB, then 10–65 dB | 1 dB |
| `i3`, `i4` | inputs 3–4 | input gain | 0–18 dB | 0.5 dB |
| `L1`–`L6` | line outputs 1–6 | output level | +6 … −58 dB; the lowest step is −inf on the host fader | 1 dB |
| `PH` | phones left | output level | +6 … −58 dB; the lowest step is −inf on the host fader | 1 dB |
| `PH.` | phones right, unlinked | output level | +6 … −58 dB; the lowest step is −inf on the host fader | 1 dB |
| `SP` | SPDIF left | output level | +6 … −58 dB; the lowest step is −inf on the host fader | 1 dB |
| `SP.` | SPDIF right, unlinked | output level | +6 … −58 dB; the lowest step is −inf on the host fader | 1 dB |
| `A1`–`A8` | ADAT outputs 1–8 | output level | +6 … −58 dB; the lowest step is −inf on the host fader | 1 dB |

For an output pair, the display and the level change depend on the front-panel
link state:

| Front-panel state | Display | Event channel | Level change |
|---|---|---|---|
| Linked | left entry only | left, even | applies to both channels |
| Unlinked | left and right entries | left even, right odd | applies to the selected channel |

The dot is used only for the two-character names `PH` and `SP`: `PH.` and
`SP.` are their right channels.  The line and ADAT entries use the channel
number: `L1`/`L2`, `L3`/`L4`, `L5`/`L6`, and `A1`/`A2` through `A7`/`A8`.
A value dot appears after the value and marks a half-dB step for `i3` and
`i4`; for example `11.` is 11.5 dB.

The output entries and their event channels:

| Linked display | Unlinked display | Output pair | Left channel | Right channel |
|---|---|---|---|---|
| `L1` | `L1`, `L2` | AN1/2 | 4 | 5 |
| `L3` | `L3`, `L4` | AN3/4 | 6 | 7 |
| `L5` | `L5`, `L6` | AN5/6 | 8 | 9 |
| `PH` | `PH`, `PH.` | Phones 7/8 | 10 | 11 |
| `SP` | `SP`, `SP.` | SPDIF | 12 | 13 |
| `A1` | `A1`, `A2` | ADAT 1/2 | 14 | 15 |
| `A3` | `A3`, `A4` | ADAT 3/4 | 16 | 17 |
| `A5` | `A5`, `A6` | ADAT 5/6 | 18 | 19 |
| `A7` | `A7`, `A8` | ADAT 7/8 | 20 | 21 |

The linked display shows the left channel of each pair.  The unlinked display
shows both channels.  The right channel is the second number (`L2`, `A2`) or,
for the two-character names, the dotted form (`PH.`, `SP.`).

Input 1/2 gain is analog; input 3/4 gain is digital.  Output level is digital
in the mixer.

### 4.3 Front-panel events

A `0x8b` status frame is four bytes:

| Bytes | Meaning |
|---|---|
| 2, bits 0–6 | value code |
| 2, bit 7 | link-state bit: set when the value applies to both channels |
| 3, bits 0–4 | encoder channel `0..21` |
| 3, bit 7 | not part of the channel; ignore |

Byte 3 bit 7 is not part of the channel.  It is set on some captured frames
and clear on others; ignore it and decode the channel from bits 0–4.  A
status-ticker frame uses channel `31` and carries no encoder value; it is
ignored.

The value code depends on the entry:

| Entry | Value code | Range |
|---|---|---|
| `i1`, `i2` | gain in dB | 0 dB, then 10–65 |
| `i3`, `i4` | gain in half-dB units | 0–36; 2 is 1 dB |
| Output entries | `6 − dB` | 0–64; 0 is +6 dB, 63 is −57 dB, 64 is −58 dB (host −inf) |

For `i3` and `i4`, an odd code is a half-dB step.  The display shows the dot
after the value for that step.  The UC uses fixed 1 dB steps for `i1` and
`i2`, and fixed 0.5 dB steps for `i3` and `i4`.  The step has no separate
code; the value code uses the step's unit.

For an output pair, the value code describes the level only.  It uses the
same formula in both link states; the link state changes the reported channel
and bit 7.

Input events use channels `0..3`; each event changes one input.  The four
inputs are mono channels, so an input event has byte 2 bit 7 clear.

Output events use channels `4..21`.  The even channel is the left side and the
odd channel is the right side.  For output events, byte 2 bit 7 is the
link-state bit of the value frame.  It is set when the device applied the
value to both channels and clear when it applied the value to one channel.  A
value frame with bit 7 clear changes only the reported channel.  A value frame
with bit 7 set changes both channels of the pair.  The output forms are:

| Front-panel state | Channel | Byte 2 bit 7 | Byte 2 bits 0–6 |
|---|---|---|---|
| Linked | left, even | 1 | `6 − dB` |
| Unlinked left | left, even | 0 | `6 − dB` |
| Unlinked right | right, odd | 0 | `6 − dB` |

A front-panel-linked pair has no right-channel event; the left event applies
to both channels.  The bit belongs to the value frame; it is not a link-state
code.  The host applies a value frame from its channel and bit 7 and does not
need a stored device link state.  The long press emits no frame; the next
value frame carries the applied form.

The front panel has gain for inputs 1–4 only; inputs 5–18 produce no gain
events.

Captured examples:

| Frame | Meaning |
|---|---|
| `9f b2 15 80` | `i1`, 21 dB, mono |
| `00 00 9a 0a` | Phones left, −20 dB, stereo pair; byte 3 bit 7 clear |
| `62 e3 2b 8b` | Phones right, −37 dB, mono; byte 3 bit 7 set |

The Phones examples show that byte 3 bit 7 is not a link marker: it differs
while the value and channel decode is unchanged.  The AP mode reports the same
four-byte frames on interface 4, bulk IN endpoint `0x8b`.  The frame layout
and channel numbers are unchanged.

## 5. Routing controls

Loopback uses request `0x15`.  An index in `0..29` addresses one output
channel in matrix display order; value `1` feeds that output into the
same-numbered input channel.  The unit ignores a single-index update:
every change writes the complete 30-entry bank, with `0` for every disabled
index.  AN5/6 therefore writes indices `4` and `5`.  The loopback bank is
live and changes the running stream.

The matrix applies live.  A `0x12` cell write takes effect on the running
engine, so a route made while audio plays is audible immediately and a scene
applied while the engine runs takes effect at once.  The complete matrix —
36 sources × 18 blocks plus 18 masters — is written on connect, because a
fresh device holds no scene.  Loopback is live as well.

Input gain uses `0x1a` with 1 dB steps for inputs 1/2 and 0.5 dB steps
(codes 0–36) for inputs 3/4. `wIndex` 0..3 selects the preamp for input
1..4. Whether one gain change rewrites all four preamp words is open.
The implemented path writes the one changed preamp word.

The range law for this product sets the maximum to 65 dB
on inputs 1 and 2.
The range law sets the maximum to 18 dB on inputs 3 and 4.
The range-law step is 1.0 dB by default.
The range-law step is 0.5 dB when the maximum is below 30 dB.
The product-3 flush branch truncates the cell value to an integer
code on inputs 1 and 2.
The product-3 flush branch doubles the cell value on inputs 3 and 4
before truncating to an integer code.
One code is therefore 1 dB on inputs 1 and 2.
One code is 0.5 dB on inputs 3 and 4.
The Fireface UC manual states the same steps.
The manual range is 10 to 65 dB in 1 dB steps plus a 0 dB setting on
inputs 1 and 2.
The manual range is 0 to 18 dB in 0.5 dB steps on inputs 3 and 4.

## 6. Switches and references

Request `0x17` is a 16-bit register:

| Bits | Function |
|---|---|
| 0, 1 | 48 V on inputs 1, 2 |
| 2, 3 | PAD on inputs 4, 3 |
| 4, 5 | Inst on inputs 4, 3 |
| 6–7 | Line output reference |
| 8–9 | Line input reference |
| 10–11 | Phones reference |
| 12, 13 | Stored boolean device settings (semantics open) |
| 14, 15 | Stored bits (semantics open) |

Switch writes use mask `0xf03f`.  Reference writes use mask `0x0fc0`.
The word is composed in full from host model state and written
under the mask, with no preceding register read on the Windows
path.  The device-side mask preserves the fields outside the mask.

The read form is request `0x17` IN with a four-byte data stage; the
register is the low 16 bits. Bits 0–13 are retained across a USB
reset and a cold power cycle (verified on firmware 127). Bit 14
reads 1 at power-on. Hosts preserve bits 12–15 read-modify-write and
do not interpret them.

Reference codes:

| Field | Bits | Codes |
|---|---|---|
| Line output | 6–7 | `1` −10 dBV, `2` Hi Gain, `3` +4 dBu |
| Line input | 8–9 | `0` Lo Gain, `1` +4 dBu, `3` −10 dBV |
| Phones | 10–11 | `1` Hi Gain, `2` −10 dBV, `3` +4 dBu |

The base value preserved outside the two masks is open.  `SPDIF In TMS` is a host-side
option on the UC and does not change this register.

## 7. Firmware programming channel

Interface 3 carries the firmware programming channel.  RME's Flash Update Tool
is its only user.  The driver and the host application do not claim the interface.

The channel moves one 256-byte page per transfer.  A page is read and written
as a whole.

| Operation | Endpoint | Transfer |
|---|---|---|
| Read command | `0x88` OUT | zero-length write |
| Page read | `0x88` IN | 256 bytes |
| Page write | `0x09` OUT | 256 bytes |

Between sessions the interface presents a staging record: eight opaque bytes,
the serial number as eight ASCII digits, then `0xff` fill.  The staging record
is volatile and returns after a power cycle.  It is not the device identity.

The update runs while the audio engine is running.  The unit does not
re-enumerate and does not change device mode.

| Phase | Traffic |
|---|---|
| Identify | EP0 `0x1c` returns the hardware revision and the firmware revision |
| Read | pages read on `0x88`, each preceded by a zero-length write |
| Erase | erased pages read on `0x88` |
| Upload | pages written on `0x09` |
| Verify | pages read on `0x88` |

The upload content is the firmware image carried by the tool.  The unit
programs the image for its hardware revision (§2.1).

## 8. Page stream

Interface 4 carries one bulk IN endpoint, `0x8a`.  It returns 256 bytes per
transfer and never NAKs.  The stream runs whether or not the host reads it.

| Offset | Contents |
|---|---|
| 0–127 | constant `0x80` |
| 128–255 | 32 four-byte slots carrying one value; the slots differ only in bit 6 of the first byte |

The value advances with the audio clock.  In one recording 3000 pages arrived
in 135.4 ms while the 16-bit field advanced about two counts per page, which is
the sample rate.

The field meanings are unknown.  Neither the driver, the reference
application nor the Flash Update Tool reads the endpoint.

## 9. Sample rate and clock

The host stream owns the UC sample rate.  The host restores its remembered
engine rate at startup and on reconnect; `Auto` releases the override and
follows the device/graph rate.

The rate sequence writes the DDS divisor word (`0x1b`, wValue =
high16(p1), wIndex = (p1 & 0xff00) | family, p1 = 0x5f5e10000000 / rate
shifted left 1 above 57000 Hz and left 2 above 114000 Hz), then the
family word. Both transport forms write these two words on every engine
start: a fresh start, a same-rate repeat, a rate change, a resume and a
recovery. The AP mode `ISO` form does not write the options word; the PC mode `INT`
form follows the family word with the options commit. Rate selection uses
`0x10`, `wIndex 48`, value `family << 4`. The nine supported rates, their
write words and their state-word readback:

| Rate | Family | Band | Family word | DDS `0x1b` wValue / wIndex | State-word index (§9.1) |
|---|---|---|---|---|---|
| 32 000 | 0 | 1x | `0x0000` | `0xc350` / `0x0000` | 0 |
| 44 100 | 1 | 1x | `0x0010` | `0x8db9` / `0x2d01` | 1 |
| 48 000 | 2 | 1x | `0x0020` | `0x8235` / `0x5502` | 2 |
| 64 000 | 0 | 2x | `0x0000` | `0xc350` / `0x0000` | 4 |
| 88 200 | 1 | 2x | `0x0010` | `0x8db9` / `0x2d01` | 5 |
| 96 000 | 2 | 2x | `0x0020` | `0x8235` / `0x5502` | 6 |
| 128 000 | 0 | 4x | `0x0000` | `0xc350` / `0x0000` | 8 |
| 176 400 | 1 | 4x | `0x0010` | `0x8db9` / `0x2d01` | 9 |
| 192 000 | 2 | 4x | `0x0020` | `0x8235` / `0x5502` | 10 |

Family: 0 = 32/64/128 kHz, 1 = 44.1/88.2/176.4 kHz, 2 = 48/96/192 kHz.
Band is the streaming multiplier (1x/2x/4x), selected by the alternate
setting. The DDS divisor word depends only on the family; the 1x words
are the capture-verified 0% pitch words below.

The word selects the 32 kHz, 44.1 kHz or 48 kHz family; the stream multiplier
follows the active stream.  The PC mode `INT` form follows a family write
with the options commit (`0x10 / wIndex 1487`); the AP mode `ISO` form does not
write the options word.  Verified across all nine rates on the UC
(firmware 127), PC mode `INT` transport and AP mode `ISO` transport: the device clock
follows the rate sequence, and the state-word index matches the running
rate (§9.1).

The options word at `wIndex 1487` carries clock source (bits 1–3),
word-clock single-speed (bit 6), SPDIF professional (bit 7) and optical
output format (bit 10; set for SPDIF, clear for ADAT).
The UC has two main-board revisions.
The earlier board (Hw Rev 3, Fireface 400 board, firmware 127) terminates
word clock with a rear mechanical push switch.
The switch activates the internal 75 ohm termination.
The yellow LED beside the switch lights when termination is active.
On that board options-word bit 0 is inert: it writes and reads back as
written, and it neither drives the termination LED nor mirrors the switch.
The later board (Hw Rev 6, UCX board, firmware 138) implements word clock
termination in software at bit 0.
Firmware 128 to 137 is unmeasured.
The host treats firmware below 138 as the earlier revision and reports no
software termination control there.
All bits clear is Internal clock, termination off on Hw Rev 6, SPDIF
Consumer and optical ADAT.
`SPDIF In TMS` is host-side and has no bit in this word.

The macOS settings app writes an alias form.  Its `wIndex` is `0x46cf` on
the UC and `0x47cf` on the UCX.  The alias encodes internal clock as 1,
always sets bits 9 and 14, and otherwise carries the same option bits.
On the UCX the alias puts word-clock termination at bit 3 and the
record-dry bit at bit 8 (the inverse of the app's BypassDSP field).  On
the UC2 firmware at or above 0x85 the alias puts termination at bit 0.
Bits 9 and 14 have no known meaning.

The Windows form (firmware 138) writes the whole
options word with `wIndex 1487` for every settings change, and again 30–45 ms
after every rate-family write.  `0x10` is never read in this form.
The settings-path form (internal types 0 and 10) sends register
`0x10` with `wIndex 0x5cf` and encodes Internal as field value 1;
SPDIF coaxial 2, Optical 4, Word 6 and LTC 8 fill bits 0–3.
Full law: [FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5.
Firmware 138 is at or above `0x85`.
The measured writes below are on UC2 firmware.
Measured writes, one setting changed at a time:

| Change | Other settings | Options commit |
|---|---|---|
| SPDIF Consumer to Professional | defaults | `0x0080 / 1487` |
| Word In Termination on | SPDIF Professional | `0x0081 / 1487` |
| Single Speed on | SPDIF Professional | `0x00c0 / 1487` |
| optical output ADAT to SPDIF | SPDIF Professional | `0x0480 / 1487` |
| clock source Internal to SPDIF coaxial | SPDIF Professional, optical SPDIF | `0x0482 / 1487` |
| every setting back to its default | | `0x0000 / 1487` |

A rate change to 44.1 kHz with SPDIF Professional and optical output SPDIF
writes `0x0010 / 0x0030`, then `0x0480 / 1487`, and `0x11` then reports the
44.1 kHz family (`0x01f0ff00`).  Bit 0 is not needed for the commit to
apply.

The options commit writes back the options word
the device holds.  `0x10` is read as four bytes, little-endian.
The bits under `0x05cf` are kept and written with `wIndex 1487`.  The
commit applies the rate family and leaves clock source and output formats
as the mixer set them.  The AP mode `ISO` form does not read or write the options
word; the PC mode `INT` form reads and rewrites it.

The read form returns the bits under `0x05cf` as last written.  The
clock-source bits report the selected source, not the locked one.  Bits
4–5 carry the active rate family, as in the `wIndex 48` word.  The other
bits of the read form are unknown.  Verified on firmware 138, PC
device mode, at 44.1, 48 and 96 kHz, with no signal at the digital inputs.

With clock source SPDIF and no signal at that input, the unit streams at
the host rate.  Verified at 44.1 and 48 kHz on firmware 138.

Pitch/varispeed uses request `0x1b` with four DDS words.  Each DDS word is
split as `wValue` = bits 31..16 and the `wIndex` high byte = bits 15..8; the
`wIndex` low byte is the fixed channel/family `0..3`.  At 0% pitch the 32 kHz,
44.1 kHz and 48 kHz words are:

| Base | `wValue` / `wIndex` |
|---|---|
| 32 kHz | `0xc350` / `0x0000` |
| 44.1 kHz | `0x8db9` / `0x2d01` |
| 48 kHz | `0x8235` / `0x5502` |

Pitch scales the DDS value as `base / (1 + pitch / 100)`.  A pitch change
writes all four words; it sends no rate-family word and no `0x10` commit.  The
fourth word tracks the 48 kHz-family clock at 25/24 and has a fixed low byte
`3`; its clock role is not part of the rate selection.

A host rate change closes the current session with
`0x13 / wValue 0x000F / wIndex 0xC000`, writes the new rate word when the
family changes, waits 200 ms, then opens the new session.  The UC keeps its
rate family across a USB reconnect.  A USB reset restores the 1× multiplier.

### 9.1 State word and rate readback

| Term | Address/shape | Definition |
|---|---|---|
| state word | request `0x11` IN, 4 bytes | the device's clock-source and rate state |
| rate index | state word bits 24–31 on internal clock | index into the rate table below |

The state word layout (rate decode, cross-checked on the unit):

| Bits | Field | Encoding |
|---|---|---|
| 8 | optical mode flag | ADAT vs SPDIF in the optical-clock path |
| 9–11 | clock source | 1 = SPDIF coax, 2 = optical, 3 = word clock, 7 = internal |
| 12–15 | rate index, SPDIF coax clock | rate table |
| 16–19 | rate index, optical clock | rate table; bit 8 selects the field |
| 20–23 | rate index, word clock | rate table |
| 24–25 | base-rate family, internal clock | 0 = 32 kHz, 1 = 44.1 kHz, 2/3 = 48 kHz |
| 26 | 2x band, internal clock | set at 2x |
| 27 | 4x band, internal clock | set at 4x |

On internal clock the top byte is the rate index: `family | (band << 2)`.
The host reads this byte as the device rate. The options word bit 6 (single
speed) forces the internal-style decode on word clock.

The rate index table:

| Index | Rate |
|---|---|
| 0 | 32 000 |
| 1 | 44 100 |
| 2, 3 | 48 000 |
| 4 | 64 000 |
| 5 | 88 200 |
| 6, 7 | 96 000 |
| 8 | 128 000 |
| 9 | 176 400 |
| 10, 11 | 192 000 |

Verified on the UC (firmware 127), PC mode `INT` transport and AP mode `ISO` transport,
all nine rates, internal clock: the top-byte index matches the running
rate, including while the host is still reconfiguring the stream. The
reference decode agrees at 192 kHz: clock bits 9–11 = 7 (internal), family
bits 24–25 = 2 (48 kHz), band bit 27 set (4x).

Request `0x19` returns a fluctuating status word on both UC modes
(low byte `0x04`, upper bytes change every read). The rate readback is the
state word. Bits 0–1 of `0x19` never assert: 80 303 reads at about 50 µs
through two full AP rate switches, and the PC nine-rate sweep.

Open items:

1. External-clock rate decode. The per-source index fields need a physical
   clock source at each digital input; deferred.
2. State word bit 0 pulses low for about 0.5 ms exactly at the rate-index
   change. Bit 4 drops for about 190 ms, 0.5–0.7 s after the switch. The
   timing matches the engine restart; the meaning is unknown.
3. The UC session-readiness condition. The reference readiness poll
   (`0x19` bits 0–1) passes instantly on the UC, so the condition that
   ends the capture-derived session gaps is unknown. The driver TODO
   (DRIVER-DESIGN §7) owns the replacement.
4. Mac UC state-word fields. The macOS settings decode reads rate fields
   at bits 12–23, clamped to 12, and maps clock source from bits 9–11.
   Its relation to the top-byte internal-clock index above is open.
5. UC2 firmware threshold. The settings-app alias places termination at
   bit 0 on UC2 firmware at or above `0x85`.
   The measured boundary is firmware 138 (Hw Rev 6); firmware 128 to 137
   is unmeasured on hardware.
   product `0x24` is a separate device identity on the
   UsbH19 descriptor protocol
   ([`FIREFFACE-UC-II-PROTOCOL-SPEC.md`](FIREFFACE-UC-II-PROTOCOL-SPEC.md)).
   It is not the UC2 revision, whose unit speaks the options-word
   protocol of this section.

## 10. Host-side mixer operations

Trim Gains is an editing mode over a channel's send levels.  A fader move in
trim mode writes the channel's `0x12` send cells directly; the send levels
are the persistent state.

Width and MS Proc are host-computed matrix operations.  The host writes the
resulting cross-feed coefficients as `0x12` cells.  The shared law is the
linear width crossfade and the mid/side encoder in
`FIREFFACE-UCX-PROTOCOL-SPEC.md` §6.2.

Talkback is a host-side operation.  The UC control stream carries the normal
matrix and output state produced by the host mixer.

### Control Room monitor actions

| Term | Address or shape | Definition |
|---|---|---|
| Main pair | Host assignment | Output pair assigned as Main Out. |
| Speaker B pair | Host assignment | Output pair assigned as Speaker B. |
| Active monitor pair | Host state | Main pair while Speaker B is off; Speaker B pair while it is on. |
| Speaker B link | Host setting | Makes the Speaker B pair follow Main fader, Dim and Recall. |
| Monitor matrix pair | `0x12` blocks `2p`, `2p+1` | The two matrix blocks for output pair `p`. |
| Output-level pair | `0x1a` encoder channels | The two output levels for output pair `p`. |

The assignment words and the link setting are host-side.  They produce no
EP0 write.

The monitor actions write these addresses:

| Action | Write |
|---|---|
| Dim | `0x1a` Main output-level pair; Speaker B pair only while linked |
| Recall | `0x1a` Main output-level pair; Speaker B pair only while linked |
| Speaker B | `0x1a` Main and Speaker B output-level pairs; mute the inactive pair |
| Mono | `0x12` sends into the active monitor matrix pair, each side attenuated by 6 dB before summing |
| External Input | `0x12` Main matrix pair; clear the pair, then copy the selected input pair |
| Talkback | `0x12` receiver matrix pairs and Main for Listenback |
| Cue | `0x12` target matrix pair |

Dim saves and restores the exact output levels.  Recall writes a new Main
output level.  Speaker B saves the inactive pair's level and restores it when
that pair is selected.  Mono, External Input, Talkback and Cue save and
restore the exact matrix cells.

The implemented model was verified against the saved Windows captures for
Dim, Recall, Speaker B with an assigned pair, External Input, Talkback,
Listenback, Main Mono and Cue.  The internal loopback measured the Dim and
Recall level changes.  Audio loopback verification of linked Speaker B and
Mono on Speaker B remains open.

## 11. Device model and USB transport

This section defines the device model and the USB transport that the earlier
sections use.

### 11.1 State ownership

The device group is read from the unit at connect: 48 V, PAD, Inst and
reference levels from `0x17` (§6), clock source and optical format from
`0x10` (§9). Input gain has no readback; it arrives as front-panel
events (§4.3).

The mixer group is written from the host scene: matrix, pans, faders,
mutes, loopback, output levels and output balance.  The kernel probe writes
the `0x16` channel slots for the device mode and the accompanying words
from §2.3.  The host scene apply then writes 30 loopback entries, one `0x17`
switch reset, four `0x1a` preamps, 18 `0x1a` output levels and 666 `0x12`
matrix/master words.  Whether the reference scene apply writes that
device group is open.  The implemented apply preserves the device group
from live reads and pushes loopback, output levels and matrix only.

Front-panel gain and output-level changes arrive on `0x8b` and update the
live model.  Byte 3 bit 7 is present on captured output frames and does not
suppress the channel.  Byte 2 bit 7 reports whether the value applied to both
channels of a pair; the link state itself is device-local.  The host scene
remains the source for the next connect.

### 11.2 Device model

| Property | Value |
|---|---|
| Model | `uc` |
| Profiles | `uc_pc` (`INT`), `uc_ap` (`ISO`) |
| Logical inputs | 18 |
| Logical outputs | 18 |
| Software playback channels | 18 |
| 1x rates | 32, 44.1, 48 kHz |
| 2x rates | 64, 88.2, 96 kHz |
| 4x rates | 128, 176.4, 192 kHz |
| ALSA PCM channels | 18 at every rate |
| Maximum rate | 192 kHz |
| Meter page | 324 bytes |
| Connection mode | vendor only |

One profile is selected for each connection.  This document owns the wire
formats, registers and transport sequences.  The profile owns channel names,
order, ranges and operations.  The front panel is in "Front-panel operation",
"Front-panel display" and "Front-panel events".

| Profile | Transport | Audio interface | Meter endpoint |
|---|---|---|---|
| `uc_pc` | `INT` | USB interface 0 | interface 1 IN `0x85` |
| `uc_ap` | `ISO` | USB interface 0 | interface 1 IN `0x85` |

### 11.3 PC mode configuration

The PC descriptor and interface map are in §1.3.

The audio engine uses the playback and capture endpoints.  At 1x and 2x that
is playback endpoint 0 and capture endpoint 0.  At 4x it adds playback
endpoint 1 and capture endpoint 1.  The `INT` endpoints use a
one-microframe interval.

Interface 2 is the MIDI interface.  It has one bulk endpoint pair, OUT
`0x07` and IN `0x86`, and it carries two logical MIDI ports.

A MIDI packet is 4 bytes:

| Byte | Bits | Meaning |
|---|---|---|
| 0 | 7..4 | MIDI port: 0 is port 1, 1 is port 2 |
| 0 | 3..0 | Packet code |
| 1 | | MIDI byte 1 |
| 2 | | MIDI byte 2, or 0 when unused |
| 3 | | MIDI byte 3, or 0 when unused |

The low nibble is a USB-MIDI 1.0 code index number in both directions:

| Code | MIDI bytes | Message |
|---|---|---|
| `0x2` | 2 | two-byte system common |
| `0x3` | 3 | three-byte system common |
| `0x4` | 3 | SysEx start or continue |
| `0x5` | 1 | SysEx end |
| `0x6` | 2 | SysEx end |
| `0x7` | 3 | SysEx end |
| `0x8`..`0xe` | 3, or 2 for `0xc` and `0xd` | channel voice |
| `0xf` | 1 | single byte |

RME's Windows driver sends the payload length in the low nibble instead:
`0xf` for one byte, `0x2` for two and `0x3` for three.  Each of those values
also carries the same payload length under the class table, so the unit
accepts both forms.  The driver sends the class form.

The unit parses each bulk transfer as a separate MIDI stream.  A message
must therefore lie within one bulk transfer.  A SysEx that starts in one
transfer and continues in the next loses the continuation bytes.

The host application sends the packet `9f 7f 5a` on the selected port once per second
while a MIDI remote output is enabled.  The port field selects the front-panel
MIDI output.

The interface is vendor-specific, so the driver matches the endpoint addresses
instead of the interface class.  It exposes one ALSA rawmidi device for each
port.  The class driver (`snd-usb-audio`) skips this interface: its subclass
is 0, not MIDI streaming.  MIDI in PC mode therefore requires this
driver.

The wire format is class-compliant USB-MIDI 1.0 even though the declaration
is vendor-specific.  RME documents the MIDI ports as class compliant under
Mac OS, i.e. in AP mode; the UC has no full class-compliant mode.
The MIDI protocol, the ALSA surface and the Mackie Control host are generic
across devices.

The unit also implements stand-alone MIDI control: disconnected from the
computer, it acts as a Mackie host itself, covering rows 1 and 3, input mute,
Select ganging and submix selection, with SEL+DYN resetting a fader to unity
gain.  This is a unit mode, not a host feature.

### 11.4 Control requests

Mixer and setting writes use EP0 control requests.  The request number selects
the target register or bank.  The data stages and the request numbers are in
"EP0 request map".

### 11.5 PC mode audio packets

| Alt | Rate class | Sample words per endpoint | Endpoints | Maximum frames per packet | Maximum packet bytes |
|---|---|---|---|---|---|
| 1 | 1x | 18 | 1 | 8 | 576 |
| 2 | 2x | 14 | 1 | 16 | 896 |
| 3 | 4x | 6 | 2 | 32 | 768 |

The IN packet and the OUT packet have the same size.  A sample frame carries
one sample word per active channel.  The PCM stream has 18 logical inputs and
18 software playback channels.  A packet carries the first 18, 14 or 12 words
of that stream.

At 1x, sample words `0..17` carry logical channels `1..18`.  At 2x, sample
words `0..13` carry channels `1..14`.  At 4x, playback endpoint 0 and capture
endpoint 0 carry words `0..5` for channels `1..6`.  Playback endpoint 1 and
capture endpoint 1 carry words `0..5` for channels `7..12`.

The sample word is S32 in PC mode, following the transport
rule (§1.1); the AP mode carries float32 (§11.6).  Sample words
are little-endian.

One URB carries 48 sample frames at 1x, 96 at 2x and 192 at 4x.  That is six
maximum-size packets.  Two URBs are in flight per endpoint.  The IN URBs are
submitted at stream start.  The OUT URBs are filled from the PCM ring and
resubmitted at completion.  An `INT` packet starts with the first sample
word.  The four-byte header and the lead word belong to the interface 0 packets.

### 11.6 AP mode audio packets

| Alt | Rate class | Sample words per frame | Maximum frames per packet | IN maximum packet | OUT maximum packet |
|---|---|---|---|---|---|
| 1 | 1x | 18 | 7 | 508 | 532 |
| 2 | 2x | 14 | 13 | 732 | 780 |
| 3 | 4x | 12 | 25 | 1208 | 1304 |

The IN packet is a four-byte header followed by `frames × sample words × 4`
bytes.  The OUT packet is `frames × (1 + sample words) × 4` bytes.  The
maximum packet columns are the descriptor allocation sizes.

The IN body is channel-major: channel `c` occupies `frames` consecutive
sample words starting at body word `c × frames`.

The IN header is a four-byte little-endian value.  Bits 0..4 carry the frame
count, bits 5..17 the position, bits 18..31 the phase.  The frame count in
the header equals the count derived from the packet length.  The position is
a 13-bit free-running counter wrapping at 8192 at 1x rates.  The
position-counter width at 2x/4x rates is an open item.

The phase field is a 14-bit accumulator counting 480 MHz ticks (2.0833 ns).
The value wraps at `tps = 480000000/rate` ticks per sample (10000 at
48 kHz, 10884.354 at 44.1 kHz) and advances one microframe per packet
mod tps, independent of the frame count.  The exact stream position at
the packet boundary is `pos + phase/tps`: the device is ahead of its
delivered count by the owed fraction, and a packet at the wrap pays it
with one extra frame (the add/drop).  Capture-verified at 48 and 44.1 kHz.

Every OUT sample frame starts with a lead word.  The UC uses the first lead
word in a packet; the remaining lead words are padding.  The first lead word
is the stream position modulo 8192.

One `ISO` URB carries `iso_packets` packets, one per USB microframe; the driver
parameter accepts 1..8 and defaults to 4.  Two URBs are in flight.  The AP
sample word is float32.

### 11.7 ALSA PCM

The driver exposes one duplex PCM.

| Property | Value |
|---|---|
| Channels | 18 playback and 18 capture |
| Formats | `FLOAT_LE` and `S32_LE` |
| Rates | 32 kHz to 192 kHz |
| Buffer | managed vmalloc buffer |

Capture sample word `n` maps to ALSA capture channel `n`.  Playback sample
word `n` maps from ALSA playback channel `n`.  The profile maps each ALSA
channel to a named input or playback row.

The driver converts between the device sample word and the ALSA format.

| Device word | `FLOAT_LE` | `S32_LE` |
|---|---|---|
| float32 | unchanged | converted |
| S32 | converted | unchanged |

At 2x and 4x, channels outside the carried sample words are silent on
capture and ignored on playback.

### 11.8 Meter and status

The meter endpoint is interface 1 IN `0x85` bulk.  The driver requests one 324-byte
page per URB.  A request for two pages returns one page, so the driver pairs
pages in the kernel.  Meter URBs run while a hwdep reader has the node open.
The page and heartbeat rules are in "Metering".

The status endpoint is interface 5 IN `0x8b` `INT`, four bytes in PC
mode.  It is interface 4 IN `0x8b` bulk in AP mode.  The frame
layout is in "Front-panel events".  The driver keeps the status URB armed
while the device is connected.

### 11.9 Alternate settings

| Rate class | Alt |
|---|---|
| 1x | 1 |
| 2x | 2 |
| 4x | 3 |

The PC mode selects the alt for the rate class.  The Win RME variant
selects alt 0 and then alt N on every stream start.  The other PC variants
select alt N on a rate-class change.  The AP mode selects alt N for the
rate class.

The driver commits the requested sample rate on every cold engine start.
The device keeps its rate across sessions and device mode switches, and the
init sequence does not set it.

### 11.10 Open transport items

1. Interfaces 3 and 4 in PC mode.  Interface 3 is the firmware
   programming channel and interface 4 carries the page stream.  The field
   meanings of the page stream are unknown.
2. MIDI port 2 on the wired outputs.  Packets carry port 1 and port 2, and
   the front panel shows activity for both.  The physical output that port 2
   drives is not identified; a loopback on that output decides it.
3. MIDI in AP mode.  MIDI is interface 2 with the PC endpoint
   addresses (§1.4).  AP MIDI port behaviour is unverified.
4. The read form of `0x10` outside the options bits and the rate family.
   §9 decodes the bits under `0x05cf` and bits 4–5; the other bits are unknown.
5. The PC mode `INT` URB size. The host chooses the frame count
   (`uc_pc_frames`, default 16, two 8-frame blocks); the device contract is
   the packet size and the rate class. The transport carries 16/32/64 frames
   at 1x/2x/4x and two URBs are queued.
6. The interface 0 header rate-band scaling.  The position width and modulus at 2x/4x
   (16384/32768).  The 1x layout (13-bit position / 8192 wrap, 14-bit phase
   counting 480 MHz ticks) is capture-verified; a 2x/4x `ISO` capture confirms
   the wider bands.  Isolated add/drop events away from the wrap are
   unattributed.
7. Status bytes 0 and 1.  "Front-panel events" uses bytes 2 and 3; the roles
   of bytes 0 and 1 are unknown.
8. The bulk endpoints on interface 0 at 1x and 2x.  `0x03` and `0x84` are
   bulk there and `INT` at 4x; the bulk role is not decoded.
9. The semantics of `0x17` bits 12–15: stored boolean device settings
   with no decoded host meaning. No RME host path reads `0x17` on the
   UC (the readback path serves other models).
   Deciding evidence: a capture in which a settings toggle moves the
   bits, or the parameter name table for block fields 40/41.

## 12. Metering

The `0x85` bulk stream carries 324-byte pages: 162 little-endian 16-bit
U16 words (U16 word N = bytes 2N..2N+2).  The pages strictly alternate in
a **meter heartbeat**: one peak page followed by one RMS page, repeating
at roughly 190 pages per second.  Page identity is positional, not
byte-encoded: the host knows which half of the heartbeat a page is by
its place in the transfer order, not by reading one of its fields.  Each
U32 field is little-endian unless stated otherwise.

| Term | Definition |
|---|---|
| **Meter heartbeat** | Two consecutive pages of different role: one peak page and one RMS page, in that order. |
| **Peak page** | The heartbeat half whose record table carries the peak/OVR meter records. |
| **RMS page** | The heartbeat half carrying the RMS banks, or its idle-state words when the engine publishes nothing. |
| **Beat words** | Bytes 4..8 of every page, read as a U32: one U16 inside the peak page's header and one U16 inside the RMS page's input bank. Their values are engine fields; their format is session-dependent; they carry no identity. |
| **Record table** | Bytes 108..323 (U32 words 54..161): 54 × U32 meter records. Both halves carry this address range; only the peak half's record table is meter content. |
| **Meter record** | One U32 in the record table; layout and law per record class below. |
| **RMS banks** | The power-word banks of the RMS page: input bank, playback bank, output bank. |
| **No-update sentinel** | `0x1fff`. In a meter record: the channel's detector did not refresh. In an RMS bank word: no value published. Never audio level data. |
| **Header** | Bytes 0..107 of every page: seven 16-byte groups at byte offsets 0, 16, 32, 48, 64, 80, 96; the last group is truncated after its second value slot at byte 104. |
| **Value slot / status slot** | The two U32 positions of a header group: +0 and +8 are value slots, +4 and +12 are status slots. On the peak page the header carries output RMS groups and their status. On the RMS page the same range spans the input bank's slots. |
| **Peak word** | The level halfword of a meter record (16-bit analog/playback/output; bits 8..30 for digital inputs). Linear scale, `0x8000`/`0x800000` full scale. Bit 31 of a digital record is not level data. |
| **OVR word** | The over halfword (low byte/nibble) of a meter record: the `0xff` event byte plus the device's consecutive full-scale-sample count; carries no level data. |
| **Heartbeat event** | One driver event carrying a complete heartbeat: the RMS page, then the peak page. The event flag `METER_PAIR` says the payload is a pair. |
| **Phase anchor** | The point at which the page order is known: device power-up starts with the RMS half. |

### Heartbeat synchronisation

1. The device emits the peak page and the RMS page alternately.
   Role is positional: a page is never classified by any of its fields.
2. The device advances its page order only when a transfer completes
   successfully. A page that is not polled waits indefinitely; a pause
   between the two halves of up to one second does not restart the pair.
3. The device has no idle timeout and no restart request. Outside a
   slip, phase advances by exactly one per consumed page.
4. The page order can slip by one page inside a running session. At a
   slip, two RMS halves arrive back to back. Slips were captured at
   streaming engine starts and stops. Not every such transition slips.
   Reader attachment and detachment between those transitions kept the
   order.
5. Device power-up anchors the order: the first page is the RMS half.
   A USB reset without power loss does not anchor reliably, so it does
   not count as an anchor.
6. The driver consumes pages in pairs and emits one heartbeat event per
   pair: RMS half first, peak half second. Userspace never sees a single
   page on a UC device. The event flag `METER_PAIR` marks the payload.
7. A normal transport stop completes a held half before stopping, so the
   phase survives reader attachment and detachment.
8. The driver checks every pair by the record-table shape: the peak half
   publishes the eight AN records, the RMS half does not. The peak half
   carries non-zero AN record words even when the analog inputs are
   silent.
9. A pair whose first half has the peak shape is not emitted. The driver
   drops that peak half and holds the RMS half as the first half of the
   next pair. Every following pair is then RMS-then-peak.
10. Once a pair has anchored the phase, a pair in which neither half has
    the peak shape is not emitted. The driver drops its first half and
    holds the second as the first half of the next pair. The phase then
    counts as not anchored until a pair decides it.
11. Any other pair the shape cannot decide is emitted in arrival order.
12. The phase is not anchored after a fresh probe while the unit kept
    running, after a failed stop drain, or after item 10. While it is not
    anchored, an emitted undecided pair carries the `PHASE_LOST` flag. A
    decided pair anchors the phase and clears the flag. The flag marks
    the roles as unverified.
13. Only one meter reader may drain the stream at a time. Concurrent
    readers each receive a sample of pages and break the phase model.

### Driver feed

1. Meter transfer is reader-triggered: with no reader the driver submits
   no meter transfers and the device sends nothing.
2. The pump consumes in pairs. The driver emits one event per complete
   heartbeat and never exposes a single page of a UC heartbeat.
3. The feed is backpressured: the driver submits the first page of the
   next pair only while the event FIFO is below its high-water mark.
   When the FIFO is full it stops at a pair boundary; the device then
   holds its next page.
4. A reader read that drains the FIFO below the low-water mark resumes
   the pump at the next pair boundary.
5. The last reader closing stops the pump at a pair boundary and drops
   unread meter events, so the next reader starts from current data.
6. The high-water mark covers one slow consumer period: sixteen
   heartbeats. The service consumer normally keeps occupancy near one
   pair, so the mark only matters when the consumer stalls.

The heartbeat pairing is a property of the UC model. The UCX and
Babyface-classic meter packets are self-describing and pass through
unchanged; the `METER_PAIR` flag distinguishes the two feeds.

### Page map

Peak page (4-byte records, two 16-bit words per record):

| Words (bytes) | Contents |
|---|---|
| 0..53 (0..107) | header: seven 16-byte output-pair RMS groups at bytes 0, 16, 32, 48, 64, 80 and 96.  Each group is `+0` left RMS power (U32), `+4` left status, `+8` right RMS power (U32), `+12` right status; the last group ends after its right RMS word at byte 104.  The header's value-slot publication is engine-state dependent; see "Output RMS bank" |
| 54..69 (108..139) | AN1..AN8 input records: high halfword = linear 16-bit peak, low halfword = OVR word when over |
| 70..89 (140..179) | S/PDIF L/R and ADAT 1..8 input records: bits 8..30 = linear peak, bits 0..7 = full-scale-sample count, `0x00001fff` sentinel before the first sample |
| 90..125 (180..251) | SW playback 1..18 records: OVR word + linear 16-bit peak |
| 126..161 (252..323) | hardware outputs AN1..8, S/PDIF and ADAT 1..8 records: OVR word + linear 16-bit peak |

Unknown bytes on the peak page: 48 of 324.  The 52 status bytes are the
two status words of the six full output-pair groups plus the last group's
left status word; four bytes are engine fields of header group 0 and the
remaining 48 are status/filler.

RMS page:

| Words (bytes) | Contents |
|---|---|
| 0..71 (0..143) | input RMS bank: four 16-bit words per input, power word at slot offset 3 (`3 + 4c` for input `c`); the other three words are slot-internal engine fields, not meters |
| 72..143 (144..287) | SW playback 1..18 RMS bank: four 16-bit words per channel with the power word at slot offset 3 |
| 144..159 (288..319) | hardware output RMS bank: the power words at 147, 151, 155, 159 = AN1, AN2, AN3, AN4; the other twelve words are slot-internal engine fields |
| 160..161 (320..323) | truncated head of output channel 4's own slot: Unknown |

Unknown bytes on the RMS page: the slot-internal engine fields inside the
RMS banks and the truncation tail.  The seven header groups' value slots
carry output levels only when the engine publishes them (see "Output RMS
bank"); the status slots and the RMS page's engine fields never carry
meter data.

### Playback and output Peak/OVR words

Each peak-page stereo pair occupies four 16-bit words:

| Pair words | Contents |
|---|---|
| `w` | first channel OVR |
| `w + 1` | first channel Peak |
| `w + 2` | second channel OVR |
| `w + 3` | second channel Peak |

Playback pair `p` starts at `w = 90 + 4p`.  Hardware-output pair `p` starts
at `w = 126 + 4p`.  Output block `p` occupies channels `2p+1` and `2p+2` in
display order; a left-only signal appears on `2p+1`.  Output pair 3
(Main 7/8) is therefore words 138..141, bytes 276..283.

A peak word is a linear 16-bit value:

```text
Peak dBFS = 20 × log10(word / 32768)
```

The word clamps at `0x7fff` (0 dBFS).  The peak word follows the row's `0x1a`
output fader: lowering the fader lowers the word.  The OVR word is separate.

The OVR word is two bytes:

| Bits | Contents |
|---|---|
| 15..8 | `0xff` while the channel is at or above full scale, the over event |
| 7..0 | consecutive samples at or above full scale, counted by the device |

The count is the device's own consecutive-over-sample count within the
record's update window: it reads 0 on the `0xff00`/`0x0000` no-over
fillers, climbs with the over fraction of the record window (4/8/11/13/15
at sine peaks of +0.05/+0.25/+0.50/+0.75/+1.00 dB), and saturates: the
upper nibble carries the count past 15 until both nibbles read `0xff`
(every window sample over).  Verified against sine and square staircases.  The device produces this count; no
control write sets an over threshold.

### Playback RMS words

The RMS page carries playback RMS for pair `p` at words `75 + 8p` (left)
and `79 + 8p` (right).  The word is linear power relative to full-scale
peak squared:

```text
RMS amplitude = sqrt(word / 32768)
RMS dBFS      = 10 × log10(word / 32768)
```

A full-scale sine therefore has word 16384 and reads −3.01 dBFS RMS.
Playback pair 1 uses bytes 150 and 158.  All nine playback pairs were
verified with an 18-channel source: each pair's RMS appears only at
`75 + 8p` and `79 + 8p`.

### Output RMS bank

The RMS page carries output RMS for channels 0..3 (AN1..AN4) in the same
per-channel slot shape as the playback bank, starting at word 144: four
words per output channel with the RMS power word at `147 + 4c`.  Word
160/161 is the truncated head of channel 4's own slot.

The peak page header carries the remaining output channels 4..17
(AN5/6 through ADAT7/8) in seven 16-byte groups.  The left power word is at
group offset 0 and the right power word at group offset 8; the words at
offsets 4 and 12 are status.  The groups map to output pairs in display
order.  This header publication is engine-state dependent, not
page-kind-dependent: in firmware states where the header publishes, its
value slots carried outgoing output levels page-consistent with the same
channels' peak/OVR records; in other states the value slots are zero or
DSP status, and the status slots always only carry DSP status.  Status
slots are never level data.

| Group byte | Output pair |
|---:|---|
| 0 | AN5/6 |
| 16 | AN7/8 |
| 32 | S/PDIF L/R |
| 48 | ADAT 1/2 |
| 64 | ADAT 3/4 |
| 80 | ADAT 5/6 |
| 96 | ADAT 7/8 |

The last group is truncated after its right RMS word; the header ends at
byte 107.  A header word is linear power with `0x80000000` full-scale peak
squared:

```text
RMS amplitude = sqrt(word / 0x80000000)
RMS dBFS      = 10 × log10(word / 0x80000000)
```

A full-scale sine has word `0x40000000` and reads −3.01 dBFS RMS.  The
header and RMS-page output RMS words follow the row's `0x1a` output fader.
The over band comes from the output record's OVR word.  A header RMS word
whose amplitude exceeds the matching output peak word is status, not a
level.

### OVR trigger

The device supplies the over event and its own full-scale-sample count.
Analog inputs, playback and hardware outputs carry the count in the OVR
word's low byte with a `0xff` event byte; digital inputs carry the count
in the low nibble when the level saturates.  The digital count is a
four-bit field spanning 0–15, stored and supplied by the device.  There is
no device register or control write for an over threshold; the count is
the only over information the device supplies.

### Analog input records

The input peak law is linear in both device modes.  The analog inputs
carry a linear 16-bit peak in the upper halfword of the peak-page record;
the digital inputs carry a linear peak in bits 8..30.  Playback and
hardware-output records use the linear 16-bit peak word as well.

For an analog input the lower halfword is the OVR word when the input is
over: high byte `0xff`, low byte the device's consecutive-over count, with
`0xff00` the no-over filler:

```text
u == 0                  -> below range
dBFS = 20 × log10(u / 32768),  u = record >> 16
```

The word is the same linear scale as the playback and output peak words.
The analog detector settles slowly, so a reading is its hold value, not an
instantaneous level.  The input reference and gain are applied before the
meter.

### Digital input records

The digital input carries a linear peak in bits 8..30; the low byte
is a full-scale-sample count.  Bit 31 is not part of the level.
The record is masked with `0x7fffff00` before reading the level:

```text
level = record >> 8 & 0x7fffff
level == 0              -> below range
dBFS  = 20 × log10(level / 0x800000)
over  = record & 0x0f
```

The low nibble is a full-scale-sample count (0..15).  A controlled
S/PDIF loop with 1, 2, 4, 8 and 12 full-scale samples per 48-sample
period read `0x01`, `0x02`, `0x04`, `0x08` and `0x0c`; repeating the
widths at a 96-sample period gave the same low nibbles.  The low nibble
saturates at 15.  The upper nibble is a status/overflow field; its packing
is not yet clear.  The level saturates at `0x7fffff`, and the over
LED uses the low-nibble count against the global **Full scale samples for
OVR** preference.  The `0x00001fff` no-update sentinel has a level below
the meter's floor and is no data.

### Input RMS words

The RMS page carries an input RMS power word at `3 + 4c` for input `c`
(`0..17`), on the same scale as the playback and output RMS banks:

```text
RMS amplitude = sqrt(word / 32768)
RMS dBFS      = 10 × log10(word / 32768)
```

The other three words in each input slot are slot-internal engine fields
and are not meters.  Their values drift within a session and do not track
the input signal (first-difference correlation against a known input peak
is zero); their semantics are an open item.

The data-page peak and flag-page RMS input words are taken after the
channel gain.  The RMS word resolution is one power LSB, so a very low
signal can read zero.

### Meter signal path

Input meters measure the physical input before loopback.  A
loopback-enabled output replaces the input's record signal, but does not
change the input meter or the input bank in the `0x85` page.

The input, playback and output RMS banks publish per channel when the
channel carries signal.  A zero power word is a level below one power LSB,
or silence.  The header value slots publish output RMS when the output
carries signal; a word above the matching output peak is status, not a
level.

The peak-page output records carry an OVR word for all 18 outputs.

Input and playback meters are pre-fader: the send fader and the selected
submix do not change them.  The data-page peak and flag-page RMS input
words are taken after the channel gain.  Hardware output meters are
post-fader: the header and RMS-page output RMS words follow the row's
`0x1a` output fader.

### Open metering items

1. The beat words' (bytes 4..8) semantics.  Observed formats include a
   steady `0x00001fff`/zero pair, two independent counter/timestamp
   pairs, and an all-zero state; one session changed its format
   mid-stream.  No session-level value carries page identity, and the
   words have no role in synchronisation.
2. Pair ordering under the UC's Mac (`ISO`) device mode.  Alternation is
   verified in that mode; the RMS-then-peak pair order is verified live
   in the PC mode `INT` transport and is carried by the same DSP firmware.
   The device-side anchor that makes a positional first-page-RMS
   read hold in AP mode is unknown.
3. Full inventory of the header's status-slot values and of the RMS
   banks' slot-internal engine fields.  These fields drift within a
   session and do not track the input signal under first-difference
   correlation, but no law has been published for them.
4. The cause of a slip. The streaming engine's alternate-setting change
   is on the streaming interface; the meter endpoint is on the control
   interface. Hypothesis: the device resets the meter endpoint's data
   toggle on that change, and the host discards the next page as a
   retransmission. A usbmon capture across a 48->96 kHz switch confirmed
   the SET_INTERFACE (alt 2) and showed healthy meter URBs with no
   duplicate page across 8891 pages, so the slip is intermittent and was
   not reproduced there. A bus analyser trace at the data-toggle level
   across a slipping engine start decides it. The shape check (item 5)
   realigns the pair regardless of the cause.
5. The shape check with live digital inputs. The RMS half's AN record
   range (bytes 108..139) spans the ADAT 3..7 input-bank slots. With live
   AN5 (analog) and SPDIF (digital) loopback inputs the pair stayed
   decidable on every heartbeat (748/748; the RMS-half count stayed 0
   because ADAT 3..7 were silent). The exact case of ADAT 3..7 carrying
   signal still needs an ADAT source.
6. `0x1fff` appears in three roles: as the no-update sentinel in meter
   records and RMS bank power words, and as a beat-word value in some
   sessions.  Whether the DSP uses one code for all three roles on
   purpose is unknown; the roles are distinct field positions.
7. The analog, playback and output over count carries past 15 in the
   count's low byte.  Whether a count above 15 occurs on the device
   is unverified.

## 13. Code map

| Concern | Source |
|---|---|
| EP0 requests and device sequences | `kernel/ff.c` |
| PCM, URBs and sample conversion | `kernel/ff.c` |
| USB-MIDI on interface 2 | `kernel/ff-midi.c` |
| Meter pairing, status and hwdep events | `kernel/ff-hwdep.c` |
| hwdep ABI | `kernel/ff-uapi.h` |
| UC control and meter decode | `ui/totalcontrol/totalcontrol-core/src/fireface/device.rs` |
| UC protocol constants and parsers | `ui/totalcontrol/totalcontrol-core/src/fireface/protocol.rs` |
| UC profile data | `ui/totalcontrol/totalcontrol-core/src/profiles/uc.rs` |
| Profile selection and ownership | `docs/spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md` |
