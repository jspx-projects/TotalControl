# List population and gating audit (open)

Status: open items remain. Audit date 2026-12-30. The clock gating, settings
tab gating, Assign/Cue derivation and reference-label derivations landed on
branch `fix/device-choice-lists`. Decode answers (no captures) then settled
the packed clock encoding, the reverb generation law, the dynamics ranges,
the OSC radio gating, the echo kind mapping and the reference grouping;
the packed clock write and the full settings law landed with them
(`FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md`). The MADIface-driver settings
decodes (per-binary directories in the scratch decode store) then settled
the clock, SPDIF-professional, single-speed and termination fields for
the MADIface-driver profiles, implemented with them. The Fireface USB
1.284 settings law is identical to 1.277. The remaining open items below
stay open.

## Scope

Every GUI selector whose population or presence can depend on the served
unit. Three inventories cross-checked: GUI population sites, core
capability derivation, and the per-device protocol specifications.

## Clock source population and write path

- Each profile declares its own `clock_sources` names. The GUI picker
  lists exactly those names (`app.rs` Audio Config, from
  `settings.clock_sources`).
- TotalMix FX has no clock-source list or setter for any class
  (`TMFX-CAPABILITY-MATRIX.md` §Global ClockSource). The lists rest on
  the Settings applets and the driver `0x10` consumer.
- The word-pair UC/UCX backend and the Babyface vendor backend write the
  options word. Their setters validate the name against the profile
  list before encoding. Every UC and UCX profile name encodes.
- The packed backend's inner model is the mock. The mock validates
  names against the profile list. The packed flush carries no clock
  cell. Decode answer, implemented: the settings law's clock send is
  register `0x10` (FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md §5). The
  packed setter sends the clock field for the UFX, Fireface 802, UCX
  II, UC II and Babyface Pro FX profiles and adopts the source only
  on a confirmed send.
- Babyface classic/Pro settings fields, implemented: their profiles
  now carry the OpticalFormat, SpdifProfessional and WordClock
  globals. The vendor backend sends each field-scoped on register
  `0x10` (bit 10 optical, bit 7 SPDIF professional, bit 6
  single-speed), adopts only on a confirmed send, and a scene
  change sends the same field with revert on failure. No
  termination or reference row stands on either profile.
- MADIface-driver decode answer, implemented: register `0x10` bits
  0-2 carry SyncRef identity (mask `0x0007`; bit 3 is rate) for
  MADIface XT, MADIface USB, MADIface Pro, Digiface USB, Digiface
  AES, Multiface III, UFX II, UFX III, UFX+, USB.MADI and RME
  USB.IO. The same law settles SPDIF professional (bit 8),
  single-speed (bit 7) and termination (bit 9) for UFX II, UFX III
  and UFX+; no optical-out position exists for those products, so
  their Optical row is gated off. Digiface Dante, Digiface
  Ravenna and Multiface Dante keep the no-change rule: no
  clock-source setter is decoded for them. Digiface AVB sends its
  clock field through the network-driver form (mask `0x00f8`,
  DIGIFACE-AVB-PROTOCOL-SPEC.md §7).
- The `clock_writable` capability flag gates the picker. It is true
  on the UC, UCX, Babyface classic/Pro profiles, on the packed
  UFX, Fireface 802, UCX II, UC II and Babyface Pro FX profiles,
  on the eleven MADIface-driver packed profiles above, and on
  Digiface AVB.
  Every other packed profile is false, so the picker is read-only
  there.
- Closed: the packed EP0 clock-write encoding behind the SyncRef
  values on both driver families. Per-name field values and masks
  are stated in FIREFFACE-USB-SETTINGS-PROTOCOL-SPEC.md §5 and in
  each device specification's clock section. Hardware confirmation
  on one packed unit per covered class remains a verification
  item, not a capture request.

## Verified: populations that already vary per device

