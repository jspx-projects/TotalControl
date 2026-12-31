# Fireface USB settings protocol specification

The device settings law for the Fireface USB units that carry a
settings dialog: enumeration, the settings buffer, the settings
store, the load and save transfers, and the register sends. Verified
in the scratch decode record for this specification. Per-device
profile facts stay in
[TOTALCONTROL-DEVICE-PROFILE-SPEC.md](TOTALCONTROL-DEVICE-PROFILE-SPEC.md).

## Terms

| Term | Definition |
|---|---|
| Settings dialog | The user-visible device settings property sheet. |
| Internal type | The device-type number the settings path uses. Separate namespace from USB product IDs and from TotalControl profile products. |
| Settings buffer | The `0xe0`-byte buffer of the load and save transfers. |
| Settings store | The persisted settings copy the load and save transfers read and write. |
| SyncRef | The clock-source enum dword at settings-buffer `+0x44`, store `+0x134`. |
| Register send | One vendor control write: register byte, `wValue`, `wIndex`. |

## 1. Enumeration

Device paths match 15 fixed prefixes. A path matches when it starts
with a prefix and ends with `ffusbmidi1`, except prefixes 10 and 11,
which carry no trailing `#`. At most four devices are kept. The match
index selects the internal type:

| Index | Prefix (VID:PID) | Internal type |
|---|---|---|
| 0, 1 | `0424:3fc5`, `2a39:3fc5` | 0 (UC) |
| 2, 3 | `0424:3fc7`, `2a39:3fc7` | 1 (Babyface classic) |
| 4, 5 | `0424:3fc8`, `2a39:3fc8` | 2 (UFX) |
| 6, 7 | `0424:3fc9`, `2a39:3fc9` | 3 (UCX) |
| 8, 9 | `0424:3fcd`, `2a39:3fcd` | 8 (Fireface 802; Fireface 802 FS when the register `0x1c` high word of §7 is at least 200) |
| 10 | `2a39:3fce` | 10 (UC, second board) |
| 11 | `2a39:3fc0` | 13 (Babyface Pro) |
| 12 | `2a39:3f82#` | 32 (UCX II) |
| 13 | `2a39:3f81#` | 33 (UC II) |
| 14 | `2a39:3f87#` | 43 (Babyface Pro II; TotalControl Babyface Pro FX) |

Internal types 0, 1, 2, 3, 8, 10, 13, 32, 33 and 43 are the supported
set. The UFX II, UFX III, UFX+ and the MADIface and Digiface families
have no internal type in this settings path. Internal type 9 has no
enumeration index, dialog template or product name in this
specification.

Dialog templates by internal type: `0x30` for types 0 and 10, `0x32`
for types 1, 13 and 43, `0x2f` for types 2 and 8, `0x37` for type 8
FS, `0x2e` for type 3, `0x35` for type 32, `0x36` for type 33. Types 0
and 10 also carry the Gain page (`0x31`) and the LTC page (`0x33`).

## 2. Settings buffer and store

The save transfer reads the input fields below. Change detection
compares each field against the store and sets one send flag per
group: the `0x10` group (OutputFormat, OpticalOut, DivWclk, SyncRef,
ADC Gain, InputSource, WckTerm), the `0x17` group (PhonesGain,
DACGain, ADC Gain, WckTerm, WckOut, Mic0/1 Power, Pad0/1), and the
DDS group (the four DDS frequencies). A samplerate change, or
WdmDevices with bit 15 set, runs the samplerate law when no stream
is busy.

