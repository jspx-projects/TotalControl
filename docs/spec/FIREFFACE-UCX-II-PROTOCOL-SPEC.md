# Fireface UCX II protocol specification

Support status: experimental.

This document defines the Fireface UCX II (product `0x25`,
USB product `0x3f82`) control protocol.
The UCX II uses the UsbH19 model class.
The UCX II does not use the UcxUfx class of the UCX and UFX.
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
| Product | Product code `0x25` | The UCX II model identity. |
| Version word | word | The DSP version reported by the unit. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |
| Cell setter | Stride 42. | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f82` |
| Host connection | USB |
| Model class | UsbH19, products `0x22..0x26` and `0x2b` |
| Capability word | `0x300008bc` |
| Cell setter | Level `×32768 ×8 >>3`, forced 0 if \|scaled\| >= `0x23fff7`, cache; mode 2 writes nothing |
| Strip flush | Law in this table group (§6). |
| Sync | Law in §6. |
| Mix receiver | Law in §9. |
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
Bit 19 gates a slot.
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
An input reference-level write applies to the channel and its
stereo-linked partner only.
No wider input group shares the code.
The input items are overwritten in the caps branch for this product.
The overwrite assigns `[" +13dBu", " +19dBu"]`.
The overwrite applies to inputs 2..7.
The codes are 0 and 1 in that order.
Inputs 0..1 carry no input Level Range list on this product.
Field `0x04` stands on inputs 2..7.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input, output and settings descriptor tables are defined below.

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
The block is the UfxP block of
[`FIREFFACE-UFX-II-PROTOCOL-SPEC.md`](FIREFFACE-UFX-II-PROTOCOL-SPEC.md) §5.
For the UCX II the block applies only when version > `0x1b`.
Version > `0x1b` also adds two output entries
(`0x34→0x0a ×1.0`, `0x05→0x0b ×100.0`) and ORs capability bit `0x1000`.
Below version `0x1e` no fixed float block is defined.

Settings (26 entries, shared `0x25`/`0x2b`).
Fields in order: `0x2c, 0x2d, 0x2e, 0x2f, 0x34, 0x31, 0x32, 0x33, 0x30,
0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3e, 0x3f, 0x40,
0x01, 0x22, 0x1a, 0x1b, 0x1f`
→ registers `0x3000, 0x3001, 0x3002, 0x3003, 0x3004, 0x3005, 0x3006,
0x3007, 0x3008, 0x3009, 0x300a, 0x300b, 0x300c, 0x300d, 0x3014, 0x3015,
0x3016, 0x3017, 0x3018, 0x3019, 0x301a, 0x3053, 0x3051, 0x3055, 0x3054,
0x3056`.
The registers carry the `0x3000` base.
Factors match the UfxP settings table.

## 6. Flush law

The flush returns early when the gate word is nonzero.
It writes to the device.

| Family | Word form |
|---|---|
| Input | channels < input count, fields < `0x33`; flag byte bit 0 skips ch >= 8; register < 0 skips; field `0x0b` clamped; fields 6 and `0x0e` flush only on ch < 4 for products `0x24`/`0x25`; `(value & 0xffff) + register·0x10000 + ch·0x400000`; field `0x00` on even channels writes a second word `+0x400000` |
| Playback cells | products `0x25`/`0x2b` only; host pan law; cell setter called with plane 1 at destinations `0x1e` then `0x1f`. The gain is the strip FX send in dB as a linear gain, 2.0 at 6 dB and above, 0.0 at -65 dB and below, clamped to 1.0 above; a set mute bit makes it 0.0; a phase-invert flag negates it. With the stereo-link and M/S flags both set the values are half the gain, the second negated on odd strips; with only the stereo-link flag set the value is the gain on its own side and 0.0 on the other; in mono both values are the gain times 0.71. The setter scales the linear value by 32768 times 8, rounds half away from zero, and zeroes the result at an absolute value of `0x23fff7` or above; the transport argument is that value divided by 8 truncated toward zero. A transport argument outside -16384..16383 shifts right by 3 (arithmetic) and carries bit 15 set; inside that range it keeps its low 15 bits. The word address is `((plane + 2·destination)·0x20 + source) | 0x4000` in bits 16 and above; plane 2 sends no word |
| Output | bound `0x33` (`0x35` with capability bit `0x1000`); `in_count·0x400000 + register·0x10000 + ch·0x400000 + (value & 0xffff)`; field `0x00` even channels second word `+0x400000`; field `0x03` clamped; field `0x0c` via the pan writer |
| Output-DSP | base `0x34000000`, `+0x200000` per block index |
| Settings | 0x42 entries; `register·0x10000 + (value & 0xffff)`; field `0x2d` is the reverb algorithm leaf: in the fifteen-name reverb-name generation its values 4..6 gain 8 and values 7 and above lose 3, outside that generation the leaf sends unchanged; field `0x18` special `+0x3e000000`; fields `0x17`/`0x11`/`0x12` base `0x30500000` for `0x25`/`0x2b` |

The `0x25` tail replays dirty input cells (destination 0) and
dirty output cells (destination 2) through the cell replay.
A trace-ring replay (stride 6, cap `0x1f41`) also runs in this flush.

The name tail runs for product `0x25`.
Each dirty channel sends six words.
The word base is `0x32000000` plus channel times `0x80000`.
Output words add `0xa00000`.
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
The clock send writes register `0x10` with
`wIndex 0x5cf`. The clock field (bits 0–3) values are: Internal 0,
Word 2, SPDIF coax. 4, AES 6, Optical In 8.
Full law: [FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md](FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md) §5.

## 8. Metering

Driver models `0x20` and `0x2b` share one meter handler.
Driver model codes are a separate namespace from product ids.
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

The stored state is requested with the packed word `0x3e0467cd`
(register `0x3e04`, value `0x67cd`).
The receive window after the request is 169 ticks.
One tick is about 15.6 ms.
The receive window is then about 2.6 s.

The UsbH19 stream word carries the address in
bits 16..30, the value in the low 16 bits and parity in bit 31.
Settings occupy `0x3000..0x307f`.
The globals switch occupies `0x3080..0x317f`.
The version word is `0x3080`; the
version is `(value >> 8) & 0xff` (§4).
TotalControl starts the stored version at 1000 before any dump.

TotalControl's completion evidence for this class is the sentinel
`0x3080` plus drained-batch stability, with no minimum word count
stated
([`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md),
startup capture).
Elapsed time decides no completion.
Elapsed time only bounds the wait at 150% of the receive window.

