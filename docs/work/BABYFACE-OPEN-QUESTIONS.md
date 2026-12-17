# Babyface-classic open questions

Status: open.

This note lists what the Babyface-classic implementation cannot settle
from evidence in the tree. Each item names the capture or hardware test
that would decide it. Settled behaviour lives in
`docs/spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md`.

The profile, backend and spec conformance fixes of 2026-12-17 resolved
the disagreements that needed no new evidence: host-side Trim, the
gain/output read policies, the removed clock-source claim, the power
half of the meter decode, mic-gain snapping on the polled path, the
preamp-skip rule, and the kernel/spec corrections in sections 1-7 and
11-12 of the protocol spec.

## Decode items

| # | Question | Evidence that decides it | Blocks |
|---|---|---|---|
| Q1 | Crosspoint stride for request `0x12`: `24·out+src` (shipped) or `36·out+src` (address map)? How does TotalMix FX pack `(src, family, dest, level)`? | A hardware routing test: write one crosspoint at each candidate address and measure where audio lands. Or a USB capture of a TotalMix FX fader move in native mode. | The shipped address law (spec §10) |
| Q2 | Clock source: OUT request, value and mask (spec §11 open item). | A Windows-driver capture (or hardware probe) switching Internal / ADAT In / SPDIF In on the unit. | Clock-source support; the profile exposes none until then |
| Q3 | IF1 bulk OUT `0x0a` EQ blocks: block format and when the unit expects them. The kernel does not expose the endpoint. | A capture of TotalMix FX changing an EQ band in native mode. | Any EQ support (currently none) |
| Q4 | The `0x17` settings word beyond the 48 V bits: a Hi-Z bit (bit 4 by analogy?) has been assumed, not verified. | A capture toggling the input Hi-Z / instrument setting in the vendor software. | An instrument/Hi-Z control (currently none) |
| Q5 | Request `0x1a` with `wIndex` 2..5: analog output level is suspected here. Unverified. | A hardware probe or capture changing the analog output level reference in the vendor software. | Output reference-level control (currently none) |
| Q6 | Native init: does the unit require the 18 `0x16` channel-init slot pairs? The kernel sends none for this device. The `0x10` init word role at native init is also unconfirmed. | A native-mode init capture from the Windows driver. | Nothing known today; the kernel init works without them |
| Q7 | Roles of interfaces 3 (`0x09`/`0x88`) and 4 (`0x8b`). The kernel never claims them. | A descriptor dump plus traffic capture per interface. | Nothing known today |
| Q8 | IF2 MIDI descriptors in normal mode (interface class, jacks). The kernel takes the port count from the descriptor when present, capped at two. | A descriptor dump of the unit in normal mode. | MIDI port count above one |
| Q9 | Mic-gain scale: the vendor law `6 + 3·wValue` dB against one off-spec measurement made with faulty wiring. | A gain re-measurement with verified wiring (known signal in, measured level out, per step). | Nothing if the vendor law holds; the shipped law is the vendor one |

## Hardware verification items

| # | Question | Evidence | TODO |
|---|---|---|---|
| Q10 | 2x/4x ISO position widening (bits 5..18 / 5..19) and the fixed phase field at bits 21..31. The kernel layout is implemented and stated in spec §2; the raw header at 2x/4x is not capture-verified. | A raw ISO header capture at 2x and 4x. | B3 |
| Q11 | Speaker B: the spec states no Speaker B capability and the backend errors. Confirm no wire path exists (or find it). | A hardware session or a vendor capture toggling Speaker B, if the unit has one. | B11 |
| Q12 | `INFO.outputs` semantics: the kernel reports 14 (including the reverb returns). | Read INFO from the running driver across rate bands and compare with the descriptor. | C7 |
| Q13 | Latency: no calibrated device lead/offset exists for this unit. | A loopback measurement per the A2 method, or reliable vendor data. | A3 |
