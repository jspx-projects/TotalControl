# Device write funnel and protocol migration

Status: **closed** — implemented 2026-12-09 (Phases 0-4 for the UCX;
see the phase statuses below). Remaining work has its own homes:
UC bindings (`UC-PROTOCOL-DECODE.md`), Babyface profile (TODO H20),
per-class input-mix evidence (H3).
Goal: every device write travels one funnel, and a generic writing machine
executes it from per-class protocol tables, so a new UCX-like model is a
table entry rather than new write code.
Scope: `totalcontrol-server` and `totalcontrol-core` (Fireface UC/UCX).
Out of scope: the legacy GUI direct path (retired by the H4 cutover to a
pure TCS client), and Babyface (seat reserved in §5, excluded for now).

## 1. Terms

| Term | Definition |
|---|---|
| Gate | The single server component that owns the device and executes submitted write plans. |
| Intent | One semantic device operation produced by the planner (`TOTALCONTROL-MIXER-STATE-SPEC.md` §11). |
| Binding | One field's wire rule: address or request, codec, access, readback source, `verified_for`. |
| Codec | A closed enum variant that encodes one semantic scalar into wire words or a vendor payload. |
| Sequence | A named multi-step write (talkback, cue, full mixer) with captured undo and a postcondition. |
| Step | One entry of a sequence: a generic primitive, or a named operation with explicit operands. |
| Machine | The core executor that applies bindings and sequences to the control sink. |
| Protocol | The per-class table of bindings and sequences the machine executes. |

## 2. Layers

| Layer | Owns | Lives in |
|---|---|---|
| Gate and actions | plans, submission, verify, partial reporting | `totalcontrol-server` |
| Intent planner | candidate-versus-observed diff, scripted intents | `totalcontrol-mixer` + server bridge |
| Protocol data | bindings, codecs, sequences, `verified_for` | new `totalcontrol-protocol` crate (§3) |
| Machine | applies a protocol to the sink; holds runtime undo state | `totalcontrol-core` |
| Sink | journal, coalescing, pacing, wire ioctls | core `control_worker.rs`, `hwdep.rs` (unchanged) |

No layer below the gate receives a device call from server code.
No protocol data lives in the server.

## 3. Crate boundary (decided)

A new crate `totalcontrol-protocol` sits below `totalcontrol-mixer` and
`totalcontrol-core`:

- It holds pure data and pure encoding: protocol classes, bindings, codec
  definitions, sequence tables, `verified_for`.
- The vocabulary it needs moves down into it: `FieldId`, `Family`, and a
  plain scalar type. `totalcontrol-mixer` re-exports them.
- It has no I/O. Encoding a value to wire form is a pure function.
- The machine runtime lives in core, beside the Fireface backend, because
  sequence steps need the sink and the device model.
- Dependency direction: protocol ← mixer ← server; protocol ← core ← server.

