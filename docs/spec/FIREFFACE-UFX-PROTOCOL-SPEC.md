# Fireface UFX protocol specification

Support status: experimental.

This document defines the Fireface UFX (product `0x04`,
USB product `0x3fc8`) control protocol.
The UFX shares the UcxUfx model class with the Fireface UCX.
Every section of [`FIREFFACE-UCX-PROTOCOL-SPEC.md`](FIREFFACE-UCX-PROTOCOL-SPEC.md)
applies to the UFX unless this document states a difference.
This document is the complete list of differences.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Descriptor patching](#5-descriptor-patching)
- [6. Flush differences](#6-flush-differences)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Windows driver model](#9-windows-driver-model)
- [10. Open items](#10-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x04` | The UFX model identity. |
| Version word | word | The DSP version reported by the unit. |
| Descriptor | 0x5c-byte strip-field record | One field of one channel family. |
| Register | u16 at descriptor `+0x50` | The device register a field writes. |
| Factor | f32 at descriptor `+0x54` | The scale applied to the model value before the write. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fc8` |
| Host connection | USB |
| Model class | UcxUfx, shared with the UCX |
| Capability word | `0x4003d`, or `0x400bd` when version word > `0x9c` |
| Record arm | yes |
| Rate bands | 1x / 2x / 4x channel counts in §3 |

The UCX capability sections (§4, §6–§11, §14, §15 of the UCX specification)
apply.
The UCX project defines the profile `ufx` in
[`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md).

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 30 | 22 | 18 |
| Playback | 30 | 22 | 18 |
| Output | 30 | 22 | 18 |

The profile carries the 1x counts (30/30/30, 15 output pairs, 15 playback pairs).

Factory input names:

| Index | Name | Type |
|---|---|---|
| 0..3 | AN 1..AN 4 | Mic |
| 4..7 | AN 5..AN 8 | Line |
| 8..11 | Mic 9..Mic 12 | Mic |
| 12..13 | AES L, AES R | SPDIF |
| 14..29 | ADAT 1..ADAT 16 | ADAT |

Factory output and playback pairs, in order:
AN 1/2, AN 3/4, AN 5/6, AN 7/8, PH 9/10, PH 11/12, AES L/R,
ADAT 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8, ADAT 9/10, ADAT 11/12,
ADAT 13/14, ADAT 15/16.

## 4. Preamps

| Input | Gain range | Step | Phantom | Pad | Instrument |
|---|---|---|---|---|---|
| 0..3 (AN 1..4) | 0..65 dB | 1 dB | no | no | no |
| 4..7 (AN 5..8) | — | — | — | — | — |
| 8..11 (Mic 9..12) | 0..65 dB | 1 dB | yes | no | yes |

The capability mask has gain and phantom bits only on inputs 8..11.
Inputs 0..3 carry no mask bits.
The resolver type windows for this product start at channel 14.
The resolver therefore cannot grant bits on inputs 0..3.
The cell probe passes field 5 unconditionally.
The GUI passes the strip channel to the mask functions unchanged.
Phantom and instrument are therefore absent on inputs 0..3.
The gain updater formats field 5 without a mask gate on inputs 0..3.
The profile keeps gain rows on inputs 0..3 at 0..65 dB.

## 5. Descriptor patching

The shared UcxUfx descriptor tables define the same input head, output head, DSP
loop and settings tables for all products of the class.
The UFX then applies product-4 overrides by version band.
The input field-5 factor is 1.0 in every band.

The descriptor row for field *f* is at its table base + *f*·0x5c.

| Version band | Word `model+0xf9bb0` | Input registers | Output registers |
|---|---|---|---|
| `0x65..0x77` | 5 | fields 0,2,4,5,7,8,11,13,14 ← 0,1,5,5,4,3,2,6,7; fields 15,16 ← −1 | fields 0,2,3,4,7,15,16 ← −1,2,3,6,4,−1,−1 |
| `0x78` | unchanged | no override | no override |
| `0x79..0x7f` | 7 | fields 0,2 ← 0,1; fields 15,16 ← −1 | fields 2,3,4 ← 2,3,8; fields 0,7,15,16 ← −1,6,−1,−1 |
| `0x80..0x8b` | −1 | fields 0,2,11 ← 2,0,1; fields 15,16 ← 3,4 | fields 0,2,3,4 ← 4,2,3,8; fields 7,15,16 ← 7,5,6 |
| `> 0x8b` | −1 | as `0x80..0x8b`, plus field 6 ← 10 | as `0x80..0x8b` |

Version `>= 0x80` also writes the f32 value 2.0 to three model words.
Version `> 0x8b` writes the same three words.
Version `>= 0xa0` continues into the shared descriptor tail.

## 6. Flush differences

The shared flush of [`FIREFFACE-UCX-PROTOCOL-SPEC.md`](FIREFFACE-UCX-PROTOCOL-SPEC.md) differs
for product 4 as follows.

| Site | UCX behaviour | UFX behaviour |
|---|---|---|
| Input field 4 | flushed on every channel | skipped on channels > 7 |
| Input field 5 | flushed on every channel | skipped on channels < 8 |
| Flag-bit-0 channel threshold | 8 | 12 |
| Record-arm register `0x3f98` | current form | old form (fields `0x22`/`0x18`) when version < `0x8c` |
| Reverb register `0x2d` | plain | permuted when version > `0x9f` |
| Standalone-MIDI gate `0x3d43` | may be written | product 4 is excluded |
| Output descriptor loop field `0x02` | word-pair backend | skipped; the output triple carries it at register 2 |
| Selector word base | word-pair backend | `0x3d000000`, fields `0x17`/`0x11`/`0x12` at value times 0.5 |
| Settings bank base | word-pair backend | base 0; descriptor registers are full addresses |

The reverb flag and permutation apply from version 160.
The legacy output form applies below version 158.

Strip receive on product 4 uses sequential blocks.
Input blocks are 0 to `input_count - 1`.
Output blocks are `input_count` to `input_count + output_count - 1`.
One matrix send on product 4 carries a tenths level word, a tenths
pan word and a coefficient word for an input source.
A playback source sends only the coefficient word.
The send and receive laws are §7.2 of
[`FIREFFACE-802-PROTOCOL-SPEC.md`](FIREFFACE-802-PROTOCOL-SPEC.md).
A pan-only change sends nothing on product 4.
The packed backend states these laws for product 4.
The kernel driver binds this product on interrupt interface 5.
The word counts share the Fireface 802 table: 32 words at 1x on one endpoint pair, 16+8 at 2x and 8+8 at 4x on two pairs.
The ALSA node carries 30 logical channels.
The state pair is EP `0x0c`/`0x8d` on interface 1.
The meter fetch uses EP `0x85` with a 392-byte page.
The status endpoint is EP `0x8b` on interface 4.
Hardware stream-open confirmation is pending.

## 7. Clock sources

The UFX shares the Settings-app status table with the Fireface 802:
Internal, Word Clock, AES/EBU In, ADAT1 In, ADAT2 In, SPDIF opt.
The Windows Settings popup contains five entries.
The popup order is Word, AES, ADAT1, ADAT2 and Internal.
The Windows popup contains no SPDIF opt. entry.
The profile lists Internal, AES, ADAT 1, ADAT 2, Word Clock.
The clock send writes register `0x10` with
`wIndex 0x7cf` (extra `0x200` over the base mask). The clock field
(bits 0–3) values are: Word 2, AES 4, ADAT1 6, ADAT2 8, Internal 1.
Full law: [FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5.

## 8. Metering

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

## 9. Windows driver model

The Windows driver assigns the UFX model code 2 (the UCX is model 3).

| Path | UFX (model 2) | UCX (model 3) |
|---|---|---|
| Meter ioctl `0x226008` handler | shared with model 8 | shared with model `0x21` |
| Options word | mask `0x7ff`, extra bits `0x200`/`0x100` | termination bit form |
| Gain flush `0x1a` iterations | 4 | 2 (default) |
| Error-restart predicate | band != 1 | band == 3 |

## 10. Open items

1. Rate-band topology in the profile schema.
   Counts fall 30 → 22 → 18 across bands.
   The profile schema carries only the 1x counts.
2. Model cells of the old-form record-arm word `0x3f98` below version
   `0x8c`.
   The packed backend sends no `0x3f98` word on this product.
4. Hardware confirmation of the packed stream-open sequence on interrupt interface 5.
