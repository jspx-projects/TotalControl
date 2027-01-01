# Fireface UFX II protocol specification

Support status: experimental.

This document defines the Fireface UFX II (product `0x1f`)
control protocol.
The UFX II uses the UfxP model class.
The UFX II does not use the UcxUfx class of the UCX and UFX.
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
| Product | Product code `0x1f` | The UFX II model identity. |
| Version word | word | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |
| RoomEQ block | output descriptors for fields `0x35..0x54` | The output-DSP entry group. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fc4` |
| Host connection | USB |
| Model class | UfxP, products `0x1c`/`0x1f`/`0x28` |
| Capability word | `0x40000bc`, OR `0x1000` when version > `0x0e` |
| Cell setter | Base stub (no level setter). |
| Strip flush | Packed flush. |
| Pan writer | Law in §6. |
| Sync | Law in §6. |
| Record arm | yes |

Record arm is yes by the three gates of the UCX specification.
Gate B grants synthetic bit 35 to product `0x1f`.
Gate C: the UfxP flush writes field 15 (input register 3, output register 5).
The three-gate verdict for this product is true.

### USB transport

The USB2 configuration length is 228 bytes.
Interface 0 carries the audio endpoints.
Interface 1 carries the interrupt, bulk and meter endpoints.
Interface 2 carries the MIDI class pair.
Interface 3 carries the state pair.

| Interface | Alternate | Endpoints |
|---|---|---|
| 0 | 0 | EP `0x81` isochronous maxpacket 0, EP `0x02` isochronous maxpacket 0 |
| 0 | 1 | EP `0x81` isochronous maxpacket `0xc00`, EP `0x02` isochronous maxpacket `0xb84` |
| 1 | 0 | EP `0x83` interrupt 8 bytes, EP `0x84` bulk `0x200`, EP `0x05` bulk `0x200`, EP `0x8a` bulk `0x200`, EP `0x0b` bulk `0x200` |
| 2 | 0 | EP `0x07` bulk `0x200`, EP `0x86` bulk `0x200` |
| 3 | 0 | EP `0x88` bulk `0x200`, EP `0x09` bulk `0x200` |

Words per packet use the rate band law:

| Rate | Words |
|---|---|
| At or below 50000 Hz | 30 |
| Above 50000 Hz and at or below 100000 Hz | 22 |
| Above 100000 Hz | 18 |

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
Input, playback, output and settings descriptor tables are defined below.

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
Field `0x35` is the RoomEQ enable.
Field `0x36` is the output delay.
Field `0x36` factor is 100.0.
Wire units for field `0x36` are 0.01 ms.
Field `0x36` spans 0..42.5 ms.
The remaining fields are the nine band parameters and three
band type fields:

| Band | Gain field | Frequency field | Q field | Type field |
|---|---|---|---|---|
| 1 | `0x39` | `0x37` | `0x38` | `0x52` |
| 2 | `0x3c` | `0x3a` | `0x3b` | none |
| 3 | `0x3f` | `0x3d` | `0x3e` | none |
| 4 | `0x42` | `0x40` | `0x41` | none |
| 5 | `0x45` | `0x43` | `0x44` | none |
| 6 | `0x48` | `0x46` | `0x47` | none |
| 7 | `0x4b` | `0x49` | `0x4a` | none |
| 8 | `0x4e` | `0x4c` | `0x4d` | `0x53` |
| 9 | `0x51` | `0x4f` | `0x50` | `0x54` |

Band 1 type codes are: 0 Bell, 1 Shelf, 2 High Pass, 3 Low Pass.
Band 8 and band 9 type codes are: 0 Bell, 1 Shelf, 2 Low Pass,
3 High Pass.
Bands 2–7 carry no type field.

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

The packed flush writes to the device.

| Family | Word form |
|---|---|
| Input | `(value & 0xffff) + register·0x10000 + ch·0x300000`; flag byte bit 0 skips ch >= `0xc`; fields `0x0d`/`0x0e`/`0x06` send only at ch >= 8, field `0x04` only at ch < 8; field `0x0b` clamped; field `0x00` on even channels writes a second word `+0x300000` |
| Playback | fields < `0x0c` only; `(in+pb)·0x300000 + ch·0xa0000 + register·0x10000 + value` |
| Output | loop bound `0x33` (`0x35` with capability bit `0x1000`); field `0x0c` via the pan writer |
| RoomEQ | only with capability bit `0x1000`; word includes `(ch + 0x185)·0x200000` |
| Settings | 0x42 entries; `value + register·0x10000 + 0x30000000`; field `0x18` special `+0x3e000000`; fields `0x17`/`0x11`/`0x12` special `+0x30500000`; field `0x2d` values 4..6 gain 8, values 7 and above lose 3 |

The field `0x18` word sends with the selector word on a selector
change: `0x3e000000` over the frame index in the high byte and
the sent selector in the low byte, or `0x3e00ffff` while the
selector is negative or at or above the output count.
The fifty-flush watchdog marks the local-time clock pending.
A pending clock sends at second zero: the time word
`0x3e080000 | hour·0x100 | minute`, then the date word
`0x3e090000 | year_byte·0x200 | month·0x20 | day`, where the year
byte for a year above 2000 is the year minus 2000 modulo 256.
Emission clears the pending clock.

The input-mix tail runs for product `0x1c`/`0x1f` only with
capability bit `0x1000`.
The tail sends destination 0 for input channels.
The tail sends destination 2 for output channels.
Each dirty channel sends six words.
The word base is `0x28000000` plus channel times `0x80000`.
Output words add input count times `0x80000`.
Word index adds its value times `0x10000`.
Each word carries two channel-name characters.
The low byte carries the first character.
The high byte carries the second character.
A nonzero byte below `0x20` as a signed byte sends as `.`.
Bytes at or above `0x80` send as `.`.
Packing stops at the first zero byte.
A linked odd channel sends a blank name.
A channel dirty flag clears only when its six words send
successfully.
The first failed word stops the tail.

## 7. Clock sources

This product offers five clock sources: Word Clock, AES, ADAT 1, ADAT 2 and Internal.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.
The wire values are Internal 0, Word Clock 1, AES 2, ADAT 1 as 3 and
ADAT 2 as 4.
The profile lists Internal, Word Clock, AES, ADAT 1 and ADAT 2.
Register `0x10` bit 8 is the SPDIF-professional field, bit 7 is the
single-speed word-clock field and bit 9 is the word-clock
termination field.
No optical-out field is defined for this product; the profile does not offer the row.

## 8. Metering

The macOS driver geometry for the UFX II is 5 pages of 512 bytes.
The Windows USB driver version 1.277 has no per-model handler for this product.
Its PID table assigns PID `0x3fc4` the default model `0x00`.
Its INF does not bind PID `0x3fc4`.
Driver model codes are a separate namespace from product ids.
The macOS driver peak-merge window is at page offset `0x100`, 0x20 dwords.
This product takes the shared else branch.
The peak pass starts at source offset `0x100` bytes.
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

## 9. Startup dump

The stored state is requested with the packed word `0x3e0467cd`
(register `0x3e04`, value `0x67cd`).
The receive window after the request is 179 ticks.
One tick is about 15.6 ms.
The receive window is then about 2.8 s.
During the window a heartbeat word (register
`0x3e07`, sequence value incremented per send) is sent.
After the first window the host sends the second-stage word
`0x3e053481` (register `0x3e05`, value `0x3481`).
Every unit of this class takes the second stage.
The remaining stored-state words follow the second-stage word.
The host sends the finish word `0x3e03234a`
(register `0x3e03`, value `0x234a`) after the second window.

The UfxP stream word carries the address in
bits 16..30, the value in the low 16 bits and a parity bit in bit 31.
The word is valid when its set-bit count is odd.

An address below `0x3000` is a channel word.
The element is address / `0x30`.
The register is address mod `0x30`.
Input fields below `0x33` are ordered by field. The field whose
descriptor register equals the word register selects the word; the
first such field wins.
At input channels 12 and above, a field with descriptor flag bit 0
set carries no word.
Output fields below `0x35` are ordered by field; the first matching
field wins.
Input register `0x09` selects field `0x04` first.
Inputs 0–7 carry that word in field `0x04`.
Inputs 8 and above carry that word in field `0x0d`.
Field `0x00` receives the word value, on both families.
Output register `0x00` is the volume property (×0.1).
Output register `0x01` is the balance property (×0.01).

Addresses `0x3000..0x309f` are settings words.
The settings descriptor register equals address − `0x3000`; fields
below `0x42` are ordered by field.
Settings field `0x1a` (address `0x3054`) is received as a float.
Wire value 0 becomes 0.0.
Wire value 1 becomes 1.0.
Wire value 2 becomes 1.0.
Wire value -1 becomes 0.0.
Every other wire value stores no scalar value.

Word `0x3200` carries the version in bits 8..15 of the value.
The low byte of the value is a float value.
A changed version byte selects the descriptor set for the new version.
Word `0x3201` carries its low 16 bits verbatim.
The value is a partner-propagation mask.
One bit per affected field and link state selects
whether a parameter value applies to the partner channel.
No send-side word carries this mask.
Word `0x3202` is the rolling status word.
Bits 8..15 of the value select a channel index.
An index below the input count selects group 0 with the index unchanged.
An index at or above the input count selects group 2 with the input
count subtracted.
The flags word is the inverted value with bits 0 and 6 swapped, masked
by `0xbe` outside those bits.
Words `0x3202` and `0x3207` together maintain one status
halfword per (group, channel).
Word `0x3202` supplies the low byte.
Word `0x3207` supplies the high byte.
A set bit transforms the read-back value of its field.
Fields `0x10`, `0x34` and `0x36` negate the value.
Fields `0x0f`, `0x15`, `0x16`, `0x24`, `0x25` and
`0x35` add 2.0 to the value.
Word `0x3203` carries the forwarded ARC USB encoder delta: value
bit 13 set ORs `0xc000` into the value, clear masks the value to
`0x3fff`; the delta is the transformed high byte as a signed
byte, applied as-is to the PC-bank encoder target.
Execution runs only while the startup countdown is zero and the
transformed value is nonzero.
Word `0x3204` carries the forwarded ARC USB key mask.
Bit changes against the previous `0x3204` value map to PC-bank
keys 12–27 (ARC USB keys 1–15, then the footswitch).
Execution runs only while the startup countdown is zero.
Word `0x3205` carries value & `0xfff`.
Word `0x3206` carries (value & `0xf`) × 2; its bit changes map to
keys 0–4.
A changed bit applies the parameter change mapped to its key.
Word `0x3207` carries the same index/group partition as word `0x3202`,
with flags `~value & 0xff`.

Addresses `0x3264..0x332b` are the first byte-pair array.
Addresses `0x332c..0x33f3` are the second byte-pair array.
Each array holds one byte per channel, indexed flat from channel 0.
The even channel of a word takes the high byte.
The odd channel takes the low byte.
Each byte is one channel's scalar value in this class.
The bytes carry per-channel dynamic-meter compensation.
The first-array byte is the compensation exponent term.
The second-array byte is the compensation level term.
The strip meter value takes both terms.
The first-array term is the byte times 0.83194673, tapered
against the strip limits.
The second-array term is the byte times 0.5.
Each term is preference-gated.
A first-array byte is compared as a signed char.
A first-array byte above `0x1e` stores as `0x80`.
A first-array byte at or above `0x80` passes the comparison unchanged.
Second-array bytes store verbatim.
TotalControl stores byte-pair words raw.

Addresses `0x33f4..0x3425` are recording-handler words.
The index is address − `0x33f4`.
The index law is the recording-handler index law of
[`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md) §9.
Indices `0x11` and above store nothing.
TotalControl stores these words raw.
Addresses `0x3426..0x3fe5` are output-DSP words.
The element is (address − `0x3426`) / `0x20`.
The register is (address − `0x3426`) mod `0x20`.
The register selects the output field among fields `0x35..0x54`.
Addresses `0x4000` and above are matrix words.
Stream bits 22..29 select the source index.
Stream bits 15..21 select the destination base index.
Stream bits 13..14 select the row within the base:
row 0 is the level at the base destination,
row 1 is the pan at the base destination,
row 2 is the level at the next destination,
row 3 is the pan at the next destination.
The level is the signed value times 0.1.
The pan is the signed value times 0.01.
The signed value is bits 0..12 of the stream word.
Bits 13..15 of the signed value are set when bit 12 is set.
A word whose bits 15–21 are `0x5e` or above ends the receive window early.
A word whose bits 15–21 are `0x5e` or above stores nothing.

