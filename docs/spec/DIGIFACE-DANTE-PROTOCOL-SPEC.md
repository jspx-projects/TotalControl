# Digiface Dante protocol specification

Support status: experimental.

This document defines the Digiface Dante (TotalMix FX product `0x21`)
control protocol.
The Digiface Dante uses the CDF model class.
No kernel driver or hardware backend serves this model yet.
The profile is reachable through the mock simulation only.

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
| Product | TotalMix FX product code `0x21` | The Digiface Dante model identity in TotalMix FX. |
| Capability word | word at model `+0xf68f0` | The class capability word. |
| Cell setter | vtable slot `+0xd8` | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fa1` and `0x3fa2` |
| Host connection | USB |
| Model class | CDF (settings class `Df`) |
| Capability word | `0x400000` |
| Cell setter | vtable slot `+0xd8` |
| Strip flush | vtable slot `+0xa8` |
| Patcher | vtable slot `+0x100` |
| Record arm | no |

The factory allocation zeroes the whole CDF object.
The base constructor zeroes from model `+0xf68f4` with size `0x60c`.
The base constructor does not zero the word at model `+0xf68f0`.
The patcher ORs `0x400000` into that word.
The final capability word is `0x400000`.
Gate A blocks the record-arm flush section.
The gate A term `(word & 0xa020000) == 0` holds for `0x400000`.
Gate B fails: this product receives no synthetic bit 35.
Gate C has no field-15 descriptor entry in the patcher evidence.
The profile sets `record_arm: false`.

No preamps exist on this product.
The gain law has no case for `0x21`.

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
| 0..63 | DA 1..DA 64 | Network |
| 64..127 | MA 1..MA 64 | Network |
| 128..129 (output only) | PH L, PH R | — |

Output and playback pairs, in order:
DA 1/2 .. DA 63/64, MA 1/2 .. MA 63/64,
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
The predicate requires a nonzero slot `+0x58` result.
The predicate requires a set bit in the per-family resolver
type-word cell array.
The predicate requires a non-null cell at the resolved slot.
The channel-count function (128 non-output, 130 output) is a loop
bound only.
It is not the per-channel existence law.

Slot `+0x58` grants input channels below `0x80` in band 0.
Slot `+0x58` grants playback channels below `0x20` in band 1.
Slot `+0x58` grants output channels below `0x10` in band 2.
The phones check grants family 2 channels 128 and 129.
The phones check is hard-coded arithmetic `(channel - 0x80) < 2`.
The phones check is not a table lookup.

## 5. Descriptor patching

The CDF patcher ORs capability bit `0x400000`.
For the Digiface Dante the patcher also writes the count word `0x80` at model `+0x13ff50`.
It writes the queue triple at model `+0xf7b30`/`+0xf7b34`/`+0xf7b38`.
The triple applies only when the version word exceeds `0x24`.
The patcher writes no descriptor registers.
The patcher writes no descriptor triples at the three channel heads
or at the settings head.

The descriptor heads are the shared templates.
The base constructor copies the shared channel template to model
`+0xb8a0`, model `+0xd72c` and model `+0xf5b8`.
Each channel-head copy is `0x1e8c` bytes.
The base constructor copies the shared settings template to model
`+0x11444`.
The settings copy is `0x17b8` bytes.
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

The strip flush at vtable slot `+0xa8` walks block structures and clears
a leaf through the device-object calls.
It does not walk channel descriptors.
It is not a register-list flush of the UCX form.
The flush law for fields, including field 15, is unknown (open item 1).

## 7. Clock sources

The Windows MADIface Settings applet 1.041 carries no clock-source popup for this product.
The applet clock fill skips this product type.
TMFX carries no clock-source list or setter for the CDF class.
The applet Dante dialog carries the network-clock controls instead.
Checkbox `0x61d` is Preferred Leader.
Checkbox `0x646` is Sync To External.
The setter stores Preferred Leader at bit 0 of config field `0x44`.
The setter stores Sync To External at bit 1 of config field `0x44`.
Combo `0x603` is the BNC I/O selector.
The setter stores the combo index into three packed status fields at once.
The readback decodes Mode, Preferred Leader and Sync from the packed status field.
The profile lists Internal only, because no selectable clock source exists for this product.

The Windows MADIface driver 1.041 handles the applet fields as
follows.
The write handler reads config field `0x44` as a whole dword.
Every use of that field is a nonzero test.
A change in config field `0x44` sets the flag that drives the
request `0x10` packing.
For this product type the whole-dword value becomes a boolean in
request `0x10` bit `0x80`.
The packing mask for that request is `0x7b87`.
When config field `0x44` changes and bit 3 of config field `0x3c`
is set, the driver sends EP0 request `0x1b`.
Request `0x1b` carries wValue `((config + 0x3c) & 3) | 8`.
Request `0x1b` carries wIndex `0xf`.
Config fields `0x68`, `0x7c` and `0x80` are never read on the write
path.
Those three fields are dropped on the write path for every type.
On the read path the driver maps device dword 7 to config field
`0x68`.
On the read path the driver maps device dword 0 to config field
`0x7c`.
On the read path the driver maps device dword 1 to config field
`0x80`.
The driver performs no arithmetic recomputation of config fields
`0x7c` or `0x80`.

## 8. Metering

The macOS driver geometry for this product is 6 pages of 1024 bytes.
The control interface is 1.
This product takes the CDF branch with the Digiface Ravenna.
Page kind 2 also writes buffer dwords 0 and 1 to destination offsets `0x1c00` and `0x1c38`.
Page kinds 3 and 4 use peak-style windows of `0x7c` dwords.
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
Presence for this product reads bits from the connection status field.
Input presence tests bit `0x40000` of that field.
Output presence tests bit `0x80000` of that field.

## 9. Open items

1. Strip-flush law at slot `+0xa8`, including field 15.
2. FX-inclusive direction of the alternative meter groups.