Receive specials:

- A channel word's register selects the input or output descriptor
  row with that register. Rows are ordered by field; the first
  matching row wins.
  The word value is divided by the row factor.
  At input element 8 and above, a field with descriptor flag bit 0
  set carries no word. The flag-bit-0 fields are fields 4, 5, 6,
  13, 14 and 20.
- Output registers `0x00` and `0x01` are handled before the output
  descriptor scan.
- Input register `0x09` selects field `0x04` before field `0x0d`.
  On products `0x24` and `0x25`, inputs 0–1 carry that word in field `0x0d`.
  On products `0x24` and `0x25`, inputs 2 and above carry that word in field `0x04`.
  On product `0x2b`, inputs 0–1 carry that word in field `0x14`.
  On product `0x2b`, inputs 2 and above carry that word in field `0x04`.
- Output register `0x00` is the volume property (×0.1).
  Output register `0x01` is the balance property (×0.01).
- A settings word (`0x3000..0x307f`) selects the settings descriptor
  row by address.
  Settings field `0x1a` (address `0x3055`) is received as a float.
  Wire value 0 becomes 0.0.
  Wire value 1 becomes 1.0.
  Wire value 2 becomes 1.0.
  Wire value -1 becomes 0.0.
  Every other wire value stores no scalar value.
- Word `0x3080` carries the version in bits 8..15.
  The low byte is a float value.
  A changed version byte selects the descriptor set for the new version.
