# Babyface Pro FX protocol specification

Support status: experimental.

This document defines the Babyface Pro FX (TotalMix FX product `0x2b`,
USB product `0x3f87`) control protocol.
The Babyface Pro FX uses the USBH19 model class.
The Babyface Pro FX does not use the CUCBF class of the Babyface Pro.
No Babyface-classic section applies by reference.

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
| Product | TotalMix FX product code `0x2b` | The Babyface Pro FX model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One patcher table row, stride 12 bytes. |
| Capability word | word at model `+0xf68f0` | The class capability word. |
| Cell setter | vtable slot `+0xd8` | stride 42. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f87` |
| Host connection | USB |
| Model class | USBH19, products `0x22..0x26` and `0x2b` (settings class `UsbH19`) |
| Serving connection class | `CCardIOUCX` |
| Capability word | `0x900018bc` |
| Cell setter | at `+0xd8` (UCX II law in [`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §2) |
| Strip flush | at `+0xa8` |
| Sync | at `+0xb0` |
| Patcher | at `+0x100` |
| Record arm | no |

The enumerator matches PID `0x3f87` and stores product `0x2b`.
The recognising wrapper covers products {6, `0x24`, `0x25`, `0x2b`}.
The wrapper class is `CCardIOUCX`.
The patcher sets the capability word to `0x900008bc` for this product.
The patcher then ORs `0x1000` unconditionally.
The final capability word is `0x900018bc`.

Record arm is no by the three gates.
Gate B: product `0x2b` is not in the synthetic-bit-35 set
`{4, 0x1c, 0x1f, 0x25, 0x28}`.
Gate C: the flush writes no field-15 entry for this product.
The three-gate verdict for this product is false.
The profile sets `record_arm: false`.

## 3. Channel model

Channel counts per family fall with the rate band (row `12,8,6`).

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 12 | 8 | 6 |
| Playback | 12 | 8 | 6 |
| Output | 12 | 8 | 6 |

The profile carries the 1x counts (12/12/12).
Factory names are the Babyface Pro names (same name-function case):
inputs AN 1, AN 2, Instr. 3, Instr. 4, AS 1, AS 2, ADAT 3..ADAT 8;
output pairs AN 1/2, PH 3/4, AS 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8.

Operation masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..1 | `0x8200ba8` |
| Input | 2..3 | `0x601390` |
| Playback | all | `0x80` |
| Output | 0..2 | `0x101c0300` |
| Output | >= 3 | `0x100c0300` |

## 4. Preamps

| Input | Gain range | Step | Phantom | Pad | Instrument |
|---|---|---|---|---|---|
| 0..1 (AN 1/2) | 0..65 dB | 1 dB | yes | yes | no |
| 2..3 (Instr. 3/4) | 0..9 dB | 0.5 dB | no | no | yes |

The gain law case is shared with Babyface Pro products `0x1b`/`0x1d`.
The profile reuses the Babyface Pro preamp rows.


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

Bit 20 set assigns `[" +4dBu", " +19dBu"]` on this product for channels below 2.
On this product output channels 0 and 1 show that two-item list.
Output channel 2 carries bit 20.
Channel 2 shows Low and High.
Channel 3 and channels above show no reference-level combo.
No output on this product carries bit 16.
The input head carries field `0x04` at register `0x07`.
The output head carries field `0x04` at register `0x08`.
The factor is 1.0 in both heads.
The reference-level cell holds the selection index.
The flush writes the cell value multiplied by 1.0 and rounded.
The readback writes the device code divided by 1.0 into the cell.
The device code therefore equals the selection index.
The input items for this product are `[" +4dBu", " +13dBu"]`.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input descriptors at model `+0xb8f0`, output at `+0xf608`,
settings at `+0x11494`.

Input head (11 entries):

| Field | Register | Factor |
|---|---|---|
| `0x02` | `0x00` | 1.0 |
| `0x0b` | `0x01` | 10.0 |
| `0x00` | `0x02` | 1.0 |
| `0x08` | `0x03` | 1.0 |
| `0x07` | `0x04` | 1.0 |
| `0x05` | `0x05` | 10.0 |
| `0x06` | `0x06` | 1.0 |
| `0x14` | `0x07` | 1.0 |
| `0x04` | `0x07` | 1.0 |
| `0x0d` | `0x08` | 1.0 |
| `0x0e` | `0x09` | 1.0 |

Output head (7 entries):
`0x02→0x02 ×1.0`, `0x03→0x03 ×10.0`, `0x00→0x04 ×1.0`,
`0x07→0x05 ×1.0`, `0x34→0x06 ×1.0`, `0x05→0x07 ×100.0`, `0x04→0x08 ×1.0`.

DSP loop (27 entries, both families) and settings (26 entries) are the
shared USBH19 tables.
The settings registers carry the `0x3000` base.
Both tables are listed in
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §5.

Output-DSP block (31 entries, same list as the UCX II block).
For the Babyface Pro FX the block applies unconditionally.
The patcher ORs capability bit `0x1000` unconditionally.

