# Device settings words — audit

Status: investigation, live. This note lists every vendor word the driver and
the host application write, what it means, who owns it, and what remains
undecoded. The transport-only split is in `DRIVER-DESIGN.md` §1.

Status key:

- **verified** — written and read back on hardware, or cross-checked against
  the reference source and the host captures.
- **partial** — the word and its function are known; some fields or model
  variants are not.
- **unknown** — the word is written by a reference host but its meaning is
  not decoded.

## 1. Device settings (host application owns)

| Request | Value / index | Owner | Meaning | Status |
|---|---|---|---|---|
| `0x10` | `wValue` bits, `wIndex 0x05cf` | TCS device section | UCX options word. Bits 0–2 clock, 3 termination, 4–5 rate family, 6 single speed, 7 SPDIF professional, 8 record dry, 9 always 1, 10 optical SPDIF, 11 MIDI, 12–13 always 0 at idle, 14 always 1, 15 large buffer. | verified (spec §11.5) |
| `0x10` | `wValue 0x0028`, `wIndex 0x05ff` | Windows host, not the Linux driver | Connect word: rate family 2 (48 kHz) plus termination. `0x0018` is family 1 (44.1 kHz) plus termination. Not a buffer size. | verified |
| `0x17` | `wValue` level, `wIndex 0x0fc0` | Windows/UC host, not the Linux driver | Gain-reference word. Input level bits 8–9, output bits 6–7, phones bits 10–11. The UCX ignores the level fields; its references are the per-channel registers. | partial |
| `0x10` | `wValue` word, `wIndex 0x1208…0x1808` | TCS device section | UCX per-output reference levels (Line Out, Phones, Line In 5–8). | verified |
| `0x15` | `wValue` on/off, `wIndex` output | TCS mixer | Loopback per output. | verified |
| `0x12` | `wValue` gain, `wIndex` cell | TCS mixer | Matrix cell gain. | verified |
| `0x1a` | `wValue` gain, `wIndex` channel | TCS mixer | Input preamp gain. | verified |
| `0x18` | `wValue` phase, `wIndex` channel | TCS mixer | Input phase. | verified |
| `0x1d` | `0x0000 / 0x0000` | driver or host | UCX stream start/stop support word. | partial |
| `0x3f99` | `0x0812` | TCS | All-parameters dump request. | verified |

The Linux driver no longer writes the options word or the level word. TCS
re-applies the live device settings after the driver connects.

## 2. Transport and stream clock (driver owns)

| Request | Value / index | Meaning | Status |
|---|---|---|---|
| `0x16` | channel init word, index | Channel format / wire sample width at stream start. | verified |
| `0x1b` | DDS divisor, family | Four-word clock quad: 32k, 44.1k, 48k, 50k base families. The divisor is `0x5f5e10000000 / base`, shifted for 2x/4x. | verified |
| `0x10` | `wValue family << 4`, `wIndex 0x0030` | Active rate family: 0 32/64/128k, 1 44.1/88.2/176.4k, 2 48/96/192k. | verified |
| `0x1d` | `0x0000 / 0x0000` | Stream start/stop support word. | partial |
| `0x13` / `0x14` | `0x000f / 0xc000` | Playback mute and unmute mask. | verified |
| `0x10` | `wValue 0x8000`, `wIndex 0x8000` | Bit 15 large buffer set at stream start (buffer longer than 32 blocks). | verified |
| `0x10` | `wValue 0x0000`, `wIndex 0x8000` | Bit 15 large buffer cleared at stream stop. | verified |
| `0x10` | `wValue 0x0800`, `wIndex 0x0800` | Bit 11 MIDI on. The driver sets it at init/stream start. It enables the MIDI path that carries the TotalMix FX for iPad SysEx control channel on MIDI port 2 in Class Compliant mode. It is also set in normal driver mode. | verified |
| `0x10` | `wValue 0x0000`, `wIndex 0x0800` | Bit 11 MIDI off. The driver clears it at stream stop. | verified |
| `0x10` | `wValue 0x2000`, `wIndex 0x3000` | Bit 13 stream/interface mode set. Used in the init/start sequence before the ~110 ms settle. | partial |
| `0x10` | `wValue 0x0000`, `wIndex 0x3000` | Bit 13 stream/interface mode clear. Used after the settle and at stop. | partial |
| `0x10` | `wValue 0x0800`, `wIndex 0xb800` | UC init: bit 11 MIDI on; the mask covers bits 11, 12–13 and 15, so the value clears the other three. | partial |
| `0x20` | `0x0001 / 0x0000` | UC global enable. | verified |

