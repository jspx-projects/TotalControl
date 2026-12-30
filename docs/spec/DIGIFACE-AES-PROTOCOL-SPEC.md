# Digiface AES protocol specification

Support status: experimental.

This document defines the Digiface AES (product `0x26`)
control protocol.
The Digiface AES uses the UsbH19 model class.
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md)
defines the class laws (cell setter, flush word forms).
This document states the Digiface AES differences.
This product takes a dedicated input head with the shared output head,
DSP loop and settings tail.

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
| Product | Product code `0x26` | The Digiface AES model identity. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f89` |
| Host connection | USB |
| Model class | UsbH19, products `0x22..0x26` and `0x2b` |
| Capability word | `0x100000bc` (the class default, retained) |
| Record arm | no |
| Windows driver model code | `0x22` |

The ioctl dispatch handlers are shared across driver models.
Ioctl `0x226014` takes the generic path for this model.
Ioctl `0x226058` takes the direct-send path for this model.
Record arm is no.
Gate A passes: the capability word clears gate A.
Gate B fails: product `0x26` receives no synthetic bit 35.
Gate C fails: neither head carries a field-15 entry.
The profile sets `record_arm: false`.

### USB transport

The USB2 configuration length is 225 bytes.
Interface 0 carries the audio endpoints.
Interface 1 carries the interrupt, bulk and meter endpoints.
Interface 2 carries the bulk pair.
Interface 3 carries the state pair.
Interface 4 carries the MIDI class pair.

| Interface | Alternate | Endpoints |
|---|---|---|
| 0 | 0 | EP `0x81` isochronous maxpacket 0, EP `0x02` isochronous maxpacket 0 |
| 0 | 1 | EP `0x81` isochronous maxpacket `0x320`, EP `0x02` isochronous maxpacket `0x3e8` |
| 1 | 0 | EP `0x83` interrupt 8 bytes, EP `0x84` bulk `0x200`, EP `0x05` bulk `0x200`, EP `0x8a` bulk `0x200`, EP `0x0b` bulk `0x200` |
| 2 | 0 | EP `0x86` bulk `0x200`, EP `0x07` bulk `0x200` |
| 3 | 0 | EP `0x88` bulk `0x200`, EP `0x09` bulk `0x200` |
| 4 | 0 | EP `0x0d` bulk `0x200`, EP `0x8c` bulk `0x200` |

Words per packet use the rate band law.
Capture words and playback words differ.

| Rate | Capture words | Playback words |
|---|---|---|
| At or below 50000 Hz | 14 | 16 |
| Above 50000 Hz and at or below 100000 Hz | 10 | 12 |
| Above 100000 Hz | 8 | 10 |

Audio transfers carry 128 packets.
Packet byte length is frames in the packet times words times 4.
The capture header word carries the frame count in its low bits.
The frame-count mask is `0x1f` below 199489 Hz and `0x7f` at or above 199489 Hz.
The flag mask is `0xc0` below 199489 Hz and `0x80` at or above 199489 Hz.
A set flag bit in a block-start header word increments the header error counter and requests a stream reset.
The header check runs once per 256-word block.
State reads use EP0 requests `0x1c`, `0x1e` and `0x1f`, each with a 4-byte value.
The transport facts in this section are verified.

The kernel binds this product on interface 0 alternate 1.
The kernel MIDI pair is EP `0x0d`/`0x8c` on interface 4.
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
| Input | 14 | 10 | 8 |
| Playback | 16 | 12 | 10 |
| Output | 16 | 12 | 10 |

The profile carries the 1x counts (14 inputs, 8 output pairs,
8 playback pairs).

Factory input names:

| Index | Name | Type |
|---|---|---|
| 0..1 | AES L, AES R | SPDIF |
| 2..3 | SPDIF L, SPDIF R | SPDIF |
| 4..5 | Mic 1, Mic 2 | Mic |
| 6..13 | ADAT 1..ADAT 8 | ADAT |

Factory output and playback pairs, in order:
AES L/R, SPDIF L/R, AN 1/2, Phones L/R,
ADAT 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8.

## 4. Preamps

| Input | Gain range | Step | Phantom | Instrument |
|---|---|---|---|---|
| 4..5 | 0..75 dB | 1 dB | yes | no |

All other inputs carry the default range-law values and no preamp rows.
The profile carries rows on inputs 4..5 only.

Operation masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 4..5 | `0x8200928` |
| Input | all other | `0x100` |
| Playback | all | 0 |
| Output | 4..5 | `0x90100` |
| Output | 6 | `0x100100` |
| Output | 7 | `0x100` |
| Output | all other | `0x80100` |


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

On this product output channels 4 and 5 carry bit 16.
Those channels show the three-item list.
Output channel 6 carries bit 20.
Channel 6 shows Low and High.
All other outputs show no reference-level combo.
The output head carries field `0x04` at register `0x05`.
The factor is 1.0.
The reference-level cell holds the selection index.
An input reference-level write applies to the channel and its
stereo-linked partner only.
No wider input group shares the code.
The flush writes the cell value multiplied by 1.0 and rounded.
The readback writes the device code divided by 1.0 into the cell.
The device code therefore equals the selection index.
The dedicated input head carries no field `0x04`.
The input items are overwritten in the caps branch for this product.
The overwrite assigns `[" +13dBu", " +19dBu"]`.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input, output and settings descriptor tables are defined below.

Input head (dedicated, 9 entries):
`0x02→0x00 ×1.0`, `0x00→0x01 ×1.0`, `0x08→0x02 ×1.0`,
`0x07→0x03 ×1.0`, `0x05→0x04 ×10.0`, `0x14→0x05 ×1.0`,
`0x0d→0x06 ×1.0`, `0x06→0x07 ×1.0`, `0x0e→0x08 ×1.0`.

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

The dedicated head carries field `0x14` at register `0x05`.
The dedicated head carries no field `0x0b`, `0x0f`, `0x10` or `0x04`.
No output-DSP block applies.
No fixed float writes apply.

## 6. Flush law

The flush word forms of
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §6
apply.
The playback-cell block and the tail replay are products `0x25`/`0x2b` only.
The channels-<4 gate for fields 6 and `0x0e` does not apply to this product.

## 7. Clock sources

The macOS Settings status table for this product lists four sources in status-index order.
The entries are Internal, AES In, SPDIF In and Optical In.
The Windows MADIface Settings applet 1.041 carries a four-entry clock popup for this product.
The popup order is AES, SPDIF, Optical and Internal.
Clock wires 1 to 4 select the popup entries in order.
The profile lists Internal, AES In, SPDIF In and Optical In.
The applet setter writes SyncRef 1 for AES.
The applet setter writes SyncRef 2 for SPDIF.
The applet setter writes SyncRef 3 for Optical.
The applet setter writes SyncRef 4 for Internal.
SyncRef 4 is the canonical Internal wire for this product.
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
For this product type the config field `0x44` bit `0x80`
contribution is cleared.
Bits 7 and 8 of EP0 request `0x10` come from config field `0x54`.

## 8. Metering

The macOS driver geometry for this product is 5 pages of 248 bytes.
The control interface is 1.
This product takes the shared else branch with the UFX II and the Multiface III.
The peak pass starts at source offset `0xa0` bytes.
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
