# Simulated device at the word boundary

Status: design assessed 2026-12-27. Firmware unpack complete (bench
inventory outside the repository). Implementation not started.

## Question

Can a simulated device stand in for each packed-word unit class well enough
to develop and test the GUI and the startup seeding without hardware?

## What the firmware packages establish

- Both vendor flash packages were unpacked and every image was identified.
- The packed-word mixer and USB logic lives in FPGA fabric. The main,
  fallback and class-compliant images of every packed unit are FPGA
  bitstreams (sync word present; bitstream payloads are compressed frames).
- The DSP images are SHARC containers. Their strings name the effects
  (reverb, echo, parametric EQ bands, crossfeed, headroom). They carry no
  mixer word protocol.
- The one raw ARM image decoded so far is a front-panel controller. It
  carries a full local parameter model (descriptor table and scaled value
  store in RAM) mirroring the unit's mixer parameters for panel editing:
  setup recall 1–6, encoder assignment, main and phones EQ/LC and mute
  flags derived from a polled FPGA status word. It polls that status word
  each cycle and reports an SPI error after repeated failed polls, so a
  local SPI link to the FPGA fabric exists in this firmware. The transfer
  routine itself is not decoded yet. The ARM carries no USB or packed-word
  transport and no audio or DSP function.
- No USB descriptor text exists in plaintext in any FPGA image.

Three consequences follow.

1. Exact device behaviour below the word boundary (clock lock, descriptor
   bytes, tail readback addressing, matrix send packing) is inside the FPGA
   fabric. Recovering it needs bitstream-to-netlist recovery. No local
   tooling for that recovery is confirmed. A capture decides those items
   directly (TODO I5, I6, I7), so netlist recovery is not the route.
2. A simulation at the packed-word boundary loses nothing for mixer state.
   The whole mixer state is reachable as words, and the word laws for the
   three packed classes are decoded.
3. The fallback and class-compliant images confirm that one unit carries
   several personalities. The simulation needs the same switch the mock
   device already has (`protocol_features`).

## Mechanism classes the simulation must cover

The profile table already names each unit's startup capture. The simulation
covers the same four cases. It must not invent a fifth.

| Case | Decoder | Units | Simulation form |
| --- | --- | --- | --- |
| Word dump, paired words | UcxUfx | UCX, UFX, 802 | Cell store plus dump emission. This class already has a hardware backend. |
| Word dump, packed | UsbH19 | UCX II, UC II, AES, Multiface III/Dante, Babyface Pro FX | Cell store plus dump emission. |
| Word dump, packed | UfxP | UFX+, UFX II, UFX III | Cell store plus dump emission. Matrix send packing stays open (TODO I6). |
| Word dump, packed | Hm, product `0x08` only | MADIface XT | Cell store plus dump emission. |
| No dump | none | CDF units, remaining Hm units, Babyface classic/Pro, MADIface Pro, UC | Trait-level mock only. Word-level simulation waits for the CDF flush law (TODO I10). |
| Device settings | none | UC | Trait-level mock only. |

## Design

One word-level simulator per decoder class, in the core crate, beside the
decoder it mirrors. It reuses the existing descriptor tables. It duplicates
no law.

- **Cell store.** One stored value per labelled field, keyed by the same
  labels `label_word` produces. The store starts from the descriptor
  defaults of the profile, the same defaults the host uses for a unit
  without a dump.
- **Dump emission.** On connect the simulator emits the stored cells as a
  word stream in the order the specs state for a startup transfer: channel
  words, matrix records, output DSP block, settings words, version word,
  completion sentinel. Packed classes set the parity bit. The emitted
  version word selects a stated firmware version, so version-gated fields
  are exercised by choosing the version.
- **Write acceptance.** Words written by the host go through the same
  classification and labelling path as received words. Each accepted word
  updates the cell store. The scene update path (`apply_packed_records`)
  then runs unchanged.
- **Round trip.** The defining test: seed a scene, encode it through the
  simulator store, emit the dump, decode it into a fresh scene, and require
  equality. The test runs per decoder class and per profile in the class.
- **Front-panel moves.** The simulator queues drained moves the way the
  real backend reports them. The mock device already has `simulate_*`
  entry points for this.
- **Meters.** Synthetic meters, as today. Meter page selection stays a
  host-side law.

The existing trait-level mock device stays the home of topology,
capabilities and gated UI behaviour. The word-level simulator wraps it: the
mock holds the channels, the simulator holds the word store and translates
between the two through the shared descriptor tables.

## Per-class open points the simulation must not paper over

- **UfxP matrix send packing** is unverified. The simulator accepts matrix
  records in the received form. It does not define a send form. Step 5
  emission for UFX II waits for the deciding capture or disassembly
  (TODO I6).
- **Input-mix tail readback addressing** is undecided. The simulator emits
  the tail words at the stated send addresses. It does not assert a
  readback law.
- **Write-side status transform** for settings fields `0x15`/`0x16` is
  undecided. The simulator stores the wire value the host sends. It applies
  no transform.
- **CDF and dump-less Hm units** have no decoded flush law. For these the
  simulation stays at trait level until TODO I10 closes. Claiming a word
  form for them now would invent protocol.

## What the simulation cannot test

- Kernel transport, USB enumeration and descriptors (TODO I7).
- Audio streaming and clock lock on hardware (TODO I5).
- The measured startup dumps themselves (TODO I8). The simulator proves
  the host laws are self-consistent. A measured dump proves they match a
  unit.

## Build order

1. UsbH19 simulator plus round-trip tests. The decoder and seeding for this
   class are complete.
2. Hm simulator for product `0x08`, round-trip tests.
3. UfxP simulator, round-trip tests over the receive form only.
4. UcxUfx simulator against the existing hardware-verified backend as the
   reference case.
5. CDF and dump-less classes join when their flush law is decoded.

Each step lands with its round-trip tests in the same change. No step
changes production behaviour.
