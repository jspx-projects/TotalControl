# RME USB.IO protocol specification

Support status: experimental.

This document defines the RME USB.IO (product `0x29`)
control protocol.
The RME USB.IO is a USB interface board for a host device.
It uses the Df model class.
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
| Product | Product code `0x29` | The RME USB.IO model identity. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | not recorded in the decoded corpus |
| Host connection | USB |
| Model class | Df |
| Capability word | `0x400000` |
| Record arm | no |

Capability word `0x400000` is set for this class.
Gate A blocks the record-arm flush section.
The gate A term `(word & 0xa020000) == 0` holds for `0x400000`.
Gate B fails: product `0x29` receives no synthetic bit 35.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x29`.

Room EQ does not exist on this product.
The user guide marks the Room EQ snapshot entry not available for the USB.IO.
The user guide marks the Room EQ reset entries not valid for the USB.IO.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 128 | 64 | 32 |
| Playback | 128 | 64 | 32 |
| Output | 128 | 64 | 32 |

The profile carries the 1x counts (128 inputs, 64 output pairs,
64 playback pairs).

Every factory name is the plain channel number (channel + 1) in every family.
All input channels carry type Network.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | all | `0x80000` (bit 19 only) |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs.
Mask 0 does not suppress a field.
Channel presence is decided by the Df visibility predicate of
[`DIGIFACE-DANTE-PROTOCOL-SPEC.md`](DIGIFACE-DANTE-PROTOCOL-SPEC.md) §4.

## 5. Descriptor patching

This class defines no descriptor registers.
No descriptor triples are defined at the three channel heads
or at the settings head.
The descriptor heads are the shared templates of
[`DIGIFACE-DANTE-PROTOCOL-SPEC.md`](DIGIFACE-DANTE-PROTOCOL-SPEC.md) §5.

## 6. Flush law

This class reports no stored state at connect.
No startup word dump is requested or received for this class.

The Df strip flush walks block structures and does not walk channel
descriptors.
The flush law for fields is unknown (open item 1).

## 7. Clock sources

No clock-source list or setter exists for this class.
The user guide driver dialog lists the clock source options USB Interface and Device.
USB Interface uses the clock of the USB.IO board.
Device uses the clock of the host device.
The profile lists Internal only, because no selectable clock source exists for this product.

## 8. Metering

The profile carries meter layout `Unified`.
The macOS driver geometry for this product is not in the decoded corpus (open item 2).

## 9. Open items

1. Strip-flush law, including field 15.
2. Meter geometry and reader law for this product.
3. USB product ID of the board.
4. Count-word writes for product `0x29`.
