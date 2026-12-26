# USB.MADI protocol specification

Support status: experimental.

This document defines the USB.MADI (TotalMix FX product `0x2c`)
control protocol.
The USB.MADI is a USB interface board for a host device.
It uses the CHM model class.
No kernel driver or hardware backend serves this model yet.
The profile is reachable through the mock simulation only.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Capability masks](#4-capability-masks)
- [5. Descriptor tables](#5-descriptor-tables)
- [6. Cell setter and queue drain](#6-cell-setter-and-queue-drain)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Open items](#9-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | TotalMix FX product code `0x2c` | The USB.MADI model identity in TotalMix FX. |
| Capability word | word at model `+0xf68f0` | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | not recorded in the decoded corpus |
| Host connection | USB |
| Model class | CHM, products `0x07`/`0x08`/`0x09`/`0x20`/`0x2c` (settings class `Hm`) |
| Record arm | no |

Gate B fails: product `0x2c` receives no synthetic bit 35.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x2c`.

Room EQ does not exist on this product.
The user guide marks the Room EQ snapshot entry not available for the USB.MADI.
The user guide marks the Room EQ reset entries not valid for the USB.MADI.

The settings-class factory assigns product `0x2c` to the CHM class.
The factory switch table has 44 entries, for products 1 to `0x2c`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 64 | 32 | 16 |
| Playback | 64 | 32 | 16 |
| Output | 64 | 32 | 16 |

The profile carries the 1x counts (64 inputs, 32 output pairs,
32 playback pairs).

Every factory name is the plain channel number (channel + 1) in every family.
All input channels carry type Madi.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | all | `0x80000` (bit 19 only) |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs.
Mask 0 does not suppress a field.

## 5. Descriptor tables

The CHM patcher enumeration in the decoded corpus covers products
`0x07`, `0x08`, `0x09` and `0x20`.
The application of the shared CHM tables to product `0x2c` is not decoded (open item 1).
The profile carries the Digiface USB sibling operation set, provisional.

## 6. Cell setter and queue drain

The queued cell setter law of the CHM class is not decoded for this product (open item 1).

## 7. Clock sources

The user guide driver dialog lists the clock source options USB Interface and Device.
USB Interface makes the USB.MADI the clock master.
Device uses the clock of the host device.
The profile lists USB Interface and Device in that order.

## 8. Metering

The profile carries meter layout `Unified`.
The macOS driver geometry for this product is not in the decoded corpus (open item 2).

## 9. Open items

1. CHM patcher, cell setter and queue-drain application to product `0x2c`.
2. Meter geometry and reader law for this product.
3. USB product ID of the board.
4. Capability word of this product.
5. USB descriptors, streaming format and sample-rate encoding.
6. Clock wire codes for the USB Interface and Device options.
