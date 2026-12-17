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
- Q3 open with narrowed scope (see decode table): TMFX builds
  64-byte `0x226054` cells through a product-blind shared path
  (classic product 5 and Pro 0x1b share the settings class), and
  the capability table returns valid for the classic at low analog
  channels. Neither "classic has EQ" nor "EQ is Pro-only" is proven
  in TMFX code. The undecided step is GUI strip creation for
  product 5.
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
  Residuals are Q17 below. IF3 use on this device stays open.

## Decode items

| # | Question | Evidence that decides it | Blocks |
|---|---|---|---|
| Q7 | IF3 (`0x09`/`0x88`) use on this unit. The Windows driver has generic firmware-style IOCTLs for it; no Babyface-specific caller is decoded, and the Mac kext never opens it. | A Windows-driver capture (or FUT tool run) on the unit exercising IF3. | Nothing known today |
| Q8 | IF2 MIDI descriptors in normal mode (interface class, jacks). The kernel takes the port count from the descriptor when present, capped at two. No descriptor dump exists in any desk store; the INF naming two ports is shared with Babyface Pro and proves nothing for the classic. | A descriptor dump (`lsusb -v`) of the unit in normal mode. | MIDI port count above one |
| Q3 | EQ on the classic: the `0x226054` cell population (`FUN_14003dbc0`), flush (slot98/slot70 tail) and driver handler carry no product comparison, and the capability table (`FUN_14005df10`, map 0x1a) is valid for product 5 at low channels/rates. Open: whether the TMFX GUI ever sets EQ dirty flags / creates EQ strips for product 5 (strip construction was outside the decode scope). The Babyface Pro (0x1b) has EQ/FX; do not transfer either way without the product-5 strip evidence. | Decode TMFX strip construction for product 5, or a hardware/USB capture of TMFX sending `0x226054` cells to a classic. | EQ support (currently none; backend errors) |

## Hardware verification items

| # | Question | Evidence | TODO |
|---|---|---|---|
| Q10 | 2x/4x ISO position widening (bits 5..18 / 5..19) and the fixed phase field at bits 21..31. The kernel layout is implemented and stated in spec §2; the raw header at 2x/4x is not capture-verified. | A raw ISO header capture at 2x and 4x. | B3 |
| Q12 | `INFO.outputs` semantics: the kernel reports 14 (including the reverb returns). | Read INFO from the running driver across rate bands and compare with the descriptor. | C7 |
| Q13 | Latency: no calibrated device lead/offset exists for this unit. | A loopback measurement per the A2 method, or reliable vendor data. | A3 |
| Q14 | Clock field: Internal / SPDIF In / ADAT In as fields 0/1/2 at bits 1..2 of the `0x10` options word (mask `0x0006`). Settled by decode; implemented. | Switch each source on hardware and confirm the unit locks to it. | Nothing if the decode holds |
| Q15 | The 36 `0x16` init writes: the kernel now sends them, matching the vendor sequence. Necessity is unproven (the kernel previously ran without them). | Confirm on hardware that init with the writes is accepted and audio runs; drop them only on that evidence. | Nothing known today |
| Q16 | Crosspoint routing: the composed wire law is settled by decode (spec §10). | Route playback 9..12 to outputs on hardware and confirm each lands where the law says. | Nothing if the decode holds |
| Q17 | IF4 status endpoint: transfer size for this model (4 or 8 bytes, model-tabled in the Windows driver) and the 5-bit mic-gain field unit. The kernel does not claim the endpoint. | A `0x8b` packet capture while turning the front-panel gain knob; decode of the driver model table at `0x10db0`. | Front-panel state readback |
| Q18 | Descriptor dump of the unit in normal mode (settles Q8 and confirms interface map). | One `lsusb -v` capture from an owner. | Q8; port count above one |
| Q19 | Mic-gain hardware confirmation: raw 0 = 0 dB and raw 1..18 = 9..60 dB, settled by the TMFX slot70 conversion (`x/3`, special case at low x) and its slot78 `(raw+2)·3` readback. Also open: whether Hi-Z changes the usable gain floor on hardware (manual says the Hi-Z range starts at +9 dB; TMFX code shows no such change). | A gain re-measurement with verified wiring (known signal in, measured level out, per step, including raw 0 and Hi-Z on input 2). | Nothing if the decode holds |
| Q20 | Clock consumer in the vendor driver: the `0x17` flush clock encoding skips models 1 and 0xd, and the function consuming the stored clock word for this model (`FUN_14000d660` candidate) is not decoded. The backend clock field rests on the Mac options-word path. | Decompile the driver clock consumer, or hardware lock test (Q14). | Nothing if Q14 holds |
