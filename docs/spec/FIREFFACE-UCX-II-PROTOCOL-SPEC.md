# Fireface UCX II protocol specification

Support status: experimental.

This document defines the Fireface UCX II (TotalMix FX product `0x25`,
USB product `0x3f82`) control protocol.
The UCX II uses the USBH19 model class.
The UCX II does not use the CUCXUFX class of the UCX and UFX.
No UCX section applies by reference.

The clock table in §7 is the Settings-app table for that ID.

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
| Product | TotalMix FX product code `0x25` | The UCX II model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One patcher table row, stride 12 bytes. |
| Capability word | word at model `+0xf68f0` | The class capability word. |
| Cell setter | vtable slot `+0xd8` | stride 42. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f82` |
| Host connection | USB |
| Model class | USBH19, products `0x22..0x26` and `0x2b` (settings class `UsbH19`) |
| Capability word | `0x300008bc` |
| Cell setter | at `+0xd8`: level `×32768 ×8 >>3`, forced 0 if \|scaled\| >= `0x23fff7`, cache at model `+0xf7c78`; `param_3 == 2` writes nothing |
| Strip flush | at `+0xa8` |
| Sync | at `+0xb0` |
| Mix receiver | at `+0xf8` |
| Patcher | at `+0x100` |
| Record arm | yes |

Record arm is yes by the three gates.
Gate B grants synthetic bit 35 to product `0x25`.
Gate C: the flush writes field 15 for this product.

## 3. Channel model

Channel counts per family fall with the rate band (row `20,16,14`).

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 20 | 16 | 14 |
| Playback | 20 | 16 | 14 |
| Output | 20 | 16 | 14 |

The profile carries the 1x counts (20/20/20, 10 output pairs).

Factory input names:

| Index | Name | Type |
|---|---|---|
| 0..1 | Analog 1, Analog 2 | Mic |
| 2..3 | Analog 3, Analog 4 | Instrument |
| 4..7 | Analog 5..Analog 8 | Line |
| 8..9 | SPDIF L, SPDIF R | SPDIF |
| 10..11 | AES L, AES R | SPDIF |
| 12..19 | ADAT 1..ADAT 8 | ADAT |

Factory output and playback pairs, in order:
Analog 1/2, Analog 3/4, Analog 5/6, Phones L/R, SPDIF L/R, AES L/R,
ADAT 1/2, ADAT 3/4, ADAT 5/6, ADAT 7/8.

## 4. Preamps

| Input | Gain range | Step | Phantom | Instrument |
|---|---|---|---|---|
| 0..1 | 0..75 dB | 1 dB | yes | no |
| 2..3 | 0..12 dB below version `0x19`; 0..24 dB from version `0x19` | 0.5 dB | no | yes |
| 4..7 | 0..12 dB below version `0x19`; 0..24 dB from version `0x19` | 0.5 dB | no | no |

Inputs 2..7 carry version-gated profile preamp rows.
The gain maximum on inputs 2..7 is 12 dB below version `0x19` and 24 dB from
version `0x19`.
The step is 0.5 dB on both branches.
The mask grants the gain bit on inputs 2..7.
The mask grants the instrument bit on inputs 2..3.
The mask grants the AutoSet bit on inputs 2..3 only.
Phantom and PAD are absent on inputs 2..7.
The level switch is present on inputs 2..3 only.
The version word comes from upload word `0x3080`.
The stored version is `(value >> 8) & 0xff`.
The version word starts at 1000 when no upload has been parsed.
Gain presence on inputs 2..7 does not depend on the version.
Only the gain maximum depends on the version.
Instrument is false: the channel 0..1 mask has no bit 4.

Operation masks at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..1 | `0x8200388` |
| Input | 2..3 | `0x600790` (v < 25), `0x601390` (v >= 25) |
| Input | 4..7 | `0x4000780` (v < 25) |
| Playback | all | `0x80` |
| Output | 0..5 | `0xd0300` |
| Output | 6 | `0x1c0300` |
| Output | >= 7 | `0xc0300`, plus bit 28 if v > `0x1b` |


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

On this product output channels 0..5 carry bit 16.
Those channels show the three-item list.
Output channel 6 carries bit 20.
Channel 6 shows Low and High.
Channel 7 and channels 8 and above show no reference-level combo.
Field `0x04` flushes to register `0x09` in both heads.
The factor is 1.0 in both heads.
The reference-level cell holds the selection index.
The flush writes the cell value multiplied by 1.0 and rounded.
The readback writes the device code divided by 1.0 into the cell.
The device code therefore equals the selection index.
The input items are overwritten in the caps branch for this product.
The overwrite assigns `[" +13dBu", " +19dBu"]`.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input descriptors at model `+0xb8f0`, output at `+0xf608`,
settings at `+0x11494`.

Input head (12 entries):

| Field | Register | Factor |
|---|---|---|
| `0x02` | `0x00` | 1.0 |
| `0x0b` | `0x01` | 10.0 |
| `0x00` | `0x02` | 1.0 |
| `0x0f` | `0x03` | 1.0 |
| `0x10` | `0x05` | 1.0 |
| `0x08` | `0x06` | 1.0 |
| `0x07` | `0x07` | 1.0 |
| `0x05` | `0x08` | 10.0 |
| `0x04` | `0x09` | 1.0 |
| `0x0d` | `0x09` | 1.0 |
| `0x06` | `0x0a` | 1.0 |
| `0x0e` | `0x0b` | 1.0 |

Output head (7 entries):
`0x02→0x02 ×1.0`, `0x03→0x03 ×10.0`, `0x00→0x04 ×1.0`,
`0x0f→0x05 ×1.0`, `0x10→0x07 ×1.0`, `0x07→0x08 ×1.0`, `0x04→0x09 ×1.0`.

DSP loop (27 entries, both families).
Fields in order: `0x15, 0x18, 0x17, 0x16, 0x22, 0x1b, 0x19, 0x1a, 0x1e,
0x1c, 0x1d, 0x23, 0x21, 0x1f, 0x20, 0x25, 0x29, 0x2a, 0x2b, 0x2c, 0x2d,
0x2e, 0x2f, 0x24, 0x26, 0x27, 0x28` → registers `0x0c..0x26`.
Factors 10.0 on fields `0x1b, 0x1a, 0x1e, 0x1d, 0x21, 0x20, 0x29, 0x2c,
0x2d, 0x2e, 0x2f, 0x26, 0x27, 0x28`, else 1.0.

Output-DSP block (32 entries).
The block is the CUFXP block of
[`FIREFFACE-UFX-II-PROTOCOL-SPEC.md`](FIREFFACE-UFX-II-PROTOCOL-SPEC.md) §5.
For the UCX II the block applies only when version > `0x1b`.
Version > `0x1b` also adds two output entries
(`0x34→0x0a ×1.0`, `0x05→0x0b ×100.0`) and ORs capability bit `0x1000`.
Below version `0x1e` the patcher returns before the fixed float block.

Settings (26 entries, shared `0x25`/`0x2b`).
Fields in order: `0x2c, 0x2d, 0x2e, 0x2f, 0x34, 0x31, 0x32, 0x33, 0x30,
0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40,
0x01, 0x22, 0x1a, 0x1b, 0x1f`
→ registers `0x3000, 0x3001, 0x3002, 0x3003, 0x3004, 0x3005, 0x3006,
0x3007, 0x3008, 0x3009, 0x300a, 0x300b, 0x300c, 0x300d, 0x3014, 0x3015,
0x3016, 0x3017, 0x3018, 0x3019, 0x301a, 0x3053, 0x3051, 0x3055, 0x3054,
0x3056`.
The registers carry the `0x3000` base.
Factors match the CUFXP settings table.

## 6. Flush law

The flush returns early when gate word
model `+0xf7b1c` is nonzero.
It writes through device vtable `+0xa8`.

| Family | Word form |
|---|---|
| Input | channels < input count, fields < `0x33`; flag byte bit 0 skips ch >= 8; register < 0 skips; field `0x0b` clamped; fields 6 and `0x0e` flush only on ch < 4 for products `0x24`/`0x25`; `(value & 0xffff) + register·0x10000 + ch·0x400000`; field `0x00` on even channels writes a second word `+0x400000` |
| Playback cells | products `0x25`/`0x2b` only; host pan law; cell setter called with destinations `0x1e` then `0x1f` |
| Output | bound `0x33` (`0x35` with capability bit `0x1000`); `in_count·0x400000 + register·0x10000 + ch·0x400000 + (value & 0xffff)`; field `0x00` even channels second word `+0x400000`; field `0x03` clamped; field `0x0c` via device vtable `+0xe0` |
| Output-DSP | base `0x34000000`, `+0x200000` per block index |
| Settings | 0x42 entries; `register·0x10000 + (value & 0xffff)`; field `0x2d` adjust +8 if < 7 else −3; field `0x18` special `+0x3e000000`; fields `0x17`/`0x11`/`0x12` base `0x30500000` for `0x25`/`0x2b` |

The `0x25` tail replays dirty input cells (destination 0) and
dirty output cells (destination 2) through the cell replay.
A trace-ring replay (ring at model `+0x10228c`, stride 6, cap `0x1f41`)
also runs in this flush.

## 7. Clock sources

The Settings-app clock table for USB product `0x3f82` is:
Internal, Word Clock, SPDIF In, AES In, Optical In.
The profile lists the same five sources in the same order.

| Popup entry | Wire value |
|---|---|
| Internal | 0 |
| Word | 1 |
| SPDIF coax. | 2 |
| AES | 3 |
| Optical In | 4 |

The wire value is the SyncRef dword.
Popup index and wire value are equal on this product.
Wires 0, 7 and 8 select the Internal entry.
Wire 1 selects Word.
Wire 2 selects SPDIF coax.
Wire 3 selects AES.
Wire 4 selects Optical In.
Any other wire selects no entry.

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
The macOS driver geometry is 5 pages of 272 bytes.

## 9. Startup dump

The reference host requests the stored state with the packed word
`0x3e0467cd` through device vtable `+0xa8` (register `0x3e04`, value
`0x67cd`). The send runs at countdown `0xaa` of the receiver's tick
window (maximum below `0xb5`); the finish call, device vtable
`+0xf8` with arguments `(0, 0, 1)`, runs at countdown 1. A matrix
overflow during the upload sets the countdown to 2. One tick is
about 15.6 ms: the tick body runs when the millisecond clock has
advanced more than 10 ms since the previous tick, and the binary
raises no timer resolution above the default 15.625 ms granularity.
The receive window after the request (169 ticks) is then about
2.6 s.

In the UsbH19 receive path the stream word carries the address in
bits 16..30, the value in the low 16 bits and parity in bit 31. The
globals occupy `0x3000..0x317f`. The version word is `0x3080`; the
stored version is `(value >> 8) & 0xff`, and it starts at 1000 when no
upload has been parsed (§4).

The reference host ends the receive on the countdown. It tests no
sentinel word and counts no words. TotalControl's completion evidence
for this class is the sentinel `0x3080` plus drained-batch stability,
with no minimum word count stated
([`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md),
startup capture). Both hosts receive the same finite dump; they differ
in what counts as proof that it ended.

