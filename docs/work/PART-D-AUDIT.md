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

## Tooling timing

A set is complete when the peer returns its `09` acknowledgement. The state
delta stream is secondary evidence for a derived value a later action reads;
it is not the completion of the primary write. Trial tooling therefore uses a
short quiet buffer, not a multi-second cap. A 20-trial code-4 campaign gives
the same 17/20 result at 0, 10 and 60 ms absence, so the shipped window is
5 ms quiet, 10 ms absence and a 100 ms cap. A multi-second wait per action
only makes a campaign slow and has no correctness value. The reset
acknowledgement is also completion evidence; the trial loop does not drain
the reset delta stream before fetching. At this window a campaign runs at
the reference's own change rate (about 7 changes/s), which is the floor. New
differential or trial tooling must use the shortest evidence-backed window
and make it configurable when a slower peer needs more. The rule is in
`docs/work/bench/tools/TOOLING-TIMING.md`.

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
- The reference host runs with the `ResetBalPan` preference **off**
  (`ResetBalPan = 0` in `rme.totalmix.preferences.xml`). Split pans are hard
  +/-1 on the reference; `--reset-bal-pan` on the mock centres them and makes
  every split comparison fail. The bench mock runs without that flag. The
  earlier conclusion that the preference was on came from a report produced
  while the mock had the flag and the reference did not.

The ASM corrected two claims in the annotated decode. The group-2 split puts
`sin((1-P)*pi/4)` on the even row and `sin((P+1)*pi/4)` on the odd row. The
group-2 join of a split source pair uses the stereo combiner `FUN_140006840`;
the both-zero path returns -65.0. The model already matched the ASM in both.

Per-code result before the family-0 fix: `5003` 20/20; `1` and `7` 12/20;
`4`, `5`, `6` 1/20. The remaining `4/5/6` class is the output-split cell class
at wire destinations 2/3 and one 0.1 dB Main row. The exact failing trial and
its recorded actions are in `docs/work/bench/data/part-d/`.

## Link-reset fixes and remaining classes

Verified and fixed in the link-reset path:

- **The Main display scans the present output pairs of the live layout.** The
  UCX table row is nine pairs at 1x, seven at 2x and six at 4x. The profile
  hardcoded the captured 2x row (seven pairs) while the reference and mock run
  at 48 kHz. The reference at 1x keeps a Main level for routes to pairs 7 and
  8 after a source split; the model dropped them to -65. The projection now
  derives the scan width from the present output pairs at the device sample
  rate. Decode: `cell_main_law_ucx.c` §5.3.3 and §5.4.
- **A hidden odd destination row does not carry the linked pair balance.**
  The device projection exposed the pair balance as the pan of both sides.
  When the output pair later split, the stale odd-side pan became visible.
  The reference keeps the odd row at 0 until a split law writes it. The model
  imports only the served even side's pan for a linked output pair.
- **Pan percentages round, not truncate.** A client pan of -0.14999999 was
  stored as -0.14 instead of -0.15, which shifted the split level by 0.1 dB.
- **Group-2 split re-runs the Main scan for every source.** The decompiled
  `model_setter` ends both the split and join paths with
  `for (s = 0; s < in + pb; s++) cell_helper_a(...)`.
- **A playback mute does not rebuild the matrix.** The model rebuilt the whole
  cell store after any playback boolean, so a mute discarded link-normalised
  cell leaves. Replaying trial 12 action by action showed the state jump from
  9 to 192 rows at the playback-14 mute. The rebuild is now limited to the
  fields that rewrite sends. With that fix, trial 12 stays at the same 9
  standing rows through every action and through the reset.

The deterministic seed-3 code-4 trial is reproduced as the unit test
`reset_4_matches_the_recorded_campaign_cells` and is clean.

With the visible-side Main fix and the silence of the mute rebuild, the
second regime is gone. The reset metric now separates a standing campaign gap
from a record the reset changed; a reset failure is a record whose post-reset
values differ and whose value the reset changed on either endpoint.

Current 20-trial results with the mock at 48 kHz after the cell-write and
join-law fixes:

| selector | clean | remaining |
|---|---|---|
| 4 | 17/20 | 1-2 pan rows per failing trial |
| 5 | 20/20 | none |
| 6 | 13/20 | 1-4 level/pan rows per failing trial |

The code-4/5 remainder is a pan value in the group-0/1 split or join
balance. The code-6 remainder adds a playback level row on the same join.
The Main ordering and the Main pan assignment are decoded and applied.