The `0x3000`/`0x0800` group is the Windows and Linux interrupt-transport
init/stream path. The macOS binaries do not write it. The Linux driver keeps
it until a capture shows whether the interrupt transport needs every step.

## 3. Read-only words

| Request | Meaning | Status |
|---|---|---|
| `0x11` | Status word: rate, clock source, lock/sync. | verified |
| `0x1c` | Firmware revision. | verified |
| `0x1e` / `0x1f` | Serial number. | verified |
| `0x3d20` | Clock-source mirror (`value / 2`). | verified |
| `0x3d21` | Sample-rate mirror (index 0–8). | verified |
| `0x3d22` | Word-clock single-speed mirror. | verified |
| `0x3d40` | Word-clock termination mirror. | verified |
| `0x3d41` | Optical-format mirror: 0 ADAT, 1 SPDIF. | verified |
| `0x3d42` | SPDIF-professional mirror. | verified |
| `0x3d43` | Stand-alone MIDI enable. | verified |
| `0x3d44` | Class-compliant mode enable. | verified |
| `0x3d45` / `0x3d46` | Unknown mirrors. | unknown |

## 4. Options-word bits outside the user settings

| Bit | Mask | Owner | State |
|---|---|---|---|
| 9 | `0x0200` | device / settings alias | Always 1 in every captured word. The macOS settings app sets it in the 0x47cf alias (0x4200). The Windows settings dialog and driver do not write it. Purpose unknown. |
| 11 | `0x0800` | driver | MIDI on. Set at init/stream start, cleared at stop. Not a user setting. This is the MIDI enable for the SysEx control channel that TotalMix FX for iPad uses on MIDI port 2 in Class Compliant mode. The UCX supports CC mode; the UC does not. The bit is also set in normal driver mode, so it is a general MIDI enable, not CC-only. |
| 12 | `0x1000` | driver | Always 0 in captured words; no writer found. |
| 13 | `0x2000` | driver | Stream/interface mode. Set before the ~110 ms settle, cleared after. The exact mode is not decoded. |
| 14 | `0x4000` | device / settings alias | Always 1 in every captured word. The macOS settings app sets it in the 0x47cf alias (0x4200). The Windows settings dialog and driver do not write it. Purpose unknown. |
| 15 | `0x8000` | driver | Large buffer, more than 32 blocks. Set at stream start, cleared at stop. |
| 4–5 | `0x0030` | driver | Rate family. Stream clock, not a user setting. |

The user settings remain bits 0–3, 6, 7, 8 and 10. Bits 9, 11, 12–13, 14
and 15 are transport or fixed device state.

## 5. Where each binary writes

| Binary | Writes | Does not write |
|---|---|---|
| macOS Fireface USB Settings | mode word at `0x10/0x47cf` with options and fixed 0x4200; level word at `0x17/0x0fc0` | options bits 11, 12–13 and 15; the settings dialog exposes no control for them |
| macOS TotalMix FX | device settings through request `0x17` with packed `(address << 16) \| value` | the options word; TMFX sets the user option state and the driver/host writes the word |
| Windows settings dialog | options word at `0x10/0x05cf` (capture) | options bits 9, 11–15; the word carries the user options only |
| Windows driver | options and family under `0x5ff` on rate apply; `0x0800` MIDI, `0x3000` stream/interface mode, `0x8000` large buffer in the init/stream path | options bits 9 and 14; the settings mask `0x5cf` excludes them |
| Linux driver | channel format, DDS, rate family, `0x0800`/`0x3000` init group, `0x8000` large buffer, stream start/stop | the options word and the level word |

## 6. Device profile and mixer representation

The user settings map to the existing `DeviceSettings` fields:
`clock_source`, `word_clock_termination`, `word_clock_single_speed`,
`spdif_professional`, `eq_for_record` and `optical_out_spdif`, plus the rate
and pitch. The UCX and UC profile `GLOBALS` expose those controls.

The transport bits (9, 11, 12–13, 14 and 15) are not profile controls and
have no mixer field. No profile or mixer change is required by this decode.
Class Compliant mode is a separate USB enumeration; the vendor-mode TCS
backend is not that path. Bit 11 is the MIDI enable for the iPad SysEx control
channel, not a mixer field.

The UC Line In, Line Out and Phones reference levels are TCS Audio Config
device rows gated for the UC; the representation is `line_in_ref`,
`line_out_ref` and `phones_ref` in `DeviceSettings`. The legacy GUI is not
changed.

2026-12-09 UC test: the three rows wrote through TCS and read back in the
`0x17/0x0fc0` word. The level word started at `0x3fc0`; the TCS-state wrote
`0x3cc0` (Line In Lo Gain, Line Out +4 dBu, Phones +4 dBu). Toggling each
row changed the expected bits and restored. The settings app shows the three
rows for the UC.