| Input offset | Field | Store offset | Persisted name |
|---|---|---|---|
| `+0x1c` | Samplerate, Hz | `+0x20` (Frequency) | Frequency |
| `+0x20..+0x2c` | DDS frequencies 0–3 | `+0x24..+0x30` | DDS frequency 0–3 |
| `+0x38` | ASIO latency enum | `+0xc`; samples at `+0x10` | ASIO Latency |
| `+0x3c` | Input Source | `+300` | Input Source |
| `+0x40` | Output Format (SPDIF professional) | `+0x130` | Output Format |
| `+0x44` | SyncRef | `+0x134` | Sync Ref |
| `+0x48` | Optical Out | `+0x138` | Optical Out |
| `+0x4c` | ADC Gain reference enum; on types 2, 3, 8, 32 and 33 the EQ+D for Record field, inverted; on type 43 the EQ for Record field, inverted | `+0x13c` | ADC Gain |
| `+0x50` (word) | DAC Gain reference enum | `+0x140` | DAC Gain |
| `+0x52` (byte) | Word-clock termination | `+0x142` | WckTerm |
| `+0x53` (byte) | Word-clock output | `+0x143` | WckOut |
| `+0x54` | Phones Gain reference enum | `+0x144` | Phones Gain |
| `+0x58`, `+0x5c` | Mic 0/1 power; on type 8 FS Optical 1 out, Optical 2 out | `+0x148`, `+0x14c` | Mic 0/1 Power |
| `+0x98`, `+0x9c` | Pad 0/1; on type 8 FS `+0x9c` is the word-clock termination | `+0x188`, `+0x18c` | Pad 0/1 |
| `+0xac` | Div Wclk | `+0x1a0` | Div Wclk |
| `+0xd4` | TMS | `+0x23c` | TMS |
| `+0xd8` | NoRegistryWrite | `+0x240` | NoRegistryWrite |
| `+0xdc` | WdmDevices (bit 15 = change now) | `+0x244` | WdmDevices |

The remaining store fields and persisted names: `+0xc` ASIO Latency,
`+0x150..+0x154` Mic 2/3 Power, `+0x158..+0x164` Mic 0–3 Gain,
`+0x168..+0x174` Mic 0–3 Pad, `+0x178`/`+0x17c` Instr 0/1,
`+0x180`/`+0x184` Instr Gain 0/1, `+0x190`/`+0x194` Link 0/1,
`+0x1a4`, `+0x1a8`, `+0x1ac`, `+0x1b0` (applied-word mirror), `+0x1c`
mmcss.

Conditional copies on save: the ADC Gain and Input Source copies run
only for internal types 2, 8, 3, 32, 33 and 43 (ADC Gain also copies
unconditionally); Mic power and Pad copies run only for type 8; the
DAC Gain copy is skipped for types 1 and 13. After the copies the
store persists under the names in the table. Persistence writes
NoRegistryWrite first; while store `+0x240` is nonzero, no other
field is written. The load transfer returns TMS and
NoRegistryWrite at output dwords `0x35` and `0x36`.

The load transfer fills the `0xe0` output buffer: dword 0 = internal
type, dword 1 = `0x1000000`, dword 3 = present flag, dword 6 = device
index, dword 7 = rate family (store `+0x20`), dwords 8–11 = DDS
frequencies, dword 12 = latency enum for the current rate, dword 13
= rate multiplier (store `+0x34`), then the store fields in the order
`+0xc`, `+300`, `+0x130`, `+0x134`, `+0x138`, `+0x13c`, `+0x140`
(word) with bytes `+0x52`/`+0x53`, `+0x144`, `+0x148`, `+0x158`,
`+0x168`, `+0x14c`, `+0x15c`, `+0x16c`, `+0x150`, `+0x160`, `+0x170`,
`+0x188`, `+0x18c`, `+400`, `+0x194`, `+0x180`, `+0x184`, `+0x178`,
`+0x17c`, `+0x1a0`, `+0x1c`, `+0x1b0`, `+0x1a4`, `+0x1a8`, `+0x1ac`,
device `+0x81e8`, device `+0x81ec`. Dword 32 is the stream-busy flag:
any of the eight streams busy sets it. The status dwords at output
`+0xa8` fill per type group (type 1 and type 8 always; type 13 when
its selector argument is nonzero). Output `+0xc0` fills from a
register `0x11` read (4 bytes; accepted only when the returned count
is greater than 3).

