# Fireface 802 protocol specification

Support status: experimental.

This document defines the Fireface 802 (TotalMix FX product `0x0a`,
USB product `0x3fcd`) control protocol.
The Fireface 802 shares the CUCXUFX model class with the Fireface UFX and
the Fireface UCX.
Every section of [`FIREFFACE-UFX-PROTOCOL-SPEC.md`](FIREFFACE-UFX-PROTOCOL-SPEC.md)
applies to the Fireface 802 unless this document states a difference.
This document is the complete list of differences.
The Fireface 802 has no standalone-MIDI gate difference stated in the UFX
specification for product 4.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Capability masks](#5-capability-masks)
- [6. Descriptor patching](#6-descriptor-patching)
- [7. Flush differences](#7-flush-differences)
- [8. Clock sources](#8-clock-sources)
- [9. Metering](#9-metering)
- [10. Forwarded remote controls (generation >= 0x14)](#10-forwarded-remote-controls-generation--0x14)
- [11. Open items](#11-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | TotalMix FX product code `0x0a` | The Fireface 802 model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Descriptor | 0x5c-byte strip-field record | One field of one channel family. |
| Register | u16 at descriptor `+0x50` | The device register a field writes. |
| Capability word | word at model `+0xf68f0` | The class capability word. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fcd`; a second ID `0x3fdd` appears in the Windows driver configuration |
| Host connection | USB |
| Model class | CUCXUFX, shared with the UFX and UCX (settings class `UcxUfx`) |
| Capability word | `0x8000bd`, OR `0x1000` when firmware version >= `0x1c` |
| Record arm | no |

Record arm is no.
Gate A passes: the capability word clears gate A.
Gate B fails: product `0x0a` receives no synthetic bit 35.
Gate C fails: the product-`0x0a` patcher branch never writes the field-15
registers.
The shared input head carries field 15 at register `0xffff`.
The flush skips a negative register.
No device-backed record-arm write exists for this product.
The profile sets `record_arm: false`.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 30 | 22 | 18 |
| Playback | 30 | 22 | 18 |
| Output | 30 | 22 | 18 |

The profile carries the 1x counts (30/30/30, 15 output pairs,
15 playback pairs).
The profile reuses the UFX channel table.

Factory names are the UFX tables.
Inputs: AN 1..AN 8, Mic 9..Mic 12, AES L/R, ADAT 1..ADAT 16.
Outputs: AN 1..AN 8, PH 9..PH 12, AES L/R, ADAT 1..ADAT 16.
At 2x and 4x the ADAT names truncate with the count.

## 4. Preamps

| Input | Gain range | Step | Phantom | Pad | Instrument | Autoset |
|---|---|---|---|---|---|---|
| 0..7 | 0..12 dB | 0.5 dB | no | no | no | no |
| 8..11 | 0..65 dB | 1 dB | yes | no | yes | no |

The gain law gives inputs 0..7 a maximum of 12 dB with step 0.5 dB.
The gain law gives inputs 8..11 the default maximum of 65 dB with step 1 dB.
The gain-range function returns success on inputs 0..7.
The gain-range function returns the sentinel path on inputs 8..11.
The capability masks of §5 decide the switches on inputs 0..11.
The input mask on channels 0..7 is `0x4000780`.
That mask carries no phantom bit (bit 3).
That mask carries no instrument bit (bit 4).
That mask carries no pad bit (bit 5).
That mask carries no autoset bit (bit 21).
The input mask on channels 8..11 is `0x398`.
That mask carries the phantom bit (bit 3).
That mask carries the instrument bit (bit 4).
That mask carries no pad bit (bit 5).
That mask carries no autoset bit (bit 21).
The resolver windows for this product begin at channel 14.
No resolver bit lands on inputs 0..11.
No input mask on this product carries the pad bit.
No input mask on this product carries the autoset bit.
The profile carries preamp rows on inputs 0..11.
The profile input operation set carries no Pad operation.
The profile input operation set carries no Autoset operation.

## 5. Capability masks

Masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..7 | `0x4000780` |
| Input | 8..11 | `0x398` |
| Input | >= 12 | `0x380` |
| Playback | all | `0x80` |
| Output | 0..7 | `0x100d0300` |
| Output | >= 8 | `0x100c0300` |

The output word `0x10080000` is constant from firmware version `0x1c`.
Below that version the word is `0x80000`.
No channel-8 or channel-10 phones special exists on this product.

## 6. Descriptor patching

The shared CUCXUFX patcher writes the same input head, output head, DSP
loop and settings tables as for the UFX.
The product-4 version bands of the UFX specification do not apply.

The product-`0x0a` branch writes these registers inside the branch:

| Side | Field registers written |
|---|---|
| Input | fields 0,2,14,13,11,12,5 at 2,5,1,6,7,7,7; field 5 register 7 with factor 10.0; fields 15,16 keep the shared values |
| Output | fields 0,2,3,4,7 at 2,3,4,7,8 |

The branch writes the f32 value 2.0 to model words `+0xc578`, `+0xe404`
and `+0x10290` unconditionally.
Patcher parameter above 7 writes the settings tail words
`0x3c24`, 1.0, `0x3c25`, `0x3c26` at model `+0x12adc`, `+0x12ae0`,
`+0x12b38`, `+0x12b94`.
Firmware version >= `0x1c` applies the output-DSP block, ORs capability
bit `0x1000`, writes the fixed float words, and returns.
The return skips the UCX tail writes of field 15 and field 16.
Field 6 keeps the shared register on this product.

## 7. Flush differences

The shared flush applies with the UFX differences of
[`FIREFFACE-UFX-PROTOCOL-SPEC.md`](FIREFFACE-UFX-PROTOCOL-SPEC.md) §6
except the record-arm register form.
The flag-bit-0 threshold is 12, as for the UFX.
Input field 4 is skipped on channels > 7.
Input field 5 is skipped on channels < 8.
Settings tail words are product-10 forms (`0x3f9e` base, `0x3d44`/`0x3d45`
by version word above `0x13`).

## 8. Clock sources

The Fireface 802 shares the Settings-app status table with the UFX:
Internal, Word Clock, AES/EBU In, ADAT1 In, ADAT2 In, SPDIF opt.
The Windows Settings popup contains five entries.
The popup order is Word, AES, ADAT1, ADAT2 and Internal.
The Windows popup contains no SPDIF opt. entry.
The profile lists Internal, AES, ADAT 1, ADAT 2, Word Clock.

| Popup entry | Wire value |
|---|---|
| Word | 1 |
| AES | 2 |
| ADAT1 | 3 |
| ADAT2 | 4 |
| Internal | 8 |

The wire values are the Settings-app default-mapper values.
The index 0 entry writes wire 1.
The index 1 entry writes wire 2.
The index 2 entry writes wire 3.
The index 3 entry writes wire 4.
The index 4 entry writes wire 8.
An index of 5 or more writes wire -1.

## 9. Metering

The meter endpoint is bulk IN `0x85`.
One read performs one transfer.
The driver requests `0x200` bytes.
A transfer shorter than `0x184` bytes yields no page.
The first `0x184` bytes of the page are copied verbatim.
No scaling or byte swapping occurs.
The output buffer is `0x188` bytes.
Bytes `0x184..0x187` hold the transfer status.
The macOS driver geometry is 5 pages of 392 bytes.
The profile carries meter layout `UfxVerbatim`.
The profile carries hardware meters and playback meters.

## 10. Forwarded remote controls (generation >= 0x14)

Generation is the high byte of dump word `0x3f00`.
At generation `0x14` or above, the remote-control branch differs from the UCX law.
Word `0x3f03` carries only the encoder byte.
The byte is the delta as-is; the host does not negate it.
No key bits are read from `0x3f03` on this branch.
Keys arrive in word `0x3f06` as a 16-bit mask.
Bit `n` diffs into PC-bank index `12 + n` (ARC USB keys 1-15, then footswitch).
Execution is the shared ProgramKeys executor with the PC-bank defaults.
Below generation `0x14` the UCX `0x3f03` law applies.
The forwarding word for direct-connected ARC USB on the USBH19 products is an
open item in their own specifications; no such word is decoded there yet.

## 11. Open items

1. Personality of the second USB product ID `0x3fdd`.
2. Rate-band topology in the profile schema (30 → 22 → 18).
