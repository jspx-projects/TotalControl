# Digiface AVB protocol specification

Support status: experimental.

This document defines the Digiface AVB (product `0x1e`,
USB product `0x3ff1` and `0x3ff2`) control protocol.
The Digiface AVB uses the Df model class.
The userspace packed backend serves this model over the hwdep
transport through the queued cell law of §6.
The kernel driver binds the USB 2.0 personality on the pitch
transport with verbatim queued words.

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
| Product | Product code `0x1e` | The Digiface AVB model identity. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3ff1` and `0x3ff2` |
| Host connection | USB |
| Model class | Df |
| Capability word | `0x400000` |
| Record arm | no |

Capability word `0x400000` is set for this class.
Gate A blocks the record-arm flush section.
The gate A term `(word & 0xa020000) == 0` holds for `0x400000`.
Gate B fails: product `0x1e` receives no synthetic bit 35.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x1e`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 128 | 128 | 64 |
| Playback | 128 | 64 | 32 |
| Output | 130 | 130 | 66 |

The profile carries the 1x counts (128 inputs, 65 output pairs,
64 playback pairs).
The two extra outputs over inputs are the phones pair.

Every factory name is the plain channel number (channel + 1), except the output phones pair.

| Index | Name | Family |
|---|---|---|
| 0..127 | 1..128 | all |
| 128 | PH L | output |
| 129 | PH R | output |

All input channels carry type Network.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | 0..127 | `0x80000` (bit 19 only) |
| Output | 128..129 (phones pair) | 0 |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs,
including the phones pair.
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

Descriptor strip fields are stored and dirty-marked.
The flush sends no strip words for this class.
The flush law is the Df law of
[`DIGIFACE-DANTE-PROTOCOL-SPEC.md`](DIGIFACE-DANTE-PROTOCOL-SPEC.md) §6:
queued matrix cells and the single-bit loopback tail.
This product takes no one-shot send.

Register `0x10` carries three single-field sends beyond the clock
mask of §7.
The Identify field is bit `0x0200`: a send carrying the bit as both
words (`wValue` and `wIndex` `0x0200`) requests device identification.
Field A is bit `0x0400`: `wValue` carries the bit or not, `wIndex`
is `0x0400`.
Field B is bit `0x0800`: `wValue` carries the bit or not, `wIndex`
is `0x0800`.
Fields A and B each take a boolean argument and are set or cleared
as a whole.

## 7. Clock sources

The clock-source write for this product sends EP0 register `0x10`
with update mask `0x00f8` (bits 3-7); `wValue` is eight times the
source argument for arguments `0..0x11`, and bit 7 alone (`0x80`)
above that range.
The clock modes 0-15 map to the source argument: mode 0 to `0x11`,
mode 1 to `0x10`, mode `k` at 2 and above to `k-2`; any other mode
maps to `0x11`.
The mode names are: mode 0 Internal Clock, mode 1 Word Clock,
modes 2-15 Input Stream 1 to Input Stream 14 in order.
The profile lists these sixteen names in mode order.

The network clock domain is separate from the device clock word:
sampling-rate and clock-source selection over the network path
(AVDECC) offers 44100, 48000, 88200, 96000, 176400 and 192000 Hz.
The profile's sample-rate list is exactly these six rates, in this
order.

## 8. Metering

The macOS driver geometry for this product is 6 pages of 1024 bytes, shared with the Digiface Dante.
The control interface is 1.
The profile carries meter layout `Unified`.
These meters use one unified reader.
The reader laws of
[`DIGIFACE-DANTE-PROTOCOL-SPEC.md`](DIGIFACE-DANTE-PROTOCOL-SPEC.md) §8 apply:
reader output buffer `0x410` bytes, data dwords at offsets `0x00..0x3ff`,
page-kind field at offset `0x400`, group field at offset `0x404`,
destination group stride `0x3870`, destination channel stride `0x38`,
the page-kind scales, and the `LevelFX` alternative-group selection.

## 9. Open items

1. Presence bits of the connection status field for this product.
2. Count-word writes for product `0x1e`.
3. Room EQ applicability on this product. The GUI supplies no Room EQ surface today (TODO I1).
5. GUI supply of the `LevelFX` selection. No code supplies it today.
6. The names and device-visible effects of register `0x10` fields
   A (`0x0400`) and B (`0x0800`) of §6.
   The send law is verified (§6); no control in the searched host
   binaries names either field, and no searched host component
   issues either send.
   Deciding evidence is a bus capture of either send correlated
   with the device-visible effect, or the issuing host component.
