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
- [9. Startup dump](#9-startup-dump)
- [10. Open items](#10-open-items)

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
| Model class | CUFXP, products `0x1c`/`0x1f`/`0x28` (settings class `UfxP`) |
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
| 0..7 | 0..12 dB | 0.5 dB | no | no | no |
| 8..11 | 0..75 dB | 1 dB | yes | no | yes |

The gain law gives channels 0..7 max 12 step 0.5 and channels 8..11
max 75 step 1.
The capability mask grants the gain bit on inputs 0..7.
The capability mask grants phantom and instrument bits only on inputs 8..11.
The resolver type windows start at channel 14.
Phantom and instrument are therefore absent on inputs 0..7.
The profile carries preamp rows on inputs 0..7 and 8..11.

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

Output-DSP (RoomEQ) block (32 entries) is applied when version > `0x0e`,
together with two tail entries
(`0x34→0x09 ×1.0`, `0x05→0x0a ×100.0` on output descriptors).
Block fields in order: `0x36, 0x35, 0x52, 0x39, 0x37, 0x38, 0x3c, 0x3a,
0x3b, 0x3f, 0x3d, 0x3e, 0x42, 0x40, 0x41, 0x45, 0x43, 0x44, 0x48, 0x46,
0x47, 0x4b, 0x49, 0x4a, 0x53, 0x4e, 0x4c, 0x4d, 0x54, 0x51, 0x4f, 0x50`
→ registers `0x00..0x1f` in order.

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

## 9. Startup dump

The reference host requests the stored state with the packed word
`0x3e0467cd` through device vtable `+0xa8` (register `0x3e04`, value
`0x67cd`).
The send runs at countdown 1 in dump state 0, only when a host call made
with the device name returns 0.
The send sets the countdown to `0xb4` and decrements it in the same tick.
At countdown 1 in dump state 1 the receiver sends `0x3e03234a`
(register `0x3e03`, value `0x234a`), sets the receive gate counter to
100 and marks every cell dirty.
At countdown 8 the receiver sends a heartbeat word (register `0x3e07`,
sequence value incremented per send).
One tick is about 15.6 ms: the tick body runs when the millisecond clock
has advanced more than 10 ms since the previous tick, and the binary
raises no timer resolution above the default 15.625 ms granularity.
The receive window after the request (179 ticks) is then about 2.8 s.

When the top two value bits of word `0x3203` equal 2 and a model flag
is zero, the host call runs with mode 0 and enters dump state 1 on
return 0.
Otherwise the host call runs with mode 1 and enters dump state 2 on
return 0.
At countdown 1 in dump state 2 the receiver sends `0x3e053481`
(register `0x3e05`, value `0x3481`), sets the countdown to 1000 and
enters dump state 3.
At countdown 1 in dump state 3 the receiver reconciles the matrix cache
into the cells, then sends `0x3e03234a`, sets the receive gate counter
to 100 and marks every cell dirty.

In the CUFXP receive path the stream word carries the address in
bits 16..30, the value in the low 16 bits and a parity bit in bit 31.
The word is valid when its set-bit count is odd.
An invalid word becomes the default record (property 1, element 0).
The receive gate counter is zero during the receive window.
Channel words and settings words are processed only while it is zero.

An address below `0x3000` is a channel word.
The element is address / `0x30`.
The register is address mod `0x30`.
An input element scans input fields below `0x33` in ascending order.
The first field whose descriptor register equals the word register wins.
A field whose descriptor flag bit 0 is set is skipped at input channels
12 and above.
An output element scans output fields below `0x35` in ascending order.
Input register `0x09` matches field `0x04` first.
Inputs 0–7 store that word into field `0x04`.
Inputs 8 and above store that word into field `0x0d`.
Field `0x00` is stored through the model setter with flag 1, on both
families.
Output register `0x00` is the volume property (×0.1).
Output register `0x01` is the balance property (×0.01).

Addresses `0x3000..0x309f` are settings words.
The word matches the settings descriptor whose register equals
address − `0x3000`, scanning fields below `0x42`.
Settings field `0x1a` (address `0x3054`) is received as a float.
Wire value 0 becomes 0.0.
Wire value 1 becomes 1.0.

Word `0x3200` carries the version in bits 8..15 of the value.
The low byte of the value is stored as a float in the model.
A changed version byte re-runs the patcher (vtable `+0x100` with product
and version) and writes 1 to a fixed set of model dirty words.
Word `0x3201` is stored verbatim (low 16 bits) into a model word.
Word `0x3202` is the rolling status word.
Bits 8..15 of the value select a channel index.
An index below the input count selects group 0 with the index unchanged.
An index at or above the input count selects group 2 with the input
count subtracted.
The flags word is the inverted value with bits 0 and 6 swapped, masked
by `0xbe` outside those bits.
The receiver passes index, group and flags to the status handler.
Word `0x3203` stores value >> 14 into a model word.
Value bit 13 set ORs `0xc000` into the value.
Value bit 13 clear masks the value to `0x3fff`.
When the receive gate counter is zero and the result is nonzero, bits
8..15 of the result go to a second handler with mode 2.
Word `0x3204` reports bit changes against the previous `0x3204` value
at keys 12–27.
Word `0x3205` stores value & `0xfff` into a model word.
Word `0x3206` stores (value & `0xf`) × 2 and reports its bit changes at
keys 0–4.
Word `0x3207` passes the same index/group partition as word `0x3202`
with flags `~value & 0xff` to the status handler.

Addresses `0x3426..0x3fe5` are output-DSP words.
The element is (address − `0x3426`) / `0x20`.
The register is (address − `0x3426`) mod `0x20`.
The word matches output fields `0x35..0x54` by register.
Addresses `0x4000` and above are matrix words.
A word whose bits 15–21 are `0x5e` or above sets the countdown to 2.

This section is decoded from the reference host binary. No unit dump
has been measured for this class yet.

## 10. Open items

1. UFX II membership in the shared clock table (MADI entries).
2. Input-mix tail law.
3. FX-inclusive direction of the alternative meter groups.
4. Windows driver model code and handler bodies for this product.
5. The meaning of word `0x3201`.
6. The status handler behind words `0x3202` and `0x3207`.
7. Which units take dump state 2, and what the `0x3e05` stage transfers.
8. The byte-pair stores at addresses `0x3264..0x3425`.
