# Audio rate/quantum authority audit

Status: open. Recommendations R1–R7 are implemented in TCS core and
server with unit tests. Live desk verification is still open (see the
deferred test list at the end). The legacy GUI is untouched.
The normative model is `docs/spec/TOTALCONTROL-AUDIO-PATH-SPEC.md`.
This note is the evidence behind the §5.2 rewrite.

## Scope and method

- Upstream PipeWire source was read at master `ef6070c` (2026-12-10):
  `src/modules/module-scheduler-v1.c` (graph recalculation),
  `src/pipewire/settings.c` (settings metadata),
  `src/pipewire/impl-node.c` (node property parsing),
  `src/pipewire/stream.c` and `pipewire-jack/src/pipewire-jack.c`
  (client property setting), `pipewire-alsa/alsa-plugins/pcm_pipewire.c`.
- Desk PipeWire is 1.6.11. The verified behaviours recorded in the
  specification §11 were measured on 1.6.11.
- TCS code was read, not run: `totalcontrol-core/src/audio_path.rs`,
  `totalcontrol-core/src/pw_clock.rs`,
  `totalcontrol-server/src/main.rs` engine service,
  `totalcontrol-server/src/settings.rs`,
  `totalcontrol-gui/src/audio_path_service.rs` and `app.rs` engine paths.
- No live PipeWire, jackd or ALSA run was made for this audit.
  Other tests were in progress on the card. A jackd run seizes the PCM.
- `jackd` binary presence was checked only (jackdmp 1.9.22).

## Verified PipeWire mechanism

The scheduler recalculates per driver node on settings changes, active-node
property changes, and node/link activation changes
(`module-scheduler-v1.c: context_recalc_graph`).

Rate, first matching row wins:

1. Global `clock.force-rate` ≠ 0: that rate, driver re-prepared.
   `get_rates` returns the single forced rate. Locks are cleared.
2. Newest follower `node.force-rate` ≠ 0 (by node stamp): that rate,
   driver re-prepared. `node.force-rate=0` means the node's `node.rate`.
3. Earlier force gone, driver runnable: restore path recomputes by rows 5–6.
4. Keep: any follower `node.lock-rate`, driver must resume, no follower
   running, or driver state is running (`state > PW_NODE_STATE_IDLE`).
5. Otherwise: largest follower `node.rate` (smallest `1/rate` fraction),
   else `clock.rate`.
6. Snap to `clock.allowed-rates` via `find_best_rate` (same-family/GCD
   preference, upsampling limits). Code default list is `[48000]`
   (`settings.c` `DEFAULT_CLOCK_RATES`) when no config sets it.
   The packaged Fireface config lists the nine device rates.

A forced rate change re-prepares when `clock_rate_update_mode` is the
hard mode. That field is never set from config in master, so it is hard.
A non-force change in rows 5–6 re-prepares only from suspended/idle states.
A change can also apply at driver start.

`clock.force-rate` validation: rejected outside the allowed rates only when
`settings.check-rate=true`. The upstream default is `false`.
The same pattern holds for `clock.force-quantum` with `settings.check-quantum`.

Quantum, first matching row wins:

1. Global `clock.force-quantum` ≠ 0: that quantum, driver re-prepared.
2. Newest follower `node.force-quantum`: that quantum, driver re-prepared.
3. Earlier force gone, driver runnable: restore path.
4. Keep: any follower `node.lock-quantum`, driver must resume, or no
   follower running.
5. Otherwise: smallest follower `node.latency` scaled to the current rate,
   else `clock.quantum`; clamped to min/max and floor/limit; rounded down
   to a power of two when `clock.power-of-two-quantum` (default true)
   and no force applies.

A non-force quantum change applies at the next cycle (`target_pending`).
No `node.quantum` property exists upstream. No setter and no parser were
found in the tree. `node.latency` is the quantum suggestion input.

Who sets what, verified in source:

