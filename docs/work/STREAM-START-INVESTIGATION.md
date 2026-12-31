# Stream-start investigation — periodic-slip ("aliasing") on track rate changes

Status: reproduced and layer-isolated (2026-12-12). Driver and device
exonerated; the slip lives in the PipeWire SPA ALSA / audioconvert
reconfiguration layer. TCS-side defects that widen the race window are
fixed in this change; the PipeWire race itself needs the controlled
validation trials listed at the end. Desk state at the end of the
investigation needs one user decision (startup mismatch, §8).

## 1. Symptom

Skipping between tracks at different sample rates in DeaDBeeF (continuous
playback, no stop/start) sometimes produces a metallic, aliased sound.
The player rate, the graph rate and the device rate all read the same
value while it happens. It can persist for a whole track and clear at
the next track change. The user hinted at two candidates: the ring runs
dry because the start is not primed, or the buffer is not a multiple of
the URB size. Both are tested below; neither is the mechanism.

## 2. Signature (measured, analog loopback out5→in5, UCX IF5)

Test tones: 440 Hz sine at 44.1/48/96/192 kHz, 20 s, played by DeaDBeeF
through PipeWire to playback pair 1, routed by the device mixer to
AN5/6, cabled to in5, recorded on capture channel 5.

- Imaged segments: the 440 Hz fundamental is present at the correct
  pitch, but image tones appear at k·2000 ± 440 Hz (k = 1, 2, …) with
  amplitudes up to ~0.5 of the fundamental, at every graph rate
  (48/96/192 kHz). Spectral purity (±10 Hz around 440 Hz) decays within
  a track (e.g. 0.92 → 0.48 over ~4.5 s) and resets at the track change.
- Waveform: smooth sine runs interrupted by phase jumps every few
  graph samples; no silence gaps; RMS constant.
- Clean segments: purity 1.000, peak exactly 440.0 Hz.

## 3. Layer isolation (each row is a measured differential)

