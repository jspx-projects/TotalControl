# MADIface XT protocol specification

Support status: experimental.

This document defines the MADIface XT (product `0x08`,
USB product `0x3fca` and `0x3fcb`) control protocol.
The MADIface XT uses the Hm model class.
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md)
applies to the MADIface XT unless this document states a difference.
This document is the complete list of differences.
The kernel driver binds the USB 2.0 personality (`0x3fcb`) for audio,
meters and mixer words on the MADI pitch transport; hardware
stream-open confirmation is pending.
The kernel driver binds the USB 3.0 personality (`0x3fca`) on the
MADI pitch transport; hardware stream-open confirmation is pending.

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
- [10. Forwarded remote controls](#10-forwarded-remote-controls)
- [11. Open items](#11-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x08` | The MADIface XT model identity. |
| Version word | reported firmware version | The word the version gates test. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fca` and `0x3fcb` |
| Host connection | USB |
| Model class | Hm, products `0x07`/`0x08`/`0x09`/`0x20`/`0x2c` |
| Record arm | no |

Gate B fails: product `0x08` receives no synthetic bit 35.
The profile sets `record_arm: false`.

### 2.1 USB transport (USB 2.0 personality)

| Property | Value |
|---|---|
| USB product ID | `0x3fcb` |
| Audio interface | 0, alternate 1 at every band |
| Capture endpoint | EP `0x81`, isochronous, max packet `0xc00` |
| Playback endpoint | EP `0x02`, isochronous, max packet `0x1300` |
| Packets per transfer | 128, variable lengths (MADI pitch transport) |
| Capture words per frame | 68 (1x), 36 (2x), 20 (4x) |
| Playback words per frame | 70 (1x), 38 (2x), 22 (4x) |
| State word pair | EP `0x0b` OUT, EP `0x8a` IN, interface 1, bulk |
| Meter endpoint | EP `0x84` IN, interface 1, bulk, 512 bytes per fetch |
| MIDI pair | EP `0x07` OUT, EP `0x86` IN, interface 2, one port |

The USB 2.0 personality profile (`madiface_xt_usb2`) carries the 1x
counts (68 inputs, 35 output pairs, 35 playback pairs).
Its factory names are the first 68 input names and the first 70 output
names of the USB 3.0 tables.

Open items for this personality: wire sample format and hardware
stream-open verification.

### 2.2 USB transport (USB 3.0 personality)

| Property | Value |
|---|---|
| USB product ID | `0x3fca` |
| Audio interface | 0, alternate 2 at every band |
| Capture endpoint | EP `0x81`, isochronous, 8192 bytes per interval |
| Playback endpoint | EP `0x02`, isochronous, 8192 bytes per interval |
| Packets per transfer | 128, variable lengths (MADI pitch transport) |
| Capture words per frame | 196 (1x), 100 (2x), 52 (4x) |
| Playback words per frame | 198 (1x), 102 (2x), 54 (4x) |
| State word pair | EP `0x0b` OUT, EP `0x8a` IN, interface 1, bulk |
| Meter endpoint | EP `0x84` IN, interface 1, bulk, 512 bytes per fetch |
| MIDI pair | EP `0x07` OUT, EP `0x86` IN, interface 2, one port |

Alternate 1 carries the capture endpoint as bulk in the descriptor
ROM.
Alternate 2 carries both audio endpoints as isochronous.

Open items for this personality: wire sample format and hardware
stream-open verification.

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

The shared Hm tables of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §5 apply:
input head (8 entries), output head (4 entries), DSP loop (27 entries),
settings (20 entries).

Product `0x08` adds two version-gated blocks.

| Version | Block |
|---|---|
| below `0x35` | settings extra, 5 entries |
| `0x35` or above | output-DSP block (32 entries) plus a 3-entry tail, capability bit `0x1000` ORed |

Version above `0x23` defines the fixed words `0x2a`,
1.0, `0x2b` and `0x2c`.

## 7. Cell setter and queue drain

The queued cell setter and queue drain of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §6 apply.

## 8. Clock sources

This product offers six clock sources: Word, AES, MADI 1, MADI 2, MADI 3 and Internal.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.
The wire values are Internal 0, Word 1, AES 2, MADI 1 as 3,
MADI 2 as 4 and MADI 3 as 5.
The profile lists Internal, Word, AES, MADI 1, MADI 2 and MADI 3.

## 9. Metering

The profile carries meter layout `Unified`.
The macOS driver geometry for this product is not in the decoded corpus (open item 1).

## 10. Forwarded remote controls

Generation is the high byte of word `0x3cb6`.
Word `0x3cbc` carries the forwarded ARC USB key mask.
Bit `n` diffs into PC-bank index `12 + n` (ARC USB keys 1-15, then footswitch).
Execution runs only while the startup countdown is zero.
At generation `0x35` or above, word `0x3cb9` carries the forwarded
ARC USB encoder delta in the same transformed form as the UsbH19
encoder word `0x3083`, applied as-is to the PC-bank encoder target.
Below generation `0x35`, word `0x3cb9` carries the mini-DIN ARC
keys in bits 1..7 with the negated encoder byte in bits 8..15,
under the UCX `0x3f03` law.

## 11. Open items

1. Meter geometry and reader law for this product.
2. USB descriptors, streaming format and sample-rate encoding.
3. Front-panel gain step granularity against the range-law step.
4. GUI supply of the `SeparateMadiPorts` naming option. Neither the GUI nor the core supplies the option today. The profile carries the option-on names.
5. Room EQ applicability on this product. The GUI supplies no Room EQ surface today (TODO I1).