Send law:

- One flush sends in the order of
  [`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md)
  §9.
- A strip or settings word address is
  channel × `0x300000` + register × `0x10000`.
- The payload is the cell value times the descriptor factor,
  rounded half away from zero, in the low 16 bits.
- A dirty cell whose descriptor register is below zero sends no
  word.
- A flag-bit-0 field on channel 12 and above sends no word.
- A cell's dirty flag clears only when its send succeeds.
- The matrix sends per source-to-destination cell, level word
  first, then pan word.
- The level payload is the level in dB times 10, rounded half
  away from zero, clamped to -4096..4095, kept in 13 bits.
- The level word is `(((source | 0x100) << 7) | destination) << 15`
  or-ed with the level payload.
- The pan payload is the pan times 100, rounded half away from
  zero, held at -100 below, kept in 13 bits.
- The pan word is `0x40004000 | ((source << 7) | destination) << 15`
  or-ed with the pan payload.
- A payload equal to its last-sent payload sends no word; a pan
  payload above 100 sends no pan word.
- A pan payload of 0 with a nonzero last-sent pan folds bit
  `0x2000` into the level word in place of the pan word, while
  the level word sends.
- A muted cell sends level -65 dB.
  No separate mute word sends.
- The settings selector cell holds an output channel index.
- The pair index is the cell with its low bit cleared.
- A negative cell holds no assignment.
- The sent selector is the Main B cell when the Speaker B gate
  cell is above 0.5 and the Main B cell is above -0.5.
- The sent selector is the Main cell otherwise.
- The selector payload is the sent selector times 0.5, rounded
  half away from zero.
- The selector word base is `0x30500000`.
- The flush sends no word `0x3201`, `0x3202` or `0x3207`.
- The flush reads no `0x3201` mask cell.
- The flush sends the stored cell times the factor.
- The flush applies no status-halfword transform.
- No write path applies the status-halfword transform; the
  transform is read-side only (§9).
- Every fiftieth flush forces the clock word to resend on the
  next flush.

No unit dump has been measured for this class yet.

## 10. Open items

1. Input-mix tail readback addressing.
   The tail sends at word base `0x28000000`.
   The receiver decodes addresses below `0x3000` as striped
   channel words.
   Deciding evidence is a unit capture of the tail words.
2. Matrix send form at the unit.
   The send law (§6) and the receive law (§9) state different
   row encodings for the pan half.
   Unit measurement decides whether the unit accepts the send
   form as stated.
3. Wire sample format. The kernel resolves the wire format from the transport (isochronous carries float32). Hardware confirmation for this product is pending.
4. Hardware stream-open verification of the transport facts in §2.