## 6. Flush law

The flush is the UCX II flush (UCX II law in
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §6),
with these product differences.

| Site | Difference |
|---|---|
| Playback cell block | runs (products `0x25`/`0x2b`) |
| Output-DSP | base `0x34000000` + `0x200000` per block index |
| Settings special bases | `0x30500000` for `0x25`/`0x2b` |
| `0x2b` tail | channel-name block: slot index rotates `&3`; 7 words at base `((slot\|0x6b0)<<0x13)`, `+0x10000` per word; default name `NO FUNCT` |
| `0x25` tail | does not run for `0x2b` |

No input/output-cell replay runs for this product.

## 7. Clock sources

No per-product clock table is assigned to USB product `0x3f87`.
TMFX carries no clock-source list for the CUSBH19 class.
TMFX mirrors the device-uploaded clock word only.
The Windows Settings applet assigns this PID to device type `0x2b`.
The applet log name for the type is Babyface Pro II.
The driver 1.277 INF names the same PID Babyface Pro II.
The driver 1.284 INF renames the same PID to Babyface Pro FX.
The applet clock popup for type `0x2b` lists Optical In and Internal.
Selecting Optical In writes SyncRef 4.
Selecting Internal writes SyncRef 0.
These SyncRef values differ from the Babyface classic and Babyface Pro values.
The profile lists Internal and Optical In.
Hardware lock confirmation remains open.

## 8. Metering

Driver models `0x20` and `0x2b` share one meter handler.
Driver model codes are a separate namespace from TMFX products.
The meter endpoint is bulk IN `0x85`.
One read performs one transfer.
The driver requests `0x200` bytes.
A transfer shorter than `0x10c` bytes yields no page.
Page fields are copied verbatim.
No scaling or byte swapping occurs.
The output buffer is `0x188` bytes.
Bytes `0x184..0x187` hold the transfer status.

| Page bytes | Output bytes |
|---|---|
| 22 qwords `0x00..0xa8` | identity `0x00..0xa8` |
| 22 dwords `0xb0..0x104` | `0x100..` |
| dword `0x108` (ring index) | `0x180..` |

The profile carries meter layout `UcxIiRing`.
The profile carries hardware meters and playback meters.
The macOS driver carries no meter geometry for this product.
The TMFX unified USB3 reader does not enumerate this product.

The TMFX meter reader for this product is a separate path.
The reader sits in slot `+0x58` of the `CCardIOUCX` vtable.
The reader runs 5 packets per read.
Each packet is IOCTL `0x226008`.
The IOCTL input is 12 bytes `{1, 1, 1}`.
The IOCTL output buffer is 400 bytes (`0x190`).
The marker dword at output `+0x180` selects the block.

| Marker | Block offset | Block index |
|---|---|---|
| `0x11111111` | 0 | 0 |
| `0x22222222` | `0x3870` | 1 |
| `0x33333333` | `0x70e0` | 2 |
| `0x55555555` | `0xa950` | 3 |
| `0x66666666` | `0xe1c0` | 4 |

Any other marker value skips the packet.
The destination block stride is `0x3870` bytes.
The reader is one class method for every product of `CCardIOUCX`.
The product field is read at exactly two places in the reader.
One read selects the meter-kind field shift for product `0x06`.
One read selects the product-`0x2b` record extraction branch.
The marker table carries no product read.
Each marker selects the same bank on every product of the class.
The Fireface UCX specification states the same bank table.

| Marker | Bank |
|---|---|
| `0x11111111` | input, post-effects |
| `0x55555555` | input, pre-effects |
| `0x22222222` | software playback |
| `0x33333333` | output, pre-effects |
| `0x66666666` | output, post-effects |
The input layout is 32 u64 slots at `+0x00`, 32 u32 slots at
`+0x100`, and the marker at `+0x180`.
The product-`0x2b` branch writes 14 records.
The branch writes 2 groups of 7 channels.
The destination group stride is `0x188` bytes.
The record stride is `0x38` bytes.
The source indices are `[0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 20, 21]`.
Destination records 0 to 11 are the channels of the bank.
Destination records 12 and 13 are the FX bus pair.
The consumer copies the appended pair after the channels as one unit.
Each record stores a double at record+0.
That double is the u64 source value times `2.7755582233075e-17`.
Each record stores a float at record+8.
That float is the u32 source value times `7.450581e-09`.
Each record stores a hold u32 at record+12.
The hold value is `max(old, u32 source & 0xf)`.
The hold value is stored only when the block index is not 0 or 2.
TMFX states an IOCTL output of 400 bytes.
TMFX states useful bytes to `0x184`..`0x188`.
TMFX states no URB packet size for this product.
The profile carries `meter_len: None`.

## 9. Open items

1. Clock hardware lock confirmation for the two applet entries.
2. Reference-level input-side groups.
   Input-side grouping beyond the linked-pair mirror is unconfirmed.
