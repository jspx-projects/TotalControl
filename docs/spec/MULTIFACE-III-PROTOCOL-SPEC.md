# Multiface III protocol specification

Support status: experimental.

This document defines the Multiface III (product `0x22`)
control protocol.
The Multiface III uses the UsbH19 model class.
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md)
defines the class laws (cell setter, flush word forms).
This document states the Multiface III differences.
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
| Product | Product code `0x22` | The Multiface III model identity. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |
| Words | count | Audio words per frame at the current rate band. |
| Packet | transfer unit | One isochronous packet inside a 128-packet audio transfer. |
| Header word | word | The first word of a capture block, carrying the frame count and flag bits. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f80` |
| Host connection | USB |
| Model class | UsbH19, products `0x22..0x26` and `0x2b` |
| Capability word | `0x100008bc` |
| Record arm | no |
| Windows driver model code | `0x1c` |

The ioctl dispatch handlers are shared across driver models.
Ioctl `0x226014` takes the generic path for this model.
Ioctl `0x226058` takes the direct-send path for this model.
Record arm is no.
Gate A passes: `0x100008bc & 0xa020000` clears gate A.
Gate B fails: product `0x22` receives no synthetic bit 35.
Gate C fails: neither head carries a field-15 entry.
The profile sets `record_arm: false`.

### USB transport

The USB2 configuration length is 149 bytes.
Interface 0 carries the audio endpoints.
Interface 1 carries the interrupt, bulk and meter endpoints.
Interface 2 carries the bulk pair.
Interface 3 carries the state pair.

| Interface | Alternate | Endpoints |
|---|---|---|
| 0 | 0 | EP `0x81` isochronous maxpacket 0, EP `0x02` isochronous maxpacket 0 |
| 0 | 1 | EP `0x81` isochronous maxpacket `0xc00`, EP `0x02` isochronous maxpacket `0xa58` |
| 1 | 0 | EP `0x83` interrupt 8 bytes, EP `0x84` bulk `0x200`, EP `0x05` bulk `0x200`, EP `0x8a` bulk `0x200`, EP `0x0b` bulk `0x200` |
| 2 | 0 | EP `0x86` bulk `0x200`, EP `0x07` bulk `0x200` |
| 3 | 0 | EP `0x88` bulk `0x200`, EP `0x09` bulk `0x200` |

Audio transfers carry 128 packets.
Packet byte length is frames in the packet times words times 4.
Words per packet use the rate band law:

| Rate | Words |
|---|---|
| At or below 50000 Hz | 24 |
| Above 50000 Hz and at or below 100000 Hz | 16 |
| Above 100000 Hz | 12 |

The capture header word carries the frame count in its low bits.
The frame-count mask is `0x1f` below 199489 Hz and `0x7f` at or above 199489 Hz.
The flag mask is `0xc0` below 199489 Hz and `0x80` at or above 199489 Hz.
A set flag bit in a block-start header word increments the header error counter and requests a stream reset.
The header check runs once per 256-word block.
State reads use EP0 requests `0x1c`, `0x1e` and `0x1f`, each with a 4-byte value.
The transport facts in this section are verified.

The kernel binds this product on interface 0 alternate 1.
Playback packets are pure audio.
Capture packets carry the 4-byte header word before the audio.
The kernel seeds the packet lengths from the pitch law at stream start.
Capture completion refills the length slot 12 URBs ahead from the header frame counts.
A set flag bit in a block-start header word counts an error and restarts the engine.
The meter fetch uses EP `0x84` with a 512-byte transfer.
Packed register words leave on EP `0x0b` of interface 1.
State responses arrive on EP `0x8a` of interface 1.
Both endpoints are verified.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 24 | 16 | 12 |
| Playback | 24 | 16 | 12 |
| Output | 26 | 18 | 14 |

The profile carries the 1x counts (24 inputs, 13 output pairs,
12 playback pairs).
The two extra outputs over inputs are the phones pair.

Factory input names:

| Index | Name | Type |
|---|---|---|
| 0..7 | AN 1..AN 8 | Mic |
| 8..23 | ADAT 1..ADAT 16 | ADAT |

Factory output and playback pairs, in order:
AN 1/2, AN 3/4, AN 5/6, AN 7/8,
ADAT 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8,
ADAT 9/10, ADAT 11/12, ADAT 13/14, ADAT 15/16,
PH L/R (output only).

## 4. Preamps

| Input | Gain range | Step | Phantom | Instrument |
|---|---|---|---|---|
| 0..7 | 0..12 dB | 0.5 dB | no | no |

The input mask for channels 0..7 carries no phantom bit.
The input head descriptor table for this product carries no phantom field.
All other inputs carry the default range-law values and no preamp rows.
The profile carries rows on inputs 0..7 only.

Operation masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..7 | `0x4000500` |
| Input | >= 8 | `0x100` |
| Playback | all | 0 |
| Output | 0..7 | `0x90100` |
| Output | 8..23 | `0x80100` |
| Output | 24 (first phones channel) | `0x100100` |
| Output | >= 25 | `0x100` |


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

On this product output channels 0..7 carry bit 16.
Those channels show the three-item list.
Output channel 24 carries bit 20.
Channel 24 shows Low and High.
All other outputs show no reference-level combo.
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

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input, output and settings descriptor tables are defined below.

Input head (shared tail, 6 entries for the Multiface products,
9 entries for the UC II):
`0x02→0x00 ×1.0`, `0x00→0x01 ×1.0`, `0x08→0x02 ×1.0`,
`0x07→0x03 ×1.0`, `0x05→0x04 ×10.0`, `0x04→0x05 ×1.0`.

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

The Windows MADIface Settings applet 1.041 carries a four-entry clock popup for this product.
The popup order is Word, Optical1, Optical2 and Internal.
Clock wire 1 selects Word in the applet cursor law.
Clock wire 2 selects Optical 1 in the applet cursor law.
Clock wire 3 selects Optical 2 in the applet cursor law.
Clock wire 0 selects Internal in the applet cursor law.
The profile lists Internal, Word, Optical 1 and Optical 2.
The applet setter writes SyncRef 1 for Word.
The applet setter writes SyncRef 2 for Optical 1.
The applet setter writes SyncRef 3 for Optical 2.
The applet setter writes SyncRef 0 for Internal.
SyncRef 0 is the canonical Internal wire for this product.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.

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

## 8. Metering

The meter fetch reads EP `0x84` with a 512-byte transfer length.
The fetch stores into a 5-page ring.
The macOS driver geometry for this product is 5 pages of 392 bytes.
The control interface is 1.
This product takes the shared else branch with the UFX II and the Digiface AES.
The peak pass starts at source offset `0x100` bytes.
The RMS-style pass writes 32 sequential channels first.
The profile carries meter layout `Unified`.
These meters use one unified reader.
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
Groups 0 and 4 carry the post-effects signal.
Groups 3 and 2 carry the pre-effects signal.

## 9. Open items

1. Wire sample format. The kernel resolves the wire format from the transport (isochronous carries float32). Hardware confirmation for this product is pending.
2. Hardware stream-open verification of the transport facts in §2.
