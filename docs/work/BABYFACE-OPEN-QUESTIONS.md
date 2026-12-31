# Babyface-classic open questions

Status: open.

This note lists what the Babyface-classic implementation cannot settle
from evidence in the tree. Each item names the capture or hardware test
that would decide it. Settled behaviour lives in
`docs/spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md`.

The profile, backend and spec conformance fixes of 2026-12-17 resolved
the disagreements that needed no new evidence: host-side Trim, the
gain/output read policies, the power half of the meter decode,
mic-gain snapping on the polled path, the preamp-skip rule, and the
kernel/spec corrections in sections 1-7 and 11-12 of the protocol spec.

A decode round on 2026-12-17 settled three more items against the
vendor binaries, and the implementation follows the decodes:

- Q2 (clock source): request `0x1c` is the firmware-revision IN read.
  The clock field is bits 1..2 of the `0x10` options word (mask
  `0x0006`, value `field << 1`). Implemented in the backend and the
  profile. Hardware confirmation is Q14 below.
- Q6 (native init): the vendor sends 36 `0x16` writes (slots 0..17 and
  32..49, value 1) before the `0x10`/`0x20` init words. The kernel now
  sends them (UC channel-init table on the Babyface descriptor).
  Necessity is Q15 below.
- Q1 (partial): the Windows model-1 packer law and the TotalMix FX
  logical index are settled. The composition for sources past index 17
  is not.

A second decode round on 2026-12-17 settled the rest that the vendor
binaries can settle:

- Q1 composition: settled completely. The TMFX setter chain
  (`n = src + (family + 2·dest)·18`, IOCTL `0x226000` buffer
  `{level, n, master_flag}`) composed with the model-1 packer gives
  exactly the shipped wire law `24·out + src` for every real source.
  The same chain with the model-0xd packer gives the Babyface Pro
  law (stride 26, playback base 12). Hardware routing confirmation
  is Q16 below.
- Q3 closed negatively: the TMFX parameter profile is the latest
  and authoritative source, and it lists no EQ (or Low Cut,
  dynamics, FX) parameter for product 5. The manual (2016) EQ
  panel text and the firmware update history (218–226: iPad app
  support, zipper-noise filter, sample-offset and encoder fixes,
  DriverKit IDs) contain no EQ addition for this device. The
  `0x226054` cell path is shared product-blind code that this
  product's profile never populates with EQ.
- Q4 settled positively: the Hi-Z instrument switch exists on
  input 2 only. TMFX sends field `0x1a + ch`; the channel-1 send
  stores to the device buffer, the driver copies it to the Instr
  shadow, and the flush composes `0x17` bit 5. Implemented.
  TMFX shows no gain-range change with Hi-Z on; the manual's
  "+9 dB floor in Hi-Z" claim is not reproduced in the code searched
  (hardware check Q19).
- Q9 settled by the TMFX gain conversion: raw 0 = 0 dB, raw 1..18 =
  9..60 dB in 3 dB steps. The shipped `6 + 3·raw` law was wrong at
  raw 0 only. Fixed in backend and profile. Per-step hardware
  re-measurement is Q19.
- Q5 narrowed by a later decode: the flush path sends `0x1a` at
  `wIndex` 0/1 only on this model, and output level is the `0x12`
  master. The driver IOCTL `0x226048` can still reach wire indices
  2..5 (logical 0..3, model-1 offset +2), and TotalMix FX carries a
  `2·float + 243` setter for that path, but the classic flush gates
  its indices 6/7 out before any write. Role and scale of wire
  2..5 are Q22 below.
- Q11 closed negatively: the TMFX profile lists Speaker B = no
  for this device (as for Dim, Mono, Talkback).
- Q7 (IF4) settled: interface 4 `0x8b` carries two-dword status
  packets; the model-1 parser fields feed the mic-gain shadows.
  Q17 decode resolved: model 1 takes 8-byte transfers (model
  table), and the 5-bit gain fields carry the raw `0x1a` index
  verbatim with no driver clamp. IF3 driver side settled: the
  Windows dispatch and pipe helpers have no model gate. Firmware
  exposure of IF3 stays open (Q7 row).
- Q8 closed: one MIDI port. The manual states one MIDI I/O and
  firmware V176 removed a second class-compliant port. No TMFX
  table states a port count. The kernel profile now pins
  `.midi_ports = 1`. The CS_ENDPOINT descriptor capture stays
  under Q18.
- Q12 closed by code read: INFO `outputs` mirrors `playback`
  (ALSA-logical 14, band-constant) in the kernel fill. It is not
  the 12 hardware outputs. The `ff-uapi.h` comment said otherwise
  and is corrected. Capture cross-check removed.
- Q20 closed by decode: the Windows clock consumer is the `0x10`
  options-word builder (mask `0x5ff`, OR `field << 1`, indices
  0..3). `FUN_14000d660` is the registry dump. Hardware lock
  confirmation remains Q14.

A third decode round settled the remaining request identities
against the Windows driver 1.277 and TotalMix FX 2.10 binaries:

- `0x16`: 60 EP0 OUT init writes (`wValue` 0, slots 0..29 and
  32..61) for every model except 9. Necessity and the Mac/kernel
  `wValue` 1 form are Q15.
- `0x20`: never sent by the Windows driver or the TotalMix FX
  Babyface flush. It exists only in the Mac/kernel stack.
  Necessity on classic firmware is Q21.
