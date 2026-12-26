# Fireface UFX II protocol specification

Support status: experimental.

This document defines the Fireface UFX II (TotalMix FX product `0x1f`)
control protocol.
The UFX II uses the CUFXP model class.
The UFX II does not use the CUCXUFX class of the UCX and UFX.
No UCX section applies by reference.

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
| Product | TotalMix FX product code `0x1f` | The UFX II model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One patcher table row, stride 12 bytes. |
| Capability word | word at model `+0xf68f0` | The class capability word. |
| RoomEQ block | output descriptors for fields `0x35..0x54` | The output-DSP entry group. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fc4` |
| Host connection | USB |
| Model class | CUFXP, products `0x1c`/`0x1f`/`0x28` |
| Capability word | `0x40000bc`, OR `0x1000` when version > `0x0e` |
| Cell setter | base-class stub at vtable `+0xd8` (no cad28 level setter) |
| Strip flush | packed flush at vtable `+0xa8` |
| Pan writer | vtable `+0xe0` |
| Sync | vtable `+0xb0` |
| Patcher | vtable `+0x100` |
| Record arm | yes |

Record arm is yes by the three gates of the UCX specification.
Gate B grants synthetic bit 35 to product `0x1f`.
Gate C: the CUFXP flush writes field 15 (input register 3, output register 5).
The three-gate verdict for this product is true.

## 3. Channel model

Channel counts per family fall with the rate band (row `30,22,18`).

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 30 | 22 | 18 |
| Playback | 30 | 22 | 18 |
| Output | 30 | 22 | 18 |

The profile carries the 1x counts (30/30/30).
Factory names follow the UFX table of
[`FIREFFACE-UFX-PROTOCOL-SPEC.md`](FIREFFACE-UFX-PROTOCOL-SPEC.md) §3:
inputs AN 1..8, Mic 9..12, AES L/R, ADAT 1..16;
outputs AN 1..8, PH 9..12, AES L/R, ADAT 1..16.

## 4. Preamps

| Input | Gain range | Step | Phantom | Pad | Instrument |
|---|---|---|---|---|---|
| 0..7 | 0..12 dB | 0.5 dB | yes (0..3 profiled) | no | yes (profiled rows) |
| 8..11 | 0..75 dB | 1 dB | no | no | yes |

The gain law gives channels 0..7 max 12 step 0.5 and channels 8..11
max 75 step 1.
The profile carries preamp rows on inputs 0..3 and 8..11.
Preamp presence on inputs 4..7 is not decided.
The caps mask and the range law grant gain there.
The strip-to-caps channel mapping is open.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input descriptors live at model `+0xb8f0` (register) / `+0xb8f4` (factor).
Playback descriptors live at model `+0xd77c` / `+0xd780`.
Output descriptors live at model `+0xf608` / `+0xf60c`.
Settings descriptors live at model `+0x11494` / `+0x11498`.

Input head (13 entries):

| Field | Register | Factor |
|---|---|---|
| `0x02` | `0x00` | 1.0 |
| `0x0b` | `0x01` | 10.0 |
| `0x00` | `0x02` | 1.0 |
| `0x0f` | `0x03` | 1.0 |
| `0x10` | `0x04` | 1.0 |
| `0x09` | `0x05` | 100.0 |
| `0x08` | `0x06` | 1.0 |
| `0x07` | `0x07` | 1.0 |
| `0x05` | `0x08` | 10.0 |
| `0x04` | `0x09` | 1.0 |
| `0x0d` | `0x09` | 1.0 |
| `0x0e` | `0x0a` | 1.0 |
| `0x06` | `0x0b` | 1.0 |

Playback head (6 entries):
`0x02→0x00 ×1.0`, `0x0b→0x01 ×10.0`, `0x00→0x02 ×1.0`,
`0x09→0x03 ×100.0`, `0x08→0x04 ×1.0`, `0x07→0x05 ×1.0`.

Output head (7 entries):
`0x02→0x02 ×1.0`, `0x03→0x03 ×10.0`, `0x00→0x04 ×1.0`,
`0x0f→0x05 ×1.0`, `0x10→0x06 ×1.0`, `0x07→0x07 ×1.0`, `0x04→0x08 ×1.0`.

DSP loop (27 entries, both families):
fields `0x15, 0x18, 0x17, 0x16, 0x22, 0x1b, 0x19, 0x1a, 0x1e, 0x1c,
0x1d, 0x23, 0x21, 0x1f, 0x20, 0x25, 0x29, 0x2a, 0x2b, 0x2c, 0x2d,
0x2e, 0x2f, 0x24, 0x26, 0x27, 0x28`
→ registers `0x0c..0x26` in order, factors 1.0 or 10.0 as listed for the
shared loop (10.0 on fields `0x1b, 0x1a, 0x1e, 0x1d, 0x21, 0x20, 0x29,
0x2c, 0x2d, 0x2e, 0x2f, 0x26, 0x27, 0x28`).

Output-DSP (RoomEQ) block (31 entries) is applied when version > `0x0e`,
together with two tail entries
(`0x34→0x09 ×1.0`, `0x05→0x0a ×100.0` on output descriptors).
Block fields in order: `0x36, 0x35, 0x52, 0x39, 0x37, 0x38, 0x3c, 0x3a,
0x3b, 0x3f, 0x3d, 0x3e, 0x42, 0x40, 0x41, 0x45, 0x43, 0x44, 0x48, 0x46,
0x47, 0x4b, 0x49, 0x4a, 0x53, 0x4e, 0x4c, 0x4d, 0x54, 0x51, 0x4f`
→ registers `0x00..0x1e` in order.

Settings (26 entries):
fields `0x2c, 0x2d, 0x2e, 0x2f, 0x34, 0x31, 0x32, 0x33, 0x30, 0x35, 0x36,
0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40, 0x01, 0x22,
0x1a, 0x1b, 0x1f`
→ registers `0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
0x0a, 0x0b, 0x0c, 0x0d, 0x14, 0x15, 0x16, 0x17, 0x18, 0x19, 0x1a, 0x52,
0x51, 0x54, 0x53, 0x55`.
Factors: 100.0 on field `0x34`, 1000.0 on field `0x3c`, 100.0 on field
`0x40` and field `0x39`, 10.0 on fields `0x35, 0x38, 0x3f, 0x1b, 0x1f`,
1.0 otherwise.

Version > `0x16` also writes fixed float words (2.0 and the 9.9/0.4 pair)
at model offsets `0xc51c/0xc578`, `0x10234/0x10290` and the paired slots.

## 6. Flush law

The packed flush writes through device vtable `+0xa8`.

| Family | Word form |
|---|---|
| Input | `(value & 0xffff) + register·0x10000 + ch·0x300000`; flag byte bit 0 skips ch >= `0xc`; fields `0x0d`/`0x0e`/`0x06` gated ch < 8; field `0x0b` clamped; field `0x00` on even channels writes a second word `+0x300000` |
| Playback | fields < `0x0c` only; `(in+pb)·0x300000 + ch·0xa0000 + register·0x10000 + value` |
| Output | loop bound `0x33` (`0x35` with capability bit `0x1000`); field `0x0c` via device vtable `+0xe0` |
| RoomEQ | only with capability bit `0x1000`; word includes `(ch + 0x185)·0x200000` |
| Settings | 0x42 entries; `value + register·0x10000 + 0x30000000`; field `0x18` special `+0x3e000000`; fields `0x17`/`0x11`/`0x12` special `+0x30500000`; field `0x2d` adjust +8 if < 7 else −3 |

The input-mix tail (destinations 0 and 2) runs for product
`0x1c`/`0x1f` only with capability bit `0x1000`.
The tail law is open item 2.

## 7. Clock sources

The UFX II uses the shared Settings-app table
Internal, Word Clock, AES In, ADAT 1 In, ADAT 2 In, MADI optical,
MADI coaxial.
The MADI entries are shared-table members.
Membership for the UFX II is open item 1.
The profile lists Internal, AES, ADAT 1, ADAT 2, Word Clock.

## 8. Metering

The macOS driver geometry for the UFX II is 5 pages of 512 bytes.
The Windows USB driver version 1.277 has no per-model handler for this product.
Its PID table assigns PID `0x3fc4` the default model `0x00`.
Its INF does not bind PID `0x3fc4`.
Driver model codes are a separate namespace from TMFX products.
The macOS driver peak-merge window is at page offset `0x100`, 0x20 dwords.
This product takes the shared else branch.
The peak pass starts at source offset `0x100` bytes.
The RMS-style pass writes 32 sequential channels first.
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

1. UFX II membership in the shared clock table (MADI entries).
2. Input-mix tail law.
3. FX-inclusive direction of the alternative meter groups.
4. Preamp presence on inputs 4..7.
   The caps and range terms grant gain there.
   The strip-to-caps channel mapping is open.
5. Windows driver model code and handler bodies for this product.