- Word `0x3081` carries its low 16 bits verbatim.
  The value is a partner-propagation mask.
  One bit per affected field and link state selects
  whether a parameter value applies to the partner channel.
  No send-side word carries this mask.
- Word `0x3082` is the rolling status word.
  Bits 8..15 select a channel index.
  An index below the input count selects group 0 with the index unchanged.
  An index at or above the input count selects group 2 with the input
  count subtracted.
  The flags word is the inverted value with bits 0 and 6 swapped, masked
  by `0xbe` outside those bits, on products `0x25` and `0x2b`.
  On other products the flags word is `0x0f` when value bit 0 is 0 and
  `0x00` when value bit 0 is 1.
  Words `0x3082` and `0x3087` together maintain one status
  halfword per (group, channel).
  Word `0x3082` supplies the low byte.
  Word `0x3087` supplies the high byte.
  A set bit transforms the read-back value of its field.
  Fields `0x10`, `0x34` and `0x36` negate the value.
  Fields `0x0f`, `0x15`, `0x16`, `0x24`, `0x25` and
  `0x35` add 2.0 to the value.
- Word `0x3083` carries the forwarded ARC USB encoder delta: the
  value with `0xc000` ORed when value bit 13 is set, masked to
  `0x3fff` when value bit 13 is clear; the delta is the
  transformed high byte as a signed byte, applied as-is to the
  PC-bank encoder target.
  Execution runs only while the startup countdown is zero and
  the transformed value is nonzero.
- Word `0x3084` carries the forwarded ARC USB key mask.
  Bit changes against the previous `0x3084` value map to PC-bank
  keys 12–27 (ARC USB keys 1–15, then the footswitch).
  Execution runs only while the startup countdown is zero.
- Word `0x3085` has no case.
- Word `0x3086` carries `(value & 0xf) × 2`; its bit changes map to
  keys 0–4. On product `0x2b`, value bit 4 ORs the value 1.
  A changed bit applies the parameter change mapped to its key.
- Word `0x3087` carries the same index/group partition as word
  `0x3082`, with flags `~value & 0xff`.

Addresses `0x3180..0x3281` are the first byte-pair array.
Addresses `0x3380..0x3481` are the second byte-pair array.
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

Addresses `0x3580..0x35cf` are recording-handler words.
The index is address − `0x3580`.
Indices `0x11` and above store nothing.
Index `0x00` stores the recording mode in the low nibble of the value.
Index `0x00` stores value bit `0x10` as a mode flag.
A mode change sets the recording refresh flags.
Index `0x01` stores the low 16 bits of a 32-bit recording value.
Index `0x02` stores the high 16 bits of that value.
Index `0x03` stores the low byte and the high byte as two bytes.
Indices `0x04` and `0x05` store the value times 0.0625 as floats.
Index `0x06` stores a segment count, capped at `0x419`.
Index `0x07` stores a second count, capped at `0x419`.
Index `0x08` stores value bits 0..11 in one field.
Index `0x08` stores value bits 12 and above in a second field.
A bits 0..11 value of `0xfff` stores as `0xffff`.
Index `0x09` stores the value.
Index `0x0a` stores the current segment index.
Indices `0x0b` to `0x0e` stage eight name bytes.
The low byte of each word takes the even staged position.
Index `0x0f` stores the value.
Index `0x10` commits one segment entry.
The committed entry carries the staged name bytes.
The committed entry carries the current segment index.
TotalControl stores these words raw.
Addresses `0x35d0..0x384f` are output-DSP words.
The element is (address − `0x35d0`) / `0x20`.
The register is (address − `0x35d0`) mod `0x20`.
The register selects the output field among fields `0x35..0x54`.

Addresses `0x2000..0x2fff` are matrix words.
Address bits 6..11 select the destination index.
Address bits 0..5 select the source index.
Value bit 15 selects the matrix half.
Half 0 is the cell level.
The level is the signed value times 0.1.
Half 1 is the cell pan.
The pan is the signed value times 0.01.
The signed value is bits 0..14 of the value.
Bit 15 of the signed value is set when value bit 14 is set.
A destination at or above the output count ends the receive
window early.
A destination at or above the output count stores nothing.

