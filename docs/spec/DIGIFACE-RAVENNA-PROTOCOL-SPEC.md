# Digiface Ravenna protocol specification

Support status: experimental.

This document defines the Digiface Ravenna (product `0x27`)
control protocol.
The Digiface Ravenna uses the Df model class.
The userspace packed backend serves this model over the hwdep
transport through the queued cell law of §6.
The kernel driver binds the USB 2.0 personality and the USB 3.0
personality at alternate 2 on the pitch transport with verbatim
queued words.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Capability masks](#4-capability-masks)
- [5. Descriptor patching](#5-descriptor-patching)
- [6. Flush law](#6-flush-law)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Open items](#9-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | Product code `0x27` | The Digiface Ravenna model identity. |
| Capability word | word | The class capability word. |
| Cell setter | Per-cell level write. | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3f8a` and `0x3f8b` |
| Host connection | USB |
| Model class | Df |
| Capability word | `0x400000` |
| Cell setter | Per-cell level write law. |
| Strip flush | Law in §6. |
| Record arm | no |

The capability word is not zeroed by the factory allocation.
`0x400000` is set in the capability word for this class.
The final capability word is `0x400000`.
Gate A blocks the record-arm flush section.
The gate A term `(word & 0xa020000) == 0` holds for `0x400000`.
Gate B fails: this product receives no synthetic bit 35.
Gate C has no field-15 descriptor entry in the descriptor tables.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x27`.

### USB transport

| Property | USB 2.0 personality | USB 3.0 personality |
|---|---|---|
| USB product ID | `0x3f8a` | `0x3f8b` |
| Audio interface | 0, alternate 1 at every band | 0, alternate 2 at every band |
| Capture endpoint | EP `0x81`, isochronous | EP `0x81`, isochronous, 8192 bytes per interval |
| Playback endpoint | EP `0x02`, isochronous | EP `0x02`, isochronous, 8192 bytes per interval |
| Packets per transfer | 128, variable lengths (MADI pitch transport) | 128, variable lengths (MADI pitch transport) |
| Capture words per frame | 64 (1x), 32 (2x), 16 (4x) | 128 (1x), 64 (2x), 32 (4x) |
| Playback words per frame | 64 (1x), 32 (2x), 16 (4x) | 64 (1x), 32 (2x), 16 (4x) |
| Word channel | EP `0x05` OUT, interface 1, bulk | EP `0x05` OUT, interface 1, bulk |
| Meter endpoint | EP `0x84` IN, interface 1, bulk, 512 bytes per fetch | EP `0x84` IN, interface 1, bulk, 1024 bytes per fetch |
| MIDI pair | EP `0x07` OUT, EP `0x86` IN, interface 3, one port | EP `0x07` OUT, EP `0x86` IN, interface 3, one port |

Alternate 1 of the USB 3.0 personality carries the capture
endpoint as bulk in the descriptor ROM.
Alternate 2 carries both audio endpoints as isochronous.
Hardware stream-open confirmation is pending for both
personalities.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 128 | 128 | 128 |
| Playback | 128 | 96 | 80 |
| Output | 130 | 130 | 130 |

The profile carries the 1x counts (128 inputs, 65 output pairs,
64 playback pairs).
The two extra outputs over inputs are the phones pair.

Every factory name is generated. No name table exists.

| Index | Name | Type |
|---|---|---|
| 0..127 | RA 1..RA 128 | Network |
| 128..129 (output only) | PH L, PH R | — |

Output and playback pairs, in order:
RA 1/2 .. RA 127/128,
PH L/R (output only).

Stereo names join the two channel names with `/`.

## 4. Capability masks

| Family | Channels | Mask |
|---|---|---|
| Input | all | 0 |
| Playback | all | 0 |
| Output | 0..127 | `0x80000` (bit 19 only) |
| Output | >= 128 (phones pair) | 0 |

Bit 19 is the Loopback field bit.
The profile grants Volume, Mute, Name and Loopback on all outputs,
including the phones pair.
The cell probe passes fields from 3 upward unconditionally.

Mask 0 on input and playback families affects only the field-4
display-range default.
Field 4 with mask 0 falls through to the display-range default 2.0.
Mask 0 does not suppress the field.
Channel presence is decided by the visibility predicate.
The predicate requires a nonzero resolver result.
The predicate requires a set bit in the per-family resolver
type-word cell array.
The predicate requires a non-null cell at the resolved slot.
The channel-count function (128 non-output, 130 output) is a loop
bound only.
It is not the per-channel existence law.

Slot `+0x58` is the Df channel-existence slot.
For this product the slot reads network flags through the device
object.
Those network flags narrow the non-phones bands.
Those network flags do not affect the phones branch.
The phones check grants family 2 channels 128 and 129.
The phones check is hard-coded arithmetic `(channel - 0x80) < 2`.
The phones check runs before the band branches.
The phones check is not a table lookup.

## 5. Descriptor patching

Capability bit `0x400000` is set for this class.
The count word `0x80` is also defined.
The queue triple is also defined.
The triple applies unconditionally.
This class defines no descriptor registers.
No descriptor triples are defined at the three channel heads
or at the settings head.

The descriptor heads are the shared templates.
Each channel-head template is `0x1e8c` bytes.
The settings template is `0x17b8` bytes.
The channel template has 85 entries of stride `0x5c`.
The settings template has 66 entries of stride `0x5c`.
The wire code at entry `+0x50` is -1 for every entry of both
templates.
The scale at entry `+0x54` is 1.0 for every entry except three.
Channel entry 51 (`Reserved1`) carries scale 0.0.
Settings entry 17 (`MainChannel`) carries scale 2.0.
Settings entry 18 (`MainBChannel`) carries scale 2.0.
No output-DSP block evidence exists for this class.

## 6. Flush law

This class reports no stored state at connect.
No startup word dump is requested or received for this class.

Descriptor strip fields are stored and dirty-marked.
The flush sends no strip words for this class.
The flush law is the Df law of
[`DIGIFACE-DANTE-PROTOCOL-SPEC.md`](DIGIFACE-DANTE-PROTOCOL-SPEC.md) §6:
queued matrix cells, the single-bit loopback tail, and the
one-shot send.

## 7. Clock sources

The Windows MADIface Settings applet 1.041 carries no clock-source popup for this product.
The applet clock fill skips this product type.
No clock-source list or setter exists for this class.
The applet Ravenna dialog carries no Preferred Leader control.
The applet Ravenna dialog carries no Sync control.
Combo `0x603` selects between MADI and Ravenna.
The setter stores the combo index at config field `0x68` only.
The profile lists Internal only, because no selectable clock source exists for this product.

The Windows MADIface driver 1.041 handles the applet fields as
follows.
The write handler never reads config field `0x68`.
No context slot is populated from config field `0x68`.
Config field `0x68` is dropped on the write path for this product.
The driver sends no device write derived from config field `0x68`.
The write handler reads config field `0x44` as a whole dword.
For this product type the whole-dword value becomes a boolean in
request `0x10` bit `0x80`.
The packing mask for that request is `0x7b87`.
On the read path the driver populates config field `0x68` from
device dword 7.
Ravenna master-clock selection outside the applet is open item 1.

## 8. Metering

The macOS driver geometry for this product is 6 pages of 1024 bytes.
The Windows driver fetch length is 512 bytes for the USB 2.0 personality (marker dword at byte offset `0x120`) and 1024 bytes for the USB 3.0 personality (marker dword at byte offset 800).
The kernel fetches the personality length.
The control interface is 1.
This product takes the Df branch with the Digiface Dante.
Page kind 2 also writes buffer dwords 0 and 1 to destination offsets `0x1c00` and `0x1c38`.
Page kinds 3 and 4 use peak-style windows of `0x7c` dwords.
A product field shifts source indices in the page-kind 3 peak pass.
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
Presence for this product is arithmetic from two connection flags.
Flag bit 1 is the alternate meter geometry selection.
Flag bit 0 is set when status bit `0x100000` is clear and the primary geometry is selected.

## 9. Open items

1. Ravenna master-clock selection path outside the applet.
