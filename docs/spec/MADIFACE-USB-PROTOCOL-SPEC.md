# MADIface USB protocol specification

Support status: experimental.

This document defines the MADIface USB (product `0x09`,
USB product `0x3fcc`) control protocol.
The MADIface USB uses the Hm model class.
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md)
applies to the MADIface USB unless this document states a difference.
This document is the complete list of differences.
The kernel driver binds the USB 2.0 personality on the pitch
transport with verbatim queued words.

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
| Product | Product code `0x09` | The MADIface USB model identity. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fcc` |
| Host connection | USB |
| Model class | Hm, products `0x07`/`0x08`/`0x09`/`0x20` |
| Capability word | `0x400024`, OR `0x1000` when version >= `0x20` |
| Family-count words | `0xc4`, `0xc6`, `0xffffffff` in family order. |
| Record arm | no |

Record arm is no by the three gates.
Gate A passes: `0x400024 & 0xa020000` clears gate A.
Gate B fails: product `0x09` receives no synthetic bit 35.
Gate C fails: Hm has no field-15 register entry in either family.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x09`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 128 | 64 | 32 |
| Playback | 128 | 64 | 32 |
| Output | 128 | 64 | 32 |

The profile carries the 1x counts (128/128/128, 64 output pairs,
64 playback pairs).

Every factory name is generated.
With the MADI-naming option on, names are bank-indexed:
M1-1..M2-64 at 1x (bank = channel / 64 + 1, index = channel % 64 + 1).
The divisor is 64, 32 or 16 at 1x, 2x and 4x.
With the option off, names are bare numbers (channel + 1).
Input, playback and output names follow the same rule.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | 0..127 | `0x80000` (bit 19 only) |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs.
Input and playback presence depends on the runtime resolver type words.
The cell probe passes fields from 3 upward unconditionally.

## 5. Descriptor tables

The shared Hm tables of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §5 apply
unchanged: input head (8 entries), output head (4 entries),
DSP loop (27 entries), settings (20 entries).
No register increments apply to this product.

The output-DSP block applies when version >= `0x20`, with capability
bit `0x1000` ORed and one tail entry.
Version > `0x17` defines the fixed words `0x2a`,
1.0, `0x2b` and `0x2c`.
The product-`0x08` settings-extra block and tail do not apply.
The product-`0x20` count-cache word does not apply.

## 6. Cell setter and queue drain

The queued cell setter and queue drain of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §6 apply.
Family counts bounding the queue come from the count words of §2.

## 7. Clock sources

The macOS Settings status table for USB product `0x3fcc` lists six sources in status-index order.
The entries are Internal, Word Clock, AES In, Optical In, Coaxial In and MADI 3 In.
The Windows MADIface Settings applet 1.041 carries a three-entry clock popup for this product.
The popup order is Optical, BNC In and Internal.
Clock wire 3 selects Optical in the applet cursor law.
Clock wire 4 selects BNC In in the applet cursor law.
The remaining seen clock wires display as Internal.
The profile lists Internal, Optical and BNC In.
The applet setter writes SyncRef 3 for Optical.
The applet setter writes SyncRef 4 for BNC In.
The applet setter writes SyncRef 0 for Internal.
SyncRef 0 is the canonical Internal wire for this product.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.

The customer-facing name option is `SeparateMadiPorts`.
That option defaults to 0 on a fresh preferences file.
With the option off, all channels use bare numbers.
With the option on, names are bank-indexed.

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

The macOS driver geometry for this product is 15 pages of 1024 bytes.
The control interface is 1.
The macOS driver peak-merge window covers every third page from page 0 offset, 0xc6 dwords.
This product takes the shared window branch with the MADIface Pro.
Page kinds 1 to 4 use destination index windows of `0x40` dwords.
Page kinds 5 and 6 use destination index windows of `0x80` dwords.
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

1. USB descriptors, streaming format and sample-rate encoding.