| Client | Properties |
|---|---|
| Native stream (`pw_stream`) | Application-chosen node props |
| pipewire-alsa plugin | `node.rate=1/rate`, `node.latency=min_avail/rate`; updated on `hw_params` change (`pcm_pipewire.c:558`) |
| pipewire-pulse | `node.rate=1/rate`, `node.latency` (`pulse-server.c:1810,2093`) |
| pipewire-jack | `node.lock-quantum=true` always; `jack_set_sample_rate`/`jack_set_buffer_size` write global `clock.force-*` or node `node.force-*` (`pipewire-jack.c:4450,4485,5426,5457`) |
| `PIPEWIRE_QUANTUM` | `node.force-rate` + `node.force-quantum` (conductor) |
| `PIPEWIRE_RATE` | `node.rate` only |

## Answers to the audit questions

How can TCS see whether the playing source determines the rate?
It cannot, directly. `pw-dump` shows requests, forces and locks.
It does not show the scheduler row that applied.
TCS can only observe the outcome: the PCM rate in `hw_params`, plus the
settings metadata. While the driver runs and no force applies, the
incumbent rate is the authority. A source request is then only pending
input to the next permitted recalculation.

Is "force graph rate to source rate" necessary?
Not for PipeWire correctness. PipeWire's behaviour is resampling.
Not for a lone player that starts from idle or recreates its stream per
track. Rows 5–6 apply its request then, with no TCS force.
It is necessary only for the opted-in product behaviour: move an
already-running graph to the active source's rate mid-playback.
The cost is a driver re-prepare (suspend/resume) and resampling of every
other stream to the forced rate.
Keeping it opt-in, off by default, conductor-yielding, promptly released,
and confirmed from `hw_params` makes TCS a correct PipeWire customer.

## TCS code mapping (verified by reading)

- Detection: PCM `owner_pid` → `/proc/<pid>/comm` →
  `pipewire`/`pipewire-pulse` = PipeWire, `jackd`/`jackdbus` = real JACK,
  other = direct ALSA (`audio_path.rs:67`, `classify:116`).
  A pipewire-jack DAW therefore classifies as PipeWire. Correct.
- Source-rate lock (TCS server, `main.rs:1194` engine service):
  newest running source with `node.rate>0` (`pw_clock.rs:1209`);
  yields to any node force/lock-rate and any foreign global force
  (`main.rs:1228`); writes `clock.rate` first; after 300 ms at a stable
  mismatched PCM rate writes `clock.force-rate`; confirms from
  `hw_params` for 1 s; releases only its own applied value
  (`release_own_force:1410`). This matches the specification §5.2 policy.
- Quantum transfer (TCS server): caller gates on no running stream
  (`settings.rs:603`), then `capture_reprepare_with_period` forces the
  target `clock.force-quantum`, confirms playback+capture periods, and
  restores the entry force (`pw_clock.rs:618`). Matches §5.2 idle rule.
- Allowed rates: the GUI legacy service writes the device list at connect
  and restores the saved list on clean exit (`audio_path_service.rs:484`,
  `app.rs:5984`). The TCS server does not manage allowed rates today.
- JACK/ALSA: no jackd launch, no JACK API use. Read-only `hw_params`
  reporting. Idle `SET_RATE` only, kernel-guarded (`ff.c:3606`,
  `core_backend.rs` owner guard). Matches §5.3/§5.4 as rewritten.

## Findings

F1. Specification text was wrong on the central mechanism.
"A running graph renegotiates when the source is the only active stream"
is false. Row 4 keeps the rate while the driver runs, one stream or many.
Fixed in §2, §3, §5.2 and the Manual.

F2. The allowed-rates list was absent from the specification.
Defaults and requests snap to it (code default `[48000]`).
TCS behaviour depends on the packaged config plus the GUI runtime write.
Added as a term, a §5.2 decision row, a TCS duty, and a §9 duty.

F3. Two writers today. The TCS server owns the lock and transfer.
The GUI legacy service still writes defaults, allowed rates, policy,
idle re-prepares, and unconditional force releases
(`audio_path_service.rs:511` zeroes both forces on Release).
That release can clear the server's fallback force.
Migration is already an open item (§11). It now also carries
allowed-rates ownership.
Decision (user, 2026-12-10): the legacy GUI stays untouched until TCS
is fully verified. A TCS↔GUI protocol is designed after that.
The GUI moves to the protocol only after it exists.
All code recommendations below therefore target TCS (server + core)
only. GUI findings F7 are deferred to the protocol migration.

