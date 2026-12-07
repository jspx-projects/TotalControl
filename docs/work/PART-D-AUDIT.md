# Part D audit — cross-model coverage

Status: audit of the mixer stack for every model the server serves. Local
captures and trial logs stay outside the repository. This note records the
verified findings, the fixes in this change, and the open items.

## Models served by the Remote mixer

The server serves two models:

- Fireface UCX (`mixer_profile::UCX`, core `profiles::ucx`);
- Fireface UC (`mixer_profile::UC`, core `profiles::uc`).

The Babyface-classic has a core device backend and a core profile. The server
has no Babyface device variant, no server profile, no driver map and no
`--model` value for it. The Remote mixer does not serve that model.

## Verified defects and fixes

### 1. Total Reset re-applied a stale individual mute (fixed)

A client mute followed by Total Reset left the output muted. The field pass
wrote `mute = false` to the device. The settings pass then wrote the block-3
mute-group flags, and the Group row's `GroupMute` law recomputed every channel
mute as `individual OR group_override`. It read `individual` from the typed
model, which still held the client mute because the final `Reconcile` had not
run. The law wrote the mute back to the device, and `Reconcile` confirmed it.

Fix: `reset_channel_fields` adopts the device mutes into the typed model after
the field pass and before the settings pass. Regression test:
`total_reset_unmutes_an_output_after_a_client_mute`.

### 2. A mock ignored `--model` (fixed)

`Device::open_model("mock", model)` always opened a UCX mock. `--model uc`
therefore served a UCX with a UC state document. Fix: the mock branch opens
the requested model and `default_name` reports the matching unit name. Test:
`a_mock_opens_the_requested_model`.

### 3. A typed document was not tied to its device model (fixed)

The document writes `profile.model`. The parser discarded it. A UCX document
loaded on a UC passed validation because both models use the same 18-channel
port list, and the loader materialised the UC's EQ/dynamics defaults over the
UCX document. Fix: the parser carries the model and `load_live_state` rejects
a document written for another model. Test:
`a_live_state_document_is_tied_to_its_device_model`.

## Verified defects, open

### 4. Babyface-classic has no server profile or device variant

`mixer_profile::for_device` returns the UC profile for every model that is not
"Fireface UCX". `Device` has only a mock and a Fireface variant, and the
Fireface model enum has `Uc` and `Ucx`. The server binary offers `ucx`, `uc`
and `auto`.

A Babyface served through `CoreBackend` would be described as a UC: 18 inputs,
18 outputs, 18 playback channels, UC port identities, UC preamps, UC globals,
UC monitor paths. Its 10/12/12 topology and pair routing are not represented.

This is a feature gap, not a regression. Closing it needs a server profile, a
device variant, pair-routing action and reset rows, and a device or capture
for the Remote served set.

### 5. Profile state facts are not enforced by the read projection

`DeviceProfile::state` (`StateFacts`) is read nowhere outside
`mixer_profile.rs`. `mixer_projection` treats a driver row of
`DeviceWrite::Unsupported` as `Authority::Host`, so the field is served. The
UC profile declares FX send, FX return and Auto Set absent.

A UC mock serves Auto Set and FX return; FX send is absent. The reference UC
served state decides which of those leaves the UC host serves. No UC capture
is available in this checkout. The GUI hides the controls from the core
capabilities, so the visible surface is gated.

### 6. Reset extras write width, M/S, phase and FX on every model

`reset_channel_extras` writes those fields unconditionally. The range pass
correctly no-ops when the channel has no EQ or dynamics object. On the UC the
extra fields have no control; on a Babyface the reset would assert values the
unit cannot hold.

### 7. Reset routing ignores pair routing

`ResetStep::Routing` clears cells and writes a diagonal matrix. A pair-routing
backend implements the pair fader and refuses matrix cells. The postcondition
check accepts the diagonal and the reset is reported as applied. The served
cell store and the unit then disagree for the non-diagonal sends.

### 8. Preset families are one DSP table

`PRESET_FAMILIES` contains only DSP properties. A UC store keeps an empty
preset and returns success. The block-5 preset slots are one constant for all
models.

### 9. UC monitor paths come from the UCX table

The server UC profile uses `UCX_MONITOR`: Main, Main B and Phones 1..4. The UC
has one Phones pair. The projection serves three permanently unassigned phones
paths. The core profile parity test does not compare the monitor table.

### 10. Present channels use the UCX ADAT lane model

`present_channels` filters ADAT lanes on whatever channel list the profile
holds. The Babyface optical pair can be S/PDIF in the same port. The identity
of the present set is derived from the UCX lane model.

