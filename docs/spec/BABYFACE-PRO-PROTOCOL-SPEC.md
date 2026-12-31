# Babyface Pro protocol specification

Support status: experimental.

This document defines the Babyface Pro (product `0x1b`,
USB product `0x3fc0`) control protocol.
The Babyface Pro shares the UcBf model class with the Babyface-classic.
[`BABYFACE-CLASSIC-PROTOCOL-SPEC.md`](BABYFACE-CLASSIC-PROTOCOL-SPEC.md)
applies to the Babyface Pro unless this document states a difference.
This document is the complete list of differences.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Capability-mask law](#5-capability-mask-law)
- [6. Mixer writes](#6-mixer-writes)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Windows driver model](#9-windows-driver-model)
- [10. Open items](#10-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x1b` | The Babyface Pro model identity. |
| Version word | word | The DSP version reported by the unit. |
| Capability word | word | The class capability word. Bit 25 records that record-arm enable is dropped. |
| Cell setter | Per-cell level write. | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fc0` |
| Host connection | USB |
| Model class | UcBf, shared with UC and Babyface-classic |
| Capability word | previous value OR `0x2000040` |
| Record arm | no |
| EQ / Dynamics | no (§5) |

Record arm is no for three independent reasons.
Gate A: capability bit 25 is set, so the model setter drops the enable.
Gate B: field 15 needs synthetic bit 35, which is granted only to
products `{4, 0x1c, 0x1f, 0x25, 0x28}`.
Gate C: the UcBf flush has no field-15 register entry.
The profile sets `record_arm: false`.

The kernel driver binds USB product `0x3fc0` on interrupt interface 5
by default and on isochronous interface 0 with `ucx_if5=0`.
Both personalities carry 14/10/8 words per frame at 1x/2x/4x.
The isochronous interface 0 packet maxima are 396/524/804 bytes in
and 420/572/900 bytes out at 1x/2x/4x.
The interrupt interface 5 packet maxima are 448/640/1024 bytes at
1x/2x/4x.
The state interface is 1, the meter endpoint is `0x85`
(512 bytes), and the MIDI pair is `0x07`/`0x86` on interface 2.
The userspace backend is the shared UcBf backend of the classic
specification, parameterised by product (stride 26, 12 inputs,
gain inputs 0..3, 40 meter slots).
Support status remains experimental: no unit capture confirms the
wire laws on this product yet.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 12 | 8 | 6 |
| Playback | 12 | 8 | 6 |
| Output | 12 | 8 | 6 |

The profile carries the 1x counts (12/12/12, 6 output pairs, 6 playback pairs).

Factory input names:

| Index | Name | Type |
|---|---|---|
| 0..1 | AN 1, AN 2 | Mic |
| 2..3 | Instr. 3, Instr. 4 | Instrument |
| 4..5 | AS 1, AS 2 | ADAT |
| 6..11 | ADAT 3..ADAT 8 | ADAT |

Factory output and playback pairs, in order:
AN 1/2, PH 3/4, AS 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8.

## 4. Preamps

| Input | Gain range | Step | Phantom | Pad | Instrument |
|---|---|---|---|---|---|
| 0..1 (AN 1/2) | 0..65 dB | 1 dB | yes | yes | no |
| 2..3 (Instr. 3/4) | 0..9 dB | 0.5 dB | no | no | yes |

Inputs 4..11 have no preamp rows.

## 5. Capability-mask law

The mask function takes (product, family, channel, version word).
The Babyface Pro values are:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..1, version < `0x7f` | `0x20001a8` |
| Input | 0..1, version >= `0x7f` | `0x20009a8` |
| Input | 2..3, version <= `0xca` | `0x1400190` |
| Input | 2..3, version > `0xca` | `0x10001d0` |
| Input | >= 4 | `0x180` |
| Playback | all | `0x80` |
| Output | all | `0xc0100` |

Field-to-bit mapping: EQ fields 21–35 → bit 8;
Dynamics fields 36–47 → bit 9; FxSend field 11 → bit 7;
Phantom field 13 → bit 3; Instrument field 14 → bit 4;
Loopback field 12 → bit 19.

Bit 8 is set on inputs 0..1 and bit 9 is not set anywhere.
The UcBf class has no EQ and no Dynamics section.
The Babyface-classic carries the same bit 8 with EQ disabled.
The profile therefore carries no EQ and no Dynamics operations.

Support is decided by mask ∩ field table and the runtime resolver bits.
The cell probe passes fields from 3 upward unconditionally.
The mask alone over-approximates.

The channel 2..3 mask change at version `0xca` is strict.
The mask `0x10001d0` applies only when the version word exceeds `0xca`.
Product `0x1d` keeps the mask `0x1400190` at every version.
The change clears bit 22.
The change sets bit 6.
Bit 22 and bit 6 are both bits of the reference-level field mask.
Reference-level acceptance on inputs 2..3 is unchanged across `0xca`.
Instrument support on inputs 2..3 is unchanged across `0xca`.
Pad support is absent on inputs 2..3 on both sides of `0xca`.
Phantom support is absent on inputs 2..3 on both sides of `0xca`.
The inbound OSC path keeps the mask `0x1400190` at every version.

The model-layer read gate accepts a field when the effective mask
intersects the per-field mask.
The effective mask is the capability mask OR the resolver mask OR
the synthetic family bits.
The per-field masks are: reference level (field 4) bits
{6, 16, 17, 20, 22, 26}; gain (field 5) bits
{0, 1, 2, 10, 12, 15, 24, 25, 27, 28, 40}; FxSend (field 11) bit 7;
phantom (field 13) bit 3; instrument (field 14) bit 4;
pad (field 20) bit 5; autoset (field 6) bit 21.

| Family and channels | Accepted fields from the capability mask |
|---|---|
| Input 0..1 | gain, phantom, pad, FxSend, EQ fields 21–35 |
| Input 2..3 | instrument, reference level, gain, FxSend, EQ fields 21–35 |
| Input >= 4 | FxSend, EQ fields 21–35 |
| Playback | FxSend |
| Output | reference level, EQ fields 21–35 |

Reference level is not accepted on inputs 0..1.
Reference level is accepted on inputs 2..3 via bit 22 at or below
version `0xca`.
Reference level is accepted on inputs 2..3 via bit 6 above version
`0xca` on product `0x1b`.
Reference level is accepted on outputs via bits 16 and 17.
Record-arm field 15 fails the model-layer gate on every family.
The profile preamp rows on inputs 0..3 read from the device.

## 6. Mixer writes

The cell setter law, level scale `int(value · 32768 ± 0.5)`, matrix cache
index `(family·20 + src)·20 + dest`, output cache, gate word and
device-object call are the UcBf laws of the classic specification §10.

The flush writes, for the Babyface Pro:

| Field | Channels | Opcode |
|---|---|---|
| Mic gain | 0..1 | `0x120000 \| ch<<16 \| code` |
| Phantom | 0..1 | `0x160000 \| ch<<16 \| bit` |
| Pad | 0..1 | `0x1c0000 \| ch<<16 \| bit`, needs capability `0xa000000` |
| Pro ch0 word | 0 only | `0x1e0000` or `0x1e0001` |
| Inst phantom | 2..3 | `0x160000` form |
| Inst gain | 2..3 | `0x120000 \| ch<<16 \| (gain·2)` |

The settings loop covers fields `0x2c..0x40`.
Field `0x2d` codes above 3 are remapped: below 7 → +8, else −3.

The cell packet for ioctl `0x226000` carries `{level, index, flag}`.
For a crosspoint, `index = source + (family + 2·dest) · 18` with
family 0 = hardware inputs and 1 = playback, and `flag` is 0.
For an output master, `index = dest` and `flag` is 1.
The driver-model `0x0d` packer takes `index = 18q + s` and emits the
wire address `s + 26·floor(q/2) + (q odd ? 12 : 0)`, plus `0x3e0` for
a master. Request `0x12` packing (`wValue = level >> 2`,
`wIndex = ((level & 3) << 14) | address`) is the common form of the
classic specification.
The composed wire law is:
inputs `26·dest + source`, playback `26·dest + 12 + source`, output
master `0x3e0 + dest`. The backend writes the wire address directly.
Hardware confirmation of the composed form on this product remains
open item 3.

The backend follows the Windows driver flush path, not the ioctl
path of §9.
Gain sends request `0x1a` with `wIndex` = channel directly.
Inputs 0..1 pack the dB value `v` (0..65) as `(v % 3) << 5 | v / 3`
for `v < 63` and `(v - 60) << 5 | 20` for `v >= 63`.
Inputs 2..3 send the half-dB count `trunc(2 * dB)` (0..18) verbatim.
Switches send one request `0x17` word under mask `0x3f`:
bit 0/1 = phantom on inputs 0/1.
Bit 4/5 = pad on inputs 0/1.
Bit 2/3 = the reference level on inputs 2/3.
Bit 2 set selects +4 dBu on input 2.
Bit 3 set selects +4 dBu on input 3.
A cleared bit 2 or 3 with a cleared follow-up bit selects −10 dBV.
A cleared bit 2 or 3 with its follow-up bit set selects Boost.
Follow-up bit 0 belongs to input 2.
Follow-up bit 1 belongs to input 3.
The two front-panel phantom LEDs follow bits 0 and 1.
A request `0x21` follow-up follows every switch word.
The backend sends the follow-up value from the reference level
of inputs 2/3, so it sends all three forms (−10 dBV, +4 dBu and
Boost). Inputs 2/3 offer the three-entry reference picker
(−10dBV code 0, +4dBu code 1, Boost code 2) and no instrument
switch: no instrument write position is decoded for this product.
Hardware verification on a Babyface Pro FS unit confirms the bit
meanings of this paragraph.
The flush sends one `0x1e` word on channel 0 only:
`0x1e0000 | bit`.
The word sets bit 12 (`0x1000`) of the direct request `0x17` word
under mask `0x1000` (§9).
Bit 12 is the AN 1>2 copy flag.
The backend does not send it.
DIM enable rides bit 13 (`0x2000`) of the same setbits word under
mask `0x2000`: the flush composes property `0x1f` as
`0x1f0000 | enable` and the dword switch converts a nonzero low
word into bit 13. DIM level rides the settings block, not this word.
Loopback rides request `0x15` (`wIndex` = channel 0..29,
`wValue` 1/0). Every toggle writes the full 30-channel map: the
selected output pair at 1 and every other channel at 0 when
engaging, and all 30 channels at 0 when releasing. A partial map
does not reliably disengage. The backend sends the full map on
every loopback toggle.

## 7. Clock sources

The Babyface Pro is in the shared Settings-app status table `bb0`
(status-side indices: SPDIF coax., SPDIF opt., Word Clock, LTC, ADAT In,
Internal).
The Windows Settings applet carries a two-entry clock popup for this
device type.
The popup order is Optical In and Internal.
Selecting Optical In writes SyncRef 2.
Selecting Internal writes SyncRef 8.
The applet writes no distinct ADAT or SPDIF value for this device type.
The profile lists Internal and Optical In.
The clock send writes register `0x10` with
`wIndex 0x5cf`. The clock field (bits 0–3) values are: Optical In 4,
Internal 1.
Full law: [FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5.
Hardware lock confirmation is open item 1.

The backend clock send is field-scoped: the encoded clock field
under mask `0x000f`.
Register `0x10` bit 10 is Optical Out (set = SPDIF output), bit 7 is
Output Format (set = Professional) and bit 6 carries EQ for
Record inverted (bit set = EQ for Record off); no single-speed
field stands for this device. Each write sends one bit under its
own mask (`0x0400`, `0x0080`, `0x0040`); the host model adopts the
value only on a confirmed send. A scene change to one field
sends the same field; a failed send keeps the device value. No
termination or reference field stands for this device.

## 8. Metering

The meter endpoint is bulk IN `0x85`.
One read performs one transfer.
The driver requests `0x200` bytes.
A transfer shorter than `0x144` bytes yields no page.
The output buffer is `0x290` bytes.
Bytes `0x00..0x03` hold the transfer status.
Page fields are copied verbatim.
No scaling or byte swapping occurs.
The gaps between the groups are zero.

The §9 table ranges are inclusive last-element starts.
Each group therefore holds 12, 14 and 14 slots.
The 40 slots are contiguous: 40 `u64` power values, then 40 `u32`
peak values, for a 480-byte page.
Slot order is inputs 0..11, playback 0..13 (12 matrix channels plus
the reverb pair), outputs 0..13 (12 matrix channels plus the FX bus).
Peak full scale is `2^27` and power full scale is `2^55`, as on the
classic; a raw value at or below 31 marks a below-range channel.

The macOS driver geometry is 1 page of 480 bytes.
The profile carries meter layout `BabyfaceProExpanded`.
The profile carries hardware meters and no playback meters.

## 9. Windows driver model

Driver model code for the Babyface Pro is `0x0d`.
The classic is model 1.

| Path | Babyface Pro (model `0x0d`) |
|---|---|
| Rate readback | request `0x17` IN, flag set |
| Settings ioctl `0x22604c` switch flush | request `0x17`, mask `0x3f`, plus a request `0x21` follow-up |
| Gain ioctl `0x226048` channel offset | +4 (classic: +2) |
| Gain flush `0x1a` | channels < 2 remapped (`v/3`, `v%3` packed) |
| Meter ioctl `0x226008` handler | §8 |
| Cell packer ioctl `0x226000` | pair stride 26, odd-block bonus 12 |

All EP0 writes are skipped in class-compliant mode.

The model-`0x0d` settings packer reads shadow fields.
Shadow `+0x148` comes from settings-struct offset `+0x58`.
Shadow `+0x14c` comes from settings-struct offset `+0x5c`.
Shadow `+0x178` comes from settings-struct offset `+0x88`.
Shadow `+0x17c` comes from settings-struct offset `+0x8c`.
Shadow `+0x188` comes from settings-struct offset `+0x98`.
Shadow `+0x18c` comes from settings-struct offset `+0x9c`.
Any change in those fields triggers the packer.
Wire bit 0 is `(shadow +0x148 != 0)`.
Wire bit 1 is `(shadow +0x14c != 0)`.
Wire bit 2 is 4 only when shadow `+0x188` equals 1.
Wire bit 3 is 8 only when shadow `+0x18c` equals 1.
Wire bit 4 is `0x10` when shadow `+0x178` is nonzero.
Wire bit 5 is `0x20` when shadow `+0x17c` is nonzero.
`wIndex` is 0 in both packer forms.
The send is request `0x17` with that packed value.

Immediately after the `0x17` send the driver sends a follow-up.
The follow-up is EP0 request `0x21`.
The follow-up carries no data stage.
Follow-up bit 0 is `(shadow +0x188 == 2)`.
Follow-up bit 1 is `(shadow +0x18c == 2)`.
The follow-up `wValue` is the two-bit value as a short.
The follow-up `wIndex` is 0.
The follow-up runs on every packer execution for model `0x0d`.
The follow-up is gated only by device word `+0x228` being 0.
The follow-up is not a 4-byte data write.

A direct-register path also sends request `0x17`.
That path sends `wValue = (short) dword`.
That path sends `wIndex = (dword >> 16) & 0xffc0`.
`wIndex` bits 0..5 are masked out by `0xffc0`.

The request `0x17` IN readback for model `0x0d` is a 4-byte read.
`wValue` is 0 and `wIndex` is 0.
The driver stores the returned dword raw at query output `+0xa8`.
The settings load (ioctl `0x22600c`) carries the dword at buffer
offset `+0xa8`.
No driver code parses its bits for model `0x0d`.
Byte 0 mirrors the switch word of §6.
Bit 0 is phantom on input 0.
Bit 1 is phantom on input 1.
Bits 2..3 are the instrument reference-level bits of §6.
Bit 4 is pad on input 0.
Bit 5 is pad on input 1.
Bits 6..7 are the rate field.
Bits 8..9 carry the input reference code.
Byte 2 (bits 16..23) echoes the front-panel selection.
Byte 3 (bits 24..31) echoes the clock source: bit 30 set =
Internal, bit 31 set = Optical.
Bits 25 and 28 are front-panel SELECT transients.
Bits 26 and 29 are switch bits without a decoded meaning.

## 10. Open items

1. Clock hardware lock confirmation for the two applet entries.
2. Device-side meaning of bits 26 and 29 of the request `0x17` IN
   dword, and seeding the host model from the readback. Bits 25
   and 28 are front-panel SELECT transients (§9). The driver
   stores the dword raw and the backend performs no readback.
   Bit 6 sits in both the rate field of §9 and the post-FX meter
   switch position of the direct request `0x17` word.
   A unit capture decides bit 6.
3. Hardware confirmation of the composed stride-26 wire law of §6.
4. Hardware stream-open confirmation on both kernel personalities.
   The kernel stream start sends the `0x10` trigger word and the
   `0x1d` word. The latency words on requests `0x14` and `0x13`
   stand in the driver stream-open path without a decoded binding
   to the host period size; a unit capture decides the binding
   before the kernel sends them.
5. The 18-bit playback-mask form on this product. The kernel carries
   the Babyface-classic form; a unit capture decides it.
6. FX send to destination pair 6. The packer composes every
   destination arithmetically and carries no pair-6 case; whether
   the model enumerates an FX-return destination row for this
   product, and the solo and pre/post semantics of such a send,
   are undecided. A unit capture decides.
7. DIM capability quirk. The flush composes the DIM low word as an
   equality of capability bits and the Main assignment when
   capability bits 25 and 27 are set. The intent of that term is
   undecided, as is whether bit 13 is the only DIM bit of the
   settings word on this product.
8. AN 1>2 on device type 5. The dword switch stores the requested
   flag inside the settings block and marks the block dirty; the
   flush then writes 1 into the same byte on every settings flush
   for that type. Whether the stored byte is a latch or whether
   the requested flag never reaches the unit is undecided. A unit
   capture of a type-5 AN 1>2 change decides.
9. Packed pitch latch on the Babyface Pro FX. No pitch computation
   or latch sender stands in the TMFX host for the packed path.
   Whether the packed path needs a follow-up latch word, and its
   register and mask, are undecided. A unit capture or a model
   decision decides.
10. Bulk EQ slot capacity. The host allocator newly claims slots
    0..20 (21 slots) at the low sample rates over a 22-entry table;
    the table scan still finds an existing binding in slot 21.
    The hardware slot count at 48 kHz is 22. Whether slot 21 is a
    partner-only slot, and the driver-side header semantics, are
    undecided. A unit capture decides.
