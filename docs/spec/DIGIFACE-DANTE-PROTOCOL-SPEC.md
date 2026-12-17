# Digiface Dante protocol specification

Support status: experimental.

This document defines the Digiface Dante (TotalMix FX product `0x21`)
control protocol.
The Digiface Dante uses the CDF model class.
No kernel driver or hardware backend serves this model yet.
The profile is reachable through the mock simulation only.
No USB product ID is assigned to this product in any driver configuration.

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
| USB product ID | none assigned (open item 1) |
| Model class | CDF |
| Capability word | base word OR `0x400000` |
| Cell setter | vtable slot `+0xd8` |
| Strip flush | vtable slot `+0xa8` |
| Patcher | vtable slot `+0x100` |
| Record arm | unknown (profile carries false) |

The base capability word value is unknown (open item 2).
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
Input and playback presence depends on the runtime resolver type words
and cell existence.
The phones-pair device mechanism is open item 3.

## 5. Descriptor patching

The CDF patcher ORs capability bit `0x400000`.
For the Digiface Dante the patcher also writes the count word `0x80` at model `+0x13ff50`.
It writes the queue triple at model `+0xf7b30`/`+0xf7b34`/`+0xf7b38`.
The triple applies only when the version word exceeds `0x24`.
The patcher writes no descriptor registers.
Descriptor base offsets, factors and DSP entries are unknown (open item 4).
Whether the shared descriptor template applies unchanged is unknown.
No output-DSP block evidence exists for this class.

## 6. Flush law

The strip flush at vtable slot `+0xa8` walks block structures and clears
a leaf through the device-object calls.
It does not walk channel descriptors.
It is not a register-list flush of the UCX form.
The flush law for fields, including field 15, is unknown (open item 5).

## 7. Clock sources

The clock list for this product is unknown.
No clock table is assigned to this product.
The profile lists Internal only.
Clock sources are open item 6.

## 8. Metering

No meter geometry for this product is known.
No USB product ID exists in any driver configuration checked.
The profile carries no meter layout (`MeterLayout::None`).

## 9. Open items

1. Transport and USB product ID.
   No driver configuration assigns one.
2. Base capability word value and the record-arm gate A verdict.
3. Phones-pair device mechanism.
   Mask is 0. The profile grants Volume/Mute/Name/Loopback there.
4. Descriptor tables (input head, output head, DSP loop, settings) for the CDF class.
5. Strip-flush law at slot `+0xa8`, including field 15.
6. Clock-source list and wire encodings.
7. Meter page geometry and layout.
8. Transport facts (network transport is unproven).