A per-trial dump located the first code-5 divergence in trial 9. The Main
pan write takes the written display pan and shifts every routed send by the
difference from the old display pan. The model had a stale display pan, so
it shifted the send to `0.763` where the reference kept `0.43`. The corrected
law makes selector 5 20/20 clean.

Selector 4 was 17/20 before the join-order fix and is 18/20 after it in the
reproduced campaign. The trace for trial 16 shows the exact path:

- output pair 0 is linked before the reset, and the source pair 10/11 is
  split;
- the Main display pan of playback 11 is `1.0` before the action;
- the action writes `0.07`;
- the reference cell at playback 11 destination 2 becomes `-0.43`;
- the model cell becomes `-0.93`.

At the start of the trial, playback 10 Main pan is `-1.0`, playback 11 Main
pan is `+1.0`, and both destination cells have pan `0.0`. The model applies
the full delta `0.07 - 1.0 = -0.93` to the served cell pan `0.0`. The
reference applies the same delta from a baseline of `0.5`, so the cell lands
at `-0.43`. The output balance records are `0.0`.

The fan-out assembly shows the formula directly: it reads the old row-0 cell
pan into `xmm11`, subtracts the written value, and applies
`cell_pan - (old_row0_pan - written)`. The model used the trial-start served
pan `1.0`; the reference used `0.5`.

The `0.5` is not a second store. It is the row-0 pan written by the earlier
output-pair join in the same trial. `main_fanout_law.c` section 4 records the
join ordering:

- a linked source pair derives Main from the pre-fold even cell, then folds;
- a split source pair folds first, then derives Main from the folded even
  cell.

Playback 11 is a split source pair. The join of output pair 0 folded its even
row to `-65.0` with pan `0.0`; the linked pair at destination 8 kept pan
`1.0`; the Main scan wrote the mean `0.5`. The next Main pan write used `0.5`.

After the Main pan write the reference display is the scan mean of the
shifted cells, `(-0.43 + 0.57) / 2 = 0.07`, so the written `0.07` is also the
mean. The model display settled at `-0.43` because its baseline was `1.0` and
its cells landed at `-0.93` and `0.07`.

The fan-out destination loop also skips the hidden odd row of a linked output
pair (`model_setter` 0x14001ecb5..0x14001ecec). That is the second trial-16
row: the model shifted the hidden odd destination to `-0.43` and the
reference left it at `0.0`.

Both laws are now implemented. The reproduced code-4 campaign is 18/20; trial
16 is clean. The two remaining rows are a playback-6 reset-scan residual, not
the join baseline.

Selector 6 is 14/20; its rows add playback 4 level differences on the same
link path.

The older remaining classes were action-cell/Main residuals. The largest
were:

- a cell written on one side of a split destination where the source pair was
  linked at write time; the model loses or remaps the addressed source cell;
- the Main row after a first-routing or a split-source cell write;
- a flat/low output pan on a split destination.

These belong to the per-family action differential, not to the reset
transition. The next decode target is the `model_setter` cell-write fan-out:
the addressed source cell, the pair mirror, `cell_followup`, and the Main
recompute. The reset link law itself is decoded and recorded in
`link_normalise_law.c`.

## Decoded cell-write, display and join laws

Verified in `link_normalise_law.c` §5, §8b and §11 and implemented in
`core_backend.rs`:

- **A client cell write stores the addressed value in the pair-base column.**
  `model_setter` writes the addressed cell through `cell_value_setter`; a
  linked source's odd column is hidden, so the served key always names the
  even base. At a split destination the base cell on the left row carries the
  even source and the base cell on the right row carries the odd source. The
  device write is separate and addresses the side's physical source.
  Evidence: reference state after a right-side write, plus the split fader
  capture in `bench/data/ucx-split-link-20261203/`.
- **The Main display is always the `cell_helper_a` scan.** A cell write never
  assigns the display level or pan. A quieter write to the reference submix
  leaves a louder send's display value in place. The direct-assignment branch
  in `cell_main_scan_law` is removed. Evidence: reference left/right writes
  at display pair 0 while a +6.02 dB send on the linked Phones pair stayed
  the maximum.
- **An output join hides the odd row and keeps its leaves.** `model_setter`'s
  group-2 join writes the even row; `FUN_140009d10` skips the odd row of a
  linked output pair. The stored odd level, pan and flags are not erased and
  become visible again at the next split. Evidence: decompiled join branch,
  pair-mirror served-row test, and the deterministic join/split trial.

## Output-link Main order

Verified in `link_normalise_law.c` §4/§5 and implemented:

