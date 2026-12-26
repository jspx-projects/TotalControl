# Digiface Dante protocol specification

Support status: experimental.

This document defines the Digiface Dante (TotalMix FX product `0x21`)
control protocol.
The Digiface Dante uses the CDF model class.
No kernel driver or hardware backend serves this model yet.
The profile is reachable through the mock simulation only.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Capability masks](#4-capability-masks)
- [5. Descriptor patching](#5-descriptor-patching)
- [6. Flush law](#6-flush-law)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Open items](#9-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | TotalMix FX product code `0x21` | The Digiface Dante model identity in TotalMix FX. |
| Capability word | word at model `+0xf68f0` | The class capability word. |
| Cell setter | vtable slot `+0xd8` | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fa1` and `0x3fa2` |
| Host connection | USB |
| Model class | CDF |
| Capability word | base word OR `0x400000` |
| Cell setter | vtable slot `+0xd8` |
| Strip flush | vtable slot `+0xa8` |
| Patcher | vtable slot `+0x100` |
| Record arm | unknown (profile carries false) |

The base capability word value is unknown (open item 1).
Record arm is unknown.
Gate B fails: this product receives no synthetic bit 35.
Gate A depends on the unknown base word.
Gate C has no field-15 descriptor entry in the patcher evidence.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x21`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 128 | 128 | 128 |
| Playback | 128 | 96 | 80 |
| Output | 130 | 130 | 130 |

The profile carries the 1x counts (128 inputs, 65 output pairs,
64 playback pairs).
The two extra outputs over inputs are the phones pair.

Every factory name is generated. No name table exists.

| Index | Name | Type |
|---|---|---|
| 0..63 | DA 1..DA 64 | Network |
| 64..127 | MA 1..MA 64 | Network |
| 128..129 (output only) | PH L, PH R | — |

Output and playback pairs, in order:
DA 1/2 .. DA 63/64, MA 1/2 .. MA 63/64,
PH L/R (output only).

Stereo names join the two channel names with `/`.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | 0..127 | `0x80000` (bit 19 only) |
| Output | >= 128 (phones pair) | 0 |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs,
including the phones pair.
Input and playback presence depends on the runtime resolver type words.
The cell probe passes fields from 3 upward unconditionally.
The phones-pair device mechanism is open item 2.

## 5. Descriptor patching

The CDF patcher ORs capability bit `0x400000`.
For the Digiface Dante the patcher also writes the count word `0x80` at model `+0x13ff50`.
It writes the queue triple at model `+0xf7b30`/`+0xf7b34`/`+0xf7b38`.
The triple applies only when the version word exceeds `0x24`.
The patcher writes no descriptor registers.
Descriptor base offsets, factors and DSP entries are unknown (open item 3).
Whether the shared descriptor template applies unchanged is unknown.
No output-DSP block evidence exists for this class.

## 6. Flush law

The strip flush at vtable slot `+0xa8` walks block structures and clears
a leaf through the device-object calls.
It does not walk channel descriptors.
It is not a register-list flush of the UCX form.
The flush law for fields, including field 15, is unknown (open item 4).

## 7. Clock sources

The Windows MADIface Settings applet 1.041 carries no clock-source popup for this product.
The applet clock fill skips this product type.
TMFX carries no clock-source list or setter for the CDF class.
The applet Dante dialog carries the network-clock controls instead.
Checkbox `0x61d` is Preferred Leader.
Checkbox `0x646` is Sync To External.
The setter stores Preferred Leader at bit 0 of config field `0x44`.
The setter stores Sync To External at bit 1 of config field `0x44`.
Combo `0x603` is the BNC I/O selector.
The setter stores the combo index into three packed status fields at once.
The readback decodes Mode, Preferred Leader and Sync from the packed status field.
The profile lists Internal only, because no selectable clock source exists for this product.
Driver handling of the applet fields on write is open item 5.

## 8. Metering

The macOS driver geometry for this product is 6 pages of 1024 bytes.
The control interface is 1.
This product takes the CDF branch with the Digiface Ravenna.
Page kind 2 also writes buffer dwords 0 and 1 to destination offsets `0x1c00` and `0x1c38`.
Page kinds 3 and 4 use peak-style windows of `0x7c` dwords.
The profile carries meter layout `Unified`.
TMFX reads these meters through one unified reader.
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
Presence for this product reads bits from the connection status field.
Input presence tests bit `0x40000` of that field.
Output presence tests bit `0x80000` of that field.

## 9. Open items

1. Base capability word value and the record-arm gate A verdict.
2. Phones-pair device mechanism.
   Mask is 0. The profile grants Volume/Mute/Name/Loopback there.
3. Descriptor tables (input head, output head, DSP loop, settings) for the CDF class.
4. Strip-flush law at slot `+0xa8`, including field 15.
5. Driver handling of the applet network-clock fields on write.
6. FX-inclusive direction of the alternative meter groups.
