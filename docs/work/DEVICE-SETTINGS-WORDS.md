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
| `0x10` | `wValue` bits, `wIndex 0x05cf` | TCS device section | UCX options word. Bits 0–2 clock, 3 termination, 4–5 rate family, 6 single speed, 7 SPDIF professional, 8 record dry, 9 always 1, 10 optical SPDIF, 11 MIDI, 12–13 always 0, 14 always 1, 15 large buffer. | verified (spec §11.5) |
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
| `0x10` | `wValue 0x8000`, `wIndex 0x8000` | UCX stream start/stop flag. | partial |
| `0x10` | `wValue 0x0000`, `wIndex 0x8000` | UCX stream start/stop flag, clear. | partial |
| `0x10` | `wValue 0x0800`, `wIndex 0xb800` | UC init word. | unknown |
| `0x20` | `0x0001 / 0x0000` | UC global enable. | verified |
| `0x10` | `wValue` group word, `wIndex 0x3000` / `0x0800` | UCX interrupt-transport init group (`grp_pre` / `grp_post`, with a ~100 ms settle). | unknown |
| `0x10` | `wValue 0x2000`, `wIndex 0x3000` | UCX interrupt-transport init group. | unknown |

The `0x3000`/`0x0800` group is Windows-only; the macOS binaries do not write
it. It is kept in the driver until a capture shows whether the interrupt
transport needs it.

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

## 4. Options-word bits not yet decoded

| Bit | Mask | State |
|---|---|---|
| 9 | `0x0200` | Always 1 in every captured word. Purpose unknown. Outside the options mask. |
| 14 | `0x4000` | Always 1 in every captured word. Purpose unknown. Outside the options mask. |
| 11 | `0x0800` | MIDI on. Known meaning, not part of the Audio Config settings. |
| 15 | `0x8000` | Large buffer, set on the interrupt personality. Known meaning. |
| 12–13 | `0x3000` | Always 0 in captured words. |
| 4–5 | `0x0030` | Rate family. Known, owned by the stream clock. |

## 5. Open audit items

1. Decode the `0x3000`/`0x0800` interrupt init group. Evidence needed: a
   Windows connect capture with the group removed or varied, and a check
   that the interrupt stream still starts.
2. Decode the UC `0x10/0xb800 = 0x0800` init word. Evidence needed: a UC
   connect capture and a stream test.
3. Decode the UCX `0x10/0x8000` stream start/stop word. Evidence needed: a
   start/stop capture.
4. Decode `0x3d45`/`0x3d46`. Evidence needed: a device-side capture.
5. Decode options-word bits 9 and 14. Evidence needed: a device-side
   capture or a host write test.
6. Decode the UC level word (`0x17/0x0fc0`) fully. The Mac app gives the
   input/output/phones fields; the Windows capture shows 0x3c00/0x3d00.
7. Confirm that the unit retains the options word across a USB reset now
   that the driver no longer writes it. If it does not, TCS needs a
   persisted device-settings preference rather than the live read.