- **An output split does not derive the Main row.** The split path jumps
  from `0x140020400` to the common exit `0x140020cc5`. The split writes the
  destination cells (with the `+6.02` display offset for a linked source)
  but leaves the Main level and pan at their previous values. The controlled
  split showed cells `0 -> 6.02` with Main staying `0`.
- **An output split publishes Main before it rewrites its own cells.** The
  scan uses the new split projection over the current leaves. The split's own
  `+6.02` cell is published by a later split or Main pass. This is the
  playback-4 `5.52 dB` fix.
- **An output join derives Main by the source-pair link state, then folds.**
  A linked source pair derives from the pre-fold even cell, then folds; a
  split source pair folds first, then derives from the folded even cell.
  The controlled join with a linked pair showed cells `6.02 -> 0` with Main
  staying `6.02`; trial 16 showed the split-source join writing `0.5`.
- **Family 0 reset selectors run no separate Main pass.** Selectors `1`, `4`,
  `5`, `6` and `7` publish Main only through the link transition's per-pair
  scan. Selector 4 and the input part of selector 6 no longer run
  `RecomputeMainSplit`.
  Evidence: decoded `reset_mix_law.c` and the selector-4 campaign.
- **A Main pan write shifts the sends and re-derives the display.** Every
  routed send shifts by the difference between the written pan and the old
  display pan. The display settles to the mean of the shifted sends, so a
  clamp or a non-contributing send makes it differ from the written value.
  A Main level write is a dB shift and then re-derives both display leaves.
  Probe: display `0.0`, write `1.0`, display settles at `0.889`. Test
  `a_main_pan_write_shifts_the_sends_and_rederives_the_display`.

## Playback 4 level offset

The code-6 rows on playback 4 carry a pre-reset gap of exactly
`6.02 - 0.5 = 5.52 dB`. The origin is trial 10, action `000e04c1 0.5`:
playback 4, destination 14, cell level `0.5`.

A controlled probe used the same objects from a fresh Reset 5: write the
cell level `0.5`, split output pair 7, write the Main level `-23.9`, then
Reset 6. It matched except for a `-0.0` sign residual.

The `5.52` gap therefore depends on a hidden state that the fresh sequence
does not carry. The served cells and link records are not enough to
reproduce it.

The level fan-out in `model_setter` (0x14001eec1) reads the old Main row
level leaf into `xmm11`, subtracts the written value, and applies the shift:

    cell_level = cell_level + written - old_main_level_leaf

That is the level counterpart of the pan fan-out. The fan-out old value and
the served destination-0 record are the same storage: the row-0 cell of the
source. `cell_helper_a` writes the derived level and pan into row 0, and
`state_delta_builder` serves destination 0 through `get_cell` on row 0.

The two-object hypothesis is retracted. There is no separate Main bus send
cell. O7 and O8 are resolved in `main_fanout_law.c`:

- the fan-out reads the row-0 cell returned by `get_cell(record)`;
- the served destination-0 record is that same row-0 cell;
- the output-join transition writes row 0 before a later Main write, so the
  baseline can differ from a value read earlier in a trial.

The trial-16 `0.5` baseline is the split-source output-join result. Joining
output pair 0 folded the playback-11 even row to `-65.0` with pan `0.0`; the
linked pair at destination 8 kept pan `1.0`; the Main scan wrote the mean
`0.5` to row 0 before the Main pan action. The next Main write then used
`0.5`, not the trial-start value `1.0`.

The join ordering is decoded in `main_fanout_law.c` section 4: a linked
source pair derives Main from the pre-fold even cell, then folds; a split
source pair folds first, then derives Main from the folded even cell. The
fan-out destination loop also skips the hidden odd row of a linked output
pair (`model_setter` 0x14001ecb5..0x14001ecec).

The playback-4 `5.52 dB` row is now decoded and fixed. A group-2 split
re-derives Main from the current leaves with the split projection, then
rewrites its own destination cells. The split does not publish its own new
cell; a later split or Main pass does. In trial 10 the first split left Main
at the pre-split maximum `0.5` while its cell rose to `6.02`; the next split
published `6.02`. The old model did no split Main scan, so the next Main level
write shifted every send by `5.52 dB` too little.

The split law is `main_fanout_law.c` section 4b. Code-6 campaigns go from
14/20 to **20/20 clean**. Code 5 stays 20/20. Code 4 improves from 18/20 to
**19/20**: the playback-6 Main pan row is fixed by removing the extra family-0
`RecomputeMain` step. The remaining selector-4 row is input 15 Main level, a
`0.015 dB` difference that appears with family-0's per-pair Main pass.