- `0x19`: readiness poll plus, for model 1, a sync-status IN read
  (monitored nibble at bits 4..7, debounced in TotalMix FX).
  It is not a rate readback.
- Native init `0x10`: no fixed `0x0800`/`0xb800` pair in the
  Windows stack. The driver sends the composed options word
  (commit mask `0x5cf`) and later `0x10` with `wValue` 0 and
  `wIndex` `0x3000`.

## Decode items

| # | Question | Evidence that decides it | Blocks |
|---|---|---|---|
| Q7 | IF3 (`0x09`/`0x88`) firmware exposure on this unit. The Windows driver can drive IF3 for this model: no model gate in dispatch or pipe helpers, pipes opened lazily by endpoint number. Open: whether the firmware exposes IF3 and answers `futp`/`futr` pages. The Mac kext never opens it. | A descriptor dump (Q18) or a Windows-driver/FUT capture on the unit exercising IF3. | Nothing known today |

## Hardware verification items

| # | Question | Evidence | TODO |
|---|---|---|---|
| Q10 | 2x/4x ISO header: position widening (bits 5..18 / 5..19) and fixed phase at bits 21..31 are verified in the vendor Mac kext v335 format code; the kernel layout matches it exactly. Firmware below `0xb4` uses modulus 3072 in that code; the kernel does not implement that exception. Raw classic header at 2x/4x is not capture-verified. | A raw ISO header capture at 2x and 4x. | B3 |
| Q13 | Latency: no usable per-device constant exists anywhere searched. The Mac kext classic declarations configure CoreAudio host-side only. The kernel lead bias is a shared band formula (12/24/48). Manual figures are documentation, not calibration. **Resolved by removal:** a device without a measured latency personality has no device term, so both latency rows show `—` on this device. A loopback measurement per the A2 method would be needed to show a value again. | A loopback measurement per the A2 method. | A3 (done) |
| Q14 | Clock field at bits 1..2 of the `0x10` options word. The Windows applet offers Internal (field 0, SyncRef 8) and Optical In (field 2, SyncRef 2) for this device; implemented with mask `0x0006`. The driver OR table also carries fields 1 and 3, which the applet never offers here. | Switch each source on hardware and confirm the unit locks to it. | Nothing if the decode holds |
| Q15 | The `0x16` init writes: both vendor stacks send them on this model. Mac/Linux: 36 writes, `wValue` 1 (float wire format), slots 0..17/32..49. Windows: 60 writes, `wValue` 0 (S32), slots 0..29/32..61; only model 9 is excluded. The kernel follows the format pairing. Necessity of the writes for the firmware is not statically determinable: the classic firmware blob carries no identifiable EP0 handler and no identifiable instruction set. | Confirm on hardware that init with the writes is accepted and audio runs; drop them only on that evidence. | Nothing known today |
| Q16 | Crosspoint routing: the composed wire law is settled by decode (spec §10). | Route playback 9..12 to outputs on hardware and confirm each lands where the law says. | Nothing if the decode holds |
| Q17 | IF4 status readback: transfer size (8 bytes, model table decoded) and field unit (raw `0x1a` index, verbatim, no clamp) are settled by decode. The kernel does not claim the endpoint. Remaining: hardware confirmation of the field map. | A `0x8b` packet capture while turning the front-panel gain knob. | Front-panel state readback |
| Q18 | Descriptor dump of the unit in normal mode (confirms the interface map and the IF2 CS_ENDPOINT content). A GitHub/web search on 2026-12-17 found no published classic capture or descriptor dump; all public Babyface captures are the Pro (different device). | One `lsusb -v` capture from an owner. | Q7 firmware exposure; descriptor confirmation |
| Q19 | Mic-gain hardware confirmation: raw 0 = 0 dB and raw 1..18 = 9..60 dB, settled by the TMFX slot70 conversion (`x/3`, special case at low x) and its slot78 `(raw+2)·3` readback. The display formatter shows the cell float at one decimal. The flush computes `raw = round(dB / 3) - 2`. No Hi-Z term appears in the formatter, the range law, the flush branch or the adjustment switch. The 3 dB grid therefore holds in both modes by decode. Remaining open: measured analog gain per step, including raw 0 and the Hi-Z input-2 floor. | A gain re-measurement with verified wiring (known signal in, measured level out, per step, including raw 0 and Hi-Z on input 2). | Nothing if the decode holds |
| Q21 | Request `0x20` necessity: the Mac/kernel global-enable word. The Windows driver never sends it on this model. The driver sends `0x20` from several initialization-adjacent paths on other models. Necessity for classic firmware is not statically determinable from the firmware blob. | A boot test on the unit omitting and sending `0x20`, checking that audio starts either way. | Nothing known today |
| Q22 | Wire `0x1a` indices 2..5 role and scale: reachable through driver IOCTL `0x226048` (logical 0..3) with a `2·float + 243` encoding, but no classic flush caller drives them. Indices 6 and 7 encode as `round(float)` unchanged. The IOCTL sender emits only for record index below 4. Indices 6 and 7 therefore produce no IOCTL on this path and reach no driver receiver. The TotalMix FX float for indices 6 and 7 is a dB value through the flush curve scaled by `0.15652` and truncated to an integer.
Hypothesis: analog output reference levels at wire indices 2..5. | Drive logical 0..3 on a unit through the IOCTL and measure the analog output level per step. | Nothing known today |