The mmcss flag lives in store `+0x1c` and reaches the load output at
dword `0x2c`. A 4-byte input-only transfer sets it: the receiver
stores the input dword at store `+0x1c` and returns no output; no
register send follows. The settings dialog sends the flag, read from
its checkbox, to every enumerated device, so the value is one
machine-wide setting carried per device.

## 3. Settings dialog controls

Combo lists are filled per internal type:

| Control | Contents |
|---|---|
| `0x628` | Samplerate: 32000, 44100, 48000, 64000, 88200, 96000, 128000, 176400, 192000 Hz |
| `0x600` | Buffer size in samples: 1x table [2048, 1024, 512, 256, 128, 96, 64, 48], 2x [4096, 2048, 1024, 512, 256, 192, 128, 96], 4x [8192, 4096, 2048, 1024, 512, 384, 256, 192], chosen by rate band |
| `0x62a` | Rate variation: +4%, +0.1%, 0%, −0.1%, −4% (index 2 = exact) |
| `0x61e` | WDM device count: 16 entries for types 2 and 8, 11 for type 32, 10 for types 0, 3, 10 and 33, 7 for types 1, 13 and 43 |
| `0x620` | Clock source (§5) |
| `0x61f` | Optical out: types 2 and 8 (non-FS) [AES/SPDIF, ADAT]; all other types [SPDIF, ADAT]; type 8 FS [AES, ADAT, SPDIF]; control `0x61a` on type 8 FS [SPDIF, ADAT] |
| `0x617` | SPDIF format: [Consumer, Professional] |
| `0x606` | Input source: type 8 [XLR, Optical 2], otherwise [AES, ADAT2] |

Dialog template `0x32` (types 1, 13 and 43) carries neither the
SPDIF-format control `0x617` nor a single-speed control; its control
`0x615` is EQ for Record. Checkbox control `0x619` (word-clock
termination / single-speed area)
is shown for type 10 and hidden for type 0. The `0x619` checkbox also
stands in templates `0x2e` (type 3), `0x35` (type 32), `0x36` (type
33) and `0x37` (type 8 FS). Control `0x636` is shown
only for types 32 and 33. Checkbox `0x614` (TMS) is present in all
seven main pages and absent from the Gain, LTC, password and About
pages; reading it writes the TMS field. NoRegistryWrite has no
control; the About-page lock toggle sets it for every device.
Checkbox control `0x616` (EQ+D for Record) stands in templates `0x2e`,
`0x2f`, `0x35`, `0x36` and `0x37` (types 3, 2 and 8, 32, 33 and type 8
FS). Its checked state writes the buffer field at `+0x4c` inverted:
checked writes 0, unchecked writes 1; the populate path reads the
field back inverted. On type 43 control `0x615` writes the same
field inverted.

On type 8 FS (template `0x37`) the Optical 1 combo `0x61a` index
0→1, 1→0 writes the buffer field at `+0x58`, and the Optical 2 combo
`0x61f` writes both the Optical Out field and the buffer field at
`+0x5c` with the same index mapping (0→1, 1→0, 2→2). The termination
checkbox `0x619` on type 8 FS writes the buffer field at `+0x9c`. The
buffer field at `+0x98` round-trips between the settings struct and
the store on type 8 and has no dialog control.

Enum writes: optical out combo index 0→1, 1→0, 2→2 into the Optical
Out field; SPDIF format combo index 0→0, 1→1 into Output Format;
input source combo index 0→0, 1→1 into Input Source; clock combo
index per §5 into SyncRef; samplerate combo index through the §4
table into the samplerate field; WDM device count plus `0x8000` when
the user confirms the change-now prompt. Reference combos on the
Gain page (types 0 and 10 only): line-in, line-out and phones combos
each list [Lo Gain, +4 dBu, −10 dBV]; combo index 0/1/2 writes enum
0/1/2 to ADC Gain, DAC Gain and Phones Gain respectively.

## 4. Samplerate and DDS law