- Clock source names (list only; write path defective above).
- Sample rate list comes from the backend profile list. Digiface AVB
  offers exactly six rates (44100, 48000, 88200, 96000, 176400, 192000);
  every other profile offers the shared nine-rate table. The
  device-profile specification states this per-profile law.
- Reverb type picker: 15 names current generation, 7 legacy. Generation
  by product and version: UFX ≥160, UCX ≥25, HDSPe MADI FX ≥24,
  MADIface XT ≥36, FF802 ≥8, any other product always current. Products
  never measured under the default-current rule: Babyface Pro FX,
  UCX II, UC II, Multiface III/Dante, Digiface AES. Needs-capture.
- Control Room Assign output pairs, Talkback/Listenback/External inputs,
  Quick-view source and destination, device picker: derived from the
  served device channels and order. Correct shape.

## Presence-gated rows with hardcoded lists

- Optical output format `ADAT/SPDIF`: row gated by `caps.optical_out`.
  List is a fixed two-way table. Population correct where present. The
  packed backend writes bit 10 of register `0x10` on the five
  settings-law products. The row is gated off on UFX II, UFX III and
  UFX+: no optical-out write position is decoded for them.
- Single-speed word clock and word-clock termination: rows gated by
  `caps.word_clock_single_speed` and `caps.word_clock_termination`.
  The packed backend writes bit 6 of register `0x10` for
  single-speed on the Fireface settings products and bit 7 on the
  MADIface-driver UFX products. Termination writes register `0x17`
  bit 0 on UCX II and UC II, and register `0x10` bit 9 on UFX II,
  UFX III and UFX+; no termination row stands on UFX, Fireface 802
  or Babyface Pro FX.
- SPDIF Consumer/Professional: row gated by `caps.spdif_professional`.
  Fixed two-way table. Population correct where present. The packed
  backend writes bit 7 of register `0x10` on the five settings-law
  products and bit 8 on the MADIface-driver UFX products.
- Device-sheet reference rows (Line In/Line Out/Phones): rows gated by
  `caps.global_line_refs` (UC plus the five packed settings-law
  products). Lists and codes are the UC code maps. UCX uses different
  maps. The packed backend writes the `0x17` reference fields.
- Channel reference pickers: shown under `caps.input_level`. The list
  `LoGain/+4dBu/-10dBV` is hardcoded. Which served units have a LoGain
  position is not stated per profile. Needs-capture for UCX II and
  UC II, the other units with a Level operation.
- Reference grouping differs per specification: UCX per-input for
  inputs 3/4 and one group above 4; UC one group over 8 inputs;
  MADIface Pro outputs have no reference selector. The GUI grouping
  follows capability flags, not a per-profile table.

## Hardcoded-global selectors with no device gating

- EQ strip band types: decode answer, implemented. One selector law
  for every backend that has EQ and every product: band 1
  Bell/Low Shelf, band 2 Bell, band 3 Bell/High Shelf. No High Pass
  is offered on band 1 and no Low Pass on band 3 (both type fields
  cap at descriptor maximum 1.0; the four-entry name tables are
  truncated by the range). The band 3 register value Low Pass (2)
  stays displayable and writable through scenes and remote
  commands; only the selector does not offer it. The OSC surface
  keeps its own device-dependent choice law (OSC-SPEC §7.2).
- Room EQ (9-band output DSP) is a different selector set. Band 1 codes
  Bell/Shelf/High Pass/Low Pass. Bands 8 and 9 codes Bell/Shelf/Low
  Pass/High Pass. Bands 2–7 have no type field. Decode confirms
  exactly this order on all three selector bands (properties
  `0x52`..`0x54`), matching the model law already in the
  specifications. Presence is version-gated per product (for
  example UFX II > 0x0e, FF802 fw ≥ 0x1c, MADIface USB ≥ 0x20,
  MADIface XT ≥ 0x35). No Room EQ type picker was found in the GUI
  inventory; only the snapshot option `load_room_eq_with_snapshot`
  exists. Status: open, needs a GUI surface decision before
  population work (TODO I1).
