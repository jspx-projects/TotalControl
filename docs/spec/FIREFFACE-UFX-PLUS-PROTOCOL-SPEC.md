# Fireface UFX+ protocol specification

Support status: experimental.

This document defines the Fireface UFX+ (product `0x1c`,
USB product `0x3fc1` or `0x3fc2`) control protocol.
The UFX+ uses the UfxP model class.
[`FIREFFACE-UFX-III-PROTOCOL-SPEC.md`](FIREFFACE-UFX-III-PROTOCOL-SPEC.md)
applies to the UFX+ unless this document states a difference.
The UFX III specification in turn references the UfxP tables of the
UFX II specification.
This document is the complete list of differences.
The kernel driver binds the USB 2.0 personality (`0x3fc2`) for audio,
meters and mixer words on the MADI pitch transport; hardware
stream-open confirmation is pending.
The kernel driver binds the USB 3.0 personality (`0x3fc1`) on the
MADI pitch transport; hardware stream-open confirmation is pending.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Capability masks](#5-capability-masks)
- [6. Descriptor differences](#6-descriptor-differences)
- [7. Flush differences](#7-flush-differences)
- [8. Clock sources](#8-clock-sources)
- [9. Metering](#9-metering)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x1c` | The UFX+ model identity. |
| Version word | word | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product IDs | `0x3fc1` and `0x3fc2` |
| Host connection | USB |
| Model class | UfxP, products `0x1c`/`0x1f`/`0x28` |
| Capability word | `0x40000bc`, OR `0x1000` when version > `0x2e` |
| Record arm | yes |
| Windows driver model code | `0xb` (USB `0x3fc1`), `0xc` (USB `0x3fc2`) |

The ioctl dispatch handlers are shared across driver models.
Ioctl `0x226014` takes the generic path for these models.
Ioctl `0x226058` takes the direct-send path for these models.
Record arm is yes by the three gates.
Gate B grants synthetic bit 35 to product `0x1c`.
Gate C: the UfxP flush writes field 15 (input register 3, output register 5).
The two USB product IDs name the same model.
The init words differ between the two IDs.

### 2.1 USB transport (USB 2.0 personality)

| Property | Value |
|---|---|
| USB product ID | `0x3fc2` |
| Audio interface | 0, alternate 1 at every band |
| Capture endpoint | EP `0x81`, isochronous, max packet `0xc00` |
| Playback endpoint | EP `0x02`, isochronous, max packet `0xb84` |
| Packets per transfer | 128, variable lengths (MADI pitch transport) |
| Words per frame | 30 (1x), 22 (2x), 18 (4x), both directions |
| State word pair | EP `0x0b` OUT, EP `0x8a` IN, interface 1, bulk |
| Meter endpoint | EP `0x84` IN, interface 1, bulk, 512 bytes per fetch |
| MIDI pair | EP `0x07` OUT, EP `0x86` IN, interface 2, one port |

The USB 2.0 personality profile (`ufx_plus_usb2`) carries the 1x counts
(30/30/30, 15 output pairs, 15 playback pairs).
Its factory names are the fixed-table names of channels 0..29.

Open items for this personality: wire sample format and hardware
stream-open verification.

### 2.2 USB transport (USB 3.0 personality)

| Property | Value |
|---|---|
| USB product ID | `0x3fc1` |
| Audio interface | 0, alternate 2 at every band |
| Capture endpoint | EP `0x81`, isochronous, 8192 bytes per interval |
| Playback endpoint | EP `0x02`, isochronous, 8192 bytes per interval |
| Packets per transfer | 128, variable lengths (MADI pitch transport) |
| Words per frame | 94 (1x), 54 (2x), 34 (4x), both directions |
| State word pair | EP `0x0b` OUT, EP `0x8a` IN, interface 1, bulk |
| Meter endpoint | EP `0x84` IN, interface 1, bulk, 512 bytes per fetch |
| MIDI pair | EP `0x07` OUT, EP `0x86` IN, interface 2, one port |

Alternate 1 carries the capture endpoint as bulk in the descriptor
ROM.
Alternate 2 carries both audio endpoints as isochronous.
The wire word counts differ from the channel-model counts of §3 at
2x and 4x.

Open items for this personality: wire sample format and hardware
stream-open verification.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 94 | 62 | 46 |
| Playback | 94 | 62 | 46 |
| Output | 94 | 62 | 46 |

The profile carries the 1x counts (94/94/94, 47 output pairs,
47 playback pairs).
The profile reuses the UFX III channel table.

Factory names follow the shared name-function case with the UFX III.
Channels 0..29 use fixed tables.
Channels 30..93 are generated as `MADI %i` with index channel − 29
(MADI 1..MADI 64).
At 2x the names reach MADI 32.
At 4x the names reach MADI 16.

## 4. Preamps

The gain law case is shared (`0x1c`/`0x1f`/`0x28`).

| Input | Gain range | Step |
|---|---|---|
| 0..7 | 0..12 dB | 0.5 dB |
| 8..11 | 0..75 dB | 1 dB |

The profile carries the UFX II preamp rows (inputs 0..7 and 8..11).
Switch flags stay provisional with the operation sets.

## 5. Capability masks

Input masks share the `0x1c`/`0x1f`/`0x28` case.

| Channels | Mask |
|---|---|
| 0..7 | `0x4000780` |
| 8..11 | `0x208398` |
| >= 12 | `0x380` |

Playback mask is `0x80` on every channel.

Output masks follow the `0x1c` case directly.
Bit 28 (`0x10000000`) is set when version >= `0x2f`.
Base value before the tail OR: `0x60300` on channels 0..1,
`0x40300` on channels >= 2.
Channels 2..7 add `0x10000`.
Channels 8 and 10 add `0x100000`.
Every output channel adds bit 19 (`0x80000`) by the tail OR.
At version 1000: channels 0..1 `0x100e0300`, channels 2..7 `0x100d0300`,
channels 8 and 10 `0x101c0300`, all other channels `0x100c0300`.

## 6. Descriptor differences

Descriptor tables are the UfxP tables of
[`FIREFFACE-UFX-II-PROTOCOL-SPEC.md`](FIREFFACE-UFX-II-PROTOCOL-SPEC.md) §5
with no product-`0x1c` register increments.
The increments of the UFX III specification do not apply.

The output-DSP (RoomEQ) block applies when version > `0x2e`.
It carries two tail entries (`0x34→0x09 ×1.0`, `0x05→0x0a ×100.0`)
and ORs capability bit `0x1000`.
Version > `0x36`, nested inside that condition, writes the fixed float
words (2.0 at model offsets `0xc51c`/`0xc578`/`0x10234`/`0x10290`,
and the 9.9/0.4 pairs).

## 7. Flush differences

The flush law is the UfxP packed flush of
[`FIREFFACE-UFX-II-PROTOCOL-SPEC.md`](FIREFFACE-UFX-II-PROTOCOL-SPEC.md) §6.
The input-mix tail runs for product `0x1c` only with capability bit `0x1000`.
The unconditional form of the UFX III specification does not apply here.

## 8. Clock sources

This product offers seven clock sources: Word Clock, AES, Optical 1, Optical 2, MADI Opt.,
MADI Coax. and Internal.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.
The wire values are Internal 0, Word Clock 1, AES In 2, Optical 1
as 3, Optical 2 as 4, MADI Optical as 5 and MADI Coaxial as 6.
The profile lists Internal, Word Clock, AES In, Optical 1,
Optical 2, MADI Optical and MADI Coaxial.
Register `0x10` bit 8 is the SPDIF-professional field, bit 7 is the
single-speed word-clock field and bit 9 is the word-clock
termination field.
No optical-out field is defined for this product; the profile does not offer the row.

## 9. Metering

The macOS driver geometry is 8 pages of 1024 bytes at USB product ID `0x3fc1`
and 15 pages of 512 bytes at USB product ID `0x3fc2`.
The control interface is 1.
This product takes the explicit UfxP branch with the UFX III.
The branch processes 6 blocks per read.
Source block stride is `0x10` dwords.
Destination block stride is `0xe0` dwords.
The second sequential pass runs only for destination groups 0 and 4.
The profile carries meter layout `Unified`.
These meters use one unified reader.
The reader output buffer is `0x410` bytes.
Data dwords occupy buffer offsets `0x00..0x3ff`.
Offset `0x400` holds the page-kind field.
Offset `0x404` holds the group field.
Group values map to destination groups 0, 1, 4, 3 and 2 for input values 1 to 5.
Destination group stride is `0x3870` bytes.
Destination channel stride is `0x38` bytes.
Page kinds 1 and 2 scale raw values by `2.7755582233075e-17` as doubles.
Page kind 3 scales `(raw & 0x7fffff00)` by `7.450580596923828e-09` as floats.
Page kind 3 max-merges `raw & 0xf` into the overrange slot.
Group 1 feeds the playback strips.
Groups 0 and 3 are the alternative input groups.
Groups 2 and 4 are the alternative output groups.
The `LevelFX` setting selects the alternative groups.
`LevelFX` above 0.5 selects input group 0 and output group 4.
`LevelFX` at or below 0.5 selects input group 3 and output group 2.
Groups 0 and 4 carry the post-effects signal.
Groups 3 and 2 carry the pre-effects signal.