| Configuration | Analog result | Conclusion |
|---|---|---|
| Direct ALSA (`aplay`/`arecord` hw:2, period 1024, buffer 32768, 48k and 96k, fresh open each) | clean | Driver ring→URB copy, device DAC/analog loopback and capture copy are innocent. |
| PipeWire, resample-only skips (graph constant, DeaDBeeF stream reconfigures in place) | clean | PW resamplers handle per-track source changes correctly. |
| PipeWire, mid-stream `clock.force-rate` toggles (driver re-prepares, player resampled) | clean | Force re-prepare alone does not slip. |
| PipeWire, fresh start after full suspend (driver closed → open at track rate) | clean | The fresh-start path establishes every precondition. |
| PipeWire, natural track-end re-prepares (stream closes/reopens, driver re-prepares to the new track rate, all rates equal) | **imaged, race-dependent** | The defect needs this transition class. |
| Sink-monitor tap during an imaged cycle | clean (purity 1.00) | Samples entering the sink node are clean; the slip is at or after the SPA ALSA node process. |
| Timer mode (`disable-tsched=false`) vs IRQ mode | imaged in both | Scheduling mode is not the determinant. |
| Period pin 1024 + headroom 2048 + `clock.quantum=1024` bundle | still imaged | The obvious config bundle does not close the race. |
| Driver counters during imaged segments | `out_underruns` Δ0, `ring_starved` 0, `run_seq` Δ0, `recoveries` 0 | No starvation, no XRUN recovery, no engine restart during imaging. The ring never ran dry (§2's first hypothesis is falsified). |

The remaining layers are the SPA ALSA node's process chunking
(`threshold`/read-size versus quantum/period) and the audioconvert
links, renegotiated while a follower stream activates during the
driver-node re-prepare. Which follower activates varies (DeaDBeeF
stream recreate, a recorder, TCS's own bounded capture): the race
needs a follower activation inside that window, which is why it is
intermittent and why a recorder attached at that moment both triggers
and measures it. This is a PipeWire-side race; TCS cannot patch it, but
TCS actions widen or narrow the window (§5).

### 3.1 Follow-up trials with pw-play (own tooling, no DeaDBeeF)

All trials: server frozen with policy props verified by
`pw-cli enum-params`, loopback route applied and verified, recorder
attached before the source stream, one variable at a time.

- Pin defect made live: with the pre-fix server Serving, both nodes
  carried `period-size=48`, `headroom=96`. A 48 kHz stream then
  negotiated period 48, buffer 1536 (clean audio at constant rate).
  A 96 kHz stream under the same pin never opened the graph at all
  (PCM left in OPEN, no RUNNING) — the pin is not a whole URB at 2x.
  This is the user-visible consequence of D1 (§5) beyond the slip.
- `clock.force-quantum` toggles (1024 → 0) at constant rate with a
  `pw-play` source and an established recorder: imaging onsets at
  toggle boundaries in some cycles (purity sawtooth 0.55 → 0.89
  within a cycle), not in others. Same operation, different outcome:
  the race is nondeterministic.
- Killing and recreating the source stream (`pw-play` restart) cures
  an imaged segment immediately, even with the graph left running.
  This matches the user's report that stop/start cures and skip
  (stream reconfigure in place) does not: the slip is a property of
  the link negotiated at stream activation, and destroy/create
  renegotiates it clean.
- Entering imaging needs no toggle: in one trial the base segment
  (straight after `pw-play` activation, recorder already attached,
  graph resampling 96 kHz → 192 kHz) was already imaged before any
  toggle, and stayed imaged across held and unheld toggles
  (held `clock.force-rate` neither cured nor worsened it once
  established). In an earlier trial with the force written *before*
  the source stream started, toggles stayed clean. Negotiation
  under a held force is deterministic; negotiation during a
  recalculation is the race window. This also matches the user's
  report of never seeing the defect with the source-rate lock on:
  the lock writes the graph default (and, at a boundary, the force)
  before the player's next stream negotiates.
- Timer mode images as well (§3 table stands).
- The pre-fix pin breaks ≥64 kHz opens entirely: with
  `period-size=48` live on both nodes, a 96 kHz stream never opens the
  graph (PCM left in OPEN; the SPA node retries against an invalid
  period). At 48 kHz the same pin negotiates period 48, buffer 1536,
  with clean audio. This is D1's concrete consequence, independent of
  the slip.
- Determinant hunt (each cell: pw-play activations on a running graph,
  analog recorded, server frozen, pin/quantum/recorder-rate varied one
  at a time): period 128/384/1024 all image; quantum (clock default)
  48 and 1024 both clean in one block of 12 and both image in the
  next; recorder rate 96 kHz native and 192 kHz both clean and both
  imaged in alternating trials. Per-activation imaging probability in
  the current graph state is roughly one in two, with no controlling
  variable found among pin, quantum, recorder rate, scheduling mode,
  or held force. A 12/12 clean block and a 5/6 imaged block under
  near-identical recorded preconditions stand back to back: an
  unrecorded PW-internal state (link negotiation history) decides.
- Held `clock.force-rate` does not replicate as protection at scale:
  one clean trial (phaseD) against imaged held trials in the A/B
  blocks. The user's lock-on immunity is consistent with a different
  mechanism: with the lock on, TCS writes `clock.rate` (and at a
  boundary the force) *before* the player's next stream negotiates,
  so the graph rate is already correct at activation and no
  recalculation happens then. Without the lock the activation itself
  drives the recalculation.
- Sink tap and analog agree to three decimals whenever both image:
  the slip is upstream of both measurements (source link or SPA
  ALSA playback process), not a recorder-link artifact. Recorder
  links established during a recalculation can additionally slip
  themselves (one all-imaged A/B block), which is why measurement
  links must be established on a settled graph and verified clean
  before trials.
- Instrumented PipeWire 1.6.11 (`spa/plugins/audioconvert`, logging
  in `setup_convert`, `reset_node`, format-change and stale-offset
  events; shadow plugin dir via `SPA_PLUGIN_DIR`): during toggles
  that trigger imaging, audioconvert resets and re-setups run with
  `in_offset`/`out_offset` always 0 (no stale-offset event ever
  fires), `rate_scale` never leaves 1.0, and re-setup at the settled
  quantum does not cure the imaged segment. The first setup at
  activation reads a transient target quantum (256 frames at
  96 kHz) before settling (1024), but re-setup at the settled value
  leaves the slip unchanged. Audioconvert state is therefore not
  the persisting site. Remaining candidate: the SPA ALSA node's
  process chunking (`threshold` = graph quantum against a pinned
  period ≠ quantum; `alsa_write_sync`/`check_position_config` in
  `spa/plugins/alsa/alsa-pcm.c`), where a chunk-size mismatch at
  activation can bake a repeating-read pattern into ring writes
  that no audioconvert reset touches. Next step: instrument
  `alsa-pcm.c` (threshold, period_frames, per-process frame counts)
  around a triggered onset, or file upstream with the pw-play
  reproduction and these logs.
- Instrumented `alsa-pcm.c` (shadow plugin dir, udev-enabled build;
  a udev-less build registers no devices): at a triggered activation,
  prepares show threshold following the transient graph quantum
  (512, then 1024 at the force toggle) with period following. The
  follower resync branch (`alsa_write_sync` rewind/silence) never
  executes: with `api.alsa.auto-link` the nodes are linked by the
  first wakeup, and the linked path skips resync entirely. No
  `mmap_commit` mismatch warnings occur. The slip therefore enters
  through `alsa_write_frames` chunking (`ready_offset` slicing of
  ready buffers) or linked start alignment, not through
  audioconvert or the resync path. Per-process chunk logging in
  `alsa_write_frames` is the remaining experiment.
- Per-process logging in `alsa_write_frames`/`alsa_read_frames`
  (same shadow-plugin method): at a triggered activation the write
  side burst-fills the ring (avail 11904 → 384 over successive
  process calls at period=threshold=384), with one wrap anomaly
  (avail unchanged for one cycle at the wrap), no `mmap_commit`
  mismatches, and matched period/quantum. Imaging persists under
  matched period/quantum, so chunk-size mismatch alone is not the
  determinant either. The burst-fill at activation is noted without
  a proven displacement mechanism: FIFO order is preserved by the
  ALSA core's appl tracking, and the trigger's position reset
  coincides with the prepared state. Proving a displacement (or
  exonerating the burst) needs ring-content logging in the driver
  (first-URB sample values against appl position at trigger),
  which is the next experiment if the upstream route stalls.

Buffer-versus-URB (§2's second hypothesis): period 1024 is a whole
number of URBs at every band (16/32/64), the buffer is 32 periods, and
imaging occurs at period 1024 as surely as at any other. Falsified.

## 4. Every stream-start path (the full model)

PipeWire scheduler (`pw-context.c`, desk 1.6.11), per driver node:

- Rate: global force > newest follower force (`node.force-rate=0`
  forces at the node's source rate) > restore path > keep (any lock,
  must-resume, no follower, or driver state above idle) > largest
  follower `node.rate` snapped to allowed rates. A running driver
  therefore keeps its rate; a source request applies only at a driver
  start or on force release. Quantum: force > restore > keep (lock,
  must-resume, no follower) > smallest follower `node.latency` scaled
  to the rate, clamped, rounded down to a power of two.
- Clients: pipewire-alsa sets `node.rate` + `node.latency` from the
  application's `hw_params`; DeaDBeeF (native stream) sets
  `node.rate=1/track_rate`, `node.latency=25 ms` in frames
  (1102/1200/2400/4800 by rate).

Driver (`kernel/ff.c`), one transition for every path:

- `hw_params` with a rate change stops the engine first (session-close
  words where required), then arms session flags and updates
  rate/mode. A rate change with the other direction prepared is
  `-EBUSY`.
- `prepare` resets the stream (running=false, pos/hw_ptr zeroed,
  prefill cleared, playback counter invalidated; #397, correctly)
  *before* `engine_start`, so setup fills see the defined prime state.
- `engine_start` (no-op if running): reset continuity and watermarks,
  compute URB geometry for the rate, commit the rate (alt select +
  DDS/family), session-open trio before URBs on UC, zeroed setup URBs,
  ISO start margin, submit, stream-start words after URBs on UCX,
  status-watch arm, playback mute owned by the prefill gate.
- `trigger START/RESUME`: positions zeroed, start grace armed, prefill
  gate armed (64 ms minimum window, stable-URB requirement, 256 ms
  bound). The gate mutes until ring delivery is stable.
- STARVED URBs during the gate send silence without counting; after
  the gate, two consecutive starved URBs raise XRUN. A single starved
  URB sends silence and does not advance the ring position.

TCS paths that change the graph:

- Source-rate-lock fallback force (was: after 300 ms at a mismatched
  running rate; now: only at a stream boundary, §6).
- Bounded quantum transfer: idle only; pin policy, force target
  quantum, confirm both periods, confirm again after force release.
- Policy pinning: period-size/headroom/period-num/disable-tsched on
  both Pro Audio nodes (was/zombie defect in §5; fixed in §6).

Transition classes and their measured verdicts:

| Class | Preconditions established | Verdict |
|---|---|---|
| Fresh start (driver suspended → open at track rate) | rate committed, URBs zeroed, positions zero, gate armed, PW primes silence then audio | clean (reference) |
| Resample-only reconfigure (driver running) | PW audioconvert rebuilds ratio; driver untouched | clean |
| Mid-stream force (driver suspend/resume under a flowing stream) | driver re-prepare as fresh start; PW follower buffers hold old-format samples | clean in the measured toggles; transient garble reported in the 2026-12-10 lock incident, self-clearing |
| Track-end re-prepare (stream closes, driver re-prepares to new rate, followers re-activate) | driver side as fresh start; PW follower/link reconfiguration races follower activation | **imaged, intermittent** |
| Quantum transfer (TCS, idle) | precondition RUNNING confirmed, pin, force, both-period confirm, post-release confirm | clean (desk-verified earlier) |

The fresh start is the reference (AGENTS.md): every precondition the
driver owns is established there. The failing class differs from it
only in PipeWire-side follower/link reconfiguration timing. No driver
state survives incorrectly (§3 counters, direct ALSA).

## 5. TCS defects found (fixed in §6)

D1. **Policy period pinned to the stored desired quantum (48).**
The engine loop derived `policy_period` from `desired_quantum()` —
48 frames on this desk (stored 2026-12-11). It therefore pinned
`api.alsa.period-size=48`, `headroom=96` on both nodes every 5 s. A
48-frame period is below the pitch-safe minimum at every rate and is
not a whole URB at 2x/4x (32/64), so opens at those rates negotiate
against an invalid pin. The period-lock design
(`PERIOD-LOCK-AND-REPREPARE.md`) pins the *running* period; the code
pinned the *stored* value. Harmless only while the stored value
happened to equal the running quantum.

D2. **Graph quantum collapses to the stored 48 between tracks.**
`clock.quantum=48` (the stored desired) is the quantum whenever no
latency-reporting follower is active (between tracks, stream
suspended). The next start therefore re-prepares across a
48 → 1024/2048 quantum jump — exactly the reconfiguration window in
which the slip occurs. Automatic adoption already raises the stored
value to the pitch-safe minimum (#396), but the idle default write and
the policy pin used the raw stored value.

D3. **Fallback force applied mid-stream.** The lock forced the graph
rate 300 ms after a mismatch, at any time. A force re-prepares the
driver under a flowing stream (the 2026-12-10 aliasing incident).
Now boundary-only (§6).

Not defects: the driver prepare order (#397) is correct and loaded;
the kernel transport counters stay clean through imaging; direct ALSA
is clean. The previously discarded "always re-prepare on every rate
change" draft (TCS + GUI, discarded worktree) would have added
re-prepares of exactly the failing class on every track change. The
proven re-prepare form is the bounded quantum transfer's
(precondition → pin → force → confirm both directions → confirm after
release), which TCS already uses for its own idle quantum changes.
Always-reprepare is not resurrected.

## 6. Fixes (this change)

- `settings::policy_period`: while a PCM runs, the pin is the running
  period; while idle, the stored desired quantum raised to the
  pitch-safe minimum at the idle rate. Unit-tested.
- Engine loop: policy pin from `policy_period`; the owner-release
  `clock.quantum` default write uses the same sanitized value and
  persists the raise.
- Source-rate-lock fallback force: applied only at a stream boundary
  (new source serial or suspended→running edge, 2 s window), still
  after the 300 ms mismatch confirmation. Spec §2/§5.2/§8 and the
  manual updated.
- The staged revert of #396 that was present in this checkout at
  session start (an uncommitted, exact reversal of merged PR #396:
  dead `node.quantum` property restored, rate fractions accepted
  inverted, zero force-rate conductor dropped, latency gating
  dropped, allowed-rates ownership dropped, pitch-safe floors lowered
  to stability floors, post-release quantum confirmation dropped,
  scheduler tables replaced by the pre-audit renegotiation claim) was
  verified wrong against the PipeWire source in
  `docs/work/bench/ref/` and restored to HEAD. #396's mechanism
  claims check out line by line (force-rate 0 substitution
  `pw-impl-node.c:1317-1328`; keep-rate-while-running and quantum
  decision `pw-context.c:1584-1758`).

## 7. What remains open

- The PipeWire race itself (§3, §3.1): follower activation during a
  driver-node re-prepare can leave a link/SPA node slipping samples
  periodically for a whole track. Pin value, quantum default,
  recorder rate, scheduling mode, and held force were each falsified
  as determinants in controlled A/B blocks; per-activation incidence
  is roughly one in two in the current graph state. TCS mitigations
  (no quantum collapse, no period churn, boundary-only forces) remove
  TCS's own contributions to recalculation churn, but do not close
  the race. Closing it likely needs a PipeWire-side fix: the pw-play
  activation protocol in §3.1 is a DeaDBeeF-independent reproduction
  for an upstream report. A TCS-side candidate remains: with the
  lock on, pre-position `clock.rate` at the predicted next source
  rate is impossible (unknown before activation); holding
  `clock.force-rate` at the last source rate does not protect either
  (§3.1). Documented user workaround stands: restart the track
  (stream destroy/create renegotiates clean).
- Validation trials (§8) with the fixed server Serving.

## 8. Desk state and validation protocol

Investigation side effects, restored as follows:

- Kernel module: untouched (the loaded module is the 2026-12-10
  post-#397 build; the tree `.ko` matches).
- Device scene: AN5/6 rows rewritten to the TCS-state values
  (hw-in pair 1 at −5.2 dB, pair 3 at −34.4 dB, playback pair 3 at
  unity, playback pair 1 off); verified silent on in5 with a tone
  playing. Fader/mute words were already at scene values.
- WirePlumber config: restored from backup (the timer-mode and
  pin/headroom experiments were reverted; `clock.quantum` back to the
  stored 48 until the fixed server reapplies).
- TCS server: the user answered both mismatch groups during the
  investigation (channel/FX group before this note's §8 was written;
  mixer group answered `device` via the settings socket on request).
  The server restarted onto the rebuilt binary and is Serving; the
  idle policy pin reads period-size 128 / headroom 256 (sanitized
  desired 48 → pitch-safe 96 → rounded to a whole-URB multiple).
  Stored `desired_quantum` is still 48 in the settings file; the
  owner-release path raises and persists it at the next release.

Validation trials (preconditions fixed before each trial, one variable
at a time; rates verified equal from `node.rate`, `hw_params` and
`pw-top` before scoring):

1. Server Serving (mismatch answered), policy props verified by
   `pw-cli enum-params` (period-size = running period, headroom = 2P),
   `clock.quantum` ≥ pitch-safe at the desired rate.
2. Continuous DeaDBeeF playback, tone playlist (20 s tones, dwell
   ≥ 2 s), skip-only (no stop/start), analog loopback route applied
   and verified, recorder attached ≥ 2 s before the first skip.
3. Score purity per 0.5 s segment + counter deltas per trial;
   ≥ 10 track-end transitions per rate pair (44.1↔48, 48↔96, 96↔192).
4. Repeat with the source-rate lock on (boundary force path) and off.
5. Pass criterion: no segment with purity < 0.98 sustained beyond the
   transition window, at all-equal rates.