The samplerate combo index maps to Hz: 0→32000, 1→44100 (default),
2→48000, 3→64000, 4→88200, 5→96000, 6→128000, 7→176400, 8→192000.

The samplerate send snaps any Hz value to the canonical rates 32000,
44100, 48000, 50000, 64000, 88200, 96000, 100000, 128000, 176400,
192000, 200000 and sets the rate-family bits `0x00`/`0x10`/`0x20`/
`0x30` (bits 4–5 of register `0x10`). It sends register `0x10` with
`wIndex 0x30`. A cross-family change (1x↔2x↔4x) restarts the stream
with a per-type parameter (5 for types 1, 2, 3, 8, 13, 32, 33 and 43;
3 for type 9) and recomputes the ASIO latency samples.

The DDS send writes register `0x1b` four times, once per DDS
frequency `f` in store `+0x24`, `+0x28`, `+0x2c`, `+0x30`, with
divider `0x5f5e10000000 / f` (104857600000000 / f): `wValue` carries
bits 16–31 of the divider, and `wIndex` carries bits 8–15 of the
divider with the channel index 0–3 in its low byte. The divider's
low byte does not reach the unit. Each DDS frequency
derives from the combo Hz, the rate-variation combo and the
fine-tune slider, clamped per rate family.

## 5. Clock-source law

Clock lists (control `0x620`) and combo→SyncRef writes:

| Internal types | Popup list | Combo→SyncRef |
|---|---|---|
| 0, 10 | SPDIF coax., Optical In, Word, LTC, Internal | 0→1, 1→2, 2→3, 3→4, 4→8 |
| 3 | SPDIF coax., Optical In, Word, Internal | 0→1, 1→2, 2→3, 3→8 |
| 2, 8 | Word, AES, ADAT1, ADAT2, Internal | 0→1, 1→2, 2→3, 3→4, 4→8 |
| 33 | Internal, Word, SPDIF coax., Optical In | 0→0, 1→1, 2→2, 3→3 |
| 32 | Internal, Word, SPDIF coax., AES, Optical In | 0→0, 1→1, 2→2, 3→3, 4→4 |
| 1, 13 | Optical In, Internal | 0→2, 1→8 |
| 43 | Optical In, Internal | 0→4, 1→0 |

Reverse SyncRef→combo: type 43: 0→1, 4→0, 8→1; types 1 and 13: 2→0,
8→1; type 33: 0, 7, 8→0, 1→1, 2→2, 3→3; type 32: 0, 7, 8→0, 1→1,
2→2, 3→3, 4→4; default: 1→0, 2→1, 3→2, 4→3, 8→4 (type 3: 4 or 8→3).

The clock send writes register `0x10`. From the save transfer the
rate argument is 0, so the rate-family bits and the extra mask are 0
and `wIndex` is `0x5cf`, plus `0x200` for types 2 and 8. `wValue`
bits:

| Bit | Source |
|---|---|
| bits 0–3 | SyncRef: 0→0, 1→2, 2→4, 3→6, 4→8, 5→10, 6→12, 7→12, 8→1 (type 10 with firmware word store `+0x128` below `0x85` still sends 1 and skips the type-2/8 extra block) |
| bit 6 (`0x40`) | Div Wclk (store `+0x1a0`) nonzero; on types 1, 13 and 43 the same store field carries EQ for Record inverted (bit set = EQ for Record off), and the applet checkbox there is EQ for Record |
| bit 7 (`0x80`) | Output Format (store `+0x130`) nonzero |
| bit 8 (`0x100`) | ADC Gain (store `+0x13c`) nonzero; on types 2 and 8, and on types 32, 33 and 43; on type 3 the field bit 3 is cleared first and bit 8 takes the ADC term. On types 2, 3, 8, 32 and 33 that field is the EQ+D for Record checkbox field (§3), written inverted, so bit 8 stands set when the checkbox is unchecked; on type 43 the same field is the EQ for Record field, also inverted |
| bit 9 (`0x200`) | Input Source nonzero; types 2 and 8 only |
| bit 10 (`0x400`) | Optical Out (store `+0x138`) equals 1; on type 8 FS the Optical 2 selection AES carries field value 1, ADAT carries 0 and SPDIF carries 2, so bit 10 stands for AES only there |
| bit 3 (`0x08`) | Word-clock termination (store `+0x142`) nonzero; type 3 only, and type 10 with firmware `0x128` at least `0x85` sets bit 0 instead |