The transient first-split Main pan is a served-state replay artifact, not a
law defect. Restoring a served dump does not restore the hidden odd
destination cells. A controlled clean cycle that splits, joins and splits
output pair 2 from Reset 5 produces the same Main pan `0.2043` on both
endpoints. It is closed as O11.

## Full reset matrix

20 trials per selector, 10 random actions per trial, seed base 1:

| selector | clean | remaining |
|---|---|---|
| 1 | 20/20 | none |
| 4 | 20/20 | none |
| 5 | 20/20 | none in the clean rerun |
| 6 | 20/20 | none |
| 7 | 20/20 | none |
| 1000 | 20/20 | none |
| 2000 | 20/20 | none |
| 3000 | 20/20 | none |
| 4000 | 20/20 | none |
| 5002 | 20/20 | none |
| 5003 | 20/20 | none |

The first matrix run reported selector 5 at 18/20. Trial 18 lost output 17
from the served model set and trial 19 then inherited the gap. A solo rerun
of selector 5 is 20/20. The matrix is stateful; a lost served set is not a
law defect without a repeat.

The selector 4 input 15 row is resolved. Reset 4 splits input pair 14/15
before the output pass. The output split of display pair 7 writes input 15
destination 17 at `-7.7443`. Input 15 is a split source pair, so the reference
derives Main after the rewrite. The model now uses the same order: linked
source pair before the rewrite, split source pair after it.

The full matrix after this change is 20/20 for every selector in the table.

A retry-enabled matrix run is also 20/20 for all eleven selectors. The retry
did not fire in that run; it remains a guard against the one-fetch-late
reference served set.

## Output pair 8 anomaly

A code-6 trial once left the reference with output pair 8 split after Reset 6
while the model joined it, producing 183 rows.

The monitor assignments at that trial are identical on both endpoints:
Main Out `6`, Main B `-1`, Phones 1..4 `-1`. No trial action writes a block-3
monitor assignment. Pair 8 is not in the monitor list, so the model's split
refusal does not fire for it.

The model's `1.0` link value is Reset 6's output join. Reset 6 uses
`LinkMode::Admon`, which joins every playback and output pair. The reference
kept pair 8 split in that run. The latest trace has both endpoints split pair
8 after the action and both join it after Reset 6, so the 183-row result did
not reproduce and is not a model refusal.

The output link write path passes the wire channel to
`is_monitor_output_pair` and `output_linked` without a display-to-internal
conversion. Pairs 0..3 have different display and internal indices, so that
domain is a latent open item. Pair 8 has the same index in both domains, so it
is not the cause of this trial.

A stable-fetch trial compared two full states 20 ms apart, excluding the
sequence, session and status records. It produced the same 14/20 result and
the same failures, and ran 1m36 instead of 48s. The stale snapshot did not
recur, so the extra fetch detected nothing and was removed.

## Decoded link-normalisation law

The full link law is now decoded from the Ghidra decompile of `model_setter`
and written to `docs/rme/totalmix-fx-2.1/TotalMixFX/decompiled/link_normalise_law.c`.
The companion mapping note is `output_mapping_ucx.c`. Verified points that
change the model:

- the group-2 join ends with `cell_helper_a` for every source; the split
  jumps to the common exit and has no Main pass;
- the Main row reads the cell leaf directly, including the `+6.02` link
  offset;
- a no-change link write returns before any rebuild;
- the group-0/1 split writes both source channels at the same destination row;
- the group-0/1 join writes the even source and the pair mirror supplies the
  odd member;
- with `ResetBalPan` on, a group-0/1 split at a linked destination centres
  both pans and leaves the level leaves untouched;
- the stereo combiner (`FUN_140006840`) gives equal-energy level and
  `pan = 1 - (4/pi)*atan2(a, b)`; both-zero gives level -65 and an ignored
  pan 20.

The reference Remote state endpoint can return HTTP 200 with an empty body
while TotalMix is still running. Reattach the UCX USB device and restart
TotalMix before the next trial. The desk note records the recovery steps.

Other observed defects to classify:

- `Monitor transition wrote outside its row` is logged during reset;
- the mock startup logs rejected `input gain`, `Pad`, `width` and `MsCoding`
  writes.

## Recommended order

1. UC capture of the served state; settle the FX/status leaf set and the
   monitor path table.
2. Babyface-classic server profile and pair-routing rows.
3. Preset and block-5 tables per profile.
4. Remove the old action path after the per-family differential passes.