## 7. Open audit items

1. Decode bit 13's exact stream/interface mode. Evidence needed: a
   Windows start/stop capture with the bit varied, and a check that the
   interrupt stream still starts.
2. Decode options bits 9 and 14. Evidence needed: a device-side capture or
   a host write test. They are fixed 1 and no settings dialog exposes them.
3. Decode the UC level word (`0x17/0x0fc0`) fully. The Mac app gives the
   input/output/phones fields; the Windows capture shows 0x3c00/0x3d00.
4. Decode `0x3d45`/`0x3d46`. Evidence needed: a device-side capture.
5. Confirm the Linux driver's `0x3000`/`0x0800` group is transport-only.
   Bit 11 is MIDI on; bit 13 is stream/interface mode.
6. Confirm the unit retains the options word across a USB reset now that
   the driver no longer writes it. The 2026-12-09 test left `0xcf28`
   unchanged; a second unit state would strengthen it.
7. Capture the options word in normal mode and in Class Compliant mode, and
   capture MIDI port 2 SysEx while TotalMix FX for iPad changes the mixer.
   This decides whether bit 11 is CC-specific or the general MIDI enable.

## 8. Driver write inventory and RME comparison

| Write | Linux driver now | macOS kext | Windows driver | Owner |
|---|---|---|---|---|
| `0x16` channel init | yes | yes, 18 pairs | yes, 60/30 slots | driver, stream format |
| `0x1b` DDS quad | yes at connect | one active DDS word at rate/start | quad at connect | driver, stream clock |
| `0x10/0x0030` rate family | yes | yes | combined with options | driver, stream clock |
| `0x10/0x0800` MIDI on | yes in the init group | not in the rate/init analysis | yes | driver, transport |
| `0x10/0x3000` interface mode | yes | no | yes | driver, transport |
| `0x10/0x8000` large buffer | yes at stream start, unconditionally | not found in the kext analysis | yes, sized by the buffer | driver, transport; needs the size condition |
| `0x1d` stream start | yes | stream start/stop | yes | driver |
| `0x13` / `0x14` mute | yes | yes | yes | driver |
| `0x20` global enable | UC yes | not the UCX path | UC/Windows | driver, transport |
| `0x10/0xb800` UC init | UC yes | no (AP) | UC PC yes | driver, UC Windows personality |
| `0x10/0x05ff` options | removed | no | yes | host app |
| `0x17/0x0fc0` level | removed | no | yes | host app |
| options commit on rate change | removed | no | yes | host app; UC needs a test |
| mixer, loopback, dump | no | TotalMix | TotalMix | host app |

Nothing user-settable remains in the driver after the options and level
removal. The remaining writes are transport and stream clock.

## 9. Rate-change behavior

- **Windows driver 1.277:** the rate apply builds the combined family and
  cached options word and writes it under mask `0x5ff`. The UCX
  settings-dialog capture at 34.06 shows `0x10/1487 = 0x0008` plus the DDS
  quad and the level word `0x17/0x0fc0`. The options are re-emitted from
  cache; they are not a user change.
- **macOS kext `hwSetSampleRate`:** writes one active DDS word and the family
  word under `0x30`. It does not write the options or the level.
- **Linux driver now:** `ff_set_rate_int` writes DDS + family; the UCX IF5
  path writes family only. No options, no level. This matches the macOS
  kext, not the Windows combined write.
- The host app writes the options and level when the setting changes. If a
  Windows-style combined commit is required, the app can re-emit them on a
  rate apply; the driver stays transport-only.
- **UC rate test, 2026-12-09:** the UC (firmware 127, interrupt transport)
  ran direct ALSA streams at 32, 44.1, 48, 96 and 192 kHz. The status rate
  index matched every rate (0/1/2/6/10); the options word family bits moved
  `0x01/0x11/0x21`; the user option bits stayed; `aplay` returned 0 and no
  driver errors appeared. The options commit removal is safe in this test.

## 10. Candidates for the next driver simplification

1. Replace the four-word DDS quad with the active DDS word at connect/start,
   matching the macOS kext. Test every rate family.
2. Test removing the `0x10/0x3000`/`0x10/0x0800` init group. The macOS kext
   does not use it; the Windows interrupt transport may need it.
3. Compare the 60/30-slot channel init with the macOS 18-pair init. Keep only
   what the Windows personality needs.
4. Test the UC `0x10/0xb800` init against the macOS AP behaviour.
5. Make the large-buffer bit conditional on the actual ALSA buffer size
   instead of setting it unconditionally at stream start.

Each is a transport change with a hardware test; none moves a user setting
into or out of the driver.