Combined per-name field values (bits 0–3): type 0/10: SPDIF 2,
Optical 4, Word 6, LTC 8, Internal 1. Type 3: SPDIF 2, Optical 4,
Word 6, Internal 8 (field value 1). Types 2/8: Word 2, AES 4, ADAT1
6, ADAT2 8, Internal 1. Type 33: Internal 0, Word 2, SPDIF 4,
Optical 6. Type 32: Internal 0, Word 2, SPDIF 4, AES 6, Optical 8.
Types 1/13: Optical 4, Internal 1. Type 43: Optical 8, Internal 0.

After the send, the applied-word mirror at store `+0x1b0` clears its
low word by the mask, then ORs in `wValue`.

## 6. Register `0x17` law

The settings send writes register `0x17`. Bits: 0–1 phantom, 2–3 pad,
4–5 instrument, 6–7 line-out reference, 8–9 line-in reference, 10–11
phones reference, 12–13 Link 0/1 active low. On types 32 and 33,
bit 0 is the word-clock termination instead of microphone power, and
bit 1 is the word-clock output (store `+0x143`) instead of
microphone power. The `wIndex` masks:
`0xf03f` for switches and references together, `0x0fc0` for
references only, `0xfc3` for types 32 and 33 (references), `0x3f` for
types 2, 8, 32 and 33 in switch mode, with type 8 adding `|0xf`.
Types 1 and 13 send no reference bits. On type 8 FS bit 0 is the
Optical 1 selection (store `+0x148` nonzero = SPDIF), bit 1 is the
Optical 2 selection (store `+0x14c` nonzero = AES or SPDIF), and bit 2
is the word-clock termination (store `+0x18c` nonzero). The
references-mode mask on type 8 is `0xfcf`, so bits 0–3 are sent
together with the references.

Reference enum→code mapping in the same send: line-in 0→0, 1→3,
2→1 (shifted to bits 8–9); line-out 0→2, 1→3, 2→1 (bits 6–7);
phones 0→2, 1→3, 2→1 (bits 10–11). Combo enum 0 is Lo Gain, 1 is
+4 dBu, 2 is −10 dBV.

Type 13 follow-up: after the `0x17` send, type 13 sends register
`0x21` with `wValue` bit 1 when store `+0x17c` (instrument 1) equals
2 and bit 0 when store `+0x188` (Pad 0) equals 2.

Helper reads: register `0x1c` returns a word; registers `0x1e` and
`0x1f` return one dword each, concatenated; register `0x11` returns
the load status dword above. Consumers: register `0x1c` fills load
output `+8` (the About-page hardware revision, the minimum across
devices) and the store firmware word at `+0x128`, which is not
persisted. Registers `0x1e` and `0x1f` fill load output `+0x10` and
`+0x14` and never enter the store. No consumer of those two dwords
exists in the settings driver, the settings dialog or the mixer
application. The two dwords are read at startup and used no further.

## 7. Status display

The load transfer polls on a 500 ms timer and the LTC page (types 0
and 10) polls its own transfer on a 100 ms timer. The LTC transfer
(ioctl `0x226044`, gated to types 0 and 10) reads a 256-byte packet
through the endpoint-index `0x8a` bulk submitter. The packet is
re-read until the low 6 bits of its 32 dwords at offset `0x80` are
unchanged between two reads, at most 10 retries; dword 1 of the
output counts the retries. The 32-byte output layout is: dword 0
transfer status, dword 1 retry count, bytes 8–11
frames/seconds/minutes/hours BCD, the flags word at byte 12 (bit 3
valid, bit 9 drop-frame, bits 10–11 fps code: 0 = 24, `0x400` = 25,
default 30, `0x800` = 29.97; bit 0 mirrors bit 3), and bytes 24–31
the accumulated bit 6 of the 32 packet dwords at offset `0x80`.
Display only; no LTC setting is written.

