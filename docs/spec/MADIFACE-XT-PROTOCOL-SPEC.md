# MADIface XT protocol specification

Support status: experimental.

This document defines the MADIface XT (TotalMix FX product `0x08`,
USB product `0x3fca` and `0x3fcb`) control protocol.
The MADIface XT uses the CHM model class.
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md)
applies to the MADIface XT unless this document states a difference.
This document is the complete list of differences.
No kernel driver or hardware backend serves this model yet.
The profile is reachable through the mock simulation only.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Capability masks](#5-capability-masks)
- [6. Descriptor tables](#6-descriptor-tables)
- [7. Cell setter and queue drain](#7-cell-setter-and-queue-drain)
- [8. Clock sources](#8-clock-sources)
- [9. Metering](#9-metering)
- [10. Open items](#10-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | TotalMix FX product code `0x08` | The MADIface XT model identity in TotalMix FX. |
| Version word | reported firmware version | The word the version gates test. |
| Capability word | word at model `+0xf68f0` | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fca` and `0x3fcb` |
| Host connection | USB |
| Model class | CHM, products `0x07`/`0x08`/`0x09`/`0x20`/`0x2c` (settings class `Hm`) |
| Record arm | no |

Gate B fails: product `0x08` receives no synthetic bit 35.
The profile sets `record_arm: false`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 196 | 100 | 52 |
| Playback | 198 | 102 | 54 |
| Output | 198 | 102 | 54 |

The profile carries the 1x counts (196 inputs, 99 output pairs,
99 playback pairs).

Factory names for inputs:

| Index | Name |
|---|---|
| 0 | Mic 1 |
| 1 | Mic 2 |
| 2 | AES L |
| 3 | AES R |
| 4..195 | generated `M<bank>-<index>`, bank = (index − 4) / 64 + 1, index = (index − 4) % 64 + 1 |

Factory names for outputs:

| Index | Name |
|---|---|
| 0 | AN 1 |
| 1 | AN 2 |
| 2 | AES L |
| 3 | AES R |
| 4 | PH L |
| 5 | PH R |
| 6..197 | generated `M<bank>-<index>`, bank = (index − 6) / 64 + 1, index = (index − 6) % 64 + 1 |

Playback names follow the output names in every family branch.
Input channel types are Mic at 0 and 1, SPDIF at 2 and 3, and Madi from 4 onward.

With the `SeparateMadiPorts` name option on, generated names are bank-indexed.
The divisor is 64, 32 or 16 at 1x, 2x and 4x.
With the option off, generated names are bare MADI numbers.
The profile carries the option-on names at 1x.

## 4. Preamps

Inputs 0 and 1 are mic/line preamps.
The range law caps their gain at 60 dB when the version word is at most `0x34`.
The range law caps their gain at 75 dB when the version word exceeds `0x34`.
The gain step is 1 dB.
The gain minimum is 0 dB.
Phantom power and AutoSet exist on inputs 0 and 1.
Pad, instrument input and the level switch do not exist on inputs 0 and 1.
No other input carries a preamp.
The user guide corroborates the mic inputs, phantom power and AutoSet.

The profile carries two preamp rows, inputs 0 and 1, with the
version-gated maximum (60 dB below version `0x35`, 75 dB from version
`0x35`), phantom and AutoSet on, pad, instrument and level off.

## 5. Capability masks

| Family | Channels | Version | Mask |
|---|---|---|---|
| Input | 0..1 | at most `0x34` | `0x20038a` |
| Input | 0..1 | above `0x34` | `0x8200388` |
| Input | 2..195 | any | `0x380` |
| Playback | all | any | `0x80` |
| Output | 4..5 | below `0x35` | `0x40300` |
| Output | all others | below `0x35` | `0xc0300` |
| Output | 4..5 | `0x35` or above | table row OR `0x10000000`, and channel 4 also OR `0x100000` |
| Output | 0..1 | `0x35` or above | table row OR `0x10020000` |
| Output | all others | `0x35` or above | table row OR `0x10000000` |

The input masks on inputs 0 and 1 carry the phantom and AutoSet bits.
No input mask carries the pad, instrument or level-switch bits.

## 6. Descriptor tables

The shared CHM tables of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §5 apply:
input head (8 entries), output head (4 entries), DSP loop (27 entries),
settings (20 entries).

Product `0x08` adds two version-gated blocks.

| Version | Block |
|---|---|
| below `0x35` | settings extra, 5 entries |
| `0x35` or above | output-DSP block (32 entries) plus a 3-entry tail, capability bit `0x1000` ORed |

Version above `0x23` writes the fixed words `0x2a` at model `+0x12adc`,
1.0 at `+0x12ae0`, `0x2b` at `+0x12b38`, `0x2c` at `+0x12b94`.

## 7. Cell setter and queue drain

The queued cell setter and queue drain of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §6 apply.

## 8. Clock sources

The user guide lists the clock source options as Internal, Word, MADI and AES.
The profile lists Internal, Word, MADI and AES in that order.
The clock wire codes are not decoded (open item 1).

## 9. Metering

The profile carries meter layout `Unified`.
The macOS driver geometry for this product is not in the decoded corpus (open item 2).

## 10. Open items

1. Clock wire codes for the four clock sources.
2. Meter geometry and reader law for this product.
3. Queue-drain caller and cadence for slot `+0xa0`.
4. HM strip-flush law and sync law.
5. Device-write encoding behind device vtable `+0x90`.
6. USB descriptors, streaming format and sample-rate encoding.
7. Front-panel gain step granularity against the range-law step.
8. GUI supply of the `SeparateMadiPorts` naming option. Neither the GUI nor the core supplies the option today. The profile carries the option-on names.
9. Room EQ applicability on this product. The GUI supplies no Room EQ surface today (TODO I1).