Rejected: tables in core directly (the server and future TCS clients need
binding selection and completeness tests without a backend), and tables in
the server (device knowledge in the Remote backend — today's defect).

## 4. Execution rule (decided)

Bindings drive atomic writes. Named operations survive only inside sequences.

- A binding carries its wire address or vendor request, one codec, and its
  readback source. The machine executes it generically.
- A field that fits no existing codec needs a new codec variant, a
  specification entry, and capture evidence. It does not get a new match
  arm in server code.
- A sequence is keyed by id per protocol class. Talkback has a UCX step
  list and a UC step list under one id.
- Steps are a closed enum of generic primitives (write word, write vendor,
  for-each channel/source, capture undo, submit burst), parameterized by
  bindings so addresses never live in Rust code.
- A step needing real computation is a named operation in core, called with
  explicit operands resolved from the model before submission.
- Runtime undo state (today's `talkback_saved`, `cue_state`, `dim_saved`
  buffers on `Fireface`) moves into the machine, keyed by sequence id.
- The machine executes against the existing `ControlSink`/`AsyncWriter`.
  The journal's coalescing and pacing do not move.

This deletes `DriverRow`'s dead offset table and its hard-coded
`(family, field)` executor match (`driver_map.rs:181` today reads
`row.write` only for the unsupported/open check).

## 5. Babyface seat

Babyface is excluded from this refactor. The design reserves it a seat:

- a future `ProtocolClass::Babyface` table in `totalcontrol-protocol`;
- an adapter executor in core over the existing sink;
- its diff-based `sync()` decomposes into sequences or remains one named
  operation.

Prerequisite when resumed: a verified Babyface device profile built from
`BABYFACE-CLASSIC-PROTOCOL-SPEC.md`. No hardware is available, so every
Babyface row starts explicitly unverified.

## 6. Current state (verified 2026-12-09)

- `docs/work/DEVICE-WRITE-INVENTORY.md` classifies all 117 registry fields:
  42 execute through `DriverRow`, 52 bypass `WritePlan`, 18 are host-only,
  5 are planned (cells, fader column). Regenerate with
  `tools/bench/device-write-inventory.py`.
- `OutputStripBalance` has a `CHANNEL_WRITES` row but no execute arm; its
  live write is the OutputStripLeaf law body (`apply_output_dsp`).
- The ratchet test in `write_plan.rs` counts direct device-write lines in
  server production code: `core_backend.rs` 100, `main.rs` 4, `mismatch.rs`
  4 (total 108). It fails on any increase.
- The trait has 108 write methods (`device.rs:451` in core); the server
  calls 77 distinct ones, 34 of them through the funnel.
- Bypass clusters, largest first: monitor writes (`write_monitor_inner`
  ~15 setters), `apply_audio` settings (15 setters), the reset helpers,
  the legacy bulk path (`sync_scalar_field`, commented "client writes
  never reach here"), `sync_dsp`.
- The mixer crate's `WriteIntent` planner has no server caller. Three
  intent vocabularies coexist (spec §11, server `WriteOp`, mixer
  `WriteIntent`). Phase 2 unifies them.
- `WritePlan` has no barrier variant today. Barriers are implicit in the
  core journal (payload-bearing vendor requests and reads).
- `WriteOp::verify` reads the device model, which setters update before
  enqueueing. `Acked` means accepted into model and queue. The reliable
  readback is a fresh `0x0812` dump.
- The sink frame log (`WireFrame` in `control_worker.rs`) records executed
  frames after journal coalescing. It is the golden-frame oracle.
- Wire choke point already exists: `Hwdep::vendor` and
  `Hwdep::write_words` (`hwdep.rs:147`, `:190`), fed by `ControlSink`
  (`control_worker.rs:44`), instantiated exactly twice in production.
- `SET_RATE` (idle rate) bypasses the sink by design: a synchronous ioctl
  on the transport lock (`hwdep.rs:130`). It stays exempt, documented.
- Fallback profile selection is unsafe for a third class and is confirmed
  verbatim today: `mixer_profile.rs:1002` (non-UCX name → UC),
  `driver_map.rs:757` (non-UC profile → UCX rows). Phase 3 removes both.
- `apply_ucx_dump_links` performs zero device writes; it is model
  normalisation and belongs to the law layer, not to a sequence.
- Monitor refresh has no single function today; the `0x3f98`/`0x3f9e`
  writes are scattered across nine sites. Consolidating it is new law
  design, proven by differential, not transcription.
- `apply_scene` (602 lines in core `device.rs`) is the legacy GUI path.
  The server scene apply already runs semantically; Phase 4 does not
  migrate the core body, it retires its callers via H4.
- H3 per-class input-mix evidence gates only the full-mixer and
  input-mix sequences in Phase 4. It does not gate Phases 0–3.

## 7. Phases

Each phase is behaviour-preserving unless stated, lands as its own PR,
and ends with the named gate green. Sink-stream golden equality (frame
log before/after) is the preservation proof wherever a write path moves.

### Phase 0 — inventory, ratchet, frame oracle (in progress)

- Coverage inventory generated (this note §6, inventory file).
- Ratchet test in place; baseline 108 sustained, never raised.
- Sink frame log in `control_worker.rs` with a recording test.
- Gate: inventory covers all 117 fields; ratchet green; frame-log test green.

### Phase 1 — the gate owns the device

Status: exit gate reached. `DeviceGate` (`device_gate.rs`) owns the device
in `CoreBackend`; plan execution goes through `submit`, and immediate
writes go through `submit_now` ops. Migrated clusters: monitor/PFL,
`apply_audio` settings, reference groups, reset helpers, the legacy bulk
scalar path, `sync_dsp`, trims, straight playback, and the mock mismatch
scene applies. There is no `DerefMut`; mutable access is gate
passthroughs only (model accessors, lifecycle drains, reset defaults).
The receiver-based census stands at zero and the ratchet baseline is
zero. The backend's `device_mut()` accessor remains for tests and the
offline mock comparison to seed a model; production writes do not use
it.

- `DeviceGate` in the server owns `&mut dyn RmeDevice`. Action bodies
  submit plans; they do not call the device.
- Reads during an action go through gate read accessors. Sequence
  operands are resolved from the model before submission.
- Migrate bypass clusters in order: monitor writes, `apply_audio`,
  reset helpers, legacy bulk path, `sync_dsp`.
- Gate: ratchet at zero in the server; random differential (tm-diff)
  unchanged; suites green.

### Phase 2 — one intent vocabulary

Status: done. The mixer crate's `WriteIntent` planner was computed only
for a trace log and discarded; it is deleted. Server `WriteOp` is the
single vocabulary, grouped by the exhaustive `intent_name` inventory
(10 groups, coverage-tested), with a real `Barrier` intent (journal
flush). Spec §11 now lists the implemented inventory; the
candidate-versus-read-back diff planner is recorded there as an open
item, not claimed as implemented.

- The law planner's output becomes the gate's input; scripted transitions
  emit explicit ordered intents. One of the three vocabularies survives.
- The gate gains a barrier/flush intent matching journal semantics.
- Spec §11 is rewritten to the implemented inventory in the same change,
  with the two-direction coverage test the spec already promises.
- Gate: every emitted intent is in the spec inventory; every spec intent
  has an emitting action or an explicit removal.

### Phase 3 — protocol crate and driving bindings

- Create `totalcontrol-protocol`; move `FieldId`/`Family`/scalar vocabulary
  down; mixer re-exports.
- UCX bindings for atomic fields first; codecs as one closed enum.
- Binding drives execution; `DriverRow` and the dead offset table are
  deleted per field as its binding takes over, proven by frame equality.
- Both fallback selections deleted; exact class lookup, no default arm.
- Gate: every present UCX field has a binding or an explicit
  host-only/unsupported/open marker; no row without `verified_for`.
- Status: atomic input fields bound and machine-executed (Phase,
  AutoSet, Record, Phantom, ReferenceLevel, PreampGain, FxSend,
  Instrument, 15 EQ fields, 12 dynamics fields), each proven by
  frame equality. Fallback selections deleted (exact match, panic on
  unknown model). Remaining fields are sequence or law-path writes,
  not atomic bindings: Mute (send-zeroing), Width/MsCoding and
  playback FX send (pair matrix rewrites), FxReturn (pair plus
  Speaker-B coupling), Loopback (pair vendor writes), OutputStrip
  level/balance (OutputStripLeaf law) and output-family words
  generally (the machine is input-addressed today). Those move with
  Phase 4 sequences; their `CHANNEL_WRITES` rows stay as the marker.

UC sequencing (decided 2026-12-09): the UC class is added only after the
UCX refactor completes. Evidence order per field: decode the relevant
TMFX path for the ground-truth wire form, capture on UC hardware where
the decode is incomplete, then add the binding row with its codec and a
frame-equality test against the existing setter. Until a UC row exists,
UC execution keeps the current setter path; no UC behaviour changes.

### Phase 4 — sequences, one at a time

Order: monitor refresh (consolidated law), talkback (UCX then UC), cue,
external input, dim/recall/main assignment, link fold/split, full mixer.
Each sequence: golden frames before/after, postcondition from device
read-back, hardware differential on the UCX. H3 evidence is required
before the full-mixer and input-mix sequences are marked verified.

Status: monitor-word consolidation, UCX talkback, cue and
external-input sequences done. Output/input link transitions and the
UC full-mixer write run as sequences. Dim engage/release/adjust,
Main Out recall, Main assignment and Mute FX also run as step lists
(stateful guards and coupling scopes stay in the wrappers; loops and
conditional releases moved verbatim into step handlers). Remaining
named operations: the Speaker B switch itself and playback link (the
trait-default composition; it writes no UCX words itself). UC arms of
every sequence stay on their existing UC setters until UC bindings
are captured.

### Phase 5 — new-model recipe

Documented onboarding: add the class table (bindings, sequences,
`verified_for`) from TMFX client-mode captures. A new codec or step kind
is a design change with specification evidence, not a table entry.

## 8. Risks

| Risk | Control |
|---|---|
| Funnel migration changes write order | Frame-log golden equality per slice; ratchet only ever decreases |
| Binding table drifts from setter internals | Binding is the executor (Phase 3); completeness test against the inventory |
| Sequence model becomes an interpreter | Closed step enum; named operations for computation; new step kinds need evidence |
| Monitor consolidation is new law, not transcription | Differential proof against TMFX before adoption |
| Third class silently receives UCX writes | Exact lookup; fallback selections deleted in Phase 3; `verified_for` on every row |
| `Acked` mistaken for device-held | Frame log + `0x0812` readback are the proofs; spec §11 already states this |
| Babyface forced into the UC/UCX shape | Explicit seat (§5); adapter executor; unverified rows stay marked |

## 9. Open items

- The scalar type that moves into `totalcontrol-protocol` (Phase 3):
  plain bool/number/index, converted from mixer `FieldValue` at the gate.
- Barrier intent semantics versus journal payload barriers (Phase 2):
  one explicit flush intent, or barrier steps that seal the journal run.
- Whether `apply_scene` in core is deleted or kept for the legacy GUI
  until H4 lands. Default: keep, untouched, out of the funnel's scope.
- Per-class input-mix evidence (H3): gates Phase 4 full-mixer only.