Two further status fields ride the load output. The error counter
static formats load output `+0xd0` and `+0xcc` as
`Errors: %d/%d`, in that order; the two dwords copy device counters
`+0x81fc` and `+0x81f8`, both zeroed by the stream-apply helper on
its start leg. The status-frame dispatch (endpoint-index `0x8b`
completions) reads the frame's first dword: a tick frame (byte 3
bit 5) takes the feedback branch and is never counted. Otherwise,
while a stream slot is active and no sample-rate change is in
progress, a frame with byte 3 bit 7 set sets the device-thread
event; the device thread stops the streams and restarts them
through the stream-apply helper, which increments `+0x81fc` once
per restart. A frame with byte 3 bit 7 clear and bit 6 set
increments `+0x81f8` in the dispatch, with no restart. The first
shown number therefore counts device-requested stream restarts
after output-error frames; the second counts output-error notice
frames that caused no restart.

The hardware-revision static formats load output `+8` as a plain
decimal, or `n.a.` when no device answered; with several devices
the minimum word across devices stands. Load output `+8` is the
high word of the register `0x1c` reply (§6): the read helper
keeps reply bits 16–31. The same word gates the Fireface 802 FS
classification (§1): a type 8 unit is an FS unit when the word is
at least 200.

Status word (output `+0xc0`): bits 0–3 lock, bits 4–7 sync, bits
8–10 current clock code (valid `0x200`, `0x400`, `0x600`, `0x800`),
rate nibbles at bits 12–15, 16–19, 20–23, 24–27 and the main rate at
bits 28–31, mapping to [32, 44.1, 48, 50, 64, 88.2, 96, 100, 128,
176.4, 192, 200] kHz. Output `+0xa8` bits 10 and 15 label ADAT1/2
versus SPDIF1/2 on types 2 and 8. The control mapping differs per
type group (default group; types 32, 33 and 43; types 2 and 8).

## 8. TotalControl mapping

TotalControl serves the packed profiles (UFX, Fireface 802, UCX II,
UC II, Babyface Pro FX) through the packed backend. Its clock write
sends register `0x10` with `wValue` = the §5 clock field for the
profile's named source and `wIndex` = `0x000f` (the clock field
only): TotalControl holds no settings store for the other settings
bits, and the `0x17` subset-mask form is the decoded precedent for
field-scoped sends. The `clock_writable` capability is true on
exactly these profiles plus the word-pair and Babyface vendor
profiles. Every other packed profile reports its clock source
without offering a change.

The same field-scoped form writes the remaining settings fields on
these five products. Each send updates one field only, and the
model adopts the value only on a confirmed send; a scene change to
one of these fields sends the same field. Register `0x10` fields:
Optical Out (bit 10, mask `0x0400`, set for SPDIF output), Output
Format (bit 7, mask `0x0080`, set for Professional) and Div Wclk
(bit 6, mask `0x0040`) on UFX, Fireface 802, UCX II and UC II.
EQ for Record (inverted) also stands on register `0x10` bit 8
(mask `0x0100`, set = EQ for Record off) on UFX, Fireface 802,
UCX II and UC II, beside the single-speed field. On
Babyface Pro FX bit 6 carries EQ for Record inverted instead (set
= EQ for Record off), and no single-speed field stands there. On
the UFX and the Fireface 802 the Input
Source field also stands on register `0x10` (bit 9, mask `0x0200`,
set for the second option: UFX ADAT2, Fireface 802 Optical 2).
Register `0x17` fields, with the §6
enum-to-bit mapping applied to the stored GUI codes: Line In
(mask `0x0300`), Line Out (mask `0x00c0`) and Phones (mask
`0x0c00`). On the UCX II and UC II the word-clock output also
stands on register `0x17` (bit 1, mask `0x0002`). Word-clock termination (register `0x17` bit 0, mask
`0x0001`) has a decoded position only on UCX II and UC II; on UFX,
Fireface 802 and Babyface Pro FX bits 0-1 of register `0x17` carry
microphone power, so no termination write exists there.
`set_line_in_ref_58` stays unimplemented on the packed backend: the
UCX word-pair group law is its only decoded form.