- Echo types `Stereo Echo/Stereo Cross/Pong Echo`: fixed table in the
  specifications on every profile. Hardcoded list matches. Kinds 0 and
  2 are inferred, only kind 1 confirmed. Needs-capture remains.
- Assign destinations: done. The list derives from the profile facts
  (`speaker_b` global, `phones_paths` count) over the fixed destination
  index space. Handlers and the Control Room panel read the same
  derivation.
- Cue targets: done. The list derives as Main plus every Phones
  destination except the last Phones path. On the current four-path
  profiles that is Main, Phones 1, Phones 2, Phones 3.
- Settings tab strip: done. The Control Room tab follows the same
  capability law as its menu entry. The host pages exist on every unit.
- Reset Mix submenu: ten entries, no gating. Decode answer: no gate
  exists on any product; all entries always stand. TotalControl's
  ungated ten-entry menu matches. Closed without captures. The
  Room EQ tail exclusion in the without-Room-EQ resets (tail block off
  for products 9, `0x1e`, `0x21`, `0x27`, `0x2c`, and `0x29` by the
  default branch) maps onto the TC server codes 1/7 and 5002/5003 only
  at field-range level; TC serves no Room EQ reset pass there. That
  mapping stays open under TODO J10.
- OSC protocol radios `RME 1.96, RME Global`: hardcoded. Decode
  answer: no per-product Global-vs-1.96 gate exists; the dialect is a
  session preference, so the GUI radios correctly stay global.
  Closed without captures.
- EQ factory preset names and the 16 preset slots: host-side preset
  tables, not device registers. Global population is defensible.
  Recall onto a unit without EQ is already gated by the EQ panel
  capability.

## Shared range laws sourced from UCX

- Dynamics and Auto Level ranges: UCX manual values, applied to every
  Dynamics-capable profile (UCX, UFX family, FF802, UCX II, Babyface
  Pro FX). Decode answer: one shared descriptor template serves every
  class and no per-class patcher rewrites the dynamics min/max/step,
  so the UCX-shaped ranges are the law on all Dynamics-capable
  profiles. Closed without captures.
- Reverb generation: decode answer. Products `0x22, 0x23, 0x24, 0x25,
  0x26, 0x2b` are omitted from the threshold law and take the current
  fifteen-name generation by the default branch. The core law already
  matches exactly. Closed without captures.
- Echo kind mapping: decode answer. `0 Stereo Echo, 1 Stereo Cross,
  2 Pong Echo`. Closed without captures.
- InputLevel codes and Instrument sensitivity seeding: UCX register
  law, applied generically. Babyface backend rejects sensitivity.
  Field-4 picker lists: done by decode. The per-product input lists
  (UCX II/UC II and Multiface III/Dante/UFX III `+13/+19 dBu`, Babyface
  Pro FX `+4/+13 dBu`, the 802/UFX II/UFX+ pair-control lists, template
  elsewhere) are in the device-profile specification §8. The GUI
  picker reads the backend's offered list and the setter accepts
  exactly its codes, writing raw field 4 on packed profiles. The UCX
  5-8 group register stands only where no per-input list stands.
  Per-output Level Range lists are recorded in the same section; no
  per-output surface exists yet (the output dropdown is the global
  reference groups). Open: which pair control drives the even channel
  on the asymmetric 802/UFX II/UFX+ lists (unit capture decides).
- Low-cut slopes 6/12/18/24 dB/oct: fixed table in the specifications.
- Sample rates: decode answer. No per-model rate list exists in the
  mixer application; the nine rates 32-192 kHz stand on every profile
  except Digiface AVB, whose network clock domain offers exactly six
  rates. Implemented per profile and stated in the device-profile
  specification and the Digiface AVB specification §7. Other
  Df/CHM profiles keep the nine until unit evidence says otherwise.
  Closed without captures, unit confirmation pending.