## Randomised Total Reset trials

`tm-diff --reset-trials <n>` runs the trials in one process. Each trial applies
ten random actions to the reference TotalMix FX and the TotalControl mock,
sends Total Reset to both, and compares the full served state.

The reset is applied once. The trial reads the postcondition after the
protocol's delta stream quiesces. The harness does not re-send the reset.

Seed base 1: **98 of 100**. Trials 47 and 50 differ in the split-pair class: an
output pair that the campaign split stays split on the reference after the
reset, with the `-293.98` off sentinel and the split Main fold. The model joins
the pair. Seed base 1000 stopped at trial 60 on a reference set
acknowledgement.

An earlier run with a reset retry reported 100/100. That retry is removed. One
of its first-attempt failures (seed 1000, trial 2) replayed clean three times,
so that one was a reference timing race. Trials 47 and 50 recur, so they are a
deterministic split-pair difference and the next decode/capture item.

The mid-campaign action comparison still reports small pan/level residuals.
Those are action-law residuals, separate from the reset postcondition.

The reference scene was saved before the run and restored after. The restored
served mixer and labels match the save. Sixty opaque block-5 tail bytes are not
accepted as set records outside a full-state restore, so they remain at the
reset value. They carry no mixer state. The desk note marks the scene
disposable.

## Verification

- `cargo test -p totalcontrol-core --lib --features alsa`
- `cargo test -p totalcontrol-mixer`
- `cargo test -p totalcontrol-server --lib`
- `cargo test -p totalcontrol-gui`
- 100 randomised reset trials against the reference UCX, capture order
  restored afterwards.

## Reset scope trials, second pass

The scope trials exposed two more facts.

- Family 0 (`1`, `4`, `5`, `6`, `7`) returns directly to the tail in
  `reset_mix`: no routing pass and no Main pass. The action table ran
  `ApplyMain`, which recomputed every Main row and sent it. The `1/7` scope
  rows were that corruption. The action table now has no `ApplyMain` for
  family 0. Test `reset_1_keeps_the_main_display`. `1`, `7` and `5003` are
  3/3 clean after the fix.
- The reference host runs with the `ResetBalPan` preference on. Split pans are
  0 on the reference and hard +/-1 on the model. The bench mock must run with
  `--reset-bal-pan` to match. The baseline capture's 0.0 pans are the
  preference, not only scene values.

The ASM corrected two claims in the annotated decode. The group-2 split puts
`sin((1-P)*pi/4)` on the even row and `sin((P+1)*pi/4)` on the odd row. The
group-2 join of a split source pair uses the stereo combiner `FUN_140006840`;
the both-zero path returns -65.0. The model already matched the ASM in both.

Per-code result before the family-0 fix: `5003` 20/20; `1` and `7` 12/20;
`4`, `5`, `6` 1/20. The remaining `4/5/6` class is the output-split cell class
at wire destinations 2/3 and one 0.1 dB Main row. The exact failing trial and
its recorded actions are in `docs/work/bench/data/part-d/`.

## Next item: link-reset Main fold and split cells

The per-code scope trials isolate the residual:

- `5003` is clean.
- `1` and `7` are clean apart from a Main-row reconcile of a standing
  campaign gap.
- `4`, `5` and `6` leave Main-row level and pan differences, plus
  split-destination cell differences.

The decode is `cell_main_law_ucx.c` section 5 and `reset_mix_link.c`:

- the Main display is the maximum over output pairs 0..6 (wire destinations
  2..15), floored at -65 dB;
- the pan is the arithmetic mean over the destinations where the destination
  pair or the source pair is linked;
- a link transition writes the link through `model_setter`; a no-change link
  does not rebuild the cells;
- a join folds a linked source pair and removes the +6.02 dB display offset at
  a linked destination;
- a split writes hard -1/+1 (preference off) and stores the pair-sum offset at
  a split destination;
- a mono source into a split destination uses the sine split.

The model implements these in `normalise_source_pair`,
`normalise_output_pair` and `main_display`. The trial finds a remaining
difference from a random pre-state. The next step is to reproduce one failing
trial's action sequence from its report in a unit test, then compare the cell
store after each action and after the reset. The law changes only after that
comparison.

## Recommended order

1. UC capture of the served state; settle the FX/status leaf set and the
   monitor path table.
2. Babyface-classic server profile and pair-routing rows.
3. Preset and block-5 tables per profile.
4. Remove the old action path after the per-family differential passes.
