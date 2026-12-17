# Babyface Pro FX protocol specification

Support status: experimental.

This document defines the Babyface Pro FX (TotalMix FX product `0x2b`,
USB product `0x3f87`) control protocol.
The Babyface Pro FX uses the USBH19 model class.
The Babyface Pro FX does not use the CUCBF class of the Babyface Pro.
No Babyface-classic section applies by reference.

Driver 1.277 names USB product `0x3f87` Babyface Pro II.
Driver 1.284 names the same product Babyface Pro FX.
The product ID is unchanged.
It is one product with a renamed description.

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
| Cell setter | vtable slot `+0xd8` | `FUN_14004e360`, stride 42. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f87` |
| Model class | USBH19, products `0x22..0x26` and `0x2b` |
| Capability word | `0x900008bc`, OR `0x1000` (unconditionally, §5) |
| Cell setter | `FUN_14004e360` at `+0xd8` (UCX II law in [`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §2) |
| Strip flush | `FUN_14004cf40` at `+0xa8` |
| Sync | `FUN_14004e5d0` at `+0xb0` |
| Patcher | `FUN_140050a30` at `+0x100` |
| Record arm | no |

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

The flush is `FUN_14004cf40` (UCX II law in
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §6),
with these product differences.

| Site | Difference |
|---|---|
| Playback cell block | runs (products `0x25`/`0x2b`) |
| Output-DSP | base `0x34000000` + `0x200000` per block index |
| Settings special bases | `0x30500000` for `0x25`/`0x2b` |
| `0x2b` tail | channel-name block: slot index rotates `&3`; 7 words at base `((slot\|0x6b0)<<0x13)`, `+0x10000` per word; default name `NO FUNCT` |
| `0x25` tail | does not run for `0x2b` |

No `FUN_14004cdf0` input/output-cell replay runs for this product.

## 7. Clock sources

USB product `0x3f87` does not occur in the corpus Mac Settings app.
No per-product clock table is assigned to it.
The profile lists Internal, ADAT In, SPDIF In (sibling-derived).
This list is provisional.

## 8. Metering

Driver model `0x2b` (PID `0x3f87`) shares meter handler `FUN_140015340`
with driver model `0x20`.
Driver model codes are a separate namespace from TMFX products.
The handler body is assembly-only in the decode corpus.
The profile carries no meter layout.
Note: the Babyface Pro (product `0x1b`) meter geometry of 1 × 480 bytes
does not transfer to this class.

## 9. Open items

1. Clock-source list and wire encodings (no Settings-app table for `0x3f87`).
   USB product `0x3f89` has an unassigned Settings table
   (Internal, AES In, SPDIF In, Optical In).
   No INF assigns it.
2. Meter page layout and slot map for driver model `0x2b`.
3. Reference-level codes and groups.
4. Capability-word store value re-verification (carried from the class law).
