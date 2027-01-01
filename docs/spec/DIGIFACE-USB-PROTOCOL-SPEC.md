# Digiface USB protocol specification

Support status: experimental.

This document defines the Digiface USB (product `0x20`,
USB product `0x3fa0`) control protocol.
The Digiface USB uses the Hm model class.
The userspace packed backend serves this model over the hwdep
transport through the queued cell law of §6.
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
- [8. Transport facts](#8-transport-facts)
- [9. Startup dump](#9-startup-dump)
- [10. Metering](#10-metering)
- [11. Open items](#11-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x20` | The Digiface USB model identity. |
| Descriptor entry | `[i32 field][u16 register][u16 pad][f32 factor]` | One descriptor row, stride 12 bytes. |
| Capability word | word | The class capability word. |
| Slot table | u16 table | The queued-cell state table. |
| Queue words | words | Queue head, count and tail. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fa0` |
| Host connection | USB |
| Model class | Hm, products `0x07`/`0x08`/`0x09`/`0x20` |
| Capability word | `0x400020` |
| Family-count words | `0xc4`, `0xc6`, `0x20` in family order. |
| Cell setter | Queued per-cell level write. |
| Queue drain | Law in §6. |
| Strip flush | Law unknown (open item 3). |
| Sync | Law unknown (open item 3). |
| Record arm | no |

Record arm is no by the three gates.
Gate A: `0x400020 & 0xa020000` passes the drop condition.
Gate B: product `0x20` is not in the synthetic-bit-35 set.
Gate C: Hm has no field-15 register entry in either family.

No preamps exist on this product.
The gain law has no case for `0x20` (default 0..65 step 1 applies to
gain-less channels and proves nothing).

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 32 | 16 | 8 |
| Playback | 34 | 18 | 10 |
| Output | 34 | 18 | 10 |

The profile carries the 1x counts (32 inputs, 17 output pairs,
17 playback pairs).

Factory names: inputs ADAT 1..ADAT 32 (four optical ports of 8).
Output and playback pairs: ADAT 1/2 .. ADAT 31/32, then PH L/R.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | 0..31 | `0x80000` (bit 19 only) |
| Output | >= 32 (phones pair) | 0 |

Bit 19 is the Loopback field bit (field 12 = bit 19).
The profile grants Volume, Mute, Name and Loopback on all outputs,
including the phones pair.
Input and playback presence depends on the runtime resolver type words.
The cell probe passes fields from 3 upward unconditionally.

Phones-pair existence is table-granted.
The existence table row is pair index 16.
Pair index 16 covers channels 32 and 33.
Families 1 and 2 grant pair 16 in every rate band.
Family 0 grants pair 16 in band 3 only.
Family 0 grants no pair 16 in bands 0, 1 and 2.
A table value of 0 or more grants existence.
The table branch also requires the channel to be below `0x70`.
This mechanism is a table lookup.
It is not the Df hard-coded phones arithmetic.


The output strip builder gates the reference-level combo.
The combo is visible when mask bits 16, 17 or 20 are set.
The output mask on this product is `0x80000`.
That mask carries bit 19 only.
No output on this product shows a reference-level combo.
Neither head carries a field `0x04` descriptor.

## 5. Descriptor tables

Entries are `(field, register, factor)`.
Input, output and settings descriptor tables are defined below.

Input head (8 entries):
`0x02→0x00 ×1.0`, `0x0b→0x01 ×10.0`, `0x00→0x02 ×1.0`,
`0x08→0x03 ×1.0`, `0x07→0x04 ×1.0`, `0x05→0x05 ×10.0`,
`0x0d→0x06 ×1.0`, `0x06→0x07 ×1.0`.

Output head (4 entries):
`0x02→0x02 ×1.0`, `0x03→0x03 ×10.0`, `0x00→0x04 ×1.0`, `0x07→0x05 ×1.0`.

DSP loop (27 entries, both families).
Fields in order: `0x15, 0x18, 0x17, 0x16, 0x22, 0x1b, 0x19, 0x1a, 0x1e,
0x1c, 0x1d, 0x23, 0x21, 0x1f, 0x20, 0x25, 0x29, 0x2a, 0x2b, 0x2c, 0x2d,
0x2e, 0x2f, 0x24, 0x26, 0x27, 0x28` → registers `0x0a..0x24`.
Factors 10.0 on fields `0x1b, 0x1a, 0x1e, 0x1d, 0x21, 0x20, 0x29, 0x2c,
0x2d, 0x2e, 0x2f, 0x26, 0x27, 0x28`, else 1.0.

Settings (20 entries).
Fields in order: `0x2c, 0x2d, 0x2e, 0x2f, 0x34, 0x31, 0x32, 0x33, 0x30,
0x35, 0x36, 0x37, 0x38, 0x39, 0x3a, 0x3b, 0x3c, 0x3d, 0x3f, 0x40`
→ registers `0x00, 0x01, 0x02, 0x03, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09,
0x0a, 0x0b, 0x0c, 0x0d, 0x26, 0x27, 0x28, 0x29, 0x2a, 0x2b`.
Factors: 100.0 on fields `0x34` and `0x39`, 100.0 on field `0x40`,
10.0 on fields `0x35, 0x38, 0x3f`, else 1.0.
At version >= `0x24` on product `0x08`, and at version >= `0x18` on
every other product, the settings table carries field `0x3e` at
register `0x2a` with factor 1.0, field `0x3f` at register `0x2b` and
field `0x40` at register `0x2c`.
Below those versions field `0x3f` is at register `0x2a`, field `0x40`
is at register `0x2b`, and field `0x3e` has no entry.

Output-DSP block (32 entries).
Fields in order: `0x36, 0x35, 0x52, 0x39, 0x37, 0x38, 0x3c, 0x3a, 0x3b,
0x3f, 0x3d, 0x3e, 0x42, 0x40, 0x41, 0x45, 0x43, 0x44, 0x48, 0x46, 0x47,
0x4b, 0x49, 0x4a, 0x53, 0x4e, 0x4c, 0x4d, 0x54, 0x51, 0x4f, 0x50`
→ registers `0x00..0x1f`.
Field `0x36` is the output delay.
Wire units for field `0x36` are 0.01 ms.
For non-`0x08` products (including `0x20`) the block applies when
version >= `0x20`, plus one entry `0x34→0x06 ×1.0`, with capability
bit `0x1000` ORed.

## 6. Cell setter and queue drain

The cell setter converts level as
`int(value · 32768.0 ± 0.5)` (sign-dependent rounding).
A nonzero gate word suppresses all device writes.

The transport submit word of one queued cell is the address in
bits 16 and above over the packed value.
The address is destination times `0x200`, plus `0x100` for a
playback source, plus the source.
The transport mode comes from bits 24..27 of the transport
info word: nibble values 0..11 map to modes 0, 1, 2, 2, 3, 4, 5,
5, 6, 7, 8, 8; every other nibble maps to mode 0.
While the renumbering gate is set and the transport mode is
above 2, a source or destination field in `0x40..0x80` loses
`0x20`, and at mode 6 and above loses a further `0x10`.
The gate is set only on product `0x27`, only while its status
word bit 20 is clear and its setup word reads zero.
The setup word reads zero on product `0x27`.
The gate refreshes only when status bit 20 changes: at a
refresh it reads set exactly when bit 20 is clear and the
setup word reads zero.
The cached bit 20 seeds clear, so a unit that starts with
bit 20 clear does not renumber until a 1-to-0 transition.
The value keeps 15 bits while the scaled level lies in
-16384..16383; outside that range it shifts right by 3
(arithmetic) and carries bit 15 set.
The setter receives the pan values of the cell.
On products `0x09`, `0x20` and `0x2c` the pan values produce
no device write.
Queued cell sends carry the level only.
On product `0x08` the pan values enter the matrix ring sends.

The driver-side submit handler consumes 16-byte entries
`[slot u16][packed value][address word][flag]`.
An entry with a nonzero flag, and every entry on driver models
`0x27` and `0x28`, goes to the direct EP0 path.
Other entries accumulate as bulk words; the buffer flushes at
256 words (1024 bytes) or at the end of the submit.
The bulk OUT endpoint is `0x0b` on products `0x09`, `0x20` and
`0x2c`, and `0x05` on the Df products `0x1e`, `0x21`, `0x27`
and `0x29`.

The driver turns one flag-0 entry into bulk words over the
queue slot and the packed value.
The value word carries the queue slot in bits 16..29, address
bit 16 in bit 31, bit 30 clear, and the packed value in the
low half.
The address word sets bit 30, carries the queue slot and
address bit 16 in the high half, and the address low bits in
the low half.
A new entry sends the value word, then the address word.
An update sends the value word only.
A level-0 write unbinds the address and sends the value word
with packed value zero for its queue slot.
An entry with a negative packed value sends no value word.
The init sweep sends one address word per queue slot and no
value word: slot count `0x800` on products `0x09`, `0x1d`,
`0x1e` and `0x20`, else `0x1000`, binding every slot to the
sentinel address `0x1ffff`.
A queued output level sends through EP0 register `0x15`:
wValue is the packed level, zero while muted, wIndex is
`0x100` plus the renumbered output index low byte.
An output index below 6 sends nothing while the transport
gate word reads zero.
The gate word is set at device open on products `0x09`, `0x1d`,
`0x1e`, `0x20`, `0x21`, `0x27`, `0x29` and `0x2c`, and reads zero
on products `0x08`, `0x1c`, `0x1f`, `0x22`, `0x23`, `0x26` and
`0x28`.

FX sends submit through the same queued cell law on the queued
Hm profiles (products `0x09`, `0x20`, `0x2c`).
The input/playback destination base is `0xc4` on product `0x07`
and `0xc6` on every other Hm product.
The output destination base is `0xc2` on product `0x07` and
`0xc4` on every other Hm product.
One strip sends its two expansion values to the base destination
and the next destination.
Inputs submit with playback flag clear, playbacks with it set,
outputs with it clear.
The input and playback expansion is the host-pan law: the gain
from the FX send in dB, zeroed by the mute cell, negated by phase
invert, then the linked/MS/mono forms.
The output expansion takes the linear FX-return value with no
mute term and no 1.0 cap: 2.0 at 6 dB and above, 0.0 at −65 dB
and below.
A linked output pair sends the even member's value and the odd
member's value to the two destinations for the even source, and
the same two values swapped for the odd source.
An unlinked output sends half its value to both destinations.
A zero scaled value unbinds the address and sends the zero value
word, as for a matrix cell.

| Family | Behaviour |
|---|---|
| Output (mode > 1) | writes directly to the device; caches the value on success |
| Input/playback (mode 0/1) | slot index `dest·0x200 + (mode ? 0x100 : 0) + src` into the slot table; sentinel `0x1000` = queued, `0x1001` = empty |

A new queue entry stores the pending value word `0x7fffffff`, family byte,
source byte and destination byte, and increments the count word.
The setter writes the entry to the device immediately after allocating or
finding the entry.
On device-write failure with a new entry it clears the entry, restores
sentinel `0x1001`, rewinds the head and decrements the count.
A level-0 write removes a queued entry and restores `0x1001`.

Family counts bounding the queue are:
`min(count-function result, device count)`.

The drain iterates slots `0..0xfff`, bounds-checks each
entry against those family counts, and writes the entry to the device with
`(slot, 0, 0, 0)`.
On success it zeroes the entry word, sets the slot to `0x1001`, lowers
the head word if needed, decrements the count and sets flag bit 2.
Queue capacity is 4096, 2048 or 1024 entries by rate band
0, 1 or 2.
The rate band is `min(rate_code/3, 2)`.
The halved capacities are 2048, 1024 or 512.
The halved products are `0x09`, `0x20` and `0x2c`.
Product `0x1d` queues at 2048, 1024 or 512 entries by rate
band 0, 1 or 2.

A timer queue timer drives the flush dispatch.
The first timer delay is 30 ms.
The timer period is 20 ms.
The timer callback skips a run when at most 10 ms elapsed
since the previous run.
The flush calls the queue drain at entry.
The drain runs only when the startup countdown is zero.
The startup countdown seeds per product at open:
product `0x07` seeds 10, products `0x09`, `0x20` and `0x2c`
seed 0, and every other Hm product seeds 14.

The single-bit writer sends one loopback flag (field `0x0c`)
per output.
The send is synchronous, not queued.
The EP0 form is register `0x16`, no data, wValue the flag as
0 or 1, wIndex `0x100` plus the output index low byte.
In the reference host the writer renumbers the index while
the renumbering gate is set, as for the queued cell law.
An index at or above `0x80` is suppressed on products `0x1e`,
`0x21`, `0x27` and `0x29`; product `0x22` suppresses indexes
above `0x18` and product `0x23` indexes above `0x28`.
A suppressed send reports success and transmits nothing.

## 7. Clock sources

The Windows MADIface Settings applet 1.041 carries a five-entry clock popup for this product.
The popup order is Input 1, Input 2, Input 3, Input 4 and Internal.
Clock wires 1 to 4 select Input 1 to Input 4 in the applet cursor law.
The remaining seen clock wires display as Internal.
The profile lists Internal, Input 1, Input 2, Input 3 and Input 4.
The applet setter writes SyncRef 1 to 4 for Input 1 to Input 4.
The applet setter writes SyncRef 0 for Internal.
SyncRef 0 is the canonical Internal wire for this product.
EP0 register `0x10` carries SyncRef packed identity in bits 0-2 (values 0-5 identity, 6-7
pack as 6, any other value packs as 0). TotalControl sends the clock
field field-scoped under mask `0x0007`; bit 3 belongs to the rate
field (bits 3-6) in this driver.


## 8. Transport facts

| Fact | Value |
|---|---|
| Simple init | one EP0 write `0x10`, `wValue 0x0800` / `wIndex 0x0800` |
| Mute protection | no `0x13`/`0x14` writes for this group |
| Alt setting | rate band: 1 = 1x, 2 = 2x, 3 = 4x |
| Audio pipe order | (0, 1), IN/OUT swapped group |
| Host-declared latencies (format 1) | input 10, output 10 |
| USB 2.0 audio endpoints | IF0 alt1 EP `0x81` ISO maxpacket `0x380`, EP `0x02` ISO maxpacket `0x3e8` |
| USB 2.0 word channel | IF1 EP `0x0b` bulk OUT, EP `0x84` bulk IN (512-byte meter fetch) |
| USB 2.0 wire words | capture 32/16/8, playback 34/18/10 at 1x/2x/4x intervals |
| Kernel binding | pitch transport, verbatim queued words, IF0 iso |

The applet status word carries four rate nibbles.
The nibble fields are bits 12..15, 16..19, 20..23 and 24..27.
Nibble values 0 to 11 select 32, 44.1, 48, 50, 64, 88.2, 96,
100, 128, 176.4, 192 and 200 kHz.
The USB 2.0 descriptors above come from the descriptor ROM.
The streaming format is open item 1.

## 9. Startup dump

Products `0x07` and `0x08` receive the stored state as a requested
word dump.
Products `0x09`, `0x20` and `0x2c` receive no startup word dump.

The stored state is requested with the packed word `0x3e0467cd`
(register `0x3e04`, value `0x67cd`).
The receive window after the request is 179 ticks.
One tick is about 15.6 ms.
The receive window is then about 2.8 s.
After the first window the host sends a second-stage word
`0x3e053481` (register `0x3e05`, value `0x3481`).
Every unit of this class takes the second stage.
The remaining stored-state words follow the second-stage word.
The finish word is `0x3e03234a` (register `0x3e03`, value `0x234a`).
On product `0x08`, a heartbeat word (register `0x3e07`, sequence
value incremented per send) and the word `0x3e080010` are sent
during the window.

The Hm stream word carries the address in bits 16..30, the value in
the low 16 bits and a parity bit in bit 31.
The word is valid when its set-bit count is odd.

An address below `0x3b60` is a channel word.
The element is address / `0x26`.
The register is address mod `0x26`.
Input elements below the input count are input words.
The first field below `0x33` whose descriptor register equals the
word register selects the word.
A field with descriptor flag bit 0 set carries no word on product
`0x07`.
The flag-bit-0 fields are fields 4, 5, 6, 13, 14 and 20.
On product `0x08`, such a field carries a word only at elements 0
and 1.
Field `0x0b` carries no word when the new value and the current
value are both above −0.05 or both at or below −65.0.
Output elements from the input count to the input count plus the
output count are output words.
The first field below `0x35` whose descriptor register equals the
word register selects the word.
Output register `0x00` with no matching field is the volume
property (×0.1).
Output register `0x01` with no matching field is the balance
property (×0.01).
No input register selects a second field.

Addresses `0x3b60..0x3cb5` are settings words (elements 400–408).
The settings descriptor register equals address − `0x3b60`; fields
below `0x42` are ordered by field.
Settings field `0x1a` is received as a float.
Wire value 0 becomes 0.0.
Wire value 1 becomes 1.0.
Wire value 2 becomes 1.0.
Wire value -1 becomes 0.0.
Every other wire value stores no scalar value.

Element 409 addresses `0x3cb6..0x3cdb` are the global words.
Register `0x05` of element 409 carries no word.
Word `0x3cb6` carries the version in bits 8..15 of the value.
The low byte of the value is a float value.
A changed version byte selects the descriptor set for the new version.
Word `0x3cb7` carries its low 16 bits verbatim.
The value is a partner-propagation mask.
One bit per affected field and link state selects
whether a parameter value applies to the partner channel.
No send-side word carries this mask.
Word `0x3cb8` is the rolling status word.
Bits 7..15 of the value select a channel index.
An index below the input count selects group 0 with the index unchanged.
An index at or above the input count selects group 2 with the input
count subtracted.
The flags word is `(~value & 0x5e)`, plus `0x100` when value bit 0
is 0 and plus `0x80` when value bit 5 is 0.
Word `0x3cb8` maintains one per-(group, channel) status halfword.
A set bit transforms the read-back value of its field.
Fields `0x10`, `0x34` and `0x36` negate the value.
Fields `0x0f`, `0x15`, `0x16`, `0x24`, `0x25` and
`0x35` add 2.0 to the value.
Word `0x3cb9` carries value >> 14, with value bit 13 set ORing
`0xc000` and clear masking the value to `0x3fff`.
A nonzero byte re-applies the currently selected parameter.
The byte magnitude carries no value.
Word `0x3cba` carries its low byte verbatim; its high byte divided
by 256 is a second value.
Word `0x3cbc` bit changes against the previous `0x3cbc` value map
to keys 12–27.
A changed bit applies the parameter change mapped to its key.
Word `0x3cbd` carries (value & `0xf`) × 2; its bit changes map to
keys 0–4.
A changed bit applies the parameter change mapped to its key.
Word `0x3cbe` carries its high byte divided by 256 and its low
byte ×0.1 as two values.

Elements 410–421 carry two byte-pair arrays.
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

Addresses from `0x4000` to below `0x4000 + 0x1bd8` are output-DSP
words.
The element is (address − `0x4000`) / `0x24`.
The register is (address − `0x4000`) mod `0x24`.
The register selects the output field among fields `0x35..0x54`.
Addresses above `0x6fff` are matrix words.
Matrix bits 20..27 select the source index.
Matrix bits 12..19 select the destination index.
Matrix bit 11 selects the matrix half.
Half 0 is the cell level.
The level is the signed value times 0.1.
Half 1 is the cell pan.
The pan is the signed value times 0.01.
The matrix value is bits 0..10 with bit 10 sign-extended into
bits 11..15.

TotalControl's completion evidence for this class is the version
word `0x3cb6` plus drained-batch stability, with no minimum word
count stated
([`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md),
startup capture).
Elapsed time decides no completion.
Elapsed time only bounds the wait at 150% of the receive window.

Send law:

- The main packed-word scan runs only on products 7 and 8.
  The other Hm products send through the queued cell law (§6)
  and the flush tail.
- One flush sends in the order of
  [`FIREFFACE-UCX-II-PROTOCOL-SPEC.md`](FIREFFACE-UCX-II-PROTOCOL-SPEC.md)
  §9.
- A strip word address is channel × `0x26` + register.
- The word is the address in bits 16..31.
- The payload is the cell value times the descriptor factor,
  rounded half away from zero, in the low 16 bits.
- A dirty cell whose descriptor register is below zero sends no
  word.
- A cell's dirty flag clears only when its send succeeds.
- The matrix block exists only on product 8.
- The matrix level is clamped to -65..6, multiplied by 10 and
  rounded half away from zero.
- The matrix level sits at register `0x26` × (input count +
  destination).
- The matrix pan sits at the level register plus one.
- The pan payload is the pan cell times 100, rounded half away
  from zero.
- The matrix mute sits at the level register plus two.
- The mute payload is 2 while the output pair is linked.
- The mute payload is 1 when the mute cell is above 0.5 and the
  pair is not linked.
- The mute payload is 0 otherwise.
- On product 8 at a version above `0x34` other than the no-dump
  value 1000, flush words shift the address by 15 bits and the
  payload keeps its low 15 bits.
- The settings selector cell holds an output channel index.
- The pair index is the cell with its low bit cleared.
- A negative cell holds no assignment.
- The sent selector is the Main B cell when the Speaker B gate
  cell is above 0.5 and the Main B cell is above -0.5.
- The sent selector is the Main cell otherwise.
- The selector payload is the sent selector times 0.5, rounded
  half away from zero.
- The selector word sends only at version above `0x34`.
- The selector word base is `0x3bf80000`.
- The flush sends no word `0x3cb7` or `0x3cb8`.
- The flush sends the stored cell times the factor.
- The flush applies no status-halfword transform.
- The cell setter stores the queued value verbatim. No write
  path applies the status-halfword transform; the transform is
  read-side only (§9).
- Every fiftieth flush forces the clock word to resend on the
  next flush.

No unit dump has been measured for this class yet.

## 10. Metering

The macOS driver geometry for the Digiface USB is 3 pages of 1024 bytes.
The control interface is 1.
The macOS driver peak-merge window is at page offset `0x200`, 0x22 dwords.
The Windows USB driver version 1.277 has no per-model handler for this product.
Its PID table assigns PID `0x3fa0` the default model `0x00`.
Its INF does not bind PID `0x3fa0`.
This product takes an explicit branch.
Page kind 1 writes 32 sequential values from buffer dwords 0 to 31.
Page kind 2 runs 17 iterations of 2 dwords.
Destination group 4 remaps to 2 in this branch.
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

## 11. Open items

1. USB descriptors and streaming format.
   Deciding evidence is a bus capture at enumeration, or a
   firmware statement of the descriptors.
2. A measured unit dump for products `0x07` and `0x08` is
   outstanding.
3. Optical SMUX behaviour at 2x/4x, main-display rule.
   Deciding evidence is a capture at 96 kHz and 192 kHz
   showing the optical channel mapping.
4. The transport info word in the TotalControl driver.
   The mode nibble and the renumbering gate inputs are stated
   in §6.
   The kernel info structure carries no mode-nibble field yet.
5. FX-send submission pack confirmation for destinations
   `0xc2` and above, the product `0x08` main-flush drain word
   form, the output cue override and force-zero arms, and the
   kind-2 reset pair.
   Deciding evidence is a capture on a queued Hm unit setting an
   input FX send and observing the destination `0xc6` words, and
   a product `0x08` capture of the same change.