The digital-input status display reads register `0x11`: the packed
backend refreshes the word in its poll loop, at most once per second,
on UFX and Fireface 802 (Word clock, AES, ADAT 1, ADAT 2 on lock bits
0–3), UCX II (Word clock, S/PDIF coax, AES, Optical on lock bits
0–3), UC II (Word clock and S/PDIF coax on lock bits 0–1, Optical on
lock bit 3) and Babyface Pro FX (Optical on lock bit 3). The Babyface
vendor backend reads the same word live, cached for one second, and
reports the Optical row on lock bit 1. An input is reported when its
lock bit is set or its rate index is neither 0 nor 15; the rate
decodes through the §7 table. Every other packed product reports no
digital-input rows.

The hardware-revision row reads register `0x1c` once at open through
the existing hwdep vendor IN mechanism, in every backend that serves
a unit with one: the word-pair backend, the packed backend and the
Babyface vendor backend. The reported value is the high word of the
reply (§7); a zero reply word or a failed read reports no revision.
The served identity carries the value to a remote GUI; the row shows
it as a plain decimal and is absent when no revision was reported.
With several units present the served unit's own value stands.

The same high word is the Fireface 802 FS gate (§1, §7): a served
802 unit with a reported value of at least 200 is an FS unit. On an
FS unit the packed backend offers the FS rows and setters of §2,
§3, §5 and §6 in the same field-scoped form, adopting each value
only on a confirmed send: Optical 1 stands on register `0x17` bit 0
(mask `0x0001`, set for SPDIF), Optical 2 sends register `0x17` bit
1 (mask `0x0002`, set for AES or SPDIF) and register `0x10` bit 10
(mask `0x0400`, set for AES only) together for its three values
(ADAT 0, AES 1, SPDIF 2), and word-clock termination stands on
register `0x17` bit 2 (mask `0x0004`). The binary Optical Out
setter on an FS unit names Optical 2 (SPDIF or ADAT). A non-FS
802 unit states no FS law: bits 0-2 of register `0x17` carry
microphone power and termination there, so every FS send refuses
and the profile surface stands unchanged.

The error counter of §7 stands in TotalControl's diagnostics. The
kernel counts on the status endpoint under the same gates: a
non-tick frame with byte 3 bit 6 set and bit 7 clear increments the
notice counter while the engine runs, and the restart counter
increments once at the output-error latch recovery trigger. Both
counters are cumulative since driver load and ride the hwdep
diagnostics transport (`status_restarts`, `status_notices` in place
of two reserved dwords, layout unchanged). The GUI Scheduling
`errors` row shows restarts / notices since driver attach or the
last diagnostics reset.

## Open items

- LTC page display in TotalControl: §7 decodes the transfer. No
  LTC row is offered.

The Babyface-classic and Babyface Pro profiles are served through
the vendor backend and carry register `0x10` fields Optical Out
(bit 10), Output Format (bit 7) and EQ for Record on bit 6
inverted (bit set = EQ for Record off) in the same field-scoped
form: one bit per send under its own mask, the model adopting the
value only on a confirmed send, a scene change sending the same
field. No single-speed field stands on either profile. Pitch
sends the four-word DDS quad of §4 followed by the composed
register `0x10` word under mask `0x05cf` (encoded clock source,
bit 6, bit 7 and bit 10 fields) through the same vendor path, the
model adopting the clamped pitch only after every word sends.
No termination or reference field stands on either profile.

