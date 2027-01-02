# Fireface UCX control specification

This document defines the USB transport, register map, channel model and
device capabilities of the Fireface UCX backend.

Units and ranges are the values used by the backend. A register value is
16-bit unless stated otherwise.

## Contents

- [1. Device model](#1-device-model)
- [2. USB transport](#2-usb-transport)
- [3. IF1 register words](#3-if1-register-words)
- [4. Register model](#4-register-model)
- [5. Channel topology](#5-channel-topology)
- [6. Input controls](#6-input-controls)
- [7. Output controls](#7-output-controls)
- [8. Equalizer and low cut](#8-equalizer-and-low-cut)
- [9. Dynamics and AutoLevel](#9-dynamics-and-autolevel)
- [10. FX bus](#10-fx-bus)
- [11. Clock, rate and options](#11-clock-rate-and-options)
- [12. Streaming](#12-streaming)
- [13. Metering](#13-metering)
- [14. State and scenes](#14-state-and-scenes)
- [15. Capabilities](#15-capabilities)
- [16. Code map](#16-code-map)
- [Appendix A — Requested state dump](#appendix-a--requested-state-dump)

## 1. Device model

| Property | Value |
|---|---|
| Settings class | `UcxUfx`, product `0x06` |
| Logical inputs | 18 |
| Logical outputs | 18 |
| Software playback channels | 18 |
| 1x rates | 32, 44.1, 48 kHz |
| 2x rates | 64, 88.2, 96 kHz |
| 4x rates | 128, 176.4, 192 kHz |
| ALSA PCM channels | 18 at every rate (ALSA domain; the mixer model domain is 18/14/12 at 1x/2x/4x) |
| Default transport | isochronous interface 0 |
| Alternate transport | interrupt interface 5 |
| Front panel | one rotary encoder with push: selects an input or output and sets its gain or volume |

The serial string is the stable unit identity. The ALSA card index changes
across reconnects and personality changes.

### 1.1 Front panel

The front-panel control is one rotary encoder with push.  A green LED shows
CHANNEL or LEVEL mode.  Pushing toggles between them; pushing repeatedly jumps
to `PH`.

CHANNEL mode cycles through:

| Display | Channel |
|---|---|
| `i1`–`i4` | inputs 1–4 |
| `L1`, `L3`, `L5` | line output pairs 1/2, 3/4, 5/6 |
| `PH` | phones / line output 7/8 |
| `SP` | SPDIF output |
| `A1`, `A3`, `A5`, `A7` | ADAT output pairs 1/2 … 7/8 |
| `SU` | load setup |

LEVEL mode sets:

| Channel | Range | Step |
|---|---|---|
| `i1`, `i2` | 0–65 dB | 1 dB |
| `i3`, `i4` | 0–12 dB | 0.5 dB |
| `L1`, `L3`, `L5`, `PH`, `SP`, `A1`, `A3`, `A5`, `A7` | +6 to −64 dB; below 0 dB a dot after the second digit; the next step is mute | 1 dB |

Input 1/2 gain is analog; input 3/4 gain is digital; output level is digital
in the mixer.

The display has two digits, each with a dot to its right.  The left dot marks
pair-adjust mode: the encoder is moving both channels of the pair.  The right
dot is a value marker, not a link marker:

| Context | Right dot |
|---|---|
| `i1`, `i2` gain | never shown; the step is whole dB |
| `i3`, `i4` gain | marks a half-dB step, e.g. `11.` is 11.5 dB in the GUI; always present for a half-dB value, absent for a whole-dB value |
| output level | shown below 0 dB and never at 0…+6 dB; marks a negative value |

The device cannot link or unlink channels.  Its fixed view is visible in the
channel cycle: inputs `i1`–`i4` are individual, and outputs appear as pairs
`L1`/`L3`/`L5` and `A1`/`A3`/`A5`/`A7`.  The link state is a host setting.

A long press on an input enters pair-adjust mode: the left dot appears and
the knob moves both channels of the selected pair, even when the device or
the GUI treats the pair as unlinked.  The display returns to the normal value
after about one second.

A long press on an output enters panorama mode:

| Display | Meaning |
|---|---|
| `CE` | centre |
| `L.1` / `r.1` | full left / full right (the guide names them `LL` / `rr`) |
| `L9.` … `L1`, `CE`, `R1` … `R9.` | intermediate balance positions |

The balance range is −100 … +100 in steps of 5; the displayed value is the
balance value divided by 10.  The display returns to the output fader after
about one second without a change.

`SU` loads one of six user setups, `FA` the factory preset, `Ad` the 8-channel
AD/DA converter mode, and `CC` Class Compliant mode when the unit is not
connected to a computer.  `i.o.` means loaded; `n.o.` means an empty slot.
Loading a setup while online changes only the front-panel parameters (input
gains and output volumes), not routing.

Front-panel gain, output-volume and output-balance changes are reported to the
host as `NN07`, `NN00` and `NN01`.  GUI link/stereo changes use the
stereo-mode state words.

## 2. USB transport

| Interface | Purpose | Endpoints |
|---|---|---|
| IF0 | ISO audio | OUT `0x0e`, IN `0x8f` |
| IF1 | Register and state transport | OUT `0x0c`, IN `0x8d` |
| IF1 | Meter pages | IN `0x85` |
| IF2 | USB-MIDI streaming | OUT `0x07`, IN `0x86` |
| IF4 | Stream status | IN `0x8b` |
| IF5 | Interrupt audio | OUT `0x01`, IN `0x02` |

| Traffic | Endpoint or request | When |
|---|---|---|
| Live parameters | bulk OUT `0x0c`, 4-byte words; bursts of 8 or 252 bytes | always |
| State echo | bulk IN `0x8d`, 4-byte words | always |
| Meters | bulk IN `0x85`, 244 bytes | always |
| MIDI | bulk IN `0x86` / OUT `0x07`, 4-byte USB-MIDI packets | while a MIDI port is open |
| Stream status | interrupt IN `0x8b` | while a stream is open |
| Audio | ISO `0x01` / `0x82` | while streaming |
| Vendor write | EP0 `0x40` | connect, stream open/close, rate apply, dialog apply |
| Vendor read | EP0 `0xC0` (`0x1c`, `0x1e`, `0x1f`, `0x11`) | continuous poll |

### 2.1 EP0 contexts

EP0 `0x40` handles:

- connect initialisation;
- audio stream open and close;
- sample-rate family apply;
- settings-dialog apply;
- loopback (`0x15`).

Live faders, mutes, pans, preamps, EQ, dynamics and FX use bulk `0x0c`.

### 2.2 EP0 read cycle

The device is polled with a 0..15 window sequence:

```text
WRITE bulk 0x0c: 0x3f00 = n
READ  EP0 0xc0:  0x1c, wLength 8
READ  EP0 0xc0:  0x1e, wLength 8
READ  EP0 0xc0:  0x1f, wLength 8
READ  EP0 0xc0:  0x11, wLength 8
```

Each read returns 4 bytes.  The `0x1c` payload is a 32-bit firmware
revision word: bits 31..16 are the firmware revision.  The lower 16 bits are
not interpreted.

The Windows host runs this cycle at about 31 Hz (1880 cycles in 60.6 s,
USBPcap settings-dialog capture).  The tray applet polls the same four
requests at about 2 Hz and writes nothing.

### 2.3 Alternate settings

The unit accepts one SET_INTERFACE at connect: interface 5, alternate
setting 1. It remains selected for streaming at 1x rates and is not reissued
for stream open/close or a 44.1↔48 kHz change.

### 2.4 Write pacing

IF1 words are coalesced into bursts of up to 63 words (252 bytes). The
backend waits 5 ms after a burst of up to 8 words and 16 ms after a larger
burst. A full scene is sent as 63-word bursts; closer spacing overflows the
device receive FIFO and the bulk transfer times out.

One bulk transfer is sent per burst. A PFL engage wrote 26
matrix words as one 104-byte transfer. A Total Reset wrote 390 words as six
63-word transfers and a 12-word tail. The gaps between those transfers were
51.2, 38.3, 20.4, 24.4 and 24.4 ms. A small action therefore carries no
per-word delay; a larger action is chunked at 63 words and spaced at roughly
a 30 Hz host cadence. Only the matrix cells that differ are written.

Live width, pan and volume changes use the same queue: one control event is
sent as one or more bursts rather than one transfer per register. A live
change made while a scene is being applied joins the scene batch.

Open items:

- The exact reference cadence is one sample. A second Total Reset capture
  with a changed scene decides whether the 20–51 ms span is the host timer,
  the device drain, or scheduler jitter.
- The reference PFL update fits one transfer. The write shape for a PFL set
  larger than 63 words is not captured.

### 2.5 MIDI

The unit exposes a class-compliant USB-MIDI 1.0 streaming interface on IF2 with
bulk OUT `0x07` and bulk IN `0x86`.  The interface class is Audio / MIDI
streaming (`01/03`).  The MIDIStreaming descriptors declare two embedded IN
jacks and two embedded OUT jacks; `bNumEmbMIDIJack` is 2 on both endpoint
descriptors, so the interface carries two logical MIDI ports.  This is
verified in normal mode: the capture shows the vendor-specific audio
interface 0 alongside the class-compliant MIDI interface.  MIDI stays class
compliant in CC mode as well.

Events are 4-byte USB-MIDI 1.0 packets: cable number in the high nibble of
byte 0, code index number in the low nibble, then one to three MIDI bytes.
Cable numbers 0 and 1 select port 1 and port 2.

The driver claims IF2 and exposes one ALSA rawmidi device for each port.  Input
URBs are submitted only while at least one input substream is open; output data
is packed into the same event packets and written to the bulk OUT endpoint.
Because the interface is class compliant, `snd-usb-audio` binds it on its own
when this driver does not hold it; the claim policy and the coexistence are in
[`TOTALCONTROL-MIDI-SPEC.md`](TOTALCONTROL-MIDI-SPEC.md) §3.

In class-compliant mode the whole unit belongs to the class driver, and RME's
iPad app controls the mixer over SysEx on MIDI port 2 (observed
on the UCX II; assumed for the UCX).  The unit also implements stand-alone MIDI
control: disconnected from the computer, it acts as a Mackie host itself,
covering rows 1 and 3, input mute, Select ganging and submix selection, with
the UCX additions STOP = Dim and F1–F6 = Setup 1–6 (plus the simple notes Dim
and Setup 1–6).  This is a unit mode, not a host feature.  The MIDI transport
is in [`TOTALCONTROL-MIDI-SPEC.md`](TOTALCONTROL-MIDI-SPEC.md); the Mackie
Control host is in
[`midi-controllers/MACKIE_MIDI.md`](midi-controllers/MACKIE_MIDI.md).

## 3. IF1 register words

A word is 32-bit little-endian:

```text
bit 31      bits 30..16      bits 15..0
parity      address:15       value:16
```

The parity bit is odd parity over the address and value fields:

```c
w = (address & 0x7fff) << 16 | value;
p = w;
p ^= p >> 16; p ^= p >> 8; p ^= p >> 4;
p ^= p >> 2;  p ^= p >> 1;
if (!(p & 1))
        w |= 0x80000000;
```

Device-to-host words on `0x8d` use the same layout.

### 3.1 Heartbeat

The backend writes `0x3f00 = 0..15` every 100 ms. The heartbeat makes the unit
stream state changes.

### 3.2 Decoded state words

| Address | Meaning |
|---|---|
| `0x3f00` | heartbeat counter |
| `0x3f01` | constant `0xffff` |
| `0x3f02` | rolling status value |
| `0x3f03` | constant `0` |
| `0x3f04`, `0x3f05`, `0x3f08` | clock direct stores |
| `0x3f10`..`0x3f18` | load telemetry array A (see below) |
| `0x3f50`..`0x3f58` | load telemetry array B (see below) |

The upload also stores words whose low byte is in `0x10`–`0x2d` and in
`0x50`–`0x6d` (byte-array stores).  It stores words whose low byte is in
`0x32`–`0x44` (switch direct stores in the clock/sample-rate area).  Words
`0x3f98` and `0x3f9e` match no upload case.  The upload ignores them.
| `0x3d03` | DIM |
| `0x3f9e` | monitor flags; bit 0 = Talkback active, bit 1 = Mono Main Out, bit 2 = Main Out mute, bit 5 = External Input active |
| `0x0002`, `0x0102` | input stereo mode |
| `0x0202`, `0x0302` | input stereo mode, second pair |
| `0x1204`, `0x1304` | output stereo mode |
| `0x0007`, `0x0107`, `0x0207`, `0x0307` | input gain 1–4, 0.1 dB |
| `0x1200..0x2300`, offset 0 | hardware-output volume, signed 0.1 dB |
| `0x1200..0x2300`, offset 1 | hardware-output balance, signed |
| `0x12a0`, `0x22a0` | selected-submix fader record |

Input gains are reported when the physical encoder moves. The word is not
emitted at connect, so it is not a startup readback: TotalControl writes the
saved scene gain at connect and follows `NN07` afterwards. Output-volume and
balance state is mapped to the Phones-first output order. The encoder reports
the `NN00` or `NN01` of the output selected on the unit's display; `PH` emits
`0x1800`/`0x1801` and `0x1900`/`0x1901`. A balance word updates both sides of
a linked output pair.

Arrays A and B are firmware load telemetry. Each word carries the same byte in both halves. At idle, array A emits `0x7070` and array B emits `0`. Dynamics raises the emitted array A byte (one dynamics pair emitted `0x8181`). Array B emitted `0` in every capture taken. The emission slot rotates under dynamics or Auto Level load and sticks on one slot at rest. The slot-selection law is an open item (§12.4 item 7). Neither array carries the displayed DSP load percentage.
The percentage is computed host-side (TOTALMIX-REMOTE-PROTOCOL-SPEC §4.12).

Front-panel gain and output-volume changes are reported as `NN07` and
`NN00`. 48 V, Inst and Level are host-written; the unit stores them but emits
no state word.

While a session is running the state stream is sparse and carries only changed
values.  The full state dump is requested on demand: after the state endpoint
is active, write `0x3f99 = 0x0812`.  The unit then emits a one-shot dump
covering the 18 input blocks, the 18 output blocks, the output stand-alone
input-mix blocks and the global FX/monitor words.  Keeping the endpoint
active is a precondition: the host writes `0x3f00` sequence 0..15 every 100 ms
and keeps
one reader on `0x8d`.  A reader that does not heartbeat sees the sparse
stream, not the dump; a second reader splits the stream.  The dump is a
one-shot connect snapshot, not a live mixer readback.  The input blocks include 48 V, Inst,
Level and AutoSet; the output blocks include references and balance.  The
detailed field map is maintained in `docs/work/DEVICE-SETUPS.md`.

The saved scene is still the host default at connect; the requested dump makes
a real comparison possible.

### 3.3 State readback

| State | Source |
|---|---|
| Input gain 1–4 | saved scene at connect; `0xNN07` after an encoder move |
| Output volume | `0xNN00` state word; saved scene at connect |
| Output balance | `0xNN01` state word |
| DIM | `0x3d03` state word |
| Talkback | `0x3f9e` bit 0 |
| Mono Main Out | `0x3f9e` bit 1 |
| Stereo mode | `0xNN02` / `0xNN04` state word |
| Fader records | `0x12a0` family |
| 48 V, Inst, Level, reference level | saved scene, written at connect |
| Options word | saved scene, written at connect |
| EQ, dynamics, FX | saved scene, written at connect |

## 4. Register model

DSP channels:

```text
hardware inputs   0x00..0x11
hardware outputs  0x12..0x23
```

A channel register is `(channel << 8) | offset`.

### 4.1 Input channel block

| Offset | Meaning | Encoding |
|---|---|---|
| `0x00` | mute | 0/1 |
| `0x01` | FX send | 0.1 dB, signed |
| `0x02` | stereo mode | 0 mono, 1 stereo |
| `0x03` | record enable | 0/1 |
| `0x05` | MS processing | 0/1 |
| `0x06` | phase | 0/1 |
| `0x07` | preamp gain | 0.1 dB |
| `0x08` | 48 V on inputs 1/2; Level on inputs 3/4 | 0/1; 0 −10 dBV, 1 +4 dBu, 2 LoGain |
| `0x09` | Inst on inputs 3/4 | 0/1 |
| `0x0a` | AutoSet on inputs 1/2 | 0/1 |
| `0x20` | low cut enable | 0/1 |
| `0x21` | low cut frequency | Hz |
| `0x22` | low cut slope | 6/12/18/24 dB/oct |
| `0x40` | EQ enable | 0/1 |
| `0x41` | EQ band 1 type | 0 Bell, 1 Shelf |
| `0x42` | EQ band 1 gain | 0.1 dB, signed |
| `0x43` | EQ band 1 frequency | Hz |
| `0x44` | EQ band 1 Q | Q × 10 |
| `0x45` | EQ band 2 gain | 0.1 dB, signed |
| `0x46` | EQ band 2 frequency | Hz |
| `0x47` | EQ band 2 Q | Q × 10 |
| `0x48` | EQ band 3 type | 0 Bell, 1 Shelf, 2 Low Pass (see §8.1 note) |
| `0x49` | EQ band 3 gain | 0.1 dB, signed |
| `0x4a` | EQ band 3 frequency | Hz |
| `0x4b` | EQ band 3 Q | Q × 10 |
| `0x60` | dynamics enable | 0/1 |
| `0x61` | CompEx gain | 0.1 dB, signed |
| `0x62` | CompEx attack | ms, raw |
| `0x63` | CompEx release | ms, raw |
| `0x64` | compressor threshold | 0.1 dB, signed |
| `0x65` | compressor ratio | × 10 |
| `0x66` | expander threshold | 0.1 dB, signed |
| `0x67` | expander ratio | × 10 |
| `0x80` | AutoLevel enable | 0/1 |
| `0x81` | AutoLevel max gain | 0.1 dB |
| `0x82` | AutoLevel headroom | 0.1 dB |
| `0x83` | AutoLevel rise time | 0.1 s |

### 4.2 Output channel block

Output registers are the input layout mirrored at `+0x1200`:

| Offset | Meaning | Encoding |
|---|---|---|
| `0x00` | volume | 0.1 dB, signed |
| `0x01` | balance | −100..+100 |
| `0x02` | mute | 0/1 |
| `0x03` | FX Return | 0.1 dB, signed, −65.0..0.0 dB |
| `0x04` | stereo mode | 0 mono, 1 stereo |
| `0x05` | MS processing | 0/1 |
| `0x07` | phase L, and R at `+0x100` | 0/1 |
| `0x08` | reference/Level code | code |
| `0x40..0x4b` | EQ and low cut | as inputs |
| `0x60..0x83` | dynamics and AutoLevel | as inputs |

### 4.3 Matrix and fader records

| Address | Meaning |
|---|---|
| `0x4000 + dsp_output*0x40 + source` | matrix coefficient |
| `source = 0..17` | hardware input |
| `source = 0x20..0x31` | software playback channel |
| `(0x12 + dsp_output) << 8 | (0xe0 + input)` | input fader/pan record |

The matrix coefficient is 15-bit signed with a scale flag. Bit 15 selects the
coarse scale (`value / 4096`); otherwise the scale is `value / 32768`.

The fader record carries two writes on the same address:

```text
level = tenths_db << 4        (-650 .. +60)
pan   = (pan << 4) | 0x8      (-100 .. +100)
```

The level and pan are one ordered record. The transport keeps the two words
adjacent inside a burst and does not coalesce them by address. A scene packs
many records into ABI-sized bursts; the burst boundary never splits a record.

The fader base is submix-dependent: the selected hardware output chooses the
`0x12e0` / `0x22e0` family.  Both sides of a stereo output have their own
record; a left-only write leaves the right post-fader level at its power-on
value.

The live write form and the dump record form differ.  The live write pan
word is `(pan << 4) | 0x8`.  The dump record pan word is the raw signed pan
in −100..+100.

A split destination writes the source fader record for the addressed side.
Its live level word carries bit 2: `(tenths_db << 4) | 0x4`.  The bit is
present for both linked and split sources.  The bit is absent on a linked
destination.  The bit marks the mono cell in the live write form.  A split
cell pan writes no device word in the live form.  The side is the pan.
The split fader word updates the addressed side of the stand-alone
input-mix record.  The word carries the stored send level with the
destination trim applied.  The pair fader records update both members'
stand-alone records.  The fader-record words carry stored levels.
Mute- and solo-effective levels ride the matrix coefficients only.

The stand-alone dump record uses a different split shape.  Bit 3 of the
dump level word selects the split shape.  A split dump record carries two
side levels and no pan.  The two side levels are signed 12-bit tenths-dB
values packed across the two record words.  Example: the split dump record
`f88f 004c` decodes to left −12 dB and right −18 dB.  Example: the normal
dump record `fc40 001e` decodes to −6.0 dB and pan 30.

The `0x4000` matrix is the live mixer gain and is write-only.  The requested
dump does not contain it.  The `0x?a0`/`0x?c0`/`0x?e0` records in the output
blocks are the unit's stand-alone input-mix record; see Appendix A.  A live
matrix write does not update that record, and writing the record does not
change the audio.

### 4.4 Global registers

| Address | Meaning | Encoding |
|---|---|---|
| `0x3c00` | Reverb enable | 0/1 |
| `0x3c01` | Reverb type | algorithm index; wire numbering per DSP generation (see §4.4 note) |
| `0x3c02` | Reverb pre-delay | ms |
| `0x3c03` | Reverb low cut | Hz |
| `0x3c04` | Reverb room scale | 0.01 |
| `0x3c05` | Reverb attack | ms |
| `0x3c06` | Reverb hold | ms |
| `0x3c07` | Reverb release | ms |
| `0x3c08` | Reverb high cut | Hz |
| `0x3c09` | Reverb time | 0.1 s units |
| `0x3c0a` | Reverb high damp | Hz |
| `0x3c0b` | Reverb smoothness | 0..100 |
| `0x3c0c` | Reverb volume | 0.1 dB, signed |
| `0x3c0d` | Reverb width | 0..100 (0 = mono, 100 = stereo) |
| `0x3c20` | Echo enable | 0/1 |
| `0x3c21` | Echo type | 0 Stereo Echo, 1 Stereo Cross, 2 Pong Echo |
| `0x3c22` | Echo delay | 0.01 s |
| `0x3c23` | Echo feedback | % |
| `0x3c24` | Echo high cut | 0 Off, 1 16k, 2 12k, 3 8k, 4 4k, 5 2k |
| `0x3c25` | Echo volume | 0.1 dB, signed |
| `0x3c26` | Echo width | 0..100 (0 = mono, 100 = stereo) |
| `NN02` | output mode word | bit 0 mute; bit 1 monitor-muted (the inactive Main/Speaker B pair) |
| `0x3d00` | Monitor pair selector | DSP pair index 0–8 (0 = AN 1/2, 1 = AN 3/4, 2 = AN 5/6, 3 = Phones, 4 = SPDIF, 5 = AS 1/2, 6–8 = ADAT pairs) naming the active monitor pair; a capture word seeds the Main assignment pair |
| `0x3d01` | Output mute enable | 0 = the unit ignores every output mute; 1 = output mutes act |
| `0x3d02` | Main Dim amount | 0.1 dB, signed |
| `0x3d03` | Dim active | 0/1 |
| `0x3d04` | Main Recall level | 0.1 dB, signed |
| `0x3d20` | clock-source mirror, not used on the USB path | reads `0`; a clock change writes only the options word |
| `0x3d21` | rate index | 0–8 for 32k … 192k |
| `0x3d22` | word-clock output single speed | 0/1 |
| `0x3d40` | word-clock input termination | 0/1 |
| `0x3d41` | optical output format | 0 S/PDIF, 1 ADAT |
| `0x3d42` | S/PDIF professional | 0 consumer, 1 professional |
| `0x3d43` | Standalone-MIDI gate | writable 0/1 |
| `0x3d44` | unknown index/sentinel | writable; −1, 0 and 2 accepted |
| `0x3d45`, `0x3d46` | unknown | writable words |
| `0x3f00` | heartbeat / window | write: sequence; read (live upload): DSP-software version in the high byte |
| `0x3f98` | monitor mask; `0x83ff` with Mono, Cue `0xfc40 \| target \| channel`, `0xffff` idle | — |
| `0x3f9e` | monitor flags; bit 0 Talkback, bit 1 Mono Main Out, bit 2 Main Out mute, bit 5 External Input | — |

The requested dump emits only `0x3d00`–`0x3d04`, `0x3d20`–`0x3d22` and
`0x3d40`–`0x3d46`. `0x3d05`–`0x3d1f` and `0x3d23`–`0x3d3f` are not present.
The unknown words are preserved in the raw dump and are not written by the
backend.

The live upload carries word `0x3f00`.
The high byte is the DSP-software version word.
A measured value is `0x1a00` on a DSP software 26 unit.
The low byte identity is open.
The host reads the high byte as the version word for the reverb generation law.
The thresholds are in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §5.6.
Register `0x3c01` uses the current-generation wire numbering at DSP 25 and above.
Register `0x3c01` uses identity numbering below DSP 25.

Echo BPM is a host-side field: changing it rewrites `0x3c22`.

The global Mute master writes `0x3d01`: `1` lets every output mute act, `0`
makes the unit ignore all output mutes. The reference names the word
`Output Mute Enable Switch`.

The standalone-MIDI gate `0x3d43` enables the unit firmware's standalone
MIDI control. Gate on: the firmware interprets a Mackie Control subset
at the DIN ports (channel faders and V-Pots 1–8, channel/bank/row moves,
STOP = Dim, EQ = master mute, mute/select/rec per channel, F1–F6 =
Setup 1–6), plus channel-1 notes (`0x5d` Dim, `0x36`–`0x3b` Setup 1–6),
and sends LED/display feedback and notes to the surface. The firmware
always operates in View Submix mode in this state. Gate off: the DIN
ports forward to the host only. The UCX has no unit menu for this word. The host sets it: the
reference control is TotalMix FX `Options/Enable MIDI Control`, whose
state is stored in the Setups and kept when changing from online to
offline. Display models also expose the same word in the unit menu
(`Options, Hardware/Diagnosis, Standalone MIDI`). A gate change sends
word `0x3d43` with value 0 or 1 on products 6 and 10. Product 4 has
no such word (receive law, Appendix).

Mono Main Out writes `0x3f9e` bit 1 and `0x3f98 = 0x83ff`; switching it off
writes `0x3f9e` bit 1 clear and `0x3f98 = 0xffff`. It mixes the assigned
Main Out and Speaker B pairs; the Phones pairs keep their stereo signal.

Dim attenuates the assigned Main output fader values and sets `0x3d03 = 1`.
Speaker B follows only while Link to Main is enabled. The Phones output fader
values are not changed. Releasing Dim restores the saved fader values and
writes `0x3d03 = 0`.

Recall writes the Main output fader values (`0x1200`/`0x1300`) to the Main
Recall level in `0x3d04`; it has no trigger register. Speaker B follows only
while Link to Main is enabled.

Main Out and Speaker B assignment are host-side monitor bookkeeping.
Word `0x3d00` names the active monitor pair: the Main pair while Speaker B
is off and the Speaker B pair while Speaker B is on.
The unit stores the word verbatim.
A Main assignment change writes the word with the Main pair index.
A Speaker B assignment change also writes the word with the active pair.
A capture word seeds only the Main assignment pair.
Speaker B on/off and the Speaker B assignment carry no register.
A change writes the monitor-mute bit 1 of the affected `NN02` mode words.

Switching Speaker B on writes `NN02` bit 1 on the Main pair and clears it on
the Speaker B pair, then writes `0x3d00` with the Speaker B pair index.
Switching it off clears bit 1 on the Main pair and sets it on the Speaker B
pair, then writes `0x3d00` with the Main pair index.
Assigning Speaker B while inactive sets bit 1 on the new pair.
Clearing or moving the assignment clears bit 1 on the old pair.
Bit 0 is the output mute and is preserved in every mode-word write.

Mute FX is host-driven. It writes the Main
FX-return leaf only. Speaker B follows the Main FX return through the
field-`0x03` fanout. Speaker B is not a mute-FX target.
TotalControl's device path saves the FX-return levels (`NN03`) of both sides
of the assigned Main Out pair and the assigned Speaker B pair.  It writes
`0xFD76` (−65 dB) to them directly.  It restores the saved levels when
released.  Both monitor pairs are muted so the action stays in effect when
Main and Speaker B switch.  Phones and the other outputs keep their FX
returns.

External Input replaces both monitor submixes, Main Out and Speaker B, with a
hardware input pair. It zeroes every input and playback crosspoint of both
pairs, routes the selected input pair's left and right sources at the
configured gain, writes `0xFD76` to both FX returns of both pairs, and sets
`0x3f9e` bit 5. Releasing restores the monitor submixes from the channel
model, restores the saved FX-return levels and clears bit 5. Phones and the
other outputs keep their own mixes. The source is a stereo hardware-input
pair; playback sources are not eligible.  No source or routing records for
External Input exist at the model layer.  The crosspoint
zeroing above is the TotalControl device-layer behaviour.

PFL is a host-driven alternative to Solo for input channels. The selected
Cue/PFL output pair is rewritten to contain only the active PFL inputs at
unity; every other input and playback crosspoint in that pair is zeroed and
both FX returns are set to `0xFD76`. Releasing the last PFL input restores the
pair from the channel model and restores its FX returns. Under exclusive PFL a
second input pair replaces the active pair; the target stays cued and the FX
returns stay at `0xFD76` until the last PFL input is released. PFL has no
device flag; the monitor mask and other monitor flags are not changed.

Open items:

- Dim active `0x3d03` and the Recall trigger: the device holds the words.
  The writes are unconfirmed.
  A GUI capture of the Dim and Recall buttons decides the writes.

### 4.5 Setup store

The unit has six setup slots. The host stores its current internal mixer
state into slot `N` (`1..6`) with one global word:

```text
0x3f97 = 0x0910 + (N - 1)
```

The host does not upload a scene. The unit snapshots the state it currently
holds, including routing, faders, EQ, FX, references and options. Slots 1 and
2 are measured; the remaining slots use the same counter.

## 5. Channel topology

### 5.1 Inputs

```text
Mic 1, Mic 2, AN 3, AN 4, AN 5, AN 6, AN 7, AN 8,
SPDIF L, SPDIF R,
AS 1, AS 2, ADAT 3, ADAT 4, ADAT 5, ADAT 6, ADAT 7, ADAT 8
```

Inputs 1–4 are mono preamps. Inputs 5/6, 7/8, SPDIF and the ADAT pairs are
stereo pairs.

### 5.2 Outputs

The DSP pair order is Phones-first. The display row is the host application's order.

| Internal pair | Display row | Name | DSP pair |
|---|---|---|---|
| 0 | 4 | Phones 7/8 | 6 |
| 1 | 1 | AN1/2 | 0 |
| 2 | 2 | AN3/4 | 2 |
| 3 | 3 | AN5/6 | 4 |
| 4 | 5 | SPDIF | 8 |
| 5 | 6 | AS 1/2 | 10 |
| 6 | 7 | ADAT 3/4 | 12 |
| 7 | 8 | ADAT 5/6 | 14 |
| 8 | 9 | ADAT 7/8 | 16 |

### 5.3 Software playback

The playback row is:

```text
AN1/2, AN3/4, AN5/6, Phones 7/8, SPDIF,
AS 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8
```

Playback channels are numbered 0..17 in that row.

## 6. Input controls

### 6.1 Preamp

| Control | Inputs | Register |
|---|---|---|
| Gain | AN1–AN4 | `NN07`, 0.1 dB |
| 48 V | AN1/2 | `NN08`, 0/1 |
| Level | AN3/4 | `NN08`, 0/1/2 |
| Inst | AN3/4 | `NN09`, 0/1 |
| AutoSet | AN1/2 | `NN0A`, 0/1 |

Level values:

| Value | Label |
|---|---|
| 0 | −10 dBV |
| 1 | +4 dBu |
| 2 | LoGain |

Gain is reported back when the physical encoder moves: the IF1 state stream
carries `NN07` in 0.1 dB. AN1/2 step in 1 dB; AN3/4 step in 0.5 dB, stored as
raw half-dB units 0..24. 48 V, Level and Inst have no observed readback.

The range law for this product sets the maximum to 65 dB
on inputs 1 and 2.
The range law sets the maximum to 12 dB on inputs 3 and 4.
The range-law step is 1.0 dB by default.
The range-law step is 0.5 dB when the maximum is below 30 dB.
The flush multiplies the cell value by the field-5 descriptor factor.
The flush adds 0.5 and truncates toward zero to form the code.
The field-5 descriptor factor is 10.0.
One code is therefore 0.1 dB at the `NN07` register layer.
The analog step on inputs 1 and 2 is 1 dB.
The analog step on inputs 3 and 4 is 0.5 dB.
The Fireface UCX manual states the same steps.
The manual range is 10 to 65 dB in 1 dB steps plus a 0 dB setting on
inputs 1 and 2.
The manual range is 0 to 12 dB in 0.5 dB steps on inputs 3 and 4.

These fields are `device_read` at the model layer.  No wire
readback was observed for them.

The model carries an Input Pad field (`0x14`).  The field has
no device register.  The UCX device level therefore has no Pad.

### 6.2 Signal processing

| Control | Register | Encoding |
|---|---|---|
| Phase | `NN06` | 0/1 |
| MS processing | `NN05` | 0/1 |
| FX send | `NN01` | 0.1 dB, signed |

The unit has no register for these; the host computes them and rewrites
the affected sends:

- **Width** — the pair's 2x2 send matrix, rewritten only while the pair
  has a live send; with every send at -infinity the sweep writes nothing.
  Let `a = (1 + w) / 2` and `b = (1 - w) / 2`, with source gains `gl` and
  `gr`. One routing writes `(dsp L, src L) = gl*a`,
  `(dsp L, src R) = gr*b`, `(dsp R, src L) = gl*b` and
  `(dsp R, src R) = gr*a`. Each send occupies one matrix cell; no second
  copy is written. The `0x44xx` anchors are the same matrix family with
  the ADAT 7/8 submix (DSP outputs 16/17) selected.

  The law was measured from USB writes on the UCX with a -6 dB
  send: width `0.5` wrote `0.750`/`0.250`, width `0.0` wrote
  `0.500`/`0.500`, and width `-1.0` wrote `0`/`1` (swapped). This is a
  linear crossfade, not an equal-power law. The requested dump does not
  expose the live matrix, so a live width send is verified from the device
  writes, not from the dump. Width is stored per channel with no pair-state
  gate: a split pair member accepts its own width write, and a linked pair
  carries one value on both members.
- **MS Proc on software playback** — the playback's send words
  (`0x4020…`, `0x4120…`, `0x41A0…` families).  On hardware inputs a linked
  pair writes `NN05` on both channels and the same send recompute.  The
  mid/side encoder is applied before the width crossfade.  With source
  gains `gl`/`gr` and width `w`, the coefficients are
  `(L→L) = gl/2`, `(R→L) = gr*w/2`, `(L→R) = gl/2` and
  `(R→R) = -gr*w/2`.  The equal-gain case was measured from USB
  writes: width `1.0` gave `0.5`/`0.5`/`0.5`/`-0.5`, and width `0.5` gave
  `0.5`/`0.25`/`0.5`/`-0.25`.  MS Proc is stored per channel with no
  pair-state gate: a split pair member accepts its own MS Proc write, and a
  linked pair carries one value on both members.
- **Fader balance and pan** — a linked source pair into a linked destination
  uses the balance law: centre keeps both side gains, and balance `b` writes
  `left = G*(1 - max(b, 0))` and `right = G*(1 + min(b, 0))` with no cross
  cells. A mono source uses the equal-power pan into both linked and split
  destinations: centre writes `G/sqrt(2)` to each side, and hard left or
  right writes `G` to one side and `0` to the other. A linked source pair
  into a split destination writes the pair level to the selected mono block;
  the display leaf, the +6.02 dB offset and the hard-pan rule are in
  `TOTALCONTROL-GUI-SPEC.md` §8.1.1.

  The laws were measured from USB writes on the UCX. A mono input
  at -6 dB centre wrote `0.354370` to both cells, which is
  `0.500977 / sqrt(2)`; a linked pair at balance -0.5 wrote `0.500977` and
  `0.250580` on the two sides with no cross cells.
- **Talkback receive per output** and **No Trim** — host-side flags; they
  write nothing.  With a talkback source selected, enabling talkback on an
  output injects that source as ordinary send words into the output and dims
  the other active sends by the Dim setting (measured -20 dB on a -20 dB
  setting).  It also sets the FX-return level of each affected monitored
  output to `0xFD76` (`-65.0 dB`); the Reverb and Echo processors remain
  enabled.  The activation flag is a read-modify-write of `0x3f9e` bit 0,
  preserving bit 1 (Mono Main Out).  Releasing Talkback restores the prior
  send and FX-return words.
- **Trim** — a per-channel attenuation applied to every send (see
  `TOTALCONTROL-GUI-SPEC.md`).

**FX send** is an absolute level in 0.1 dB (`0x0000` = 0.0 dB, `NN01`).
A fader drag writes `0x0000` to the send and restores the knob value when
the drag ends; the send value itself is the knob value and does not track
the fader.  The post-fader coupling is not expressed in `NN01`.

**Playback FX send** uses one consecutive register per software-playback
channel: `0x47a0 + n` and `0x47e0 + n` for channel `n` (0..17). The value
is the amplifier word produced by `matrix_gain`; `0x0000` is off. A send
at the `-65.0 dB` off position writes `0x0000`, not a small non-zero
amplitude. The send expands per channel before the two registers are
written: the channel phase flag negates the linear value; a mono channel
scales it by 0.71 to both registers; a linked pair writes the linear
value to both registers from the even channel and only the second
register from the odd channel; linked M/S halves the value to both
registers and negates the second register from the odd channel.

### 6.2.1 Talkback activation

Talkback is a host-driven rewrite of the monitored sends. The source route
uses a four-word block per side. For a hardware input at zero-based index
`i`, the Talkback block is:

For a receiving DSP output `D` and hardware input index `i`:

| Field | Address |
|---|---|
| source level | `((0x12 + D) << 8) \| (0xE0 + i)` |
| source pan | the same address, second word |
| source send | `0x4000 + D * 0x40 + i` |

Each receiving side has its own block. A linked output pair writes the block
for both DSP outputs and takes the pair value from the left side. A split
output pair writes only the receiving side; changing a receive flag while
Talkback is active writes or clears that side's block immediately. A split
AN 1/2 pair with only AN 1 receiving therefore wrote `0x12e0` and `0x4000`,
not `0x13e0` or `0x4040`.

The measured Phones 1 receiver had DSP output 2, so its 18 inputs occupied
`0x14e0..0x14f1` and `0x4080..0x4091`. The addresses move with the receiving
output; they are not fixed to Phones 1. Level and pan are written as two
consecutive words at the same address; pan is `(pan << 4) | 0x8`, with
`0x0008` at centre, `0xF9C8` hard left and `0x0648` hard right.

The source send is a matrix coefficient. At source fader `0 dB` and pan
centre it is `0x8B33`; `-6 dB` is `0x2CE8`, `-20 dB` is `0x08F5`, and
`-21 dB` is `0x07FC`. The coefficient is the matrix encoding of the source
fader gain multiplied by the equal-power pan gain. At `-65 dB` the source
block is omitted. The source level word remained `0xD760` (`-65.0 dB`) in
the measured Phones 1 routing; the route gain is carried by the companion
matrix word.

The source block is followed by the attenuated active sends and the FX
returns. A normal ON/OFF burst is 60 bytes (15 words). The periodic monitor
refresh described below can add a leading `0x3f98` word to the same transfer,
making it 64 bytes. With no active sends, the burst is shorter. When
the Listenback source is the same input as the Talkback source, no source
block is written; the captured form is 36 bytes, containing only the
active sends, FX returns and `0x3f9e`.

The activation sequence also:

- attenuates active sends into the Talkback-receiving outputs by the
  Talkback Dim amount, and active sends into Main by the Listenback Dim
  amount;
- writes each affected output's FX-return level (`0x1203`, `0x1303`, …) to
  `0xFD76` (`-65.0 dB`), without disabling the Reverb or Echo processors;
- sets bit 0 of `0x3f9e` with a read-modify-write, preserving bit 1 (Mono
  Main Out).

A `0 dB` Dim writes no active-send word at all. At `-65 dB` the affected
send is `0x0000`. Listenback Dim is independent of the Listenback input:
with the input at `None`, Main sends still use the configured Listenback Dim.

Listenback with a different source adds a second source block at the Main
output's DSP addresses: `0x12e0 + i` / `0x13e0 + i` with matrix
`0x4000 + i` / `0x4040 + i` when Main is DSP 0. With the same source as
Talkback, only the first source block is present.

Deactivation restores the words captured before activation and clears bit 0.
A source change while Talkback is inactive emitted a 4-byte
`0x0001 = 0x0000` cleanup in the measured scene; a live source change also
rewrote the old and new source blocks. A `None` source emits no activation
burst.

The host rewrites the monitor mask (`0x3f98`) and the monitor flags
(`0x3f9e`) together every 1.5–1.9 s while it is connected. `0x3f98` is
`0x83ff` while Mono Main Out is active, `0xffff` while idle, and with Cue
active it is `0xfc40`, plus `0x80` when the Cue/PFL target is not Main, plus
the zero-based DSP output channel being cued. The refresh is independent of
Talkback and can share a USB transfer with an unrelated burst.

### 6.3 Mute, solo and stereo mode

| Control | Behaviour |
|---|---|
| Mute | `NN00 = 1`; active sends are zeroed and restored on unmute |
| Solo | host-side monitoring state; no solo register |
| Stereo mode | `NN02`, 0 mono / 1 stereo |

Solo writes no device word of its own. With active sends, solo and unsolo
rewrite the affected send cells; with no active send, the toggle produces no
host-to-device traffic.

An input-pair link or split writes `NN02` on both channels, for example
`0x0402` and `0x0502` for inputs 5/6. It writes no matrix cell; the cell
rebuild is host-side.

### 6.4 Mode buttons

Stereo, 48 V, Inst, AutoSet and Phase are per-channel states. Link state is
`NN02`. The linked-pair parameter rules are defined in
[`TOTALCONTROL-OSC-SPEC.md`](TOTALCONTROL-OSC-SPEC.md) §11.

## 7. Output controls

### 7.1 Volume, balance and mute

| Control | Register | Encoding |
|---|---|---|
| Volume | `NN00` | 0.1 dB, signed; −650 = −∞ |
| Balance | `NN01` | −100..+100 |
| Mute | `NN02` | 0/1 |
| Stereo mode | `NN04` | 0 mono / 1 stereo |

The front-panel VOLUME encoder writes the `NN00` registers of the output
selected on the unit's display (`L.1`–`L.6`, `PH`, `SP`, `A.1`–`A.8`). The
selection is independent of the Control Room Main and Phones assignments;
`PH` always addresses channels 7/8.

Balance writes the same value to both channels of a linked pair. It is
independent of the pair volume.

Volume and mute are independent. A volume write stores the `NN00` fader word
even while the output is muted (`NN02 = 1`). Mute does not zero or defer the
fader. A scene restore or a fader move on a muted output leaves the unit's
fader at the stored level, so the startup comparison reads it back in
agreement.

Balance addresses:

```text
AN1/2       0x1201 / 0x1301
AN3/4       0x1401 / 0x1501
AN5/6       0x1601 / 0x1701
Phones 7/8  0x1801 / 0x1901
SPDIF       0x1a01 / 0x1b01
ADAT 1/2    0x1c01 / 0x1d01
ADAT 3/4    0x1e01 / 0x1f01
ADAT 5/6    0x2001 / 0x2101
ADAT 7/8    0x2201 / 0x2301
```

### 7.2 FX Return

`NN03` sets the effect return for one output channel: 0.1 dB, signed,
−65.0..0.0 dB. A linked pair writes both channels; writing either side
updates both registers in the state dump. Values above 0.0 dB are ignored by
the unit.

### 7.3 Loopback

Loopback uses EP0 request `0x15`:

```text
value = 1 on, 0 off
index = DSP output channel 0..17
```

The flag is per DSP output channel. A split output pair writes one index; a
linked pair writes both indices and uses the left side as the pair value. The
whole 30-entry bank is available; the host application refreshes all 30 entries when it
changes a loopback state.

### 7.4 Cue

Cue copies the selected hardware output channel's submix to the Cue/PFL
target. The target is chosen in the application; it is not encoded by the Cue
button. The target selector `CueToChannel` value 0 is the current Main Out
assignment and values 1..4 are the Phones 1..4 assignments. The host replaces
the target's input and playback fader records and matrix crosspoints, sets
both target FX returns to `0xFD76` (`-65.0 dB`), and writes the monitor mask.
Releasing Cue restores the target from the channel model, restores the saved
FX-return levels, and returns `0x3f98` to idle.

The source is one output channel. A linked pair carries one stereo submix:
its left and right cells feed the target's left and right sides. A split pair
carries one mono submix on the selected side: that side's cells feed both
target sides. The cue latch is set on the selected side; a linked pair sets
both DSP sides because it is one output.

The monitor mask is `0xfc40`, plus `0x80` when the target is not Main, plus
the zero-based DSP output channel being cued. Examples: Cue on AN1/2
(DSP 0) to Main is `0xfc40`; the same source to Phones is `0xfcc0`; Cue on
AN5/6 (DSP 4) to Phones is `0xfcc4`; Cue on the odd side of a split AN5/6
(DSP 5) to Phones is `0xfcc5`.

The ALSA simple-mixer backend exposes the matrix but not the monitor mask or
FX returns, so its Cue implementation is limited to the target matrix copy.

### 7.5 Phase and No Trim

Each hardware output side has its own phase register: left at `base + 0x07`,
right at `base + 0x107`, with `base = 0x12 + 2 x pair`. The value is `1` for
inverted, `0` for normal.

| Pair | Ø L | Ø R |
|---|---|---|
| AN 1/2 | `0x1207` | `0x1307` |
| AN 3/4 | `0x1407` | `0x1507` |
| AN 5/6 | `0x1607` | `0x1707` |
| Phones 7/8 / Main | `0x1807` | `0x1907` |
| SPDIF | `0x1a07` | `0x1b07` |
| ADAT 1/2 … 7/8 | `0x1c07` … `0x2307` | `+0x100` |

No Trim is a host-side flag per output channel: sends into a No-Trim
destination use a trim factor of 1, so Trim Gain changes leave that
destination untouched.

## 8. Equalizer and low cut

EQ and low cut are available on every hardware input and every hardware
output.

### 8.1 EQ

| Parameter | Range | Register |
|---|---|---|
| Enable | on/off | `NN40` |
| Band 1 type | Bell, Shelf | `NN41` |
| Band 1 gain | ±20 dB | `NN42` |
| Band 1 frequency | 20 Hz..20 kHz | `NN43` |
| Band 1 Q | 0.7..5.0 | `NN44` |
| Band 2 gain | ±20 dB | `NN45` |
| Band 2 frequency | 20 Hz..20 kHz | `NN46` |
| Band 2 Q | 0.7..5.0 | `NN47` |
| Band 3 type | Bell, Shelf, Low Pass | `NN48` |
| Band 3 gain | ±20 dB | `NN49` |
| Band 3 frequency | 20 Hz..20 kHz | `NN4a` |
| Band 3 Q | 0.7..5.0 | `NN4b` |

The writer maps frequency directly in Hz and Q as Q × 10.

The band 3 type enumeration is not settled.  The descriptor
maximum for the type field is 1.0.  Values 2 and 3 are accepted.
TotalControl writes 2 for Low Pass. The type selector offers Bell
and Shelf on bands 1 and 3 only (the 1.0 descriptor maximum on
both bands); Low Pass on band 3 is a register value the selector
does not offer.

### 8.2 Low cut

| Parameter | Range | Register |
|---|---|---|
| Enable | on/off | `NN20` |
| Frequency | 20..500 Hz | `NN21` |
| Slope | 6/12/18/24 dB/oct | `NN22` |

The slope writer maps 6/12/18/24 to 0/1/2/3.

A linked input pair exposes one EQ/low-cut block to the host: writing either
side updates both `NN20`–`NN22` and `NN40`–`NN4b` registers, and the device
keeps the last value written. The left channel is the reference; the GUI and
the scene carry the same values on both sides.

## 9. Dynamics and AutoLevel

Dynamics are available on every hardware input and every hardware output.

| Parameter | Range | Register | Encoding |
|---|---|---|---|
| Dynamics enable | on/off | `NN60` | 0/1 |
| CompEx gain | −30..+30 dB | `NN61` | 0.1 dB, signed |
| CompEx attack | 0..200 ms | `NN62` | ms, raw |
| CompEx release | 100..999 ms | `NN63` | ms, raw |
| Compressor threshold | −60..0 dB | `NN64` | 0.1 dB, signed |
| Compressor ratio | 1..10 | `NN65` | × 10 |
| Expander threshold | −99..−20 dB | `NN66` | 0.1 dB, signed |
| Expander ratio | 1..10 | `NN67` | × 10 |
| AutoLevel enable | on/off | `NN80` | 0/1 |
| AutoLevel max gain | 0..18 dB | `NN81` | 0.1 dB |
| AutoLevel headroom | 3..12 dB | `NN82` | 0.1 dB |
| AutoLevel rise time | 0.1..9.9 s | `NN83` | 0.1 s |

Gain, attack and release are shared between compressor and expander.
Attack and release are stored as raw milliseconds.
The flush scales the stored value by factor 1 only.

## 10. FX bus

The Reverb and Echo registers are listed in §4.4.

- Reverb: enable, type, pre-delay, low cut, room scale, high cut, smoothness,
  volume, width.
- Echo: enable, type, delay, feedback, high cut, volume, width.
- Each output has an FX Return level (`NN03`).

The output meter pages carry two extra power channels for the FX bus and two
extra peak words at meter offsets 232..239. The FX values follow the FX send
level.

The backend applies the whole Reverb block and the whole Echo block in one
IF1 burst each.

## 11. Clock, rate and options

### 11.1 Rate family

| Term | Context | Definition |
|---|---|---|
| ISO rate sequence | every engine start | one DDS divisor word for the target family, then the family selector; the actual clock |
| Windows settings-dialog rate apply | stream idle | the full apply: options word (§11.5), level word (`0x17/0x0fc0`), four-word `0x1b` DDS quad |
| IF5 connect preload | connect | the four-word DDS quad in the interrupt connect sequence (§11.3) |
| base-rate family | 0, 1, 2 | the DDS divisor group: 0 = 32/64/128 kHz, 1 = 44.1/88.2/176.4 kHz, 2 = 48/96/192 kHz |
| band | 1x, 2x, 4x | the streaming multiplier, selected by the alternate setting |

The family word is request `0x10`, index 48, value `family << 4`. The
nine supported rates, their write words and their status readback:

| Rate | Family | Band | Family word | DDS `0x1b` wValue / wIndex | Rate status `0x19` (§11.6) | State-word index (§11.7) |
|---|---|---|---|---|---|---|
| 32 000 | 0 | 1x | `0x0000` | `0xc350` / `0x0000` | `0x0184` | 0 |
| 44 100 | 1 | 1x | `0x0010` | `0x8db9` / `0x2d01` | `0x0984` | 1 |
| 48 000 | 2 | 1x | `0x0020` | `0x8235` / `0x5502` | `0x1184` | 2 |
| 64 000 | 0 | 2x | `0x0000` | `0xc350` / `0x0000` | `0x2184` | 4 |
| 88 200 | 1 | 2x | `0x0010` | `0x8db9` / `0x2d01` | `0x2984` | 5 |
| 96 000 | 2 | 2x | `0x0020` | `0x8235` / `0x5502` | `0x3184` | 6 |
| 128 000 | 0 | 4x | `0x0000` | `0xc350` / `0x0000` | `0x4184` | 8 |
| 176 400 | 1 | 4x | `0x0010` | `0x8db9` / `0x2d01` | `0x4984` | 9 |
| 192 000 | 2 | 4x | `0x0020` | `0x8235` / `0x5502` | `0x5184` | 10 |

The DDS divisor word depends only on the family; the band multiplier
follows the streaming alternate setting.

The ISO rate sequence writes two EP0 words:

| Order | Request | wValue | wIndex |
|---|---|---|---|
| 1 | `0x1b` | high16(p1) | (p1 & 0xff00) \| family |
| 2 | `0x10` | family << 4 | 0x0030 |

p1 = 0x5f5e10000000 / rate, shifted left 1 above 57000 Hz and left 2
above 114000 Hz. The sequence is written on every engine start: a fresh
start, a same-rate repeat, a rate change, a resume and a recovery. The
options word is not part of the sequence; settings writes own it. The
driver re-sends the family's last host-written DDS word, so a pitched clock
survives a restart; a family with no host word uses its nominal divisor.

The Windows settings-dialog rate apply and the IF5 connect preload write
the four-word DDS quad; the fourth word is the 50 kHz family (`0x7d00` /
`0x0003`). The ISO rate sequence sends one target-family word; the UCX
interrupt rate change sends none.

Verified across all nine rates on the UCX (firmware 49) with direct-ALSA
starts: every start writes one DDS word and one family word, writes no
options word, and the measured device clock matches the requested rate at
1x, 2x and 4x. The output lead absorbs the transition silence, and
recovery is clean.

### 11.2 Clock source

The clock index is written with request `0x10`:

```text
value = index << 1
mask  = 0x0006
```

| Index | Source |
|---|---|
| 0 | Internal |
| 1 | SPDIF Coaxial |
| 2 | Optical |
| 3 | Word Clock |

The unit has no LTC source. The clock field is bits 0–2, encoded as the
source index shifted left one: 0, 2, 4 and 6.

The settings-path form (internal type 3) sends
register `0x10` with `wIndex 0x5cf` and encodes Internal as field
value 1 (bit 0 set, index 0); SPDIF coaxial 2, Optical 4 and Word
Clock 6 agree with the table above.
Full law: [FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5.

### 11.3 Connect initialisation

1. `SET_CONFIGURATION`
2. `SET_INTERFACE(5, 1)`
3. 60 × `0x16`, value 0 (indices 0..29 and 32..61)
4. 4 × `0x1b` clock quad (the IF5 connect preload)
5. `0x10/0x05ff = 0x0028` (`0x0018` in a later capture; §12.4).
   The value is rate family plus termination. The Windows host writes it;
   the Linux driver leaves this device setting to the host application.
6. `0x17/0x0fc0 = 0x3c00`. The Windows/UC gain-reference word; the UCX
   ignores its level fields. The Linux driver leaves it to the host
   application.
7. the `0x10/0x3000` and `0x10/0x0800` group (sequence below)
8. 30 × `0x15` loopback bank
9. `0x3f99 = 0x0812`
10. 1087-word bulk scene

The `0x1b` quad is:

```text
(wValue 0xc350, wIndex 0x0000)
(0x8db9, 0x2d01)
(0x8235, 0x5502)
(0x7d00, 0x0003)
```

These are the same four DDS words as the UC. A pitch change on the interrupt
transport scales the quad as `base / (1 + pitch / 100)` and writes all four
words. The control is the host varispeed setting, not the family selection
in §11.1. The four words are the four base-rate family divisors: 32 kHz,
44.1 kHz, 48 kHz and 50 kHz (family 0..3); the fourth word is the 50 kHz
divisor, verified by the UC pitch capture where it tracks the 48 kHz word
at 25/24. The ISO pitch path writes one active-family word. The ISO rate
sequence does not use the quad: it sends the active family's stored word on
every start (§11.1).

The driver clamps the active family's word to the pitch envelope
(DRIVER-DESIGN §4.1.1): the programmed clock stays at or below the band's
packet capacity (`8000 × max_frames`). At 192 kHz the positive range ends at
+4.1667 %; every other rate carries the full ±5 %. The clamp is counted by
`pitch_clamps` and returned in the vendor write's value/index. The other
families' words pass untouched.

The mode group (item 7) writes, in order:

```text
0x10/0x3000 = 0x0000
0x10/0x3000 = 0x0000
0x10/0x0800 = 0x0800
0x10/0x0800 = 0x0000
0x10/0x3000 = 0x2000
   (gap of about 110 ms, the interface-reselect settle)
0x10/0x3000 = 0x0000
0x10/0x0800 = 0x0800   (five writes over about 40 ms)
```

The sequence, values and gap are capture-verified; the bit semantics are
an open item (§12.4).

### 11.4 Application reconnect

When the host application opens with the USB driver already attached, it does not
reissue `SET_CONFIGURATION`, `SET_INTERFACE` or the `0x16`/`0x1b` vendor
initialisation. It writes:

1. 30 × `0x15` loopback bank, indices 0..29, value 0;
2. a 1106-word bulk scene in 18 bursts: 17 × 252 bytes and 140 bytes;
3. the normal heartbeat.

The scene begins with the fader/matrix records and ends with the global FX and
monitor words.

### 11.5 Options word

Request `0x10`, index 1487, carries the unit's options as one word. A write
carries the bits in `wValue` and the mask in `wIndex`.

| Bits | Mask | Meaning | Values |
|---|---|---|---|
| 0–2 | `0x0007` | clock source | 0 Internal, 2 SPDIF coaxial, 4 Optical, 6 Word Clock |
| 3 | `0x0008` | word-clock input termination | 0 off, 1 75 Ω on |
| 4–5 | `0x0030` | base rate family | 0 32k, 1 44.1k, 2 48k, 3 50k |
| 6 | `0x0040` | word-clock output single speed | 0 off, 1 on |
| 7 | `0x0080` | SPDIF professional | 0 consumer, 1 professional |
| 8 | `0x0100` | record dry | 0 EQ + D in the record path, 1 dry (raw capture) |
| 9 | `0x0200` | always 1 in captured words | purpose unknown |
| 10 | `0x0400` | optical output | 0 ADAT, 1 SPDIF |
| 11 | `0x0800` | MIDI on | 0 off, 1 on |
| 12–13 | `0x3000` | always 0 in captured words | — |
| 14 | `0x4000` | always 1 in captured words | purpose unknown |
| 15 | `0x8000` | large buffer (more than 32 blocks) | 0 ISO, 1 interrupt |

The options mask is `0x05cf` (bits 0–3, 6, 7, 8 and 10). The combined
options and rate-family mask is `0x05ff` (`0x05cf | 0x0030`). Bits 9 and
11–15 are outside both masks and are preserved by every host write.

Bit 8 is record dry. Set means the capture is the raw input without the
input EQ and dynamics. Clear means EQ + D for Record is in the capture path.
The manual's "EQ + D for Record" checkbox is therefore the inverse of the
bit: checked writes bit 8 clear.

Bit 10 set means optical SPDIF; clear means optical ADAT.

The clock source is bits 0–2, encoded as the §11.2 index multiplied by two:
0 Internal, 2 SPDIF coaxial, 4 Optical, 6 Word Clock. The `0x3d20` mirror
reads that value divided by two (0–3). The clock field is three bits.

The macOS Fireface USB Settings app writes an alias at index `0x47cf`
(`0x46cf` on the UC). The alias encodes internal clock as 1 instead of 0 and
always sets bits 9 and 14 (`0x4200`). The device/Windows word at `0x05cf`
uses 0 for internal and does not set `0x4200`. The option bits are otherwise
the same. The `0x4000` index bit is a write alias/strobe.

The connect word `0x10/0x05ff = 0x0028` is rate family 2 (48 kHz) plus
termination. The later `0x0018` is rate family 1 (44.1 kHz) plus termination.
It is not a buffer or latency value. Its mask includes the options, so the
constant value clears them; the Windows host writes the user's settings
afterwards. The Linux driver leaves the options to the host application.

The level word `0x17/0x0fc0` is the Windows/UC gain-reference word. The UCX
ignores its level fields; the UCX reference levels are the per-channel
`0x1208`, `0x1308`, `0x1408`, `0x1508`, `0x1608`, `0x1708` and `0x1808`
registers. The host application writes those levels; the Linux driver does
not write the level word.

The group-write shape is verified.  Inputs 4–7 rewrite on a group-0 write
of 4 or more.  Outputs 0–5 rewrite on a group-2 write below 6.  The
The descriptor register for output field 4 is register 6.  A USB
capture of an output reference-level change shows one frame carrying
registers `0x1208` through `0x1708` with one shared index value (0, 1 or
2).  The device-object packing maps descriptor register 6 onto the
`0x1208` family.

The settings dialog applies each option as a full-word write under
`0x05cf`. A USBPcap capture records individual toggles of bits 3, 6, 7, 8
and 10, and clock source changes in bits 0–2. The read form returns the
options plus the bits above `0x05cf` (measured on firmware 46). The raw
readback is never written back; only the masked bits are written.

The host reads the options at open and keeps the live values over a stale
scene. The reference levels have no readback and are written from the device
settings at connect.

### 11.6 Rate status word

Request `0x19` (IN, 4 bytes) returns the rate status word:

| Bits | Field | Encoding |
|---|---|---|
| 0–1 | readiness | 0 = ready; readiness is polled until these bits clear |
| 2 | constant 1 | set at every rate and engine state observed |
| 7–8 | constant 1 | set at every rate and engine state observed |
| 11–12 | base-rate family | 0 = 32 kHz, 1 = 44.1 kHz, 2 = 48 kHz |
| 13–14 | band multiplier | 0 = 1x, 1 = 2x, 2 = 4x |

The stable fields are readiness in bits 0–1 and the family/band in bits
11–14. Decode those fields; do not compare the whole word. The constant
bits are not identical across transports: on the ISO path 44.1 kHz
returns `0x0884`, while the interrupt-path table below gives `0x0984`.
The family (bits 11–12) and band (bits 13–14) fields agree. The word
tracks the device's actual rate during streaming rate changes. The
state-word rate index (§11.7) is the transport-independent fallback used
by the driver when the 0x19 word is not available. A family change under
a band change passes
through the old family's multiplier state: 44.1 → 192 kHz shows 176.4 kHz
transiently in the status word.

Open items:

- Bits 0–1 never asserted in live rate-switch captures (54 µs sampling,
  260k reads), at idle, or with the engine stopped. The busy window, if
  any, is unobserved; a cold-init capture decides it.
- The meaning of the constant bits 2, 7, 8 is unknown; they are
  invariant across rate and engine state.

### 11.7 State word rate readback

| Term | Address/shape | Definition |
|---|---|---|
| state word | request `0x11` IN, 4 bytes | the device's clock-source and rate state |
| rate index | state word bits 24–31 on internal clock | index into the rate table below |

The state word layout is the UC state word layout (UC spec §9.1). On
internal clock the top byte is the rate index: `family | (band << 2)`,
with family 0 = 32 kHz, 1 = 44.1 kHz, 2/3 = 48 kHz, and bit 26 = 2x,
bit 27 = 4x. The host reads this byte as the device rate.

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

The top-byte readback is the host's device-rate confirmation. Verified on
the UCX at 32 and 96 kHz through the device-rate pending feedback; the
full nine-rate index sweep is verified on the UC (UC spec §9.1). The rate
status word (§11.6) carries the same family and band state with the
readiness bits.

### 11.8 Input sync state

The state word also reports each digital input's lock and sync state, the
active clock source and the rate most recently seen on each input.

| Bits | Field | Encoding |
|---|---|---|
| 0 | S/PDIF coaxial lock | 1 = locked |
| 1 | optical lock | 1 = locked |
| 2 | word-clock lock | 1 = locked |
| 4 | S/PDIF coaxial sync | 1 = in sync |
| 5 | optical sync | 1 = in sync |
| 6 | word-clock sync | 1 = in sync |
| 9–11 | active clock source | 7 internal, 1 S/PDIF coaxial, 2 optical, 3 word clock |
| 12–15 | S/PDIF coaxial rate index | §11.7 table |
| 16–19 | optical rate index | §11.7 table |
| 20–23 | word-clock rate index | §11.7 table |
| 24–27 | active rate index | §11.7 table |

Measured on the desk at 48 kHz. On the internal clock the word was
`0x02f02f11`: active clock 7, coaxial lock and sync set, coaxial rate
index 2. Selecting the coaxial source changed the active clock field to 1
while the lock, sync and coaxial rate fields remained set.

The input status shows a source only when its lock bit is set or its rate
index is neither `0` nor `15`. The optical field reads `0` with no signal;
the word-clock field reads `15`. A locked index `0` is a 32 kHz input.

Open items:

- Optical and word-clock lock, sync and rate fields have no external
  source measurement yet.

## 12. Streaming

### 12.1 ISO interface 0

| Rate class | Alt | Words/frame | Packet frames | IN max packet | OUT max packet |
|---|---|---|---|---|---|
| 1x | 1 | 18 | 8 | 508 | 532 |
| 2x | 2 | 14 | 16 | 732 | 780 |
| 4x | 3 | 12 | 32 | 1208 | 1304 |

Input packet:

- 4-byte header: bits 0..4 frame count, bits 5..17 position (1x; widens at
  2x/4x), bits 21..31 phase;
- block/planar 32-bit samples;
- `iso_packets` ISO packets per URB (1..8, default 4), one per microframe.

The position is a free-running counter wrapping at 8192 at 1x (13-bit,
bits 5..17), 16384 at 2x (14-bit, bits 5..18) and 32768 at 4x (15-bit,
bits 5..19).  The phase is an 11-bit field (bits 21..31) at every rate
band, counting 60 MHz ticks (16.667 ns); the value wraps at
`tps = 60000000/rate` ticks per sample (1250 at 48 kHz, 1360.5 at 44.1 kHz,
625 at 96 kHz, 312.5 at 192 kHz) and advances one microframe per packet mod
tps, independent of the frame count.  The exact position at the packet
boundary is `pos + phase/tps` (the device is ahead by the owed fraction;
the add pays it at the wrap).  The bits between the position field and bit
21 are unknown.  The 2x/4x position widening and the phase field need
device confirmation (§12.4).

Output packet:

- interleaved `lead_word + nch float32` frames;
- every lead word is written; it is the stream position the frame plays at,
  modulo the ring;
- the ring wraps at 8192 at 1x, 16384 at 2x and 32768 at 4x.

### 12.2 Interrupt interface 5

- Alt 1: 1x rates (44.1/48 kHz verified), 18 words/frame, 576 B packets.
- Alt 2: 2x, 14 words/frame (ADAT SMUX).
- Alt 3: 4x, two endpoints, 6 words each.
- S32 samples, no ISO header.
- The URB is a fixed number of 8/16/32-frame blocks. `ucx_if5_frames`
  sets the 1x frame count (default 16, two blocks); the 2x and 4x URBs are
  twice and four times as long, so 16/32/64 frames. Two URBs are queued:
  32/64/128 frames.
- The measured device round trip is 106/176/320 frames at 1x/2x/4x. The
  two-URB queue is 32/64/128 frames; the unit is 74/112/192 frames. The
  unit split is symmetric: 37/37, 56/56, 96/96 frames.

Alt 1 is selected once at connect and 1x streams on it.
Alt 2/3 carry the 2x/4x bands. The exact selection order at 2x/4x is
an open item (§12.4).

### 12.3 Stream setup

ISO path (interface 0), the shipped init:

```text
channel init 0x16 (18 inputs and 18 playback channels), value 1 (float32)
settings     0x10 value 0x0800 index 0xb800
enable       0x20 value 0x0001 index 0x0000
```

Interrupt path (interface 5): SET_INTERFACE(5, alt 1), then the connect
driver block in order (E2b replug capture):

| Count | Request | wIndex | wValue | Role |
|---|---|---|---|---|
| 60 | `0x16` | 0..29, 32..61 | 0x0000 | channel init, S32 |
| 1 | `0x1b` | 0x0000 | 0xc350 | DDS/clock quad, word 0 |
| 1 | `0x1b` | 0x2d01 | 0x8db9 | word 1 |
| 1 | `0x1b` | 0x5502 | 0x8235 | word 2 |
| 1 | `0x1b` | 0x0003 | 0x7d00 | word 3 |
| 1 | `0x10` | 0x05ff | 0x0028 | settings |
| 1 | `0x17` | 0x0fc0 | 0x3c00 | gain reference |
| 2 | `0x10` | 0x3000 | 0x0000 | settings group |
| 1 | `0x10` | 0x0800 | 0x0800 | settings group |
| 1 | `0x10` | 0x0800 | 0x0000 | settings group |
| 1 | `0x10` | 0x3000 | 0x2000 | settings group |
| — | — | — | — | 100 ms settle |
| 1 | `0x10` | 0x3000 | 0x0000 | settings group |
| 5 | `0x10` | 0x0800 | 0x0800 | settings group |

The `0x16` value follows the wire-format pairing (0 = S32, 1 = float32).
The DDS quad is written at connect. A streaming rate change writes the
family word only (the UCX interrupt form, DRIVER-DESIGN §7); the host
settings apply rewrites the DDS quad. The settings-group field semantics
are an open item (§12.4).

Interrupt stream start:

```text
settings 0x10  0x8000 / 0x8000
0x1d           0x0000 / 0x0000
unmute mask    request 0x14
```

Interrupt stream stop:

```text
mute mask      request 0x13
```

The playback mask covers channels 2..31. Channel bit `n` is mask bit `n+2`.

### 12.4 Open streaming items

1. The 2x/4x alternate selection on interface 5: the device enumerates
   alt 1/2/3. Alt 1 carries 18 input words, alt 2 carries 14, and alt 3
   carries two input endpoints of 6 words. The Linux IF5 path selects
   alt 2 at 88.2/96 kHz and alt 3 at 176.4/192 kHz and streams duplex
   cleanly (28/28 checks). The exact selection
   order is not captured.
2. Settings-group field semantics: the `0x10` indices 0x3000/0x0800
   connect sequence, values and the ~110 ms gap are capture-verified
   (§11.3). The captured writes carry bit 11 (`0x0800`) and bit 13
   (`0x2000`); their relation to the options-word fields written under
   the same masks (§11.5) is unknown.
3. The `0x10/0x05ff` connect word varies between captures: `0x0028`
   (40) and `0x0018` (24). Hypothesis: the host streaming buffer or
   latency setting in samples. A capture that varies the host buffer
   setting decides it.
4. The level word `0x17/0x0fc0`: observed `0x3c00` and `0x3d00`
   (bit 8 of the word). The bit layout is unknown; a settings-dialog
   capture changing one level control at a time decides it. The interrupt
   settings apply writes it (`0x3c00`) after the options word and before
   the DDS quad; the TCS settings path does not rewrite it.
5. Optional audible characterization of the rate transition: the
   two-word ISO rate sequence (§11.1) is bench-verified — the device
   cadence follows the requested rate across family and band changes with
   the output lead intact. An analog output capture across a tone-playing
   round-trip measures the audible gap.
7. Load telemetry emission slot: arrays A/B (§3.2) emit on `0x8d` at
   about 50 words per second. The emission slot sticks at rest and
   rotates under dynamics or Auto Level load. The slot-selection law
   and the meaning of the emitted bytes are unknown. Captures that
   vary one strip feature at a time and record the slot sequence
   decide the law. Array B's nonzero condition is also unmeasured.
8. ISO position-counter rate-band scaling: the position field width and
   modulus widen to 14-bit / 16384 at 2x and 15-bit / 32768 at 4x; the
   phase field is fixed 11-bit (bits 21-31) at every band, a 60 MHz
   accumulator. The 1x layout (13-bit / 8192) is capture-verified; a 2x/4x
   ISO capture confirms the wider bands and the phase field. The driver
   implements the widening and the fixed phase field.

## 13. Metering

The meter endpoint is IF1 IN `0x85`. A packet is 244 bytes.
A capture on the current USB firmware (49) shows 244-byte transfers
throughout. The packet length did not grow with the firmware update.

The device publishes the five banks continuously at about 30 Hz per bank
(about 149 packets/s, USBPcap capture); the host consumes at its own rate.

| Bytes | Contents |
|---|---|
| 0..159 | 20 little-endian `u64` mean-square values: 18 channel values, then two FX bus values |
| 160..231 | 18 little-endian `u32` channel peak values |
| 232..239 | two little-endian `u32` FX bus peak values |
| 240..243 | tag |

The two FX values are zero on input and playback pages. On output pages they
follow the FX send level and are meter data, not protocol status. An FX peak
at full scale (`2^27`) is the overload indication; there is no separate
overload flag register.

| Tag | Bank |
|---|---|
| `0x11111111` | input, post-effects |
| `0x55555555` | input, pre-effects |
| `0x22222222` | software playback |
| `0x33333333` | output, pre-effects |
| `0x66666666` | output, post-effects |

The input and output pages form a pre-effects/post-effects pair each.
The host application's Post FX meter switch selects between them; the
selection is host-side. Playback has one page.

Scales:

```text
power dBFS = 10 * log10(power / 2^55)
peak  dBFS = 20 * log10(peak  / 2^27)
power <= 31 = below range
peak == 0   = below range
```

The standard tap uses the pre-effects pages: input `0x55555555` and output
`0x33333333`. The Post FX tap uses the post-effects pages: input
`0x11111111` and output `0x66666666`. Playback meters use the playback
page under either tap. Hardware-output meters are reordered from DSP
order to the Phones-first output order. TotalControl's meters use the peak
word; the power word is mean square and reads several dB below the peak for
music.

## 14. State and scenes

The host scene is authoritative for the mixer state.

A scene stores:

- matrix cells and pan values;
- input, playback and output faders and mutes;
- input and output EQ, low cut, dynamics and AutoLevel;
- output balance and FX Return;
- loopback flags;
- Reverb and Echo settings;
- channel names and trim values.

The backend writes the mixer scene at connect and after relevant rate or
stream changes.  The preamp group (input gain and right gain, 48 V, Inst,
Level and AutoSet) and the reference levels are also written from the saved
scene at connect. The options word (clock source, optical format, SPDIF
professional, word-clock rate and termination, EQ + D for Record) is
device-owned: the backend reads it from the unit at connect and keeps the live
value. A connect write of the options word carries the live value.

The unit retains input gain and the main output fader across a power cycle.
The user guide also states that the unit permanently stores its configuration
and complete mixer state and reloads them at power-on.  That stored state is a
standalone feature: loading a setup while online changes only the front-panel
parameters (gains and output volumes), not routing.

The host can request the full mixer snapshot with `0x3f99 = 0x0812` while the
state endpoint is active.  The dump contains the input gain, 48 V, Inst, Level,
AutoSet, references, balance, channel DSP and stand-alone input-mix records
that the sparse running stream does not report.  TotalControl requests and
retains that dump at open.

The options word, clock source and sample rate are not part of the dump; they
remain host-written from the saved scene.  Channel names and trim are host-only.
The saved scene is still the default at connect, and the startup policy decides
which fields the host writes and which it adopts from the dump.

Front-panel output volume, DIM, MS and gain changes remain live `0x8d` words.
DIM, Talkback, Mono Main Out and stereo mode stay device-owned where they are
reported.  EQ, dynamics, FX, matrix and fader records are in the requested dump
and are also written by the host at connect.

TCS-states are keyed by unit serial. Each unit keeps its own TCS-state file.

A total reset writes the monitor levels.  Main Out resets to −10 dB.
MainB and Phones reset to −20 dB.  The other outputs reset to 0 dB.

## 15. Capabilities

| Feature | UCX |
|---|---|
| Matrix pair routing | yes |
| Per-cell mono matrix | yes |
| Input/output faders, mute, solo | yes |
| Input phase | yes |
| Loopback | yes, per output side; linked pairs mirror |
| Input/output stereo split | yes |
| EQ, low cut, dynamics, AutoLevel | yes |
| 48 V | inputs 1/2 |
| Inst | inputs 3/4 |
| Input Level | inputs 3/4 |
| AutoSet | inputs 1/2 |
| PAD | no at the device level (the model carries an Input Pad field with no device register) |
| Output balance | yes |
| FX Return | yes |
| Reverb and Echo | yes |
| Output reference Level | yes; group writes and register offsets verified by capture (§11.5) |
| Pitch | yes, four `0x1b` DDS words when clock master |
| Width | host-computed 2x2 matrix |
| MS processing | yes, `NN05` and matrix |
| AN 1>2 | no |
| Input Link | host setting |
| EQ + D for record | yes |
| Optical output format | yes |
| SPDIF professional | yes |
| Word clock output single speed | yes |
| Word clock input termination | yes |
| Clock sources | Internal, SPDIF coax., Optical, Word |

## 16. Code map

| Concern | Source |
|---|---|
| IF1 word encoding and parity | `kernel/ff.c` |
| hwdep ABI and events | `kernel/ff-hwdep.c`, `kernel/ff-uapi.h` |
| Stream start/stop and rate | `kernel/ff.c` |
| IF1 constants and matrix encoding | `ui/totalcontrol/totalcontrol-core/src/fireface/protocol.rs` |
| Device write paths, meters and scenes | `ui/totalcontrol/totalcontrol-core/src/fireface/device.rs` |
| Channel DSP registers | `ui/totalcontrol/totalcontrol-core/src/fireface/settings.rs` |
| Channel topology | `ui/totalcontrol/totalcontrol-core/src/profiles/ucx.rs` |
| Capability guards | `ui/totalcontrol/totalcontrol-core/src/fireface/models.rs` |

## Appendix A — Requested state dump

After the state endpoint is active, write `0x3f99 = 0x0812` to request a
one-shot state dump.  The UCX returns about 1,635 unique words on `0x8d`,
covering the hardware inputs, hardware outputs, their stand-alone input-mix
records and the global FX/monitor words.  The dump is not a live stream; it is
a connect snapshot.

The dump ends with word `0x3f50`.
At idle the penultimate word is `0x3f10 = 0x7070`.
Word `0x3d46` is third-to-last.
The repeating live cycle follows the dump at once: `0x3f00`, then
`0x3f01` or `0x3f03`, then `0x3f02`, then `0x3f10`, then `0x3f50`.
Word `0x3f50` recurs in the live cycle.
The host treats a dump as complete when it carries over 1500 unique words
and word `0x3d46`, and two consecutive polls add no new distinct word.
The repeating live cycle follows the dump and adds no new distinct
address. No elapsed-time bound decides completion: the sentinel and the
stability of drained batches decide it. Elapsed time only bounds the
wait at 150% of the receive window (about 1.6 s here); reaching it
ends the capture incomplete, and a transport error ends it the same
way. The request word, sentinel and minimum count above are the
verified instance for this product; another class states its own words in
the profile store (`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`, startup capture).

The `0xa0`/`0xc0`/`0xe0` element families are input-mix words.
The globals page is `0x3f`; the version word is `0x3f00`.
On the globals page, registers `0x10..0x2d` and `0x50..0x6d`
(addresses `0x3f10..0x3f2d` and `0x3f50..0x3f6d`) are the two
byte-pair arrays of §3.2.
The bytes carry per-channel dynamic-meter compensation.
A stored byte in the first array above `0x1e` is clamped to `0x80`.
Registers `0x32..0x42` are recording-handler words.
Indices 0..`0x10` store recording state.
TotalControl stores these words raw.

The receive window after the request is 69 ticks.
One tick is about 15.6 ms.
The receive window is then about 1.1 s.
Completion is decided by the sentinel, the minimum count and
drained-batch stability above.
Elapsed time decides no completion.

An incomplete dump is not compared.
An incomplete dump does not seed the model.
In 25 repeated captures each complete dump carried exactly 1636 unique
words.
Word `0x3d46` was present in every complete capture.
The only word that varied between captures was the volatile word `0x3f02`.

The table is the observed layout.  “Unknown” means the address is present but
its meaning has not been confirmed.

### SimpleARC live word `0x3f03`

The original ARC (9-pin Mini-DIN, REMOTE jack) has no wire command set.
The firmware forwards raw control state in live word `0x3f03`.
The host executes the assigned commands.

| Bits | Meaning |
|---|---|
| 8..15 | encoder delta, signed byte; the host applies `-(int8)(value >> 8)` |
| 1..7 | key mask; bit 1 = Prog, bit 2 = A, bit 3 = B, bit 4 = C, bit 5 = D, bit 6 = E, bit 7 = F |
| 0 | flag; `0` clears the device-bank encoder function |

The word streams continuously in the live cycle.
Baseline is `0x0000`.
An encoder detent is a one-sample pulse in bits 8..15.
Clockwise gives byte `0xff`.
Counter-clockwise gives byte `0x01`.
Key edges are diffed against the previous mask.
The firmware also executes the encoder standalone on the selected monitor output.
The host applies the same delta as an absolute write.
The echoed volume words converge the model on the firmware value.
Execution is the shared ProgramKeys executor (`program_keys` in totalcontrol-core) with the
Device-bank defaults: Prog Speaker B, A Talkback (Push),
B Mono, C Mute Main, D Cue Phones 1, E Cue Phones 2, F External Input.
The executor also executes stored assignments for Global Mute
Enable, Link Main AB, Mute FX, Reverb Enable and Echo Enable
under the assignment's key mode, Cue Main Out, Mute Phones
1..4, and the phantom and instrument bottom switches.
Boolean commands resolve under the assignment mode.
Push mode writes on while pressed and off on release.
Push-Or counts overlapping presses per command code.
An increment edge raises the count and writes on.
An increment edge raises the count when the current value is on.
An increment edge sets the count to one when the current value is off.
A decrement edge lowers the count.
A decrement edge writes off when the count reaches zero.
Push-Off writes off on press and on on release.
Push-off on-or is the inverted Push-Or count.
Its release edge is the increment edge.
Its press edge is the decrement edge.
A mode value above 6 resolves as Toggle.
Hold counts are session state.
Applying an assignment configuration clears the hold counts.
Encoder-target assignments in the range -99..-80 select the
bank encoder function.
The Room EQ assignment resolves against the main output's
Room EQ enable and writes the resolved state to that output.
A Dynamics Gain assignment steps the named input's Dynamics
gain by 0.5 dB per detent, clamped to -30..+30 dB.
The code offset names inputs 1..4.
A profile whose capability mask carries bit 18 or bit 26
names inputs 9..12 instead.
A Mic Gain or Instrument Gain assignment steps the named
input's preamp gain by one raw step per detent, clamped to
zero through the input's reported gain maximum.
The code offset names inputs 1..4 on the low arm and inputs
9..12 on the high arm, as for Dynamics Gain.
The paired Mic Gain 1+2 and Instrument Gain 3+4 assignments
step both inputs of the pair per detent.
Assignments for the mute, solo and fader groups,
snapshots and layout presets have no device-level execution
in the shared executor: group enables are server-owned
state, and snapshot and layout codes name host state.
The encoder default target is Volume Main in 0.5 dB steps.
The active pair is the Speaker B pair while Speaker B is on.
Otherwise the active pair is Main Out.
The physical Recall button is not forwarded in `0x3f03`.
Pressing it shows the Phones volume indicator on the device display.
It then sets the Phones level to the firmware recall level.
Holding it longer than 2 seconds stores the current level as the firmware recall level.
That action is firmware-local.
The firmware recall level is a device store.
It is separate from the host Control Room recall level.
The device also holds the host Control Room recall level in word `0x3d04`.
A long-press store shifts the `0x3d04` value by the store delta.
The device emits the shifted `0x3d04` word once.
The host adopts the emitted recall level.
Observed: a long-press store from `-52 dB` to `-20 dB`
moved the host Control Room recall from `-38 dB` to `-6 dB`.
The host delta (`+32 dB`) equals the firmware store delta (`+32 dB`).
A second store from `-20 dB` to `-15 dB`
moved the host Control Room recall from `-6 dB` to `-1.5 dB`.
The host delta is `+4.5 dB`.
The display rounds the store magnitude to integers.
The half-detent difference fits the actual store delta being `+4.5 dB`.
A third store from `-15 dB` to `-23 dB` emitted `0x3d04 = 0xffa1`.
The word reads `-9.5 dB` in signed tenths.
That value is the previous host recall `-1.5 dB` shifted by the store delta `-8 dB`.
The level change emits the normal volume words, so the host model follows it.

### Input channels

Input `n` (`0..17`) uses base `n << 8`.

| Offset | Meaning | Encoding |
|---|---|---|
| `0x0000` | mute | 0/1 |
| `0x0001` | FX send | signed 0.1 dB; `0xfd76` = −65.0 dB, `0xff9c` = −10.0 dB |
| `0x0002` | stereo | 0 mono / 1 stereo |
| `0x0003` | record enable | 0/1 |
| `0x0004` | unknown | 0 observed; not the remote state |
| `0x0005` | MS processing | 0/1 |
| `0x0006` | phase, left | 0/1 |
| `0x0007` | preamp gain | 0.1 dB; `0x012c` = 30.0 dB |
| `0x0008` | 48 V (inputs 1/2) / Level (inputs 3/4) | 0/1; Level 0 −10 dBV, 1 +4 dBu, 2 LoGain |
| `0x0009` | Inst | 0/1 |
| `0x000a` | AutoSet | 0/1 |
| `0x0020` | low cut enable | 0/1 |
| `0x0021` | low cut frequency | Hz |
| `0x0022` | low cut slope | code |
| `0x0040` | EQ enable | 0/1 |
| `0x0041` | band 1 type | code |
| `0x0042` | band 1 gain | signed 0.1 dB; `0x003c` = +6.0 dB |
| `0x0043` | band 1 frequency | Hz |
| `0x0044` | band 1 Q | code |
| `0x0045` | band 2 gain | signed 0.1 dB |
| `0x0046` | band 2 frequency | Hz |
| `0x0047` | band 2 Q | code |
| `0x0048` | band 3 type | code |
| `0x0049` | band 3 gain | signed 0.1 dB |
| `0x004a` | band 3 frequency | Hz |
| `0x004b` | band 3 Q | code |
| `0x0060` | dynamics enable | 0/1 |
| `0x0061` | dynamics gain | signed 0.1 dB |
| `0x0062` | dynamics attack | ms |
| `0x0063` | dynamics release | ms |
| `0x0064` | compressor threshold | signed 0.1 dB |
| `0x0065` | compressor ratio | code |
| `0x0066` | expander threshold | signed 0.1 dB |
| `0x0067` | expander ratio | code |
| `0x0080` | AutoLevel enable | 0/1 |
| `0x0081` | AutoLevel max gain | 0.1 dB |
| `0x0082` | AutoLevel headroom | 0.1 dB |
| `0x0083` | AutoLevel rise time | 0.1 s |

Input mute also clears the input's stand-alone record in the dump.  Solo has
no single flag in the dump; it is implemented by zeroing the other sends.

### Output channels

The hardware-output blocks are:

| Block | Output pair |
|---|---|
| `0x12`/`0x13` | AN 1/2 |
| `0x14`/`0x15` | AN 3/4 |
| `0x16`/`0x17` | AN 5/6 |
| `0x18`/`0x19` | Phones 7/8 |
| `0x1a`/`0x1b` | SPDIF |
| `0x1c`/`0x1d` | ADAT 1/2 |
| `0x1e`/`0x1f` | ADAT 3/4 |
| `0x20`/`0x21` | ADAT 5/6 |
| `0x22`/`0x23` | ADAT 7/8 |

Each channel uses the same offset block:

| Offset | Meaning | Encoding |
|---|---|---|
| `0x0000` | volume | signed 0.1 dB; `0xff86` = −12.2 dB |
| `0x0001` | balance | signed −100..+100 |
| `0x0002` | mute | 0/1 |
| `0x0003` | FX return | signed 0.1 dB, −65.0..0.0 dB; writing either side of a linked pair updates both |
| `0x0004` | stereo | 0/1 |
| `0x0005` | MS processing (§4.2) | 0 observed |
| `0x0006` | unknown | 0 observed |
| `0x0007` | phase, left | 0/1 |
| `0x0008` | reference/Level code | code |
| `0x0020` | low cut enable | 0/1 |
| `0x0021` | low cut frequency | Hz |
| `0x0022` | low cut slope | code |
| `0x0040` | EQ enable | 0/1 |
| `0x0041`..`0x004b` | EQ bands | as inputs |
| `0x0060`..`0x0067` | dynamics | as inputs |
| `0x0080`..`0x0083` | AutoLevel | as inputs |

### Stand-alone input-mix record

Each output block carries 18 input records at the following addresses.  This
is the unit's stand-alone input-mix record, not the live mixer matrix.  A live
matrix write does not update it, and writing the record does not change the
audio.  The live matrix is the `0x4000` register family, which the dump does
not contain.  A direct write to a record address does not change the record
the dump reports.
The split fader word and the pair fader records update the record.

| Input index | Record address |
|---|---|
| 0–7 | `0x?a0 + 2n` |
| 8–9 | `0x?c0 + 2(n−8)` |
| 10–17 | `0x?e0 + 2(n−10)` |

Examples: input 0 to output 0 at `0x18a0`/`0x18a1`; input 2 to output 0 at
`0x18a4`/`0x18a5`.  The level word is signed tenths dB shifted left by 4
(`0xfc40` = −6.0 dB); the companion word is the signed pan value.

Software-playback sends have no record in this snapshot.

### Globals

| Address | Meaning |
|---|---|
| `0x3c00` | Reverb enable |
| `0x3c01`..`0x3c0d` | Reverb parameters |
| `0x3c20` | Echo enable |
| `0x3c21`..`0x3c26` | Echo parameters |
| `0x3d00` | Monitor pair selector, DSP pair index 0–8 |
| `0x3d01` | Output mute enable (0 = all output mutes ignored) |
| `0x3d02` | Main Dim amount |
| `0x3d03` | Dim active |
| `0x3d04` | Main Recall level |
| `0x3d20` | clock-source mirror; not written on the USB path |
| `0x3d21` | rate index |
| `0x3d22` | word-clock output single speed |
| `0x3d40` | word-clock input termination |
| `0x3d41` | optical output format |
| `0x3d42` | S/PDIF professional |
| `0x3d43` | Standalone-MIDI gate |
| `0x3d44`–`0x3d46` | unknown/writable |

The dump does not contain `0x3d05`–`0x3d1f` or `0x3d23`–`0x3d3f`.
`0x3f00`..`0x3f50` are heartbeat/status words, not state.

### Receive descriptors

| Term | Definition |
|---|---|
| descriptor row | One 0x5c-byte row in a class table; the row index is the field. |
| register | The low-byte channel offset named by a channel descriptor row. |
| settings address | The full 16-bit address named by a settings descriptor row. |
| factor | The f32 at descriptor row +4; the flush multiplies by it. |

The descriptor tables consist of a static set of descriptor rows
with product and version overrides.
A channel dump word's low byte is its register.
A settings dump word's full address is its settings address.
Descriptor rows are ordered by field; the first matching row wins.
Every input offset in the input table above has a UCX descriptor row.
Every output offset from `0x02` to `0x08` has a UCX descriptor row.
Output offset `0x00` (volume) and offset `0x01` (balance) have no head
descriptor row.
Those two properties are received directly, at ×0.1 and ×0.01,
with no descriptor row.

Input head rows after the product-6 (UCX) override:

| Field | Register | Meaning (§4.1) |
|---|---|---|
| 0 | `0x02` | stereo mode |
| 2 | `0x00` | mute |
| 4 | `0x07` | channel gain (see receive specials) |
| 5 | `0x07` | preamp gain (see receive specials); factor 10.0 |
| 6 | `0x0a` | AutoSet |
| 7 | `0x06` | phase |
| 8 | `0x05` | MS processing |
| 11 | `0x01` | FX send; factor 10.0 |
| 13 | `0x08` | 48 V / Level (see receive specials) |
| 14 | `0x09` | Inst |
| 15 | `0x03` | record enable |
| 16 | `0x04` | no §4.1 name |

Output head rows after the product-6 (UCX) override:

| Field | Register | Meaning (§4.2) |
|---|---|---|
| 0 | `0x04` | stereo mode |
| 2 | `0x02` | mute |
| 3 | `0x03` | FX return; factor 10.0 |
| 4 | `0x08` | reference/Level code |
| 7 | `0x07` | phase |
| 15 | `0x05` | MS processing |
| 16 | `0x06` | no §4.2 name |

The shared DSP rows are installed in both the input and the output
descriptor arrays.

| Field | Register | Meaning | Factor |
|---|---|---|---|
| 21 | `0x20` | low cut enable | 1.0 |
| 22 | `0x40` | EQ enable | 1.0 |
| 23 | `0x22` | low cut slope | 1.0 |
| 24 | `0x21` | low cut frequency | 1.0 |
| 25 | `0x43` | EQ band 1 frequency | 1.0 |
| 26 | `0x44` | EQ band 1 Q | 10.0 |
| 27 | `0x42` | EQ band 1 gain | 10.0 |
| 28 | `0x46` | EQ band 2 frequency | 1.0 |
| 29 | `0x47` | EQ band 2 Q | 10.0 |
| 30 | `0x45` | EQ band 2 gain | 10.0 |
| 31 | `0x4a` | EQ band 3 frequency | 1.0 |
| 32 | `0x4b` | EQ band 3 Q | 10.0 |
| 33 | `0x49` | EQ band 3 gain | 10.0 |
| 34 | `0x41` | EQ band 1 type | 1.0 |
| 35 | `0x48` | EQ band 3 type | 1.0 |
| 36 | `0x80` | AutoLevel enable | 1.0 |
| 37 | `0x60` | dynamics enable | 1.0 |
| 38 | `0x81` | AutoLevel max gain | 10.0 |
| 39 | `0x82` | AutoLevel headroom | 10.0 |
| 40 | `0x83` | AutoLevel rise time | 10.0 |
| 41 | `0x61` | dynamics gain | 10.0 |
| 42 | `0x62` | dynamics attack | 1.0 |
| 43 | `0x63` | dynamics release | 1.0 |
| 44 | `0x64` | compressor threshold | 10.0 |
| 45 | `0x65` | compressor ratio | 10.0 |
| 46 | `0x66` | expander threshold | 10.0 |
| 47 | `0x67` | expander ratio | 10.0 |

Settings rows installed by the static table.
Version word `0x19` and above replaces the last three rows as shown.

| Field | Address | Meaning | Factor |
|---|---|---|---|
| 1 | `0x3d01` | Output mute enable | 1.0 |
| 26 | `0x3d03` | Dim active | 1.0 |
| 27 | `0x3d02` | Main Dim amount | 10.0 |
| 31 | `0x3d04` | Main Recall level | 10.0 |
| 44 | `0x3c00` | Reverb enable | 1.0 |
| 45 | `0x3c01` | Reverb type | 1.0 |
| 46 | `0x3c02` | Reverb pre-delay | 1.0 |
| 47 | `0x3c03` | Reverb low cut | 1.0 |
| 48 | `0x3c08` | Reverb high cut | 1.0 |
| 49 | `0x3c05` | Reverb attack | 1.0 |
| 50 | `0x3c06` | Reverb hold | 1.0 |
| 51 | `0x3c07` | Reverb release | 1.0 |
| 52 | `0x3c04` | Reverb room scale | 100.0 |
| 53 | `0x3c09` | Reverb time | 10.0 |
| 54 | `0x3c0a` | Reverb high damp | 1.0 |
| 55 | `0x3c0b` | Reverb smoothness | 1.0 |
| 56 | `0x3c0c` | Reverb volume | 10.0 |
| 57 | `0x3c0d` | Reverb width | 100.0 |
| 58 | `0x3c20` | Echo enable | 1.0 |
| 59 | `0x3c21` | Echo type | 1.0 |
| 60 | `0x3c22` | Echo delay | 100.0 |
| 61 | `0x3c23` | Echo feedback | 1.0 |
| 62 | `0x3c24` (version ≥ `0x19` only) | Echo high cut | 1.0 |
| 63 | `0x3c24` / `0x3c25` (version ≥ `0x19`) | Echo high cut / Echo volume | 10.0 |
| 64 | `0x3c25` / `0x3c26` (version ≥ `0x19`) | Echo volume / Echo width | 100.0 |

Receive specials:

- The `0x07` input word selects field 4 first.
  On product 6, inputs 0–3 carry that word in field 5.
  On product 6, inputs 4 and above carry that word in field 4.
  On product `0x0a`, inputs 0–7 carry that word in field 5.
  On product `0x0a`, inputs 8 and above carry no field for that word.
  On product 4, inputs 8–11 carry that word in field 5.
  On product 4, the other inputs carry that word in field 4.
- The `0x08` input word selects field 13 first.
  On product 6, inputs 2–3 carry that word in field 4.
  On product 6, the other inputs carry that word in field 13.
  On product `0x0a`, inputs 0–7 carry that word in field 4.
  On product `0x0a`, inputs 8 and above carry that word in field 13.
  On product 4, every input carries that word in field 13.
- Field 0 receives the `0x02` input word on product 6.
- Settings field 26 (`0x3d03`, Dim active) is received as a float.
  Wire value 0 becomes 0.0.
  Wire value 1 becomes 1.0.
  Wire value 2 becomes 1.0.
  Wire value -1 becomes 0.0.
  Every other wire value stores no scalar value.
- Word `0x3d43` is a boolean (wire value nonzero) on products 6
  and 10.
  Product 4 has no such word.
- Word `0x3f00` carries the version in its high byte.
  A changed version byte selects the descriptor set for the new version.

No settings value is carried by words `0x3d00`, `0x3d20`,
`0x3d21`, `0x3d22`, `0x3d40`, `0x3d41`, `0x3d42`, `0x3d44`, `0x3d45` or
`0x3d46`.
Below version `0x19`, word `0x3c26` also carries no settings value.
The list covers the dump only.

Open items:

- The model meaning of input field 16 (register `0x04`) and output field 16
  (register `0x06`) is open.
  Each such word appears in the `0x0000` observed state.
- Descriptor rows for fields 4, 5, 6, 13, 14 and 20 carry row-flag
  bit 0.
  Such a row carries no word at input channel 8 on product 6, or
  at input channel 12 on products 4 and `0x0a`.
