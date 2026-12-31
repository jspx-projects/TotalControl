# Digiface AVB protocol specification

Support status: experimental.

This document defines the Digiface AVB (product `0x1e`,
USB product `0x3ff1` and `0x3ff2`) control protocol.
The Digiface AVB uses the Df model class.
The userspace packed backend serves this model over the hwdep
transport through the queued cell law of §6.
The kernel driver binds the USB 2.0 personality and the USB 3.0
personality at alternate 2 on the pitch transport with verbatim
queued words.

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

### USB transport

| Property | USB 2.0 personality | USB 3.0 personality |
|---|---|---|
| USB product ID | `0x3ff2` | `0x3ff1` |
| Audio interface | 0, alternate 1 at every band | 0, alternate 2 at every band |
| Capture endpoint | EP `0x81`, isochronous | EP `0x81`, isochronous, 8192 bytes per interval |
| Playback endpoint | EP `0x02`, isochronous | EP `0x02`, isochronous, 8192 bytes per interval |
| Packets per transfer | 128, variable lengths (MADI pitch transport) | 128, variable lengths (MADI pitch transport) |
| Capture words per frame | 64 (1x), 32 (2x), 16 (4x) | 128 (1x), 64 (2x), 32 (4x) |
| Playback words per frame | 64 (1x), 32 (2x), 16 (4x) | 128 (1x), 64 (2x), 32 (4x) |
| Word channel | EP `0x05` OUT, interface 1, bulk | EP `0x05` OUT, interface 1, bulk |
| Meter endpoint | EP `0x84` IN, interface 1, bulk, 512 bytes per fetch | EP `0x84` IN, interface 1, bulk, 1024 bytes per fetch |
| MIDI pair | none | none |

Alternate 1 of the USB 3.0 personality carries the capture
endpoint as bulk in the descriptor ROM.
Alternate 2 carries both audio endpoints as isochronous.
Hardware stream-open confirmation is pending for both
personalities.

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

## 7. Clock sources

No clock-source list or setter exists for this class.
The profile lists Internal only, because no selectable clock source exists for this product.
The AVB network clock configuration belongs to the network dialog, not to the mixer clock source.

## 8. Metering

The macOS driver geometry for this product is 6 pages of 1024 bytes, shared with the Digiface Dante.
The Windows driver fetch length is 512 bytes for the USB 2.0 personality (marker dword at byte offset `0x120`) and 1024 bytes for the USB 3.0 personality (marker dword at byte offset 800).
The kernel fetches the personality length.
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
