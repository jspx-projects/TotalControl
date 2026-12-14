# GUI on TCS — link protocol design and legacy GUI gap list

Status: design proposal, 2026-12-12. No implementation.
Owner: architecture (successor design for the TCLink draft and the
SERVER-SPLIT native front-end sketch).

## 1. Question

The TotalControl GUI still opens the device itself (`device_service.rs`).
TCS (`totalcontrol-server`) owns the device, the mixer model, TCS-state,
the Remote listeners, and part of the audio engine.
The GUI must become a TCS client (TODO H4, MASTER-GUI-MODEL slice 1).
The GUI may run on a different host than TCS (TCS headless, e.g. on a
Raspberry Pi, GUI on a workstation).

Requirements from the user:

- The TCS↔GUI protocol should be the same kind as the TCS↔Remote protocol.
  Shared code and concepts should be maximal.
- Obvious improvements over the Remote protocol are allowed.
- The GUI must be able to call up TCS menus and dialogs.
  TCS may be headless on another host.
- Sockets for the GUI connection were already considered.

## 2. What exists today (verified)

| Surface | State | Evidence |
|---|---|---|
| RME Remote listener | Complete: HTTP `?t=deviceList`/`?t=all`, UDP sessions, sets, `0x09` ack, `0x0b` deltas, `0x03` meters, epoch `0x11` close | `totalcontrol-server/src/http.rs`, `udp.rs`, spec `TOTALMIX-REMOTE-PROTOCOL-SPEC.md`, TODO H13 done |
| Settings socket | 5 ops (`get`, `set` audio-only, `switch`, `engine`, `mismatch`), Unix, request/response only, no push | `totalcontrol-server/src/settings.rs:594-779` |
| Server library | `Backend` trait + `CoreBackend` TD laws (actions, groups, snapshots, layouts, presets, reset, Control Room, typed scene apply) usable in-process only | `totalcontrol-server/src/backend.rs`, `core_backend.rs` |
| Remote client library | `remote_client::Client` speaks the RME Remote protocol; used by `--connect` mode | `totalcontrol-server/src/remote_client.rs:587` |
| Legacy GUI device path | Owns device via `device_service` thread (C1 commands, C2 snapshot, C3 meters); ~85 operations as `Run(closure)` | `totalcontrol-gui/src/device_service.rs:75-83,659-1291` |
| Legacy GUI audio path | `audio_path_service` (kernel-fact collector + PipeWire worker) runs in the GUI | `totalcontrol-gui/src/audio_path_service.rs` |
| OSC/MIDI engines | Live in the GUI, not in TCS (H19 open) | `totalcontrol-gui/src/osc.rs`, `midi.rs`, `controllers/`; TODO H19 |
| TCLink draft | Protobuf schema (incomplete address model), Python framing fixture in `docs/work/tclink/`. No Rust crate exists in the tree | `docs/work/tclink/tclink.proto`; `TOTALCONTROL-SUITE-ARCHITECTURE.md:370-372` claims a crate that is absent |
| TCS settings windows | Separate `totalcontrol-settings` binary (5 tabs), talks settings.sock | `totalcontrol-settings/src/td.rs`, GUI-SPEC §16.10 |

Three earlier proposals conflict and were never reconciled:

- MASTER-GUI-MODEL: GUI uses "the same protocol surface the Remote uses".
- SERVER-SPLIT-DESIGN §6.1.1: decided against Remote reuse; native socket protocol.
- TOTALCONTROL-SUITE-ARCHITECTURE: TCLink over protobuf. SERVER-CONTROL-PROTOCOL proposes a fourth shape (OSC `/tc/` tree).

This note resolves the conflict. Hypothesis labels mark unverified parts.

## 3. Design decision

**One semantic layer, two wire bindings.**

The RME Remote binding stays exactly as it is, for RME's client only.
The GUI binding is a native persistent socket protocol.
Both bindings share everything below the wire:

| Shared layer | Shared means |
|---|---|
| Field registry and addresses (`FieldId`, `Address::Channel/Cell/Monitor/Setting`) | One vocabulary. Spec `TOTALCONTROL-MIXER-STATE-SPEC.md` §3–4. |
| TD law application | One apply point: `CoreBackend::apply`. Remote sets, GUI sets, OSC, MIDI all enter here. |
| Actions | One action inventory (reset, snapshots, layouts, presets, groups, assignment, cue, talkback, scene apply). Spec §7, §12. |
| Change journal | One 4096-entry ring, origin-tagged, epoch-scoped (`remote_session.rs`). Both bindings read it. |
| Records | The GUI `Set` and `Delta` carry the same 8-byte key/value records as Remote set frames and deltas. One codec (`record.rs`), one key resolution, one parity rule. |
| Epoch semantics | A unit switch bumps the epoch and closes every session on both bindings. |
| Apply ordering | The serialized apply worker and the fetch barrier serve both bindings. |
| Meters source | One `MeterSnapshot` computed in TCS. Both bindings publish views of it. |

The GUI binding adds only what the Remote wire cannot express.
Each addition is an obvious-improvement justification, not a fork:

