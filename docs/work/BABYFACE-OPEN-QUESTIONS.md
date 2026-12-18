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
- Q5 closed negatively: `0x1a` is mic-gain only (`wIndex` 0/1);
  output level is the `0x12` master. No reference-level control.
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

## Decode items

| # | Question | Evidence that decides it | Blocks |
|---|---|---|---|
| Q7 | IF3 (`0x09`/`0x88`) firmware exposure on this unit. The Windows driver can drive IF3 for this model: no model gate in dispatch or pipe helpers, pipes opened lazily by endpoint number. Open: whether the firmware exposes IF3 and answers `futp`/`futr` pages. The Mac kext never opens it. | A descriptor dump (Q18) or a Windows-driver/FUT capture on the unit exercising IF3. | Nothing known today |

## Hardware verification items

| # | Question | Evidence | TODO |
|---|---|---|---|
| Q10 | 2x/4x ISO header: position widening (bits 5..18 / 5..19) and fixed phase at bits 21..31 are verified in the vendor Mac kext v335 format code; the kernel layout matches it exactly. Firmware below `0xb4` uses modulus 3072 in that code; the kernel does not implement that exception. Raw classic header at 2x/4x is not capture-verified. | A raw ISO header capture at 2x and 4x. | B3 |
| Q13 | Latency: no usable per-device constant exists anywhere searched. The Mac kext classic declarations configure CoreAudio host-side only. The kernel lead bias is a shared band formula (12/24/48). Manual figures are documentation, not calibration. **Resolved by removal:** a device without a measured latency personality has no device term, so both latency rows show `—` on this device. A loopback measurement per the A2 method would be needed to show a value again. | A loopback measurement per the A2 method. | A3 (done) |
| Q14 | Clock field: Internal / SPDIF In / ADAT In as fields 0/1/2 at bits 1..2 of the `0x10` options word. Settled by decode in both vendor stacks (Mac options path; Windows consumer mask `0x5ff`, OR `field << 1`); implemented with mask `0x0006`. | Switch each source on hardware and confirm the unit locks to it. | Nothing if the decode holds |
| Q15 | The `0x16` init writes: both vendor stacks send them on this model. Mac/Linux: 36 writes, `wValue` 1 (float wire format), slots 0..17/32..49. Windows: 60 writes, `wValue` 0 (S32), slots 0..29/32..61; only model 9 is excluded. The kernel follows the format pairing. Necessity is unproven (the kernel previously ran without them). | Confirm on hardware that init with the writes is accepted and audio runs; drop them only on that evidence. | Nothing known today |
| Q16 | Crosspoint routing: the composed wire law is settled by decode (spec §10). | Route playback 9..12 to outputs on hardware and confirm each lands where the law says. | Nothing if the decode holds |
| Q17 | IF4 status readback: transfer size (8 bytes, model table decoded) and field unit (raw `0x1a` index, verbatim, no clamp) are settled by decode. The kernel does not claim the endpoint. Remaining: hardware confirmation of the field map. | A `0x8b` packet capture while turning the front-panel gain knob. | Front-panel state readback |
| Q18 | Descriptor dump of the unit in normal mode (confirms the interface map and the IF2 CS_ENDPOINT content). A GitHub/web search on 2026-12-17 found no published classic capture or descriptor dump; all public Babyface captures are the Pro (different device). | One `lsusb -v` capture from an owner. | Q7 firmware exposure; descriptor confirmation |
| Q19 | Mic-gain hardware confirmation: raw 0 = 0 dB and raw 1..18 = 9..60 dB, settled by the TMFX slot70 conversion (`x/3`, special case at low x) and its slot78 `(raw+2)·3` readback. Also open: whether Hi-Z changes the usable gain floor on hardware (manual says the Hi-Z range starts at +9 dB; TMFX code shows no such change). | A gain re-measurement with verified wiring (known signal in, measured level out, per step, including raw 0 and Hi-Z on input 2). | Nothing if the decode holds |