- DSP load weights: fitted on UCX only. Every other profile is zero.
  Safe today (reports no load), not a population defect.
- Installer descriptor triples: decode answer. The 24-entry table of
  descriptor index, code and default float is consumed only by the
  settings-descriptor installer. No TotalControl action follows.
  Closed.
- CUSBH19 flush: decode answer. The packed flush covers only products
  `0x22` and `0x23`; UC II (`0x24`) and UCX II (`0x25`) take the generic
  queued flush. The UCX II and UC II specifications already state the
  queued flush. No correction needed. Closed.
- Trait-default capabilities: a backend that does not override
  `capabilities()` inherits defaults with EQ and FX-adjacent flags
  true under `protocol_features`. Every profiled backend overrides.
  Keep the override requirement explicit in review.

## RME per-device differences established in the specifications

- Clock source lists and SyncRef codes differ per family. Internal is
  SyncRef 0 on most packed classes, 4 on Digiface AES, 8 on UcBf.
  Babyface Pro FX uses 0/4 where classic/Pro use 8/2.
- EQ, dynamics and FX presence differs by class: full block on
  UcxUfx, UfxP and parts of UsbH19; no EQ/dynamics/FX on UC and UcBf
  (except Babyface Pro FX in UsbH19); output-only EQ shapes on
  Digiface AES and Multiface III/Dante with no output-DSP block.
- Loopback is one of only four output operations on Digiface USB
  template profiles (Df and CHM classes). Babyface classic has no
  loopback operation.
- Dante-family network clock controls live in network dialogs, not in
  the mixer clock source list. Multiface Dante, Digiface Dante,
  Digiface Ravenna and Digiface AVB list Internal only as mixer clock.
- Profile reuse is extensive: UFX II/III/Plus and FF802 reuse UFX
  operation sets; Df profiles reuse the Digiface USB operation sets
  verbatim; MADIface Pro reuses Babyface Pro sets. Reused sets are
  inheritance, not measurement. Each reuse is a capture candidate
  where the specifications are silent.

## Proposed shared-layer fix

1. Every enumerated selector becomes a profile-owned table of
   name-plus-code entries: clock sources first, then strip EQ types,
   Room EQ presence and codes, reference-level positions per profile.
2. The profile table is the only declaration. GUI populations and
   setter validation both read that one table. A name the picker
   shows must be a name the setter accepts, by construction.
3. Presence gating (settings tabs, assign destinations, cue targets)
   derives from the same profile operation/global sets in one law.
4. Specification updates land in the same change: device-profile
   schema, GUI specification, manual.
5. Unverified entries stay open here as capture requests. No invented
   options, following the EQ Off removal in `0d3a2a1b`.

## Order of work

1. Clock source gating: done (above). The packed EP0 write encoding
   is decoded and implemented on both driver families; unit
   confirmation per covered class stays a verification item.
   Remaining clock open items: network-driver register `0x10` bit
   names. Closed by decode: the Digiface AVB per-name clock modes
   (0 Internal Clock, 1 Word Clock, 2-15 Input Stream 1-14; the
   profile now lists them and the picker is writable there), and the
   MADIface DDS divider send location — neither the MADIface
   driver nor its applet computes or sends a divider; the stored
   DDS frequencies are persistence-only state (scratch verdict in
   `madiface-usb-driver/NOTES.md`).
2. Settings tab gating and Assign/Cue derivation: done.
3. Strip EQ type conflict and Room EQ codes: done by decode (above).
   The Room EQ editor surface itself stays open under TODO I1.
4. Sample rates per profile and Reset Mix menu gating: done by
   decode (above). Dynamics ranges and the OSC surface are closed by
   decode (above). Remaining: the Room EQ tail-exclusion mapping
   under TODO J10, and the pair-side assignment of the asymmetric
   input Level Range lists (unit capture decides).