Send law:

- One flush sends, in order: input strip words, output matrix
  words, output strip words, the output-DSP block, the settings
  bank, the heartbeat word, the clock word, then product tails.
- A strip or settings word address is
  channel × `0x400000` + register × `0x10000`.
- The payload is the cell value times the descriptor factor,
  rounded half away from zero, in the low 16 bits.
- A dirty cell whose descriptor register is below zero sends no
  word.
- A flag-bit-0 field on channel 8 and above sends no word.
- Field `0x0b` clamps the cell to -65..0 before the factor.
- Output field `0x03` clamps the cell to -65..0 before the
  factor.
- Output field `0x03` sends -65.0 while the output mute/link
  flag is set.
- Field `0x00` on an even channel also sends the same word at
  the next channel.
- The matrix level is clamped to -65..6, multiplied by 10 and
  rounded half away from zero.
- The matrix level word sits at the destination's level register.
- The matrix pan word sits at the level register plus one.
- The pan payload is the pan cell times 100, rounded half away
  from zero.
- The matrix mute word sits at the level register plus two.
- The mute payload is 2 while the output pair is linked.
- The mute payload is 1 when the mute cell is above 0.5 and the
  pair is not linked.
- The mute payload is 0 otherwise.
- A cell's dirty flag clears only when its send succeeds.
- The settings selector cell holds an output channel index.
- The pair index is the cell with its low bit cleared.
- A negative cell holds no assignment.
- The sent selector is the Main B cell when the Speaker B gate
  cell is above 0.5 and the Main B cell is above -0.5.
- The sent selector is the Main cell otherwise.
- The selector payload is the sent selector times 0.5, rounded
  half away from zero.
- The selector word base is `0x30000000`.
- The selector word base is `0x30500000` on products `0x25`
  and `0x2b`.
- Field `0x18` packs its selector in the high byte and the sent
  Main selector in the low byte.
- The flush sends no word `0x3081`, `0x3082` or `0x3087`.
- The flush reads no `0x3081` mask cell.
- The flush sends the stored cell times the factor.
- The flush applies no status-halfword transform.
- The cell setter stores the cell value verbatim. No write path
  applies the status-halfword transform; the transform is
  read-side only (§9).
- A counter below 6 sends the word `0x3e060910` plus the
  counter once.
- The flush sends the ProgramKeys packed word
  `0x3e020000 | packed` when `packed` differs from the shadow
  of the last sent word, storing the shadow on a successful
  send.
- Firmware below `0x35` walks the device bank (6 rows) and
  sends the low byte of `packed`.
- Firmware `0x35` and above walks the PC bank (15 rows) and
  sends the full low 16 bits of `packed`.
- The walk runs from the last row of the bank to the first.
  Bit `2*pos` is set for every walked row; bit `2*pos+1` is
  set when the row's assigned state reads on; bit `0x10000`
  is set when the last walked row carries an assigned code.
- The device-bank walk ORs `0x80` while no encoder function
  is selected.
- The PC-bank walk ORs `0x80008000` while a negative encoder
  function is selected.
- Every fiftieth flush forces the clock word to resend on the
  next flush and resets the ProgramKeys shadow, forcing the
  packed word to resend on the next flush.

No unit dump has been measured for this class yet.

## 10. Open items

1. Measured startup dump.
   A unit capture of the class dump verifying the end-of-dump point and
   the word count behind the `0x3080` sentinel of §9.
2. Settings words `0x3078..0x307f`.
   The reference binary has no standalone-MIDI gate for this family:
   its USBH19 settings descriptor table has no `0x307c` entry, and no
   flush or decode site writes or compares `0x307c`; the two raw
   `0x307c0000` dwords in the image are unaligned reads over an
   EQ-coefficient float. Whether the unit firmware carries a gate
   word in this range is open. Deciding evidence: a unit capture of
   a gate toggle from the unit menu.
