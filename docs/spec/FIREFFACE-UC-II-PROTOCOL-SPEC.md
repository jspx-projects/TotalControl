# Fireface UC II protocol specification

Support status: not implemented.

No retail product carries this identity.
Do not bind USB product ID `0x3f81`.
The profile serves the mock simulation only.

This document defines the Fireface UC II (product `0x24`)
control protocol.
The UC II uses the UsbH19 model class.
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md)
defines the class laws (cell setter, flush word forms).
This document states the UC II differences.
The UC II takes the shared-tail descriptor set, not the UCX II set.
Fireface UC II is the protocol name for product `0x24`.
No retail product carries that name.
Product `0x24` is not the UC2 board revision.
The firmware 138 Hw Rev 6 unit speaks the UC options-word protocol
([`FIREFFACE-UC-PROTOCOL-SPEC.md`](FIREFFACE-UC-PROTOCOL-SPEC.md) §9).
This product speaks the UsbH19 descriptor protocol.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Descriptor tables](#5-descriptor-tables)
- [6. Flush law](#6-flush-law)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Open items](#9-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x24` | The UC II model identity. |
| Version word | word | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f81` |
| Host connection | USB |
| Model class | UsbH19, products `0x22..0x26` and `0x2b` |
| Capability word | `0x100008bc` |
| Record arm | no |

Record arm is no.
Gate A passes: `0x100008bc & 0xa020000` clears gate A.
Gate B fails: product `0x24` receives no synthetic bit 35.
Gate C fails: neither head carries a field-15 entry.
The profile sets `record_arm: false`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 18 | 14 | 12 |
| Playback | 18 | 14 | 12 |
| Output | 18 | 14 | 12 |

The profile carries the 1x counts (18/18/18, 9 output pairs).

Factory input names:

| Index | Name | Type |
|---|---|---|
| 0..1 | Mic 1, Mic 2 | Mic |
| 2..3 | AN 3, AN 4 | Instrument |
| 4..7 | AN 5..AN 8 | Line |
| 8..9 | SPDIF L, SPDIF R | SPDIF |
| 10..11 | AS 1, AS 2 | ADAT |
| 12..17 | ADAT 3..ADAT 8 | ADAT |

Factory output and playback pairs, in order:
AN 1/2, AN 3/4, AN 5/6, PH 7/8, SPDIF L/R, AS 1/2,
ADAT 3/4, ADAT 5/6, ADAT 7/8.

## 4. Preamps

| Input | Gain range | Step | Phantom | Instrument |
|---|---|---|---|---|
| 0..1 | 0..75 dB | 1 dB | yes | no |
| 2..3 | 0..12 dB below version `0x19`; 0..24 dB from version `0x19` | 0.5 dB | no | yes |
| 4..7 | 0..12 dB below version `0x19`; 0..24 dB from version `0x19` | 0.5 dB | no | no |

Inputs 2..7 carry version-gated profile preamp rows.
The gain maximum on inputs 2..7 is 12 dB below version `0x19` and 24 dB from
version `0x19`.
The step is 0.5 dB on both branches.
The mask grants the gain bit on inputs 2..7.
The mask grants the instrument bit on inputs 2..3.
The mask grants the AutoSet bit on inputs 0..3.
Phantom and PAD are absent on inputs 2..7.
The level switch is present on inputs 2..3 only.
The version word comes from upload word `0x3080`.
The stored version is `(value >> 8) & 0xff`.
The version word starts at 1000 when no upload has been parsed.
Gain presence on inputs 2..7 does not depend on the version.
Only the gain maximum depends on the version.
Instrument is false: the channel 0..1 mask has no bit 4.

Operation masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..1 | `0x8200108` |
| Input | 2..3 | `0x601110` |
| Input | 4..7 | `0x4001100` |
| Input | >= 8 | `0x100` |
| Playback | all | 0 |
| Output | 0..5 | `0x90100` |
| Output | 6 | `0x180100` |
| Output | >= 7 | `0x80100` |

Playback carries no mask on this product.
The playback mask `0x80` of the UCX II does not apply.


The output strip builder gates the reference-level combo.
The combo is visible when mask bits 16, 17 or 20 are set.
The gate term is `(mask & 0x130000) != 0`.
Bit 18 gates other slots.
Bit 18 does not gate the combo.
Bit 19 gates a slot.
Bit 17 set assigns the items `[" +4dBu", " +13dBu", " +19dBu", " +24dBu"]`.
That assignment applies only on products `0x28` and 8.
Bit 20 set assigns the items `["Low", "High"]`.
Bit 16 set assigns the items `[" +4dBu", " +13dBu", " +19dBu"]`.
That assignment applies on products `0x22`, `0x23`, `0x24`, `0x25`, `0x26` and `0x28`.
The default item cluster is `[" -10dBV", "+4dBu", "Hi Gain", "+24dBu"]`.
The input-side default items are `[" -10dBV", " +4dBu", " Lo Gain"]`.

On this product output channels 0..5 carry bit 16.
Those channels show the three-item list.
Output channel 6 carries bit 20.
Channel 6 shows Low and High.
Channels 7 and above show no reference-level combo.
Field `0x04` flushes to register `0x05` in both heads.
The factor is 1.0 in both heads.
The reference-level cell holds the selection index.
An input reference-level write applies to the channel and its
stereo-linked partner only.
No wider input group shares the code.
The flush writes the cell value multiplied by 1.0 and rounded.
The readback writes the device code divided by 1.0 into the cell.
The device code therefore equals the selection index.
The input items are overwritten in the caps branch for this product.
The overwrite assigns `[" +13dBu", " +19dBu"]`.
The overwrite applies to inputs 2..7.
The codes are 0 and 1 in that order.
Inputs 0..1 carry no input Level Range list on this product.
Field `0x04` stands on inputs 2..7.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input, output and settings descriptor tables are defined below.

Input head (shared tail extended to 9 entries):
`0x02→0x00 ×1.0`, `0x00→0x01 ×1.0`, `0x08→0x02 ×1.0`,
`0x07→0x03 ×1.0`, `0x05→0x04 ×10.0`, `0x04→0x05 ×1.0`,
`0x0d→0x05 ×1.0`, `0x06→0x06 ×1.0`, `0x0e→0x07 ×1.0`.

Output head (shared tail, 4 entries):
`0x02→0x02 ×1.0`, `0x00→0x03 ×1.0`, `0x07→0x04 ×1.0`, `0x04→0x05 ×1.0`.

DSP loop (shared tail, 15 entries, both families).
Fields `0x15, 0x18, 0x17` carry registers `0x10, 0x11, 0x12`.
The remaining fields carry registers `0x20..0x2b` in order:
Fields in order: `0x15, 0x18, 0x17, 0x16, 0x22, 0x1b, 0x19, 0x1a, 0x1e,
0x1c, 0x1d, 0x23, 0x21, 0x1f, 0x20`.
Factors 10.0 on fields `0x1b, 0x1a, 0x1e, 0x1d, 0x21, 0x20`, else 1.0.

Settings tail (shared, 5 entries):
`0x22→0x3001 ×1.0`, `0x01→0x3003 ×1.0`, `0x1b→0x3004 ×10.0`,
`0x1a→0x3005 ×1.0`, `0x1f→0x3006 ×10.0`.

No output-DSP block applies.
No fixed float writes apply.
The UCX II input entries for fields `0x0b`, `0x0f`, `0x10` do not apply.
The UCX II output entries for fields `0x03`, `0x0f`, `0x10` do not apply.
The 27-entry DSP loop and 26-entry settings table of the UCX II do not apply.

## 6. Flush law

The flush word forms of
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §6
apply.
The playback-cell block and the tail replay are products `0x25`/`0x2b` only.
Fields 6 and `0x0e` flush only on channels < 4 for this product.

## 7. Clock sources

The Settings-app clock table for USB product `0x3f81` is:
Internal, Word Clock, SPDIF In, Optical In.
The profile lists the same four sources in the same order.
The assignment rests on the driver-configuration ID binding.
`0x3f81` is absent from no searched artifact.
`0x3fcf` occurs in no searched artifact.

| Popup entry | Wire value |
|---|---|
| Internal | 0 |
| Word | 1 |
| SPDIF coax. | 2 |
| Optical In | 3 |

The wire value is the SyncRef dword.
Popup index and wire value are equal on this product.
Wires 0, 7 and 8 select the Internal entry.
Wire 1 selects Word.
Wire 2 selects SPDIF coax.
Wire 3 selects Optical In.
Any other wire selects no entry.
The clock send writes register `0x10` with
`wIndex 0x5cf`. The clock field (bits 0–3) values are: Internal 0,
Word 2, SPDIF coax. 4, Optical In 6.
Full law: [FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5.
The Settings applet carries a Termination checkbox for this
product.
The checkbox refresh reads bit 0 of the termination state.
The checkbox commit writes bit 0 of the termination state.
Software termination control exists at applet level for this
product.

## 8. Metering

This product shares the UCX meter handler (driver model `0x21`, USB product ID `0x3f81`).
Driver model codes are a separate namespace from product ids.
The meter endpoint is bulk IN `0x85`.
One read performs one transfer.
The driver requests `0x200` bytes.
A transfer shorter than `0xf4` bytes yields no page.
Page fields are copied verbatim.
No scaling or byte swapping occurs.
The output buffer is `0x188` bytes.
Bytes `0x184..0x187` hold the transfer status.

| Page bytes | Output bytes |
|---|---|
| 20 qwords `0x00..0x98` | identity `0x00..0x98` |
| 20 dwords `0xa0..0xec` | `0x100..` |
| dword `0xf0` (ring index) | `0x180..` |

The macOS driver geometry is 5 pages of 248 bytes.
The profile carries meter layout `UcxIf1`.
The profile carries hardware meters and playback meters.

## 9. Open items

1. Word clock termination wire position on product `0x24`.
   The applet software control is stated in §7.
   The profile carries no termination global.
   The wire bit position is unverified for this product.
   Deciding evidence is a capture of the configuration write
   that carries the termination bit on a unit of this product.
