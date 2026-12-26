# Multiface Dante protocol specification

Support status: experimental.

This document defines the Multiface Dante (TotalMix FX product `0x23`)
control protocol.
The Multiface Dante uses the USBH19 model class.
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md)
defines the class laws (cell setter, flush word forms).
This document states the Multiface Dante differences.
This product takes the shared-tail descriptor set, not the UCX II set.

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
| Product | TotalMix FX product code `0x23` | The Multiface Dante model identity in TotalMix FX. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One patcher table row, stride 12 bytes. |
| Capability word | word at model `+0xf68f0` | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f88` |
| Host connection | USB |
| Model class | USBH19, products `0x22..0x26` and `0x2b` (settings class `UsbH19`) |
| Capability word | `0x100008bc` |
| Record arm | no |

Record arm is no.
Gate A passes: `0x100008bc & 0xa020000` clears gate A.
Gate B fails: product `0x23` receives no synthetic bit 35.
Gate C fails: neither head carries a field-15 entry.
The profile sets `record_arm: false`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 40 | 24 | 16 |
| Playback | 40 | 24 | 16 |
| Output | 42 | 26 | 18 |

The profile carries the 1x counts (40 inputs, 21 output pairs,
20 playback pairs).
The two extra outputs over inputs are the phones pair.

Factory names (one table for all families):

| Index | Name | Type |
|---|---|---|
| 0..7 | AN 1..AN 8 | Mic |
| 8..39 | Dante 1..Dante 32 | Network |
| 40..41 (output only) | PH L, PH R | — |

Factory output and playback pairs, in order:
AN 1/2, AN 3/4, AN 5/6, AN 7/8,
Dante 1/2 .. Dante 31/32,
PH L/R (output only).

## 4. Preamps

| Input | Gain range | Step | Phantom | Instrument |
|---|---|---|---|---|
| 0..7 | 0..12 dB | 0.5 dB | no | no |

All other inputs carry the default range-law values and no preamp rows.
The profile carries rows on inputs 0..7 only.
The input mask carries no phantom bit.
The TMFX preamp resolver carries no slot for this product.
Phantom is therefore absent at the TMFX layer.

Operation masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..7 | `0x4000500` |
| Input | >= 8 | `0x100` |
| Playback | all | 0 |
| Output | 0..7 | `0x90100` |
| Output | 8..39 | `0x80100` |
| Output | 40 (first phones channel) | `0x100100` |
| Output | >= 41 | `0x100` |


The output strip builder gates the reference-level combo.
The combo is visible when mask bits 16, 17 or 20 are set.
The gate term is `(mask & 0x130000) != 0`.
Bit 18 gates other slots.
Bit 18 does not gate the combo.
Bit 19 gates slot `+0x68`.
Bit 17 set assigns the items `[" +4dBu", " +13dBu", " +19dBu", " +24dBu"]`.
That assignment applies only on products `0x28` and 8.
Bit 20 set assigns the items `["Low", "High"]`.
Bit 16 set assigns the items `[" +4dBu", " +13dBu", " +19dBu"]`.
That assignment applies on products `0x22`, `0x23`, `0x24`, `0x25`, `0x26` and `0x28`.
The default item cluster is `[" -10dBV", "+4dBu", "Hi Gain", "+24dBu"]`.
The input-side default items are `[" -10dBV", " +4dBu", " Lo Gain"]`.

On this product output channels 0..7 carry bit 16.
Those channels show the three-item list.
Output channel 40 carries bit 20.
Channel 40 shows Low and High.
All other outputs show no reference-level combo.
Field `0x04` flushes to register `0x05` in both heads.
The factor is 1.0 in both heads.
The reference-level cell holds the selection index.
The flush writes the cell value multiplied by 1.0 and rounded.
The readback writes the device code divided by 1.0 into the cell.
The device code therefore equals the selection index.
The input items are overwritten in the caps branch for this product.
The overwrite assigns `[" +13dBu", " +19dBu"]`.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input descriptors at model `+0xb8f0`, output at `+0xf608`,
settings at `+0x11494`.

Input head (shared tail, 6 entries for the Multiface products,
9 entries for the UC II):
`0x02→0x00 ×1.0`, `0x00→0x01 ×1.0`, `0x08→0x02 ×1.0`,
`0x07→0x03 ×1.0`, `0x05→0x04 ×10.0`, `0x04→0x05 ×1.0`.

Output head (shared tail, 4 entries):
`0x02→0x02 ×1.0`, `0x00→0x03 ×1.0`, `0x07→0x04 ×1.0`, `0x04→0x05 ×1.0`.

DSP loop (shared tail, 15 entries, both families), registers `0x10..0x14`
and `0x20..0x2b`:
Fields in order: `0x15, 0x18, 0x17, 0x16, 0x22, 0x1b, 0x19, 0x1a, 0x1e,
0x1c, 0x1d, 0x23, 0x21, 0x1f, 0x20`.
Factors 10.0 on fields `0x1b, 0x1a, 0x1e, 0x1d, 0x21, 0x20`, else 1.0.

Settings tail (shared, 5 entries):
`0x22→0x3001 ×1.0`, `0x01→0x3003 ×1.0`, `0x1b→0x3004 ×10.0`,
`0x1a→0x3005 ×1.0`, `0x1f→0x3006 ×10.0`.

No output-DSP block applies.
No fixed float writes apply.
No field-15 entry exists in either head.

The UCX II input entries for fields `0x0b`, `0x0f`, `0x10` do not apply.
The UCX II output entries for fields `0x03`, `0x0f`, `0x10` do not apply.
The 27-entry DSP loop and 26-entry settings table of the UCX II do not apply.

## 6. Flush law

The flush word forms of
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §6
apply.
The playback-cell block and the tail replay are products `0x25`/`0x2b` only.

## 7. Clock sources

The Windows MADIface Settings applet 1.041 carries no clock-source popup for this product.
The applet places this product type in the disabled-controls group.
TMFX mirrors the device-uploaded clock word only.
The applet Multiface Dante dialog carries the network-clock controls.
Checkbox `0x61d` is Preferred Master.
Checkbox `0x646` is Sync to WCK.
The setter stores Preferred Master at bit 0 of config field `0x44`.
The setter stores Sync to WCK at bit 1 of config field `0x44`.
The readback decodes Leader and WCK sync from the packed status field.
The profile lists Internal only, because no selectable clock source exists for this product.

The Windows MADIface driver 1.041 write handler reads config
field `0x3c` and config field `0x44`.
The driver writes config field `0x3c` to the registry value
"Sync Ref".
The driver writes config field `0x44` to the registry value
"Div Wclk".
Config field `0x44` is read as a whole dword.
Every use of config field `0x44` is a nonzero test.
Config fields `0x68`, `0x7c` and `0x80` are never read on the
write path.
Those three fields are dropped on the write path.
For this product type config field `0x44` becomes a boolean.
That boolean occupies bit `0x80` of EP0 request `0x10`.
Bits 0 to 2 of EP0 request `0x10` are forced to binary 010.
That forcing overrides the config field `0x3c` packing into
bits 0 to 2.
When config field `0x44` changes and bit 3 of config field `0x3c`
is set, the driver sends EP0 request `0x1b`.
Request `0x1b` carries wValue `((config + 0x3c) & 3) | 8`.
Request `0x1b` carries wIndex `0xf`.

## 8. Metering

The macOS driver geometry for this product is 5 pages of 1024 bytes.
The control interface is 1.
This product takes an explicit branch.
Page kind 2 runs 3 iterations of 8 sequential dwords.
Each iteration writes a peak-style float and max-merges the overrange nibble.
Other page kinds fall through to the shared else branch.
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

## 9. Open items

1. FX-inclusive direction of the alternative meter groups.
2. Windows driver model code and handler bodies for this product.
3. Reference-level input-side groups.
   Input-side grouping beyond the linked-pair mirror is unconfirmed.
