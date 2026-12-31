# USB.MADI protocol specification

Support status: experimental.

This document defines the USB.MADI (product `0x2c`)
control protocol.
The USB.MADI is a USB interface board for a host device.
It uses the Hm model class.
The userspace packed backend serves this model over the hwdep
transport through the queued cell law of
[`DIGIFACE-USB-PROTOCOL-SPEC.md`](DIGIFACE-USB-PROTOCOL-SPEC.md) §6.
The kernel driver binds USB product `0x3f8f` on isochronous
interface 0 on the MADI pitch transport.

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
| Product | Product code `0x2c` | The USB.MADI model identity. |
| Capability word | word | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f8f` |
| Host connection | USB |
| Model class | Hm, products `0x07`/`0x08`/`0x09`/`0x20`/`0x2c` |
| Record arm | no |

Gate B fails: product `0x2c` receives no synthetic bit 35.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x2c`.

Room EQ does not exist on this product.
The user guide marks the Room EQ snapshot entry not available for the USB.MADI.
The user guide marks the Room EQ reset entries not valid for the USB.MADI.

The settings-class factory assigns product `0x2c` to the Hm class.
The factory switch table has 44 entries, for products 1 to `0x2c`.

The descriptor ROM carries one configuration.
Interface 0 alternate 0 carries no endpoint.
Interface 0 alternate 1 carries the isochronous pair
`0x81`/`0x02` at 3072 bytes maximum packet each.
Interface 1 carries the interrupt endpoint `0x83` (8 bytes),
the meter endpoint `0x84`, the bulk endpoint `0x05` and the
word channel endpoint `0x0b`.
Interface 2 carries the MIDI pair `0x07`/`0x86`.
Interface 3 carries the firmware pair `0x88`/`0x09`.

The kernel driver selects alternate 1 at every rate band.
Capture carries 64/32/16 words per frame at 1x/2x/4x.
Playback carries 64/32/16 words per frame at 1x/2x/4x.
The meter fetch is 512 bytes.
The driver model code for this product is `0x2e`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 64 | 32 | 16 |
| Playback | 64 | 32 | 16 |
| Output | 64 | 32 | 16 |

The profile carries the 1x counts (64 inputs, 32 output pairs,
32 playback pairs).

Every factory name is the plain channel number (channel + 1) in every family.
All input channels carry type Madi.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | all | `0x80000` (bit 19 only) |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs.
Mask 0 does not suppress a field.

## 5. Descriptor tables

The The descriptor enumeration for this class covers products
`0x07`, `0x08`, `0x09` and `0x20`.
The application of the shared Hm tables to product `0x2c` is not decoded (open item 1).
The profile carries the Digiface USB sibling operation set, provisional.

## 6. Cell setter and queue drain

The queued cell setter law of the Hm class is not decoded for this product (open item 1).

## 7. Clock sources

The user guide driver dialog lists the clock source options USB Interface and Device.
USB Interface makes the USB.MADI the clock master.
Device uses the clock of the host device.
The profile lists USB Interface and Device in that order.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.
The wire values are USB Interface 0 and Device 3.

## 8. Metering

The profile carries meter layout `Unified`.
The meter fetch is 512 bytes (§2).
The full meter geometry for this product is open (open item 2).

## 9. Open items

1. Descriptor definition, cell setter and queue-drain application to product `0x2c`.
2. Meter geometry and reader law for this product beyond the 512-byte fetch.
3. Capability word of this product.
4. Streaming format and sample-rate encoding on the kernel binding. Hardware stream-open confirmation is open.