F4. `node.quantum` is a dead property upstream.
TCS code parses it from sources and gates quantum policy on it
(`settings.rs:249,304,382`). It must not gate policy.
Spec §11 records the code follow-up. No code change in this audit.

F5. Active-source selection diverges from PipeWire.
TCS follows the newest running source. PipeWire row 5 takes the largest
source rate at a permitted recalculation. Open decision in §11.

F6. Conductor/source lists are graph-global, not card-scoped.
A source on another sink can enter the lock decision while the served
card is under jackd or a conductor. Deciding test case recorded in §11.

F7. GUI-path divergences (legacy writer, same migration):
`detected_path` maps an unresolved owner to External/ALSA, not PipeWire.
`quantum_apply` has a Transfer arm for a running stream, unlike the
server's idle-only gate. Both are GUI-spec/code follow-ups.

F8. Pre-existing doc contradictions outside this audit's fix scope:
picker floor (stability minimum vs pitch-safe minimum) and default
quantum (512 vs pitch-safe vs 256) differ across AUDIO-PATH-SPEC,
GUI-SPEC passage A, STATE-SPEC, DRIVER-DESIGN, ARCHITECTURE and the
Manual. TODO H24 owns that reconciliation. Resolution recommended
(decision in spec §4/§6, code follow-up R7): the floor depends on who
chooses. Explicit choice with lock off uses the stability minimum.
Automatic adoption and lock-on picking use the pitch-safe minimum.
The other documents align to this split in the implementing change.

## Recommended TCS code changes (no GUI changes)

Scope: `totalcontrol-core` and `totalcontrol-server` only.

R1. Remove `node.quantum` from TCS. Delete the `PlaybackSource.quantum`
parse (`pw_clock.rs:1178`) and its three policy gates
(`settings.rs:249,304,382`). Parse `node.latency` instead (frames at the
source rate). Treat a running source with a latency request as a quantum
participant: confirm the PCM period after the transfer restores its entry
force, and report pending when the latency request wins again.

R2. Gate the source-rate lock on the served card's PCM owner. Apply the
fallback force only while the served card's owner is PipeWire.
An owner of jackd, a direct-ALSA DAW, or an unknown comm must inhibit
the force. The kernel owner is ground truth. The graph-global source
and conductor lists alone are not card-scoped.

R3. Move allowed-rates ownership into the TCS server. At startup the
server applies the served device's envelope list, saving the replaced
list. It restores the saved list only while the live list is still the
list it wrote. Until the GUI migration, both writers write the same
device list value. That convergence is temporary and recorded in §11.

R4. Parse `node.force-rate=0` as a conductor at the source rate.
Upstream converts a zero force-rate to the `node.rate` denominator
(`impl-node.c`). TCS currently reads zero and skips the node
(`pw_clock.rs:1043`). A present force-rate property therefore needs
handling: zero force-rate plus a node rate is a rate conductor.
Forcing quantum zero stays a non-force.

R5. Parse `node.rate` fractions strictly as `denominator/numerator`.
Upstream reads the fraction literally (`impl-node.c`). TCS currently
accepts the inverse orientation (`parse_node_rate`, `pw_clock.rs:1131`).
A plain integer rate stays accepted.

R6. Keep the newest-running-source selection. See the decision note
in the audit report. Add no application-name heuristics.

R7. Split the quantum floor by who chooses (§4, §6, §8 of the spec).
Explicit user choice with the lock off: stability minimum, warnings
below. Automatic adoption (owner takeover, adopted graph rate change,
lock follow): raise the stored value to the pitch-safe minimum at the
new rate, persist it, write the default only while idle.
Lock on: picker floor is the pitch-safe minimum.
Today every auto-raise path stops at the stability minimum
(`settings.rs:312,391`; core `raised_quantum`). The code follow-up is
two floors: `explicit_floor = stability_minimum`,
`auto_floor = pitch_safe_quantum`. The 512 default already satisfies
the auto floor at every device rate (pitch-safe max is 384 at 192 kHz).
Honest limit: an automatic rate adoption cannot fix the quantum of the
already-running graph. The guarantee is for the stored default and the
next start. The running graph keeps its frame count across the change.

Not recommended now: card-scoping the source/conductor lists through
the link graph. R2 gives the needed protection at kernel cost only.

