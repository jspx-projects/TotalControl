# MADIface Pro protocol specification

Support status: experimental.

This document defines the MADIface Pro (TotalMix FX product `0x1d`,
USB product `0x3fc3`) control protocol.
The MADIface Pro shares the CUCBF model class with the UC,
Babyface-classic and Babyface Pro.
[`BABYFACE-PRO-PROTOCOL-SPEC.md`](BABYFACE-PRO-PROTOCOL-SPEC.md)
applies to the MADIface Pro unless this document states a difference.
This document is the complete list of differences.

## Contents

- [1. Terms](#1-terms)
- [2. Device model](#2-device-model)
- [3. Channel model](#3-channel-model)
- [4. Preamps](#4-preamps)
- [5. Capability-mask law](#5-capability-mask-law)
- [6. Mixer writes](#6-mixer-writes)
- [7. Clock sources](#7-clock-sources)
- [8. Metering](#8-metering)
- [9. Open items](#9-open-items)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Product | TotalMix FX product code `0x1d` | The MADIface Pro model identity in TotalMix FX. |
| Version word | word at model `+0xf68ec` | The DSP version reported by the unit. |
| Capability word | word at model `+0xf68f0` | The class capability word. |
| Cell setter | vtable slot `+0xd8` | The per-cell level write law. |

## 2. Device model

| Property | Value |
|---|---|
| USB product ID | `0x3fc3` |
| Host connection | USB |
| Model class | CUCBF, shared with UC, Babyface-classic and Babyface Pro (settings class `UcBf`) |
| Capability word | previous value OR `0x8000040` |
| Count word | model `+0xf8890` = `0x44` (68) |
| Record arm | no |

Record arm is no.
Gate A passes: the ORed bits clear gate A.
Gate B fails: product `0x1d` receives no synthetic bit 35.
Gate C fails: the CUCBF flush has no field-15 register entry.
The profile sets `record_arm: false`.

The cell setter delegates to the queued setter for this product only.
The queued slot table is at model `+0x100894`.
The plain stride-20 cache setter of the sibling products does not apply.

## 3. Channel model

Channel counts per family fall with the rate band.

| Family | 1x | 2x | 4x |
|---|---|---|---|
| Input | 68 | 36 | 18 |
| Playback | 68 | 36 | 20 |
| Output | 68 | 36 | 20 |

The profile carries the 1x counts (68/68/68, 34 output pairs,
34 playback pairs).

Factory names: channels 0..3 use the Babyface Pro tables.
Channels 4..67 are generated.

| Index | Name | Type |
|---|---|---|
| 0..1 (input) | AN 1, AN 2 | Mic |
| 2..3 (input) | Instr. 3, Instr. 4 | Instrument |
| 4..67 | M1-1..M1-64 at 1x | Madi |

Output channels 0..3 are AN 1, AN 2, PH 3, PH 4.
Output channels 4..67 take the same generated names.
With the MADI-naming option off, channels 4..67 are bare numbers
(index channel − 3 in display mode).
The bank index divides by 64, 32 or 16 at 1x, 2x and 4x.

## 4. Preamps

| Input | Gain range | Step | Phantom | Instrument |
|---|---|---|---|---|
| 0..1 (AN 1/2) | 0..65 dB | 1 dB | yes | no |
| 2..3 (Instr. 3/4) | 0..9 dB | 0.5 dB | no | yes |

The gain law case is shared with the Babyface Pro (`0x1b`/`0x1d`/`0x2b`).
Inputs 4..67 have no preamp rows.
The profile reuses the Babyface Pro preamp rows.


The output strip builder gates the reference-level combo.
The combo is visible when mask bits 16, 17 or 20 are set.
The output mask on this product is `0xc0100`.
That mask carries bits 8, 18 and 19 only.
No output on this product shows a reference-level combo.

## 5. Capability-mask law

The Babyface Pro mask table of
[`BABYFACE-PRO-PROTOCOL-SPEC.md`](BABYFACE-PRO-PROTOCOL-SPEC.md) §5
applies with these values at version 1000:

| Family | Channels | Mask |
|---|---|---|
| Input | 0..1 | `0x20001a8` |
| Input | 2..3 | `0x1400190` |
| Input | >= 4 | `0x180` |
| Playback | all | `0x80` |
| Output | all | `0xc0100` |

The version branches of the Babyface Pro inputs do not apply.
The channel 0..1 branch ignores the version for this product.
The channel 2..3 high-version form requires the Babyface Pro product.
The CUCBF class has no EQ and no Dynamics section.
The profile carries no EQ and no Dynamics operations.

## 6. Mixer writes

The typed flush opcodes of the Babyface Pro specification §6 apply
for channels 0..3.
The settings loop covers fields `0x2c..0x40` with the same field-`0x2d`
remap.
The patcher applies the shared settings block (21 entries) and one
input entry (field `0x05`, register `0xffff`, factor 10.0).
No input-head, output-head or DSP-loop block exists in this class.
No register increments apply to this product.
The per-cell write law is the queued setter of §2, not the plain
cache setter.

## 7. Clock sources

The macOS Settings status table for USB product `0x3fc3` lists six sources in status-index order.
The entries are Internal, Word Clock, AES In, Optical In, Coaxial In and MADI 3 In.
The Windows MADIface Settings applet 1.041 carries a two-entry clock popup for this product.
The popup order is Optical and Internal.
Clock wire 3 selects Optical in the applet cursor law.
The remaining seen clock wires display as Internal.
The profile lists Internal and Optical.

The customer-facing name option is `SeparateMadiPorts`.
That option defaults to 0 on a fresh preferences file.
With the option off, channels 4 and above use bare numbers.
With the option on, names are bank-indexed.
The storage key is `SeparateMadiPorts` in section `Preferences`.
The applet setter writes SyncRef 3 for Optical.
The applet setter writes SyncRef 0 for Internal.
SyncRef 0 is the canonical Internal wire for this product.

The Windows MADIface driver 1.041 write handler reads config
field `0x3c` and config field `0x44`.
The driver writes config field `0x3c` to the registry value
"Sync Ref".
The driver writes config field `0x44` to the registry value
"Div Wclk".
Config field `0x44` is read as a whole dword.
Every use of config field `0x44` is a nonzero test.
Config fields `0x68`, `0x7c` and `0x80` are never read on the
write path.
Those three fields are dropped on the write path.
For this product type config field `0x44` becomes a boolean.
That boolean is the wValue of EP0 request `0x18`.
Request `0x18` carries wIndex 1.
Config field `0x44` contributes nothing to EP0 request `0x10`.

## 8. Metering

The macOS driver geometry for this product is 15 pages of 1024 bytes.
The control interface is 1.
The macOS driver peak-merge window covers every third page from page 0 offset, 0x46 dwords.
This product takes the shared window branch with the MADIface USB.
Page kinds 1 to 4 use destination index windows of `0x40` dwords.
Page kinds 5 and 6 use destination index windows of `0x80` dwords.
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

1. FX-inclusive direction of the alternative meter groups.
2. Windows driver model code and handler bodies for this product.
3. Queued-setter queue-drain caller and cadence.
