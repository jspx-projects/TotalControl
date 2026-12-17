# Fireface UFX+ protocol specification

Support status: experimental.

This document defines the Fireface UFX+ (TotalMix FX product `0x1c`,
USB product `0x3fc1` or `0x3fc2`) control protocol.
The UFX+ uses the CUFXP model class.
[`FIREFFACE-UFX-III-PROTOCOL-SPEC.md`](FIREFFACE-UFX-III-PROTOCOL-SPEC.md)
applies to the UFX+ unless this document states a difference.
The UFX III specification in turn references the CUFXP tables of the
UFX II specification.
This document is the complete list of differences.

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
- [10. Open items](#10-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | TotalMix FX product code `0x1c` | The UFX+ model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One patcher table row, stride 12 bytes. |
| Capability word | word at model `+0xf68f0` | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product IDs | `0x3fc1` and `0x3fc2` |
| Host connection | USB |
| Model class | CUFXP, products `0x1c`/`0x1f`/`0x28` |
| Capability word | `0x40000bc`, OR `0x1000` when version > `0x2e` |
| Record arm | yes |

Record arm is yes by the three gates.
Gate B grants synthetic bit 35 to product `0x1c`.
Gate C: the CUFXP flush writes field 15 (input register 3, output register 5).
The two USB product IDs name the same model.
The init words differ between the two IDs.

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

The profile carries the UFX II preamp rows (inputs 0..3 and 8..11).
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

Descriptor tables are the CUFXP tables of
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

The flush law is the CUFXP packed flush of
[`FIREFFACE-UFX-II-PROTOCOL-SPEC.md`](FIREFFACE-UFX-II-PROTOCOL-SPEC.md) §6.
The input-mix tail runs for product `0x1c` only with capability bit `0x1000`.
The unconditional form of the UFX III specification does not apply here.

## 8. Clock sources

The UFX+ shares the CUFXP Settings-app table with the UFX II:
Internal, Word Clock, AES In, ADAT 1 In, ADAT 2 In,
MADI optical, MADI coaxial.
The MADI entries belong to the UFX+.
The profile lists the same seven sources.
Popup order within the shared table is open item 1 in the UFX III
specification and applies here for the UFX II side only.

## 9. Metering

The macOS driver geometry is 8 pages of 1024 bytes at USB product ID `0x3fc1`
and 15 pages of 512 bytes at USB product ID `0x3fc2`.
The control interface is 1.
The profile carries no meter layout (`MeterLayout::None`).
The page contents and slot map are open items.

## 10. Open items

1. Meter page layout (slot map and scaling for the 8 × 1024 B and 15 × 512 B geometries).
2. Windows driver model code and handler bodies for this product.
3. Preamp presence on inputs 4..7 (range-law values only).
4. Clock-source wire encodings for this class.