| Remote wire limitation | GUI binding improvement |
|---|---|
| Ack before apply, no rejection information (`udp.rs:905-917`) | `Ack{request_id, ok, error, revision}` after apply. The GUI must show rejected writes honestly (GUI-SPEC §1.1 display truthfulness). |
| Deltas only on the client's next heartbeat (`udp.rs:1058-1067`) | Immediate push on a stream socket. No heartbeat pacing, no clients that silently stop receiving. |
| No device events (xrun, unit lost, mismatch, save failure) | `Event` frames: epoch close, unit present/lost/switched, mismatch pending/resolved, sync error, save error, engine change, settings change. |
| Capability must be guessed by diffing the blob | `HelloAck` carries the device profile identity, channel topology, and capability set. |
| 10 state sessions, 15 s countdowns, refetch-per-connect (`remote_session.rs:18-32`) | Connection-lived sessions. Reconnect sends `Hello{last_revision}`; server answers journal delta or full snapshot. |
| Meters: 3×20-slot banks, peak-oriented word, heartbeat-paced (`meter.rs`, spec §6.4) | Typed meter frames: per-channel RMS + peak + OVR + FX, server-side peak hold, client-subscribed rate (default 15 Hz, the GUI draw rate). |
| No versioning, no auth (spec §3.2 divergence) | Protocol version in `Hello`. Token required on non-loopback TCP. Unix socket: same-user trust, as settings.sock today. |
| One TCP connection per HTTP fetch, 1 s device-list poll | One persistent connection per client. Unit list arrives in `HelloAck` and in `UnitListChanged` events. |

Protobuf is not used. Both ends are Rust in one workspace.
A binary frame header plus raw records for the state plane and small
typed payloads for the control plane are enough.
The TCLink draft's frame kinds, meter frame, and hub backpressure rules
are kept; its partial address model is replaced by the field registry
(the draft predates the registry and covers only ~11 parameters).

## 4. Transport