## Incident 2026-12-10: aliasing at a forced rate change

Sequence, all observed live with the TCS server from this branch:

1. DeaDBeeF started a 192 kHz track. The graph stayed at 48 kHz.
   Verified at the time: DeaDBeeF node carried `node.rate=1/192000`,
   no conductor existed, the allowed-rates list contained 192000,
   the PCM was RUNNING at 48000, and DeaDBeeF's stream node was in
   the running state. Rate decision row 4 (driver running) kept the
   incumbent rate. The source was resampled.
2. Clicking the source-rate lock engaged `clock.force-rate=192000`.
   The device rate became correct. The audio aliased badly.
3. Stopping and starting the same track again was clean.
4. The next track (44.1 kHz) aliased again at the correct rate and
   the correct negotiated format (S24LE stereo at the graph rate,
   `pw-top` stream ERR 0). The aliasing then solved itself after a
   while, with no intervention.

Driver counters read during the incident (`ff-lab stats`, read-only):
`out_underruns 0`, `out_gaps 0`, `ring_starved 0`, `recoveries 0`,
every ISO packet-error counter 0, `out_prefills 31` with no timeouts.
Cumulative `ring_missed 51` and `events_dropped 67789` were present.

Conclusion: the aliasing is a transient host-side renegotiation
effect. Plugin and graph follower buffers holds samples staged for
the previous format while the rate switch re-prepares the driver.
The differential argument is decisive: the legacy GUI drives the
same driver, device and PipeWire daemon without this symptom.
Only the host behaviour differs. The legacy GUI never forces the
graph rate. The TCS fallback force switches the format under a
flowing stream.
Those buffers flush, and the audio becomes clean. The kernel driver
transport stayed clean throughout. This matches the open items
B5 (DeaDBeeF/graph-side supply behaviour not isolated; plain WAV
clean) and B6 (quantum-change renegotiation transient) in the
consolidated TODO. The driver priming re-anchor (R7) is verified;
the open lead-seed constant and the start-alignment measurement
(A8) do not produce this symptom.

Prevention decision is open and paused. The candidate is the
boundary-only force from the discussion: never switch the graph
rate under a flowing stream. Apply a needed force only when the
source is not running or its stream boundary is reached. Until
then, the Manual states the restart-the-track remedy.

## Deferred live tests (do not disturb running tests)

Run when the card is free, in this order:

1. PipeWire idle recalc: from idle, start a 44.1 kHz source;
   confirm PCM rate 44100 with `clock.force-rate=0` and `clock.rate`
   unchanged. Then start a 48 kHz source; confirm the rate follows
   the largest request rule at the next idle start.
2. PipeWire running request: with a 48 kHz stream playing, add a
   44.1 kHz source without recreating the card stream;
   confirm the PCM stays 48 kHz and the new source resamples.
3. Source-rate lock on: repeat (2) with the lock on;
   confirm default write, 300 ms fallback force, `hw_params`
   confirmation, and restore to the default/request on release.
4. Allowed-rates snap: set `clock.allowed-rates=[48000]`, request
   44100 by `clock.rate` from idle; confirm the graph stays 48000.
   Restore the nine-rate list.
5. Real jackd: stop other card users. Start
   `jackd -d alsa -d hw:<card> -r 96000 -p 128 -n 3`.
   Confirm TCS classifies JACK, reports 96000/128/384 read-only,
   writes nothing, and `SET_RATE` refuses while jackd holds the PCM.
   Restart jackd at 48000; confirm TCS follows without a TCS write.
6. Direct ALSA: hold the card with a small ALSA client at a driver-valid
   period; confirm read-only reporting and heading `AUDIO ENGINE · ALSA`.
7. Cross-path: jackd running while a PipeWire source plays to another
   sink (finding F6 case). Confirm the lock does not force the graph.

## Document changes made with this audit

- `docs/spec/TOTALCONTROL-AUDIO-PATH-SPEC.md`: terms, §2, §3 matrix,
  §5.2 decision tables and client-property table, §5.3 real-jackd
  clarification, §9 allowed-rates duty, §11 corrections and open items.
- `docs/TOTALCONTROL-Manual.md`: source-rate mechanism sentences and
  the running-change paragraph now state the idle-start rule and the
  stored-only quantum rule.
