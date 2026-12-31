# Differential campaign and the Main-display / pair laws (2026-12-03)

Status: shared work note.  Evidence for the link/routing differential work,
the reference reset state and the remaining residual differences.

## Method

The reference is TotalMix FX 2.1 on the UCX; TCS is `totalcontrol-server` with
the UCX mock loaded from the captured state.  Each run:

1. sends Total Reset (5002 plus reset names) to both endpoints;
2. fetches the full served state from both and requires **zero** differences
   over every served record (session, sequence and known noise excepted),
   retrying the reset and aborting if the states do not match;
3. uses that confirmed state as the start state for action generation, so a
   seed produces the same action list on both endpoints;
4. sends each action to both endpoints and waits for the observer delta
   stream to quiesce before the next action, and once more before the final
   full-state fetch.

The last step is required because `09` completes the primary write only.
TMFX computes derived state (Main display, pair folds) on its own schedule,
and a following action can read that derived state in a gate.  Without the
barrier the reference endpoint is not reproducible: the same seed produced
different final states on repeat.  With it, the start hash, both final
endpoint hashes and the difference set are identical across repeats.

## Laws established

- **Main fader level or pan** is a master **shift** over the routed sends,
  not an assignment.  The host adds `written - old_display` to every routed
  cell field, clamps the field range, then recomputes row 0.  The served
  level is the scan maximum and the served pan is the scan mean.
  `model_setter` Main fan-out, `0x14001ef6d`, then `cell_helper_a`.
- **Main row flags (solo)** are not a pan write.  A Main flags write stores
  the flags leaf and must not enter the level/pan fan-out.
- **`cell_helper_a` reads the cell leaf directly.**  A split destination's
  cell already carries the +6.02 dB pair-sum offset; the display includes it.
- **Group-2 (output pair) link:** the split branch writes the two mono cells
  and the strip offset and does **not** recompute the Main display; the join
  branch folds the two rows and then calls `cell_helper_a` for every source.
  A split of the reference display pair re-derives the source-fader row as
  well (measured on the UCX).
- **Group-2 join folds both members of a split source pair.**  Two silent
  rows give the -65 dB default from `FUN_140006840`; a linked source pair
  folds as `(even + odd) / 2 - 6.02`.
- **A line-level pair** is pair-wide for strip fields below `0x36`, except
  link (`0x00`) and phase (`0x07`); gain is per channel on this family.  The
  mirror must also run on the typed semantic input actions (mute and the
  other input booleans), not only on the generic strip setter.
- **`cell_helper_a` pan counts a destination** when the destination pair is
  linked or the source pair is linked.  A split source into a split
  destination contributes level but not pan.

## Batch results

Baseline is the flags-fix + per-action barrier state; `clean` is 23 seeds.
`after1` adds the Main-pan delta law; `after2` adds the typed-action mirror.

### Baseline (seeds 1..23)

| seed | diffs |
|---|---:|
| 1 | 1 |
| 2 | 12 |
| 3 | 9 |
| 4 | 10 |
| 5 | 14 |
| 6 | 11 |
| 7 | 12 |
| 8 | 8 |
| 9 | 7 |
| 10 | 14 |
| 11 | 11 |
| 12 | 13 |
| 13 | 6 |
| 14 | 1 |
| 15 | 5 |
| 16 | 4 |
| 17 | 7 |
| 18 | 2 |
| 19 | 6 |
| 20 | 8 |
| 21 | 3 |
| 22 | 8 |
| 23 | 10 |

sum 182, median 8, max 14

### After Main-pan delta law (seeds 1..10)

| seed | diffs |
|---|---:|
| 1 | 1 |
| 2 | 14 |
| 3 | 2 |
| 4 | 10 |
| 5 | 7 |
| 6 | 11 |
| 7 | 8 |
| 8 | 2 |
| 9 | 4 |
| 10 | 6 |

sum 65, median 6.5, max 14

### After Main-pan delta law and typed-action mirror (seeds 1..10)

| seed | diffs |
|---|---:|
| 1 | 1 |
| 2 | 12 |
| 3 | 1 |
| 4 | 10 |
| 5 | 7 |
| 6 | 10 |
| 7 | 8 |
| 8 | 2 |
| 9 | 3 |
| 10 | 6 |

sum 60, median 6.5, max 12

## Remaining

The residual is concentrated in the Main display row and in a few
split-destination cell pans.  Known open items:

- the exact cell-pan derivation when a join reads two destination rows that
  were written by different histories;
- precision and operation order in the join arithmetic (the sub-millidB
  family);
- the reference-split Main refresh mechanism, currently a measured
  exception;
- output fader and Main-bus column writes.

## Reproduce

The confirmed reset start hash for seeds 1..23 is
`16919433422073587935` (FNV/`DefaultHasher` over the served records with
session, sequence and noise excluded).  A run of a fixed seed must produce
the same start hash and the same per-endpoint end hashes.  The campaign is
10 or 23 seeds of 100 random actions; each report carries the seed, the
start hash, both end hashes, the action log and the diff rows.