| Mode | Transport | Default |
|---|---|---|
| Same host (primary) | Unix stream socket `$XDG_RUNTIME_DIR/totalcontrol/link.sock` | Always bound with TCS |
| Other host | TCP, explicit opt-in bind | Port 7011 (7010 is the production Remote endpoint, `tray_config.rs:14-16`; the TCLink draft's 7010 collides) |
| Mock server | `link-mock.sock`, every answer marked simulated | As settings-mock.sock today |

Stream sockets give ordering, framing, and push for free.
UDP is not used for the GUI binding.
Meters on a stream need explicit drop policy (latest-wins per client,
see §6), because a stream cannot drop bytes the way UDP drops datagrams.
Hypothesis: at 15 Hz × ≤64 channels the meter stream is under 10 KB/s
and cannot back up behind GUI rendering. Verify by measurement in slice 1.

A non-loopback TCP bind requires a token.
The token lives in TCS settings and is shown in the TCS settings Remote page.
The GUI stores the endpoint and token in its own GUI config (one field each).
TLS is deferred. A LAN deployment is a trusted network, stated in the manual.

## 5. Frames

Frame: fixed header (magic, version, kind, flags, payload length, frame
sequence) followed by the payload. Kinds:

| Kind | Direction | Payload |
|---|---|---|
| `Hello` | C→S | protocol version, client name/version, capabilities, `last_revision`, meter rate, dialog capability flag |
| `HelloAck` | S→C | protocol version, session id, epoch, revision, served unit, present-unit list, device profile capabilities |
| `Snapshot` | S→C | Records blob (same bytes as `?t=all` minus session/sequence records), chunked if large |
| `Set` / `SetBatch` | C→S | Records. One gesture = one batch (see §7 undo). |
| `Ack` | S→C | request id, ok, error code + text, revision after apply |
| `Action` | C→S | Request id, action name from the §7 inventory, typed arguments |
| `Delta` | S→C | Revision, epoch, origin, records. Direct records withheld from origin; derived records to all (same rule as Remote, `remote_session.rs:308-360`). |
| `Meters` | S→C | Revision-independent meter frame (§6). Latest-wins. |
| `Engine` | S→C | Audio-path status snapshot (§8). Sent on change, plus on Hello. |
| `Settings` | both | TCS settings plane (§9). Get/set one page, returns refreshed page + validation errors. |
| `Dialog` | both | TCS dialog plane (§10). |
| `Log` | S→C | OSC/MIDI debug lines when subscribed (`Subscribe` params). `Action ClearLog` the other way. |
| `Event` | S→C | UnitSwitched/UnitLost/UnitPresent, MismatchPending/MismatchResolved, SyncError, SaveFailed, ServerStopping. |
| `Ping`/`Pong`, `Error` | both | Liveness; protocol errors outside a request. |

Request ids allow pipelining. Sets during a drag do not wait for their Ack.
The Ack still arrives in order per request and carries the post-apply revision.
The GUI shows a value as pending (orange, GUI-SPEC §1.1) until the Ack or
the confirming Delta lands. This replaces today's Mirror exceptions
(optimistic local updates at `device_service.rs:410-500,838-843,883-912,1195`):
no field is special-cased, every field confirms the same way.

Flow control, per client, server side:

- Delta queue bounded. Overflow: drop the client to `Resync` (full snapshot),
  never block the apply worker. (Same rule as the TCLink hub fixture.)
- Meter frames: overwrite pending frame. A slow client sees fewer frames.
- Control frames (Ack, Event, Dialog, Settings): never dropped; they are small.

## 6. Meters

TCS computes one meter snapshot from the device at device rate.
Peak hold and OVR latching happen in TCS (today: GUI service, `DS:1661-1760`).
Ballistics stay client-side. The GUI needs raw level + peak + OVR fast
enough that its canvas interpolation matches today's behaviour
(GUI inventory §7: 15 Hz ticks, canvas self-frames).

Meter frame per channel (input/playback/output, FX send/return buses):
RMS level, peak level, OVR flag. Values in dB as fixed-point tenths
or f32; encoding is a slice-1 detail. FX overload flags included.
Strength readouts derive client-side from the same frames.

The Remote `0x03` bank format is not reused on this binding.
It carries only 20 slots per bank and a peak-oriented word.
The decode from device meter pages to per-channel levels is shared code
(`meter.rs` laws), only the packing differs.

## 7. Writes, actions, undo

Field writes are `Set` records. Everything the legacy GUI cannot express
as a field write becomes a named `Action` through the same TD law path:

| Action family | Members (legacy GUI source) |
|---|---|
| Reset Mix | 10 variants (`app.rs:1959-1970,21524`). Server `run_reset` exists (`core_backend.rs:10073`). |
| Libraries | Snapshot store/recall slot 0–7 (+name), Layout store/recall 0–5, preset store/recall/factory. Server-side already (`core_backend.rs:10074-10097`). |
| Groups | Set members per kind+slot, link toggle, clear; global fader group toggle member/enable; mute/solo master toggle (remember-set semantics server-side). Server holds memberships (`groups.rs`); the GUI edit-session flash stays GUI-local. |
| Monitor | Cue set/clear (exclusive law server-side), Talkback on/off with config, Dim set/toggle, Dim recall, Speaker B, Mono, Mute FX, External Input, assignment set (move semantics, shared action). |
| Scene | `ApplyScene(document)` → existing `Backend::apply_scene` (`core_backend.rs:7755-7776`), gains a wire binding. `ExportScene` → server returns the scene document; the GUI writes the `.tcscene` file through its own file dialog. Factory scenes are server actions returning a document, applied through the same path. |
| Undo/Redo | See below. |
| Engine | §8 intents. |
| Units | `SwitchUnit{model, serial}` (today's settings.sock `switch`), `ListUnits` in HelloAck/Event. |

Compound writes that are GUI-local today move to the apply point:

- Trim fan-out to every routing (`app.rs:6481-6505`): client sends one
  Trim set; the law fans out. (Verify the typed trim law covers live
  writes, not only typed load; TODO G5e.)
- Linked-pair gain delta arithmetic (`app.rs:3600s`): the registry law
  owns it; the client sends the addressed gain set. The Remote binding
  already documents this law (OSC-SPEC §7; server input row, TODO G5b).
- Group/ganged propagation: server-side memberships already gang
  (`core_backend.rs:4249-4273`). Client gesture replication is deleted.
- Dynamics/Reverb/Echo whole-struct writes: the client sends per-field
  records from its local knob state. Read-modify-write races disappear
  because each field is absolute and the last writer wins per field.
  (Legacy parity note: today one knob sends the whole struct copied from
  live state. Per-field sets are strictly safer with concurrent clients.)

Undo: server-side. TCS keeps a stack of TCS-state scene documents
(cap 50, as today `app.rs:9491`), cleared on unit switch.
One undo step = one accepted `SetBatch` or `Action`, coalesced by the
client sending one batch per gesture (700 ms rule stays client-side:
the GUI batches drag updates and marks gesture end with the batch).
Undo/Redo are Actions. Device settings stay out of undo
(`keep_device_settings`, `app.rs:9663` parity).
Remote-protocol undo is a no-op in TCS today (`core_backend.rs:10069-10072`).
Server-side undo fixes that as a side effect. Decision needed: do
Remote-originated sets create undo steps? Recommendation: yes, one
journal, every origin. Open item §13.

## 8. Audio engine plane

The full audio-path service moves into TCS (H24 direction;
`AUDIO-RATE-AUTHORITY-AUDIT.md` froze the move until this protocol
exists — this note is that unfreeze point).
TCS already runs a partial engine service (`main.rs:1198-1204`,
settings.rs helpers). The GUI holds the complete intent executor
today (`audio_path_service.rs`) and direct-on-UI-thread PipeWire
fallbacks (`app.rs:3962-4095,13185-13209`) that must not survive.

The link carries:

- `Engine` status frames: detected path (PipeWire/JACK/ALSA), PCM owner
  and conductor name, graph rate, desired rate, running quantum/period,
  buffer, latency in/out (computed in TCS from kernel facts + core tables),
  transport diagnostics counters (scheduling/stream/session classes),
  digital input lock state, host sink volume.
- Engine intents as Actions: set desired rate, set desired quantum,
  force rate/quantum, set scheduling policy, re-prepare, host-volume unity,
  reset transport counters.

Picker states (Active/Grayed/Filler, owner tooltips, pitch envelope
clamp, clock-source lock while streaming) are computed in TCS from the
same pure `audio_path` model and sent in the status frame.
The GUI renders; it does not re-derive authority.
`audio_snapshot()` already carries much of this JSON (`core_backend.rs:13341-13390`);
the latency computation and counter classes are the additions.
Virtual surround sinks are TCS host actions (settings in TCS-state,
bridge spawn in TCS). The GUI sends two booleans.

## 9. TCS settings plane

One `Settings` frame kind covers the settings.sock vocabulary and more:

| Page | Contents | Today |
|---|---|---|
| Audio device | `apply_audio` vocabulary (clock, refs, pitch, options) | settings.sock `set` (`settings.rs:746-752`) |
| Engine prefs | desired rate/quantum, source-rate lock | settings.sock `engine` (`settings.rs:671-726`) |
| OSC | enable, dialect, ports, feedback host | TCS settings file only; engine in GUI |
| MIDI | enable, debug log, per-device in/out/protocol, options, assignments | TCS settings file only; engine in GUI |
| Startup | per-unit startup policy, OVR sample count | partially writable only via mismatch `always` |
| Remote | endpoint/port, link endpoint/token, connected clients | port read-only while running (GUI-SPEC §16.10) |

`get` returns the page; `set` applies immediately (GUI-SPEC §1.1
settings-dialog behaviour), validates server-side, persists atomically,
and returns the refreshed page plus per-field errors.
A refused value (e.g. sample rate while an owner holds the PCM —
today a known settings.sock hazard, `UCX-DEVICE-SETTINGS-AND-HOST-RATE.md:396-398`)
returns an error the GUI shows; it never applies silently.
Settings changes broadcast as Delta-equivalent `SettingsChanged` events
so a second GUI or the settings app converges.

The separate `totalcontrol-settings` binary becomes a client of this
plane. Whether it survives as its own binary or folds into the GUI is
open (§13). MASTER-GUI-MODEL decided the GUI absorbs the pages;
TRAY-APP-PLAN decided the opposite. This design makes either possible;
the plane, not the binary, is the contract.

## 10. Dialog plane — calling up TCS menus

TCS owns every dialog's state and transition. Any client may present it.

| Frame | Meaning |
|---|---|
| `DialogShow{page}` S→C | TCS asks a dialog-capable client to present `page`: `Mismatch`, `Settings:<page>`, `AudioConfig`. |
| `DialogAnswer{page, choice/values}` C→S | The presenting client returns the user's answer. Supervisor serializes; first valid answer wins. |
| `Action OpenDialog{page}` C→S | GUI menu entry asks TCS to open a page (e.g. Options → TotalControl, Options → MIDI and OSC, tray Settings). TCS replies with the page data on the Settings plane and marks the GUI as presenter. |

Rules:

- The mismatch question stays TCS-owned end to end
  (comparison, stored policy, post-write recheck; SERVER-SPEC §10).
  The GUI modal is a presenter, identical in role to today's tray card.
  GUI-SPEC §16 already allows this ("a connected TotalControl GUI may
  present the same dialog on TCS's behalf", ARCHITECTURE §9).
- With no GUI connected, the tray card on the TCS host still presents.
  With neither, TCS waits in `Mismatch` (today's behaviour, unchanged).
- On a headless Pi: TCS enters Mismatch, pushes `DialogShow{Mismatch}`
  to the connected GUI on the workstation, the user answers there,
  TCS serves. No local display needed at any point.
- Settings dialogs present locally in the GUI from Settings-plane data.
  Edits stream back as `Settings set`. `Close` is GUI-local.
  A second client opening the same page receives `SettingsChanged`
  events and converges; simultaneous edits are last-writer-wins per field.
- GUI-local dialogs (About, workspace/scene file confirmations, notice
  toasts) never cross the wire. Scene file dialogs are GUI-host IO (§7).

This satisfies the requirement directly: "call up one of the menus of TCS"
is `OpenDialog` + the Settings plane, from any GUI on any host.

## 11. Legacy GUI gap list

Inventory basis: `totalcontrol-gui/src/app.rs` Message enum (~185 variants),
`device_service.rs`, `audio_path_service.rs`, widgets, tray.
"Remote today" = what the RME Remote binding in TCS can already carry.
"Link" = this design. "Prereq" = TCS work that must land first.

### 11.1 Mixer core

| Legacy feature | Today | Remote today | Link | Prereq |
|---|---|---|---|---|
| Channel mute/solo, volume, pan/balance | Absolute sets via Mirror/worker | Yes (records) | `Set` | — |
| Matrix cells (level/pan) | `MatrixCellChanged` | Yes | `Set` | — |
| Stereo link/split | Setter per kind | Yes | `Set` (law server-side) | — |
| Phase L/R, width, MS proc | Setters | Yes | `Set` | — |
| Preamp: gain, 48V, PAD, Inst, level, AutoSet, sensitivity | Setters; linked-pair delta arithmetic GUI-local | Partially (gain law server-side per input row) | `Set`; arithmetic in law | Verify PAD/sensitivity laws |
| References (UC word / UCX per-channel groups) | Setters + group ordinals | Group projection exists | `Set` + `apply_audio` vocab | — |
| Trim (fan-out to all routings) | GUI-local fan-out | Typed load only (hypothesis) | `Set`, law fans out | Live-write trim law |
| FX send / return | Knob sets | Yes | `Set` | — |
| Cue (exclusive) | Immediate device action | Yes (shared action) | `Action CueSet` | — |
| Global mute/solo masters (remember-set) | GUI-local `MasterSet` | No (block-3 flags only; membership host-side in TCS-state) | `Action MasterToggle` | Master-set action in TCS |
| Drag streams (fader, knob, crosspoint, EQ handle, pitch) | Canvas press/drag/release; coalescing in worker inbox | Sets at gesture rate, ack-before-apply | `SetBatch` per gesture segment + Ack; coalescing server-side by key | — |
| Relative nudges (cursor keys, wheel, encoder) | GUI computes absolute | Absolute only | Client computes absolute `Set` (native client may also send `Nudge` action later) | — |
| Atomic EQ band point (freq+gain in one gesture) | `EqBandPoint` | Two records | One `SetBatch` (atomic at apply worker) | — |
| EQ types/freq/Q/gain, low cut | Setters | Yes (input/output rows) | `Set` | — |
| Dynamics whole-struct | List copy → whole struct | Per-field records exist | Per-field `Set` | — |
| Reverb/Echo whole-struct + global FX page | Whole struct | Block-3 records | Per-field `Set` | — |
| No Trim, Talkback receive, Loopback, Record enable | Setters | Yes | `Set` | — |

### 11.2 Control Room and monitoring

| Legacy feature | Today | Remote today | Link | Prereq |
|---|---|---|---|---|
| Dim set/toggle, Dim amount | Setters | Yes | `Set`/`Action` | — |
| Dim recall (restore pre-Dim level) | Immediate action | No proven record | `Action DimRecall` | Server action (state exists: recall_db settings) |
| Speaker B (+link), Mono, Mute FX | Setters | Yes | `Set` | — |
| Talkback on/off + input/dim config | Compound `set_talkback_with` | Select field typed; engage via action | `Action Talkback{on,input,dim}` | Confirm engage law parity |
| Listenback config | Settings struct | No | `Action`/settings fields | Law check (G2 precedence open) |
| External Input on/source/gain | Setters | Yes | `Set` | — |
| Assignments (Main/B/Phones/Cue target) | GUI map + multi-writes at apply | Yes (move semantics) | `Action AssignMonitor` | — |
| PFL mode, exclusive-solo flags | Settings | Yes (records) | `Set` | — |

### 11.3 Libraries, scenes, undo

| Legacy feature | Today | Remote today | Link | Prereq |
|---|---|---|---|---|
| Snapshots 1–8 store/recall/name | Workspace slots, `apply_scene` | Slot records (store/recall) | `Action` + name `Set` | Name field check |
| Layouts 1–6 store/recall | Collapsed-set in workspace | Slot records | `Action` | — |
| Groups edit session (flash, seed, add/remove) | GUI orchestration | Enable flags only (membership never sent by Remote) | `Action GroupSetMembers`; flash GUI-local | — |
| Temporary fader group, ganged flag | GUI-local | No | `Action` (TCS-state already stores `global_fader_*`) | — |
| Reset Mix ×10 | GUI scene surgery + apply | Server `run_reset` (block-5 `0x0005`) | `Action ResetMix{variant}` | Variant parity check vs `reset_action.rs` |
| Factory surround scenes | GUI builders | No | `Action FactoryScene{kind}` → document → `ApplyScene` | Move builders to TCS (they already build via core scene path) |
| Scene open/save/save-as | GUI file IO + `apply_scene` | No file plane | GUI file dialog; `ApplyScene(document)` / `ExportScene` | Wire `apply_scene` (in-process today) |
| Undo/redo (50-deep, gesture-coalesced) | GUI scene stacks | No-op | Server stacks + `Action Undo/Redo`; gesture = one batch | Server undo journal |
| Host-scene vs live-model arbitration, startup reapply | GUI (`host_scene`, merge, +1 s reapply) | TCS startup sync owns it | Server-side already; GUI deletes its copy | Parity verification (H18) |
| Channel rename | GUI-local labels only (never in Scene) | Name records exist server-side | `Set` name records; GUI keeps display-name preference | Decide label owner (see §13) |

### 11.4 Device settings and audio engine

| Legacy feature | Today | Remote today | Link | Prereq |
|---|---|---|---|---|
| Clock source (locked while streaming) | Picker, gated GUI-side | Block-3 records | `Settings` audio page + `Engine` status carries editable flag | — |
| Sample rate 3-state picker, current-rate readout | GUI derivation from poll | No | `Engine` status (state + owner tooltip data) + intent Actions | Audio service in TCS |
| Pitch slider (envelope clamp, external-clock freeze) | 3 GUI paths (`set_pitch`, `write_pitch_clock`, `pro_pitch`) | `apply_audio` accepts `pitch_percent` | `Settings` audio page; one path | Retire `pro_pitch` duplication |
| Optical/SPDIF/WC options, references, EQ+D record, AN12, Input Link, Width | Setters/`apply_audio` | Partial | `Settings` audio page | — |
| Firmware/serial, input lock/rate status | Poll 250 ms | `audio_snapshot` JSON | `Engine` status + HelloAck identity | — |
| Graph rate/quantum pickers, pending-orange reconcile | GUI + APS intents + UI-thread fallbacks | Engine prefs only (3 keys) | Intents as Actions; status drive picker state | Audio service in TCS (H24) |
| Latency in/out computation | GUI formula from live stream + tables | No | Computed in TCS, sent in `Engine` status | Move computation with service |
| Transport diagnostics counters + reset | Poll 250 ms, GUI baselines | `audio_snapshot.diagnostics` exists | `Engine` status; `Action ResetCounters` | Reset class semantics server-side |
| Host sink volume + unity | APS read + `SetSinkUnity` | No | `Engine` status + Action | Audio service in TCS |
| Audio performance (cpu_dma_latency hold) | GUI-local fd | No | TCS setting + TCS holds fd while streaming | TCS holder |
| Virtual surround 5.1/7.1 sinks | GUI spawns bash bridge | No | TCS settings (TCS-state) + TCS spawns bridge | Move bridge to TCS |
| Playback meter tap (PipeWire monitor) | GUI `pw_meter` when no device feed | Server meters from device only | TCS decides source; GUI sees unified `Meters` | Source selection parity |

### 11.5 Surfaces, dialogs, lifecycle

| Legacy feature | Today | Remote today | Link | Prereq |
|---|---|---|---|---|
| Options menu → Audio Config / TotalControl / MIDI and OSC / Control Room | GUI panels | No | `OpenDialog` → Settings plane pages (§10) | Settings plane |
| SCENE menu (Open/Save/SaveAs/Factory) | rfd dialogs + apply | No | GUI-local dialogs + Scene actions (§7) | Wire scene actions |
| Startup mismatch modal | GUI-local flow (legacy) | Tray card via settings.sock | `DialogShow{Mismatch}` → any presenter | — (server done, H3) |
| TCS settings windows (tray, 5 tabs) | Separate binary, settings.sock | settings.sock ops | Settings plane; tray keeps fallback | — |
| Tray (legacy GUI tray: Show/Hide, Dim, snapshot recall, Settings, Quit) | In GUI process | TCS tray exists (TotalControl-tray) | TCS tray is the one tray; GUI tray role deleted. `Show GUI` launches/connects GUI | Launch path host→GUI address config |
| Unit picker (top bar) | `available_targets()` in GUI | `switch` op needs model+serial from caller | `HelloAck` unit list + `Action SwitchUnit` | Server enumeration already internal; expose list |
| Device switch teardown/reapply | GUI full sequence | Supervisor transition + epoch close | Server transition; GUI receives EpochClose → resync | — |
| OSC 1.96 + Global engines + feedback | GUI workers | None in server | Engines move to TCS (H19); feedback generated there | H19 |
| OSC/MIDI debug logs | GUI rings (500 lines), always populated | No | `Log` subscription + `ClearLog` | H19 (log source in TCS) |
| MIDI controller discovery (ALSA/procfs) | GUI scans TCS-host? No — GUI host | No | Enumeration in TCS; list in Settings page data | H19 |
| Controller definitions (file load, options, assignments) | GUI loads files | No | TCS loads; options/assignments are Settings data; malformed-file reasons in page data | H19 |
| Meters display (ballistics, strength text, FX meters, output power-sum fallback) | GUI canvas + bus | Remote banks (different packing) | `Meters` frames; ballistics client-side; power-sum fallback in TCS meter computation | Verify fallback parity |
| Undo/redo keys, zoom, Tab views, rename/type-in fields, hover, collapse, flyouts, routing modes (Submix/Free interpretation), matrix hover readout | GUI-local | n/a | Stay GUI-local. Gesture→absolute-set translation stays in GUI | — |
| Keyboard shortcuts blocked under modal | GUI | n/a | Same, with dialog presenter state from TCS | — |
| Single-instance socket, `--minimized`, autostart | GUI tray | TCS tray owns autostart (`tray.json`) | GUI single-instance stays (window mgmt); session autostart is TCS tray's | — |
| CLI flags (`--mock*`, `--osc*`, `--view`, `--scale`, `--flyouts`, `--device-panel`) | GUI args | Mock server exists (`--core mock`) | GUI gains `--connect <addr>` / `--tcs <path>`; `--mock` becomes connect-to-mock | Link client mode |
| GUI config / `.tcws` workspace / `host-settings.json` | GUI writes all | TCS-state/TCS settings exist server-side | Split per STATE-SPEC §3/§7 (H21 remainder): GUI keeps presentation only; workspace scene→TCS-state migration at cutover (H4) | H21 completion |

### 11.6 Summary of the gap

- Field writes (the majority, ~60% of Messages): supported by Remote
  records today; the link reuses them unchanged.
- Actions (~15%): mostly exist server-side as TD laws; they need a wire
  binding, not new semantics. Two need new server state: undo journal,
  master-set toggle law.
- Engine plane: the service must move to TCS (H24). This is the largest
  single move. The GUI's UI-thread PipeWire fallbacks die with it.
- OSC/MIDI hosting (H19): prerequisite for dialog parity and for
  headless operation with controller surfaces. Already decided; not done.
- File IO stays on the GUI host by design (dialogs, `.tcscene` writes).
  The wire carries documents, never paths.
- Debug logs and controller discovery need log/enumeration data on the
  Settings plane. Small additions, listed above.

## 12. Migration slices

| Slice | Change | Behaviour after |
|---|---|---|
| 0 | Prereqs: H19 OSC/MIDI in TCS; audio_path_service in TCS (H24); H21 store split completion; server undo journal; `GroupSetMembers`/master-toggle actions; trim live-write law verification | TCS can host everything the GUI shows, headless |
| 1 | `totalcontrol-link` crate (frame codec, records, client). Server link listener (Unix). GUI `--connect` read-only mode: Snapshot→Scene projection, Delta→mirror update, Meters→MeterSnapshot. The existing `Mirror` type gains a link transport behind the same trait surface | GUI renders a live TCS-served mixer; device still opened by GUI for control (read-only shadow) |
| 2 | Writes: `Set`/`SetBatch` + Ack; pending-orange replaces optimistic exceptions; gesture batching | GUI controls TCS mixer; Remote and GUI concurrent |
| 3 | Actions plane (Reset Mix, libraries, groups, assignments, talkback/cue compounds, scene apply/export, undo) | Full mixer parity incl. Scene menu |
| 4 | Settings + Dialog planes; mismatch presentation in GUI; tray fallback unchanged | "Call up TCS menus" works; headless Pi + remote GUI mismatch answered |
| 5 | Engine plane; GUI `audio_path_service` retired as writer; surround bridge + audio-perf holder in TCS | Audio Config panel fully TCS-driven |
| 6 | OSC/MIDI config + logs over link (engines already in TCS from slice 0); settings binary folds into GUI or becomes link client | MIDI and OSC dialog parity, debug logs remote |
| 7 | TCP link listener + token; retire GUI direct device path, `device_service`, host-settings residuals | One device owner. GUI is a pure client (H4 done) |

Slice 1 is deliberately read-only. It proves the Snapshot→Scene
projection and meter rates against the live server before any write path
moves (correctness first, P1). Slice 2's Ack replaces every optimistic
exception at once; the exception list (`device_service.rs` §9.3 of the
inventory) is the checklist.

Test plan per slice: mock server (`--core mock`) drives the GUI client
in CI; golden record blobs against captured Remote traffic (existing
`tm-diff` tooling); two-client convergence (GUI + Remote + OSC) on the
mock; slow-client drop-to-resync; epoch switch mid-drag.

## 13. Open items

| # | Question | Recommendation |
|---|---|---|
| 1 | Server-side undo steps from Remote-originated sets: yes or no? | Yes. One journal, every origin. |
| 2 | Channel display labels: device name records (server) or GUI-local overlay (today)? | Server name records are the model; GUI keeps only the show-original-names preference. Rename writes records. |
| 3 | Does `totalcontrol-settings` survive as a binary? | Fold pages into the GUI; keep the binary only if slice 4 shows a second presenter is wanted. |
| 4 | Link TCP port and token UX | 7011, opt-in bind. Token shown in Remote settings page; GUI prompts once, stores token in GUI config. |
| 5 | Meter frame values: f32 dB or fixed-point? | Decide in slice 1 by bandwidth/latency measurement. Either is compatible with the frame kind. |
| 6 | `Nudge`/relative verbs on the wire? | Not in v1. Native client sends absolute sets. Add only if a second native client (TUI) needs it. |
| 7 | Trim live-write law and Dim-recall action semantics on hardware | Verify against UCX/UC captures before slice 3 (needs-capture where absent). |
| 8 | GUI→TCS discovery on a LAN (address entry vs mDNS) | Manual address in GUI config, same as Remote client host field. No discovery protocol in v1. |
| 9 | Multiple GUIs presenting dialogs simultaneously | First `DialogShow` presenter owns the question; server serializes answers (supervisor rule). Settings pages converge via `SettingsChanged`. |
| 10 | Does the TUI become a link client too? | Yes, same crate. Out of scope here; free once slice 1 lands. |

## 14. Contradictions resolved

| Earlier conflict | Resolution in this design |
|---|---|
| MASTER-GUI-MODEL "same protocol surface as Remote" vs SERVER-SPLIT "never reuse Remote" | Same semantic layer and same record vocabulary; different wire binding. Both statements become true at different layers. |
| TCLink protobuf draft | Frame kinds, meter frames, hub rules kept. Protobuf and the partial address model dropped (field registry supersedes). Rust `totalcontrol-link` crate replaces the absent crate the suite note claimed. |
| Settings UI in tray app vs in GUI | The Settings plane is the contract. Either presenter works. GUI absorbs pages per MASTER-GUI-MODEL; the settings binary becomes a thin client or retires (§13.3). |
| TCLink port 7010 | 7010 is shipped Remote (127.0.0.2). Link TCP is 7011, opt-in. |
| Shared memory for same-host clients (SERVER-SPLIT "decided") | Not used. One stream-socket code path for local and remote. Simpler, and meter drop policy is explicit. Revisit only on measured need (P3). |
| GUI-owned layout blob in TCS (suite §9) vs GUI-owned GUI config (STATE-SPEC) | STATE-SPEC stands. GUI config never leaves the GUI host. |
| Headless editor rejected vs headless GUI-anywhere | No contradiction: TCS serves pre-configured state headless; setup and dialogs happen in a GUI wherever it runs, through this link. |

## 15. Evidence index

- Server listeners, sessions, settings ops: §2 table.
- GUI inventory: Message enum `app.rs:2088-2613`; Mirror exceptions
  `device_service.rs:410-500`; audio intents `audio_path_service.rs:103-129`;
  menus/dialogs `app.rs:14830-14917,15492,17644,21688,22078`;
  meters `device_service.rs:1309-1349,1622-1831`.
- Specs: `TOTALCONTROL-SERVER-SPEC.md`, `TOTALMIX-REMOTE-PROTOCOL-SPEC.md`,
  `TOTALCONTROL-MIXER-STATE-SPEC.md` §3–4,§7,§12,
  `TOTALCONTROL-STATE-SPEC.md` §3,§5.4,§6,§7, `TOTALCONTROL-GUI-SPEC.md` §1.1,§1.3,§1.4,§3.3,§16.10.
- Work notes: `MASTER-GUI-MODEL.md`, `SERVER-SPLIT-DESIGN.md`,
  `TOTALCONTROL-SUITE-ARCHITECTURE.md`, `HEADLESS-OPERATING-MODEL.md`,
  `TODO.md` H4/H9/H19/H21/H24, `AUDIO-RATE-AUTHORITY-AUDIT.md:150-154`.

## 16. Amendment 2026-12-12 — client specification and decisions

The protocol contract now lives in
[`TOTALCONTROL-CLIENT-SPEC.md`](../spec/TOTALCONTROL-CLIENT-SPEC.md).
This section records the decisions and evidence behind it.
It supersedes §7 (undo), §11.3 (labels), §13 items 1, 2, 3 and 5.

### Remote undo/redo (evidence)

- Verified: the Remote undo button sends one ordinary set record
  `00 00 00 d0 = 0.0` to the host. Undo is a host command. It is not client-local.
  Evidence: REMOTE-PROTOCOL-SPEC §4.12.3 and §8 undo trace;
  `bench/data/tm-actions-20261130/README.md:7-10,23`.
- Verified: the host executes undo as host application state.
  OSC-SPEC §12.4: undo/redo write no UCX registers.
- No evidence: a Remote-protocol redo record exists in any capture.
  Open item H26 (needs-capture). Do not invent the record.
- No evidence: whether host undo reverts Remote-originated sets.
  The TCS journal (§6 of the client spec) keeps one journal for every origin.
  The missing capture does not block it.
- Defect: TCS consumes the Remote undo record as a no-op
  (`core_backend.rs:10069-10072`). REMOTE-PROTOCOL-SPEC §4.12.3 requires
  the server to treat that set as undo. TODO H25 tracks the fix.

### Decisions

| # | Decision | Consequence |
|---|---|---|
| 1 | Full server-side undo/redo journal for our clients. | One journal, scene-document entries, device settings excluded. GUI gesture batching defines entry boundaries. |
| 2 | RME Remote behaviour stays as RME intended it. | Remote undo executes the journal once H25 lands. Remote redo stays unimplemented until captured (H26). No TCS invention. |
| 3 | Labels: RME model kept; our GUI adopts it. | Name records are host-owned served state (already in TCS, `FieldId::Label`). The legacy GUI-local label overlay retires at cutover. Empty records draw factory names. Full clients rename freely. Scoped clients cannot rename (CLIENT-SPEC §10). |
| 4 | Settings stay in TCS. | The settings plane (CLIENT-SPEC §9) serves all presenters. The GUI menu calls individual tabs or all tabs via `OpenDialog`. The settings binary stays for now: it is the only settings surface when no GUI runs (RME Remote only). Retirement is re-decided after slice 4. |
| 5 | Meters: complete frames at the subscribed rate. | Full frame, every channel, silence included. Default 15 Hz. Changed-only packing is rejected for v1: a channel omitted from frames freezes at its last client value. Cost of full frames is ~300 B/frame, ~5 KB/s per client at 15 Hz. Encoding (fixed-point vs float) is measured in slice 1 (CLIENT-SPEC §13). |
| 6 | Submix scope for network clients. | User rights in three classes, as in the RME manual: full, view-only, scoped to a set of one or more output pairs. One TCS user list binds link clients and RME Remote sessions. Enforcement at the TCS apply point. Reads unfiltered in v1. GUI presentation in GUI-SPEC §18. Amended 2026-12-12 (manual evidence, UCX-II Remote chapter): RME defines "viewing only, changing a specific sub-mix, or full access" expressly for band members' monitor mixes. |
| 7 | TCP port 7011, token per credential. | Unix and loopback TCP need no token. Non-loopback TCP needs the credential token. The token and the scope are one entry, managed on the Remote and clients settings page. |
| 8 | Full rights are binding-relative. | Rights authorize; the binding bounds what a session can express. RME "full access" is smaller than link full access: the Remote binding cannot edit group membership (membership is host state the protocol never serves; the Groups card writes only block-3 enable flags — REMOTE-PROTOCOL-SPEC §4.7.1, §6.8 trace) and its submix selection is client-local view state that sends no record (§4.7.1). TCS keeps both RME behaviors. The link carries group-membership actions, so a full GUI client is a true full remote operation. Selection stays per-client view context on every binding (MIXER-STATE-SPEC §6.9); TCS has no privileged host view to diverge from. |

## 17. Slice 6 MIDI split sketch (deferred design)

User direction, 2026-12-12. The split is designed in slice 6, not now.

- OSC and MIDI engines live in TCS (H19 stands).
- The MIDI surface splits into two settings pages:
  - ARC-specific page: the ARC USB device surface.
  - Generic MIDI page: enable/disable device MIDI functionality;
    Mackie configuration over the device MIDI ports; other
    controllers over the device MIDI ports.
- USB MIDI controllers (separate USB devices, not the unit's ports)
  must also be configurable. How the generic page presents device
  ports versus USB controllers is the slice-6 design question.
- The current single MIDI & OSC dialog (one controller listbox
  mixing unit ports and USB devices) is the legacy shape to replace.

## 18. Protocol model decisions (2026-12-13)

User direction, 2026-12-13, after the desk session on the link GUI.
These decisions are recorded here. Implementation follows in slices
tracked as H32–H34 in `docs/work/TODO.md`. The specifications move
with the implementation slices.

Verified by code inspection on 2026-12-13:

- The server sends the Ack before the originator's derived delta.
- The client reader advances its cursor on Ack (`client.rs:313`).
- The next delta then looks like a gap and triggers a full resync.
- Dedupe is per-connection (`link.rs:630`).
- The GUI mints a new instance id per reconnect (`link_client.rs:499`).
- Outbound session queues are unbounded (`link.rs:484`).
- Meter frames are sent unconditionally at the negotiated rate (`link.rs:771`).

Hypothesis, test pending (H34): output records are display-addressed
on the wire while the projected GUI scene is internal-ordered.
One round-trip test decides it.

### Decisions

| # | Decision | Consequence |
|---|---|---|
| 1 | The server is the central control point. It keeps all clients current. It does not need to remember which client sent a change. | Native link sessions receive every changed record, including the originator's own direct records. Remote UDP sessions keep RME origin omission for TMFX compatibility. |
| 2 | An Ack is only an Ack. | Ack correlates one request with one outcome. Ack never advances a client cursor. The cursor advances on Snapshot and Delta only. A gap is a delta base ahead of the cursor. |
| 3 | The GUI applies its own write locally as provisional. | Confirmed layer plus pending overlay. Ack Applied promotes. Ack Refused rolls back. |
| 4 | Meters flow unconditionally at the negotiated rate. | Silence included. Default 15 Hz. |
| 5 | Keepalive is any-frame liveness. | The client sends Ping once per second per session. The server replies Pong at once. Any received frame resets the receiver timer. Client timeout 3 s. Server timeout 5 s. |
| 6 | Outbound queues are bounded per session. | Meters coalesce to the latest frame. Delta overflow closes the session. Snapshot on reconnect heals. |
| 7 | Dedupe survives reconnect. | One instance id per GUI process. Monotonic request counter across reconnects. Server store keyed by (instance id, request id), bounded. |
| 8 | A users-list change closes authenticated sessions. | Unix-socket sessions stay open. Clients reconnect with new rights. |
| 9 | Epoch is the server generation counter. | A unit change bumps it. A random boot id is mixed in so a restart never reuses an epoch. |
| 10 | All GUIs are equal for now. | No master GUI concept. The server is the master. Rights classes (full, view-only, scoped) remain the control. Offline prepared writes replay after the snapshot and win, with a notice. Epoch or boot mismatch drops the queue. |
| 11 | Monitor-pair split follows RME laws. | An assigned monitor pair cannot split. The device bit can be split by the front panel. The server re-links on detection (H34). Phones assignments are host-side; the unit receives nothing for them. |
| 12 | Mismatch presentation: sync first, then dialog. | The server sends the TC reference snapshot at connect even while a question is pending. Two sequential dialogs follow RME order: Channel and FX settings, then Mixer state. The first visible full GUI is presenter. The GUI raises its window on offer. The tray shows status only and answers nothing. |
| 13 | TC owns all settings. The GUI serves them. | Settings pages and dialogs are fetched from TC and presented by the GUI. GUI-local items stay local. Tray quick info is the exception: connected device and connected GUIs (ours and RME's). The default-GUI checkbox stays. A separately started remote GUI comes later; the TCP protocol already serves it. |

### Open decisions

| Item | State |
|---|---|
| Offline replay conflicts | Recommendation: same boot and epoch replays all queued writes, prepared values win, notice shown. Keys changed meanwhile are not skipped. |
| Structural base revision | Deferred. Fader writes are absolute and last-writer-wins. Add a base revision only if desk evidence shows harm. |
| Queue bound numbers | Implementation detail. About 2048 frames per session, meters always coalesced. |