Receive specials in the UsbH19 dispatcher:

- A channel word matches the input or output descriptor registers in
  ascending field order.
  The matched value is divided by the descriptor factor.
  Matches on field `0x00` go through the model setter with flag 1.
- Input register `0x09` matches field `0x04` before field `0x0d`.
  On product `0x25`, inputs 0–1 store that word into field `0x0d`.
  On product `0x25`, inputs 2 and above store that word into field `0x04`.
- Output register `0x00` is the volume property (×0.1).
  Output register `0x01` is the balance property (×0.01).
- A settings word (`0x3000..0x307f`) matches the settings descriptor
  addresses.
  Settings field `0x1a` (address `0x3055`) is received as a float.
  Wire value 0 becomes 0.0.
  Wire value 1 becomes 1.0.
- Word `0x3080` carries the version in bits 8..15.
  The low byte is stored as a float in the model.
  A changed version byte re-runs the patcher (vtable `+0x100` with product
  and version) and writes 1 to a fixed set of model dirty words.
- Word `0x3081` is stored verbatim (low 16 bits) into a model word.
- Word `0x3082` is the rolling status word.
  Bits 8..15 select a channel index.
  An index below the input count selects group 0 with the index unchanged.
  An index at or above the input count selects group 2 with the input
  count subtracted.
  The flags word is the inverted value with bits 0 and 6 swapped, masked
  by `0xbe` outside those bits, on products `0x25` and `0x2b`.
  On other products the flags word is `0x0f` when value bit 0 is 0 and
  `0x00` when value bit 0 is 1.
  The dispatcher passes index, group and flags to the status handler.

Open items for the receive path:

- The meaning of word `0x3081` is open.
- The status handler behind word `0x3082` is open.

This section is decoded from the reference host binary. No unit dump
has been measured for this class yet.

## 10. Open items

1. Reference-level input-side groups.
   Input-side grouping beyond the linked-pair mirror is unconfirmed.
2. Measured startup dump.
   A unit capture of the class dump verifying the end-of-dump point and
   the word count behind the `0x3080` sentinel of §9.
