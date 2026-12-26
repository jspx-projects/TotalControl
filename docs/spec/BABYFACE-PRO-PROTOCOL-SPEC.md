# Babyface Pro protocol specification

Support status: experimental.

This document defines the Babyface Pro (TotalMix FX product `0x1b`,
USB product `0x3fc0`) control protocol.
The Babyface Pro shares the CUCBF model class with the Babyface-classic.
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
| Product | TotalMix FX product code `0x1b` | The Babyface Pro model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Capability word | word at model `+0xf68f0` | The class capability word. Bit 25 records that record-arm enable is dropped. |
| Cell setter | vtable slot `+0xd8` | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fc0` |
| Host connection | USB |
| Model class | CUCBF, shared with UC and Babyface-classic |
| Capability word | previous value OR `0x2000040` |
| Record arm | no |
| EQ / Dynamics | no (§5) |

Record arm is no for three independent reasons.
Gate A: capability bit 25 is set, so the model setter drops the enable.
Gate B: field 15 needs synthetic bit 35, which is granted only to
products `{4, 0x1c, 0x1f, 0x25, 0x28}`.
Gate C: the CUCBF flush has no field-15 register entry.
The profile sets `record_arm: false`.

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
The CUCBF class has no EQ and no Dynamics section.
The Babyface-classic carries the same bit 8 with EQ disabled.
The profile therefore carries no EQ and no Dynamics operations.

Support is decided by mask ∩ field table and the runtime resolver bits.
The cell probe passes fields from 3 upward unconditionally.
The mask alone over-approximates.

## 6. Mixer writes

The cell setter law, level scale `int(value · 32768 ± 0.5)`, matrix cache
index `(family·20 + src)·20 + dest`, output cache, gate word and
device-object call are the CUCBF laws of the classic specification §10.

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

The Windows packer for driver model `0x0d` transforms its logical index
with divisor `0x12`, pair stride 26 and odd-block bonus 12.
Request `0x12` packing is the common form of the classic specification.
The TMFX setter chain is shared with the classic (same settings class
and device-object slot `+0x88`), so the composed wire law is:
inputs `26·dest + source`, playback `26·dest + 12 + source`, output
master `0x3e0 + dest`. Hardware confirmation is outstanding.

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
Hardware lock confirmation is open item 1.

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

| Page bytes | Output bytes |
|---|---|
| qwords `0x00..0x58` | `0x08..` |
| qwords `0x60..0xc8` | `0x98..` |
| qwords `0xd0..0x138` | `0x128..` |
| dwords `0x140..0x16c` | `0x1b8..` |
| dwords `0x170..0x1a4` | `0x200..` |
| dwords `0x1a8..0x1dc` | `0x248..` |

The macOS driver geometry is 1 page of 480 bytes.
The profile carries meter layout `BabyfaceProExpanded`.
The profile carries hardware meters and no playback meters.

## 9. Windows driver model

Driver model code for the Babyface Pro is `0x0d`.
The classic is model 1.

| Path | Babyface Pro (model `0x0d`) |
|---|---|
| Rate readback | request `0x17` IN, flag set |
| Settings ioctl `0x22604c` switch flush | request `0x17`, mask `0x3f`, plus a 4-byte follow-up write |
| Gain ioctl `0x226048` channel offset | +4 (classic: +2) |
| Gain flush `0x1a` | channels < 2 remapped (`v/3`, `v%3` packed) |
| Meter ioctl `0x226008` handler | §8 |
| Cell packer ioctl `0x226000` | pair stride 26 |

All EP0 writes are skipped in class-compliant mode.

## 10. Open items

1. Clock hardware lock confirmation for the two applet entries.
2. Per-parameter `device_read` flags.
3. Reference-level codes and groups.
4. Whether the channel 2..3 mask change at version `0xca` changes Pad/Inst support.
5. Semantics of the model-`0x0d` 4-byte `0x17` follow-up write.
6. Bit meaning of the rate-readback register `0x17` IN for the Pro.
7. Device-object packing of `(src, family, dest, level)` into the driver dword.
