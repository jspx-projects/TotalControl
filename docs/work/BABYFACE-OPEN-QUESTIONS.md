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

## Decode items

| # | Question | Evidence that decides it | Blocks |
|---|---|---|---|
| Q1 | Composition of the `0x12` wire address for sources past index 17: what block and source count in the TotalMix FX logical index `block·36 + source`? The packer law is settled (spec §10); the shipped wire law `24·out + src` may be off for later playback crosspoints under one reading. The backend keeps the shipped law. | A hardware routing test on playback 9..12, or completion of the TotalMix FX `(src, family, dest, level)` dword decode. | The shipped address law for `src` ≥ 18 (spec §10) |
| Q3 | IF1 bulk OUT `0x0a` EQ blocks: block format and when the unit expects them. The kernel does not expose the endpoint. No format is decoded. | A capture of TotalMix FX changing an EQ band in native mode. | Any EQ support (currently none) |
| Q4 | The `0x17` settings word beyond the 48 V bits: a Hi-Z bit (bit 4 by analogy?) has been assumed, not verified. The UC bit map does not transfer. | A capture toggling the input Hi-Z / instrument setting in the vendor software. | An instrument/Hi-Z control (currently none) |
| Q5 | Request `0x1a` with `wIndex` 2..5: analog output level is suspected here. Unverified. The `+2` driver-API offset is settled as logical, not wire. | A hardware probe or capture changing the analog output level reference in the vendor software. | Output reference-level control (currently none) |
| Q7 | Roles of interfaces 3 (`0x09`/`0x88`) and 4 (`0x8b`). The kernel never claims them. The Windows driver parses status packets from `0x8b` for this model; that is suggestive only. | A descriptor dump plus traffic capture per interface. | Nothing known today |
| Q8 | IF2 MIDI descriptors in normal mode (interface class, jacks). The kernel takes the port count from the descriptor when present, capped at two. No descriptor dump exists in the desk stores. | A descriptor dump of the unit in normal mode. | MIDI port count above one |
| Q9 | Mic-gain scale: the vendor law `6 + 3·wValue` dB against one off-spec measurement made with faulty wiring. The wire law (`0x1a`, `wIndex` 0/1) is settled; the scale stands unrefuted. | A gain re-measurement with verified wiring (known signal in, measured level out, per step). | Nothing if the vendor law holds; the shipped law is the vendor one |

## Hardware verification items

| # | Question | Evidence | TODO |
|---|---|---|---|
| Q10 | 2x/4x ISO position widening (bits 5..18 / 5..19) and the fixed phase field at bits 21..31. The kernel layout is implemented and stated in spec §2; the raw header at 2x/4x is not capture-verified. | A raw ISO header capture at 2x and 4x. | B3 |
| Q11 | Speaker B: the spec states no Speaker B capability and the backend errors. Confirm no wire path exists (or find it). | A hardware session or a vendor capture toggling Speaker B, if the unit has one. | B11 |
| Q12 | `INFO.outputs` semantics: the kernel reports 14 (including the reverb returns). | Read INFO from the running driver across rate bands and compare with the descriptor. | C7 |
| Q13 | Latency: no calibrated device lead/offset exists for this unit. | A loopback measurement per the A2 method, or reliable vendor data. | A3 |
| Q14 | Clock field: Internal / SPDIF In / ADAT In as fields 0/1/2 at bits 1..2 of the `0x10` options word (mask `0x0006`). Settled by decode; implemented. | Switch each source on hardware and confirm the unit locks to it. | Nothing if the decode holds |
| Q15 | The 36 `0x16` init writes: the kernel now sends them, matching the vendor sequence. Necessity is unproven (the kernel previously ran without them). | Confirm on hardware that init with the writes is accepted and audio runs; drop them only on that evidence. | Nothing known today |
