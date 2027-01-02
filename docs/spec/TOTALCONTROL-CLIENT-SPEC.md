# TotalControl client protocol specification

This document defines the native client protocol of TotalControl (TCS):
the link between TCS and a TotalControl GUI client.
The RME Remote wire format is defined in
[`TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](TOTALMIX-REMOTE-PROTOCOL-SPEC.md).
The mixer model, field registry and actions are defined in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md).
The visible behaviour of the GUI is defined in
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md).

## 1. Terms

| Term | Definition |
|---|---|
| Link | The native client protocol of TCS. |
| Client | A TotalControl GUI process connected to TCS over the link. |
| TC client | The Client. The short name used in prose. |
| TM client | A TotalMix Remote process on the Remote protocol. |
| Present device | A real Fireface the TCS host enumerates. |
| Served unit | The one unit TCS currently serves: a present device, or the mock device. |
| Mock device | The synthetic unit TCS can serve in place of hardware. Its state is discarded on every switch away from it. |
| Full client | A client whose credential carries full rights. |
| Scoped client | A client whose credential carries submix rights. |
| User | One entry in the TCS user list: a name, a password token, and rights. |
| Rights | Full, view-only, or scoped to a set of submixes (§10). |
| Submix | One hardware output pair of the served unit, addressed by its pair index in the device profile. |
| Scope | The set of submixes a scoped user may write (§10). |
| Session | One link connection with its rights, revision cursor and meter subscription. |
| Epoch | The generation number that closes every session after a unit change. A server boot id is part of the epoch, so a restart never reuses an epoch. Defined in [`TOTALCONTROL-SERVER-SPEC.md`](TOTALCONTROL-SERVER-SPEC.md). |
| Revision | The counter of accepted mixer changes of the served unit. |
| Record | One 8-byte key/value pair. The record key and value shapes are defined in [`TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](TOTALMIX-REMOTE-PROTOCOL-SPEC.md) §4. |
| Snapshot | The complete record set of the served unit at one revision. |
| Delta | The records changed by one accepted transition, with its revision and origin. |
| Set | One or more records a client writes. |
| Action | One named transition from the action inventory (§5). |
| Ack | The result of one Set or Action: applied, refused, partially applied, or superseded, with the resulting revision and a reason where applicable. |
| Meter frame | The per-channel meter values of one TCS meter snapshot (§7). |
| Engine status | The audio-path status of the TCS host (§8). |
| Settings page | One named group of TCS settings (§9). |
| Menu | One TCS-owned settings surface a client renders from a menu definition (§9.1). |
| Menu definition | The read-only structure TCS sends with a settings get: tabs, columns, sections, settings and elements (§9.1). |
| Tab | Level 1 of a menu definition: one branch per tab. |
| Column | Level 2 of a menu definition: one layout column of sections. A column carries no semantics. |
| Section | Level 3 of a menu definition: one titled group of settings, visually offset from other sections. |
| Setting | Level 4 of a menu definition: one row in a section, with a label, one element and a value binding. |
| Element | The control kind of a setting (§9.1.2). |
| Element payload | Level 5 of a menu definition: the choices, range, columns, actions or editor reference an element carries (§9.1.2). |
| Composite element | An element that binds more than one value or one record set: `collection_editor`, `assignment_row` (§9.1.3). |
| Collection editor | A composite element: a visible record list with add, edit and delete actions and one editor page per record. |
| Assignment row | A composite element: one label, one command listbox and one mode listbox. |
| Dialog | One TCS-owned question or settings surface a client presents (§11). |
| Presenter | The client that presents one dialog instance. |
| Journal | The TCS undo/redo stacks of the served unit (§6). |
| Journal entry | One undo step: the mixer state before one accepted change or one gesture (§6). |
| Gesture | One continuous user movement: one drag, one knob turn. A gesture identifier groups its batches into one journal entry. |
| Origin | The surface that caused a change: link client, Remote client, OSC, MIDI, device, or restore. |

## 2. Transport

| Mode | Transport | Rule |
|---|---|---|
| Same host | Unix stream socket `$XDG_RUNTIME_DIR/totalcontrol/link.sock` | Always bound with TCS. A same-host session carries full rights. |
| Other host | TCP stream, default port 7011 | Bound only on explicit opt-in in TCS settings. |
| Mock server | Unix socket `$XDG_RUNTIME_DIR/totalcontrol/link-mock.sock` | Every answer is marked simulated, as for `settings-mock.sock`. |

A connection is one persistent stream.
Frames are length-prefixed and may be pipelined.
Requests carry a request id.
Responses and events on one connection arrive in send order.
Acks and deltas form one ordered stream per session (§4).

Frame integers are little-endian.
One frame carries at most 1 MiB of payload.
Snapshot frames carry at most 256 KiB each.
A frame with invalid magic or an over-length prefix
closes the session without a state change.

The link has four logical channels on the one transport:

| Channel | Direction | Frames |
|---|---|---|
| Commands | Client → TCS | `Set`, `SetBatch`, `Action` |
| State | TCS → client | `Snapshot`, `Delta`, `Ack` |
| Telemetry | TCS → client | `Meters` |
| Status | TCS → client | `Event`, `Engine` status |

Telemetry never carries mixer state.
State never carries meter values.
A meter frame causes no state resynchronisation.

Authentication follows the transport:

- A Unix socket session needs no token.
  TCS creates the socket with mode 0600 in the per-user runtime directory.
- A TCP session on a loopback address needs no token.
- A Unix or loopback session without a user name is the local user.
  The local user carries full rights.
  This is a trust decision: any process of the same OS user on the
  TCS host is trusted with full rights.
- A TCP session on a non-loopback address authenticates by challenge-response.
  `Hello` carries the user name.
  TCS sends a fresh nonce.
  The client answers with a keyed hash of the nonce under the user token.
  The token itself never crosses the connection.
  TCS refuses the handshake on a missing user or a bad proof
  and sends no state.
- Non-loopback deployment assumes a trusted network or a secure tunnel.
  Transport encryption is an open item (§13).
  The challenge-response proof keeps credentials unrecoverable
  from a passive capture in the meantime;
  it does not protect session traffic from an active attacker
  on the same network segment.

The Remote listener keeps its own port and format.
The link never shares the Remote port.

A client derives co-hosting from its transport. A Unix or loopback session
is same-host. A non-loopback TCP session is remote. Controller ownership
follows this distinction
([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1).

## 3. Handshake

The client opens with `Hello`.
`Hello` carries the protocol version, the client name and version,
the user name for a non-loopback TCP session (§2),
a client instance id stable for the life of the client process,
the resume cursor (epoch, last revision; zero on first connect),
the requested meter rate in hertz, and a dialog-capability flag.

TCS answers `HelloAck` or refuses.
The protocol version is major.minor.
Minor versions are additive.
A major mismatch refuses the handshake with the reason.
A refused client shows the reason and does not retry unchanged.
`HelloAck` carries the protocol version, the session id, the epoch,
the current revision, the served unit identity,
the list of present units plus the mock device, and the device profile capabilities.
Each list entry names its model and serial. The mock entry is marked mock.
Each entry also carries `profile_id`.
`profile_id` is the profile label of the unit from the core profile table
([`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md) §2).
The canonical model name cannot distinguish the transport personalities that share one model name.
`profile_id` distinguishes them.
A client classifies topology, display order, meter ballistics and device kind from `profile_id` when the peer served one.
A client resolves those classifications by exact model name when the peer served none.
The field rides at minor version 1.
Minor versions are additive, so a peer at minor version 0 omits the field and reads as absent.
The served identity also carries the unit's hardware-revision word when the backend reports one; presence-list entries and older peers omit it and it reads as absent.
The capabilities name the channel topology and the supported controls.
A client renders only controls the capabilities support.

`HelloAck` also carries the session's user name and rights.
A scoped session receives its scope pair indices.
A full session receives the full user list:
name and rights per user, never a token.

TCS then sends one `Snapshot` at the current revision.
A client whose resume cursor names the current epoch and a revision
inside the change journal receives the missed deltas instead of a snapshot,
except while a startup question is pending (§11).
A client from another epoch, or outside the journal, receives a snapshot.
TCS captures the catch-up cursor and the live stream
under one lock.
Historical deltas and live deltas reach the client
in revision order, with no gap and no duplicate.

A scoped session carries its scope in `HelloAck`.
The scope is part of the session from the first frame.
TCS mints the scope from the credential. The client cannot widen it.

## 4. State synchronisation

TCS sends each accepted transition as one `Delta`.
The revision is the change-log index of the TCS change journal:
it advances by the number of records the transition changed.
A delta's base revision is the index before its records
and its revision is the index after them.
A `Delta` carries its base revision, its revision, the epoch,
the origin, and the changed records.
Output channel records address display channels.
The link library converts them to internal scene indices
on read, and internal indices to display channels on write.
Display order is profile data
([`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §5.8).
A client applies a delta whose base is at or behind its held revision.
Records are absolute values.
Applying them in stream order converges.
A client whose held revision is behind the base
discards its state and requests a fresh snapshot.
A client never applies a delta across a revision gap.

- Every changed record reaches every session, including the origin.
  The originator receives its direct records and the derived records alike.
- Records from the device reach every session.
- A change to the present-unit list reaches every session as one
  `units_changed` event. The event carries the full present list and
  the served identity. No session closes for a list-only change.

A session that falls behind the change journal receives a full-state
resync delta, or a closing event if the resync does not fit one frame.
Each session has a bounded outbound queue.
Meter frames coalesce to the latest frame.
A session whose outbound delta queue overflows
receives one resync.
A second overflow closes the session.
The client reconnects and resumes (§3).

Keepalive runs on the same stream.
The client sends one Ping per second per session.
TCS replies Pong at once.
Any received frame resets the receiver liveness timer.
The client reconnects after 3 s without a server frame.
TCS closes the session after 5 s without a client frame.

An Ack correlates one request with one outcome.
An Ack never advances a cursor.
Acks and deltas are serialised into the session's one ordered stream.
The cursor advances on Snapshot and Delta frames only.

A unit change bumps the epoch.
TCS closes every session with a closing event.
The client returns to the handshake state and re-registers.

The link library projects snapshot and delta records
to typed mixer state for the client application.
Application code consumes addresses and field values, never records.
The projection applies the linked-pair output fader law
([`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §6.6).
An odd member fader record contributes nothing while the pair is linked.
The even member record stands for both members.

## 5. Writes and actions

A client writes fields by their registry address
([`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §3).
A client never addresses a device register.
The link encoding of one field write is one record (§1).
The client link library owns that encoding.
Application code holds typed addresses and values.
TCS resolves each field write against the mixer state,
validates it, and runs the shared laws and write plans.

A `Set` carries field writes. A `SetBatch` carries field writes for one gesture segment.
A `SetBatch` is atomic.
TCS validates the whole batch before applying any field write.
A refused batch applies nothing.
One applied batch is one transition and one revision increment.
A write to one address twice in one batch keeps the last value.

A client sends the next batch without waiting for the Ack of the previous one.
TCS coalesces unapplied writes to one address from one session:
the newest value wins.
Every request receives exactly one Ack, including a superseded request.

Every mutating request carries a command id.
The id is unique per client instance and request.
TCS deduplicates by (client instance id, command id)
over a bounded recent window.
A duplicate returns the original Ack and executes nothing.
A reconnecting client reuses its instance id and counter,
so a retry after a dropped connection cannot execute twice.

An `Ack` reports one of four outcomes:

| Outcome | Meaning |
|---|---|
| Applied | The write changed state. The Ack carries the new revision. |
| Refused | Nothing changed. The Ack names the reason class. |
| Partially applied | Part of an action applied. The Ack carries the applied and failed counts. |
| Superseded | A newer unapplied write to the same address replaced this request. Nothing applied. The Ack carries the current revision. |

Refusal reason classes are invalid address, outside scope,
unavailable control, device busy, stale epoch, and startup question pending.
A partially applied outcome occurs on scene apply.
A refused write changes no state.
A client may show its own unconfirmed value as pending.
Ack Applied promotes the pending value.
Ack Refused rolls it back to the confirmed state.
A client never shows a refused value as applied.
A partially applied value settles to the confirming delta.

Concurrent writes to one field are last-writer-wins per field.
A `Set` carries no expected revision.
An old revision never refuses a write.
Every client converges on the same state from the same delta stream.

An `Action` names one transition of the action inventory:

| Action family | Actions |
|---|---|
| Reset | Reset Mix with one variant |
| Libraries | Snapshot store, recall and rename. Layout store and recall. Preset store, recall and factory recall. A snapshot recall may carry the per-recall load flags `load_rec_play_with_snapshot` and `load_groups_with_snapshot` (absent means off), `load_room_eq_with_snapshot` (absent means on) and `snapshot_do_not_load` (absent means 0). |
| Host channel state | Set one channel's trim (`block`, `index`, `db`). |
| Groups | Set group members, toggle a group link, clear a group. Set the global fader group. Toggle the mute master. Toggle the solo master. |
| Monitor | Assign a monitor path. Set the Cue target. Engage or release Talkback with its configuration. Set Dim. Recall Dim. Set Speaker B. Set Mono. Set Mute FX. Set External Input. Cancel every active PFL. |
| Scene | Apply a scene document. Export the current scene document. Apply a factory scene. |
| Engine | The intents of §8. |
| Units | Switch the served unit. |
| Undo | Undo. Redo. |

Every action runs through the shared action path of
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §7.
An action's parameters are the typed fields of its law there.
Its result is its Ack outcome.
No action writes the device outside the device gate.
A scoped session may send only the actions §10 allows.
Actions that name a desired state carry that state.
Toggle-shaped actions (the masters, undo, redo) rely on
command-id deduplication for retry safety.

The unit switch action is Acked applied
before the epoch closing event reaches any session.

## 6. Undo journal

TCS owns one undo journal per served unit.
The journal holds scene documents.
A scene document captures the complete undoable mixer state:
every mixer field the device profile carries,
excluding device settings and preset state.
One journal entry is the mixer state before one accepted change,
or before the first batch of one gesture.

A drag sends several batches under one gesture identifier.
The first accepted batch of a gesture opens the journal entry.
Later batches of the same gesture add no entry.
A batch flagged as the gesture end closes the gesture.
A gesture also closes after 700 ms without a batch.
A session close closes an open gesture.
Sets from surfaces without a gesture identifier (Remote, OSC, MIDI) group by a 400 ms time window from the window's first set.
Sets inside the window add no entry.
The first set after the window expires opens the next entry.
A batch or set that changes nothing opens no entry.
The snapshot staged at group begin stays staged until the group's first change or the group closes.
Undo and redo end any open group.
Undo restores the newest entry and pushes the current state to the redo stack.
Redo restores the newest redo entry.
An undo or redo restore loads the entry against the pre-load device read-back:
the load skips a record the device already holds (MIXER-STATE-SPEC §5.7). The
full-mixer convergence pass then replays every primary cell, so a device that
diverged from the model converges to the restored state. The returned delta is
the before/after diff of the served state.
A new accepted change clears the redo stack.
The journal is bounded. The bound is an implementation value.

Device settings are not journal state.
Undo never changes clock, rate, pitch, references, or options.
Preset store and preset recall create no journal entry.
A preset overwrite is not undoable.

Origin rules:

- A full client's gestures create journal entries.
- A full client's discrete batches create one journal entry each.
- A Remote client's sets create journal entries, grouped by the 400 ms window.
- An OSC or MIDI surface's changes create journal entries, grouped by the 400 ms window.
- The device itself creates no journal entry.
- A restore (scene apply, snapshot recall, layout recall, reset) creates one entry for the whole restore.

The Remote undo record is a journal undo command.
It is the block-5 record `00 00 00 d0` with value `0.0`, sent as an ordinary set.
TCS treats that set as undo, never as a session-id write.
The Remote redo record is `01 00 00 50` with value `0.0`.
TCS treats that set as redo, never as a state write.

A scoped client sends no undo.
TCS refuses Undo and Redo from a scoped session.

## 7. Meters

TCS computes one meter snapshot from the served unit.
Peak hold and the OVR latch live in TCS.
RMS release ballistics are client presentation.

A meter frame carries, for every input, playback and output channel
and for the FX send and return buses: the RMS level, the peak level,
and the OVR flag.

After the standard (pre-effects tap) channels, a meter frame may carry
a second channel list with the same layout read from the device's
post-effects taps. The list is absent when the backend has no
post-effects tap. It is appended after the standard channels, so a
decoder of the shorter layout reads the standard channels and ignores
the trailing list. The GUI's Post FX switch selects between the lists;
the selection is GUI-local and never changes what TCS serves.

A meter frame also carries the epoch and a per-session meter sequence number.
The sequence increments by one per frame.
TCS sends the complete frame at the session's subscribed rate.
The default rate is 15 Hz.
An accepted requested rate is 1 to 60 Hz.
A request outside that range is clamped.
A frame never omits a channel.
A silent channel reports silence in the frame.
A client derives its silence, release and numeric readouts from the frames it receives.

A meter frame is latest-value data.
TCS overwrites an unsent meter frame instead of queueing it.
A slow client receives fewer frames. It never blocks a write path.

## 8. Engine status and intents

TCS sends one engine status on handshake and on every change.
Engine status carries:

- the detected audio path: PipeWire, JACK, or direct ALSA;
- the PCM owner name and the conductor name, when present;
- the graph rate, the desired rate, and the device rate;
- the running quantum or period, and the stored quantum;
- Latency in and Latency out, computed in TCS;
- the transport diagnostics counters in their reset classes;
- the digital input lock states;
- the host sink volume;
- the server journal's undo and redo depths;
- which layout slots hold a stored layout;
- the host-only channel trims that have no served record: the
  non-zero trims, each entry `[block, internal channel index, dB]`.
- the snapshot dirty flag: whether the current mixer differs from
  the current snapshot slot under the default recall scope;
- the layout slot last recalled, 1-based; 0 when no layout has been
  recalled this session;
- the published controller-visibility masks: one entry
  `[block, channel, mask]` per channel that differs from the
  all-visible default. The key is absent until the first publish,
  so “never published” differs from “published empty”.
- the current window of every running TCS surface instance: one
  `[instance key, [[block, channel], ...]]` entry per instance.
  The key is always present; an empty list means no surface runs.
  Runtime state, never persisted.

An absent trim entry means trim 0. A client adopts the published
trims as server state.
TCS computes the snapshot dirty flag once, under the default recall
scope.
The flag is false when no snapshot slot is current.
The flag is false when the current slot is empty.
A tc-client GUI records the slot it recalls.
It adopts a served hide set only when the published layout slot
matches its recorded slot.
An empty-slot recall echoes its slot the same way.
A foreign recall never adopts into another GUI.
A tc-client GUI adopts the published flag unconditionally. A
tc-client GUI adopts the published visibility masks
unconditionally once the key is present. A tc-client GUI adopts
the served surface windows wholesale on every status, so a
stopped surface's channels leave the remote tint (§9.1 of the
controller specification). A GUI linked to TCS that
has never published seeds TCS from its local masks exactly once;
an empty local document publishes nothing. The two snapshot load
preferences stay GUI-local presentation state: TCS stores neither,
publishes neither, and a snapshot recall carries the preferences
as parameters only.

Rates are integer hertz.
Quantum and period are integer frames.
Latency values are float milliseconds.
Transport counters are integer counts in their reset classes.
Host sink volume is float percent and float decibels.
Journal depths are integer entry counts.
The client dims its Undo/Redo controls on the depths
([`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md) §1).

Engine status also carries, per picker, whether the value is editable,
a report, or controlled by an named owner.
The client renders the picker states from engine status.
The client derives no audio authority locally.

A client sends engine intents as actions: set the desired rate,
set the desired quantum, force a rate or quantum, set the scheduling
policy, re-prepare the graph, set the host sink to unity, and reset
the transport counters.
TCS validates each intent against the live audio path.
A refused intent returns a refusal Ack with the controlling owner named.

## 9. Settings plane

TCS settings have these pages:

| Page | Contents |
|---|---|
| Audio device | Clock source, references, pitch, optical and S/PDIF options, word clock options |
| Audio engine | Desired rate, desired quantum, source-rate lock, audio performance |
| MIDI | TCS-owned controllers (the unit's own ports and the TCS host's USB MIDI): enabled, debug log, per-device input/output/protocol, option values, key assignments |
| ARC | Enabled, device key, ARC key and encoder assignments (§9.1.5). The ARC USB surface is configured separately from generic MIDI controllers. |
| OSC | Enabled, dialect, input port, output port, feedback destination. TCS binds the listener and runs it with or without a GUI. |
| Startup | Per-unit startup policy, OVR full-scale sample count |
| Remote and clients | Remote endpoint and bound port, stored Remote port, link endpoint, the user list with rights, the Remote server and user-management enable flags, and the available submixes as stored pair index plus factory pair name |

A client reads one page with a settings get.
A client writes one page with a settings set.
A set applies immediately.
A set is atomic over the request:
TCS validates every value in the request against the live state.
One invalid value refuses the whole request and changes nothing.
The refusal names the invalid fields.
TCS persists an accepted set atomically.
Each page carries a settings revision.
An accepted set increments its page revision by one.
TCS broadcasts the changed page with its new revision to every session.
A client that misses a broadcast revision re-reads the page.

Virtual surround outputs are TCS-state, not a settings page.
The VU release rate is GUI config, not a settings page.
TCS-owned controllers are settings pages: the unit's own ports and the TCS
host's USB MIDI (the `midi` page), and the OSC listeners (the `osc` page)
([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1).
A remote or standalone GUI's own-host controllers are that GUI's GUI
config, edited locally. They are not a settings page.
The `midi` page also serves `card_id`: the served unit's ALSA card id on the TCS host.
A GUI uses the served card id to recognise the unit's own MIDI ports in its local discovery.
A GUI never derives that card id from its own mock topology.

A scoped session sends no settings traffic.
TCS refuses settings reads and writes from a scoped session.

### 9.1 Generic menu model

A settings page may carry one menu definition.
TCS sends the definition in the settings get, under the key `menu`.
The definition is read-only.
A settings set that carries `menu` is refused.
A page without a menu renders from its existing page values only.
A page with a menu renders from the definition and the page values.
The client renders no control the definition does not name.
The client invents no control the definition names differently.

The definition is derived by TCS for the served unit.
Choice lists are derived from the served unit's device profile capabilities.
A profile without a control contributes no choice for that control.
The derivation is TCS's decision.
The client treats every choice value as opaque.
The client never filters, extends or reorders a choice list.

Menu values live in the page values of the same get.
Each setting binds one or two value keys in the page values.
TCS supplies a default value for every bound key in the get.
A settings set writes value keys only.
TCS validates every written value against the definition TCS generated for the same served unit.
One invalid value refuses the whole set (§9).
The refusal names the invalid fields.
An unknown setting id is invalid.
A write to a read-only element is invalid.
A write to a disabled setting is invalid.
A write of an unavailable choice is invalid.

Assignment values are stored per served unit.
A unit switch shows the incoming unit's stored values.
A unit with no stored values shows the defaults TCS supplies.
One assignment set is stored per device.
It is presented for the selected device.

#### 9.1.1 Levels and shape

A menu definition has five levels.

| Level | Name | Carries |
|---|---|---|
| 1 | Tab | `id`, `title` |
| 2 | Column | `sections` |
| 3 | Section | `id`, `title`, `settings` |
| 4 | Setting | `id`, `label`, `element`, its value binding, its payload |
| 5 | Element payload | the choices, range, columns, actions or editor reference of the element |

One column is the default.
Two columns are a layout option.
A column boundary is presentation only.
No value, rule or choice depends on a column.

The definition shape is:

```json
{
  "menu": {
    "tabs": [
      {
        "id": "example_tab",
        "title": "Example",
        "columns": [
          {
            "sections": [
              {
                "id": "example_section",
                "title": "Section",
                "settings": [
                  { "id": "example_bool", "label": "Example",
                    "element": "checkbox", "value": "example_bool" }
                ]
              }
            ]
          }
        ]
      }
    ]
  }
}
```

A tab may carry `editors` beside `columns`.
An editor is a page of the same shape as a tab.
An editor is presented only as the record editor of a collection editor (§9.1.3).

Every setting carries these common fields.

| Field | Type | Rule |
|---|---|---|
| `id` | string | Unique within the menu definition. |
| `label` | string | The row label. For `checkbox` and `button` the label stands on the control. |
| `element` | string | One element kind of §9.1.2. |
| `enabled` | bool | Optional, default true. False greys the setting and refuses its writes. |
| `requires` | string | Optional. The `id` of a checkbox setting. The setting is greyed while that checkbox is false. |
| `tooltip` | string | Optional. A few words. Longer guidance lives in the manual. |
| `label_above` | bool | Optional, default false. For `listbox`: the label stands in the primary stack above the listbox, left-aligned, instead of in the label stack. |
| `span_label_stack` | bool | Optional, default false. For `listbox`: the listbox starts in the first stack and spans the first and second stacks. With `label_above`, the label above it starts in the first stack too. |
| `action_button` | object | Optional. One side control beside the element, in the secondary stack. A setting of its own: `id`, `label`, `element`, `value`, and the element payload. |
| `action_buttons` | array | Optional. Side buttons in the secondary stack, stacked vertically. Each entry is a setting of its own, as `action_button`. |
| `action_checkbox` | object | Optional. One side checkbox beside the element, in the secondary stack. A setting of its own, as `action_button`. |

#### 9.1.2 Standard elements

The element catalogue is closed.
A menu definition names no element outside this table.
A new element kind enters only through a revision of this specification.

| Element | Stored value | Payload | Write rule |
|---|---|---|---|
| `label` | string, read-only | `text` (fixed text) or `value` (live page value) | A set value is refused. |
| `checkbox` | bool | none | A non-bool value is refused. |
| `radio_group` | string choice | `choices`, at least two | A value outside `choices` is refused. |
| `listbox` | string choice | `choices`, at least one | A value outside `choices` is refused. |
| `button` | none stored | `action` (string id) | The set carries the button's `value` key as `true`. TCS executes the action and stores nothing. |
| `text_edit` | string | `value_kind`: `text`, `integer` or `decimal`; optional `min`, `max`, `unit` | A wrong kind or an out-of-range number is refused. |
| `slider` | number | `min`, `max`, `step`; optional `unit` | An out-of-range number is refused. |
| `progress` | number 0 to 1, read-only | none | A set value is refused. |
| `collection_editor` | array of records | §9.1.3 | §9.1.3 |
| `assignment_row` | two string choices | §9.1.3 | §9.1.3 |

A choice is one object.

| Field | Type | Rule |
|---|---|---|
| `value` | string | The stored value. Opaque to the client. |
| `label` | string | The rendered text. |
| `unavailable` | bool | Optional, default false. The choice renders with an unavailable mark. A write of it is refused. |

`listbox` is a closed choice.
The client offers no free-text entry in a listbox.
`radio_group` shows every choice at once.
`listbox` shows one choice and offers the rest in a dropdown.
The definition chooses between them.
The choice count never converts one element kind into the other.

`label` renders a report, not a control.
A `label` with `value` shows the live page value.
A `label` with `text` shows the fixed text.
`progress` renders a read-only status bar.

#### 9.1.3 Composite elements

A `collection_editor` value is an array of records.
One record is one object.
One record field is one editor setting `id`.
The payload is:

| Field | Rule |
|---|---|
| `value` | The page key holding the record array. |
| `columns` | Objects with `key` (an editor setting id) and `label`. |
| `editor` | The `id` of one editor page of the same tab. |
| `actions` | The row actions. `add`, `edit` and `delete` are the standard three. |

The client renders one table row per record.
The client renders one column per `columns` entry.
The record fields an editor setting binds are the record's fields.
Label and button editor settings bind no record field.
The editor page opens as a modal dialog over the menu.
A confirmed editor returns one record to the client.
The client then writes the whole record array in one settings set.
A cancelled editor writes nothing.
`add` appends the returned record.
`edit` replaces the selected record.
`delete` removes the selected record without an editor.
TCS validates every record against the editor page.
One invalid record refuses the whole set.

An `assignment_row` binds two values.

| Field | Rule |
|---|---|
| `command_value` | The page key holding the command choice. |
| `mode_value` | The page key holding the mode choice. |
| `command_choices` | The command choices for this row. |
| `mode_choices` | The mode choices for this row. |

TCS refuses a command value outside `command_choices`.
TCS refuses a mode value outside `mode_choices`.
TCS refuses an unavailable choice in either list.
The two choice lists are derived per row.
A row whose command class carries no modes offers one mode choice.
A bound value key may be a dotted path into the page values.
Each segment selects one field of the object at that level.
A numeric segment selects the object field of that name.
`assignments_device.0.command` selects the `command` field of row `0` of the `assignments_device` object.

#### 9.1.4 Rendering rules

The rendering of a menu is visible behaviour.
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md) §16.11 owns the look of every element.
This section owns only the binding between definition, values and writes.
A disabled setting shows its current value.
A disabled setting accepts no gesture.
A `requires` setting is disabled while its checkbox setting is false.
The checkbox setting itself is never disabled by its own `requires`.

Every accepted set broadcasts the changed page with its new revision (§9).
A client that receives a broadcast re-renders from the new values.
A client never derives a value locally and presents it as stored.
A client may show its unconfirmed value as pending until the broadcast (§5).

#### 9.1.5 First consumer: the ARC menus

The ARC settings page carries one menu definition with two tabs.
The tab titles are used verbatim.
The client presents the definition from `Options > ARC & Function Keys`
([`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md) §1.4.1).
Emission of the definition is not gated by the `midi` page's enabled value.
The `midi` page's enabled value gates the TCS-owned generic controller instances only.
GUI-owned instances (a remote or standalone GUI's own-host controllers) are gated by the owning GUI's GUI config.
Emission is not gated on a unit being served.
Without a served unit, TCS emits the ungated superset.
Every superset choice is available offline.
Offline writes store under the empty unit key.
The first served unit without stored assignments adopts the offline assignments.
Adoption copies the empty key's assignments to that unit's key.
Adoption persists the copy in the settings store.
A unit with stored assignments keeps its own.
Stored assignments are restored on every later serve of that unit.
The fresh device-bank defaults depend on the served unit's capability mask.
A mask intersecting `0x2030000` seeds rows 0 to 6 with the no-function command in toggle mode.
A mask with no intersection with `0xac0000` seeds row 1 in toggle mode and rows 0, 5 and 6 with the no-function command.
A mask with `0x200000` and the generation bit `0x1000` set seeds rows 0 to 6 in toggle mode; their codes keep the defaults.
Stored assignments are unaffected by any seed rule.
The stored mode byte of a row is gated by the class of its command.
Class 1 and class 2 commands store toggle mode.
Class 3 commands store the enable byte only.
Class 0 commands store the mode byte verbatim.
With no unit served, the offline seed keeps the unconditional defaults.

| Tab id | Title | Bank |
|---|---|---|
| `arc_device` | ARC and Function Keys | Device bank: keys arriving through the served unit. |
| `arc_usb` | ARC USB Settings | PC bank: an ARC USB forwarded by the unit, and an ARC USB on the TCS host's USB port. |

Both tabs share one command vocabulary.
Both tabs differ only in which bank's assignments they edit.
The F4 to F8 rows name host keyboard function keys.
No wire word delivers them.
TMFX gates these keys on its DisableInputViews preference
(the host global also read by its settings dialog alongside
UIPasscode): while that preference is nonzero the F4 to F8
dispatcher executes nothing.
TC carries no DisableInputViews preference, so TC sets no
gate on these keys.
A focused GUI window delivers an F4 to F8 press to its
device-bank row, press only.
Key repeat repeats the press.
A snapshot code on the row recalls through the snapshot path.
Every other code executes through the ProgramKeys executor.
The `arc` page carries the TCS-owned banks. A remote or standalone GUI's
own-host ARC USB uses the same command vocabulary but stores its
assignments and usage setting in that GUI's GUI config
([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1).

Both tabs carry one column.
Each section holds one column of the same stacks
([`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md) §16.11.1).

Sections and settings of both tabs:

| Tab | Section title | Setting | Element | Rule |
|---|---|---|---|---|
| `arc_device` | Remote Controller | Prog, A to F | `assignment_row` | One row per key. |
| `arc_device` | Remote Controller | Default Encoder Function | `listbox`, `label_above`, `span_label_stack` | Last setting of the section. `choices` derived below. One `action_button` side control: Default. It resets every device-bank row and the encoder function to the defaults. |
| `arc_device` | Function Keys | F4 to F8 | `assignment_row` | One row per key. |
| `arc_device` | Import/Export all ARC, Function Keys and ARC USB Settings | SAVE, LOAD | `button`, actions `arc_export`, `arc_import` | Client-local JSON actions. SAVE writes the assignment values to a JSON file. LOAD reads them back as one settings set. Neither key reaches TCS. |
| `arc_usb` | Keys | 1 to 15 | `assignment_row` | One row per key. Labels are the key numbers. |
| `arc_usb` | Foot Switch | fs | `assignment_row` | The footswitch row. |
| `arc_usb` | (none) | Default Encoder Function | `listbox`, `label_above`, `span_label_stack` | `choices` derived below. Two `action_buttons` side controls: All Off sets every PC-bank row to the no-function command. Default sets every PC-bank row to its default. The section carries no title. The setting label above the listbox says it. |
| `arc_usb` | Usage of PC connected ARC USB | (none) | `listbox`, `span_label_stack` | No caption in front of the listbox. Choices: Always, Ignore PC connected ARC USB, Disable when device is offline. One `action_checkbox` side control beside it: SysEx only. |

`SysEx only` is a writable checkbox.
TCS stores writes of `sys_ex_only` with the `arc` page values.
The ARC USB session forces packed mode while it is on
([`../midi-controllers/RME_ARC_USB_MIDI.md`](../midi-controllers/RME_ARC_USB_MIDI.md) §11.2).

The usage setting gates the PC-connected ARC USB of the owning process.
`Always` processes it unconditionally. `Ignore PC connected ARC USB` never
processes it. `Disable when device is offline` processes it only while the
served unit is online. For a GUI-owned ARC USB, it processes only while the
link is up.
TCS serves one unit. The usage setting applies to one ARC USB session.
The usage value stores with the owning process's controller configuration:
TCS settings for a TCS-owned ARC USB, the GUI's GUI config for a GUI-owned
one.

The encoder function choices are, in order:

| Slot | Label | Rule |
|---|---|---|
| 0 | Volume Main (Default) | Always present. |
| 1 to 4 | Volume Phones 1 to 4 | One entry per phones pair the served profile carries. Absent pairs contribute no entry. |
| next | No function | Always present. |
| next | Volume Main (0.1 dB) | Always present. |
| next | Volume Main (0.5 dB) | Always present. |
| last | Volume Main (TotalControl) | Always present. Same label in both tabs. |

The key rows' command choices are the capability-filtered command list of the served profile.
A command the profile does not carry is absent from the list.
A command the executor cannot run on the served profile is not offered.
A row whose current command cannot run keeps that one choice, marked `unavailable: true`.

## 10. Rights and submix scope

A user carries one of three rights classes:

| Rights | Meaning |
|---|---|
| Full | Every write and action this specification defines. |
| View-only | No writes and no actions. Reads and meter frames only. |
| Scoped | Writes and actions to the user's scope only, defined below. |

A scoped user names a scope: a non-empty set of submixes.
A submix is one hardware output pair
by its pair index in the served unit's device profile.
One user may carry several submixes.

The scope allows writes to these addresses only, for the pairs in the scope:

| Address | Fields |
|---|---|
| Cell with destination in a scoped pair | Level, pan, solo flag |
| Channel of a scoped pair (output row) | Fader level, balance |

The scope allows these actions only:

- Talkback engage and release, when a talkback configuration already exists. The configuration itself is not writable by a scoped client.

View-only allows no writes and no actions.

Scoped and view-only refuse everything else, including:

- a cell write to any other destination, including the Main destination;
- any channel field outside the scoped pair's output row:
  source mute, solo, gain, EQ, dynamics, trim, width, link, and names;
- a rename of any channel, including the scoped pair's channels;
- monitor assignments, Cue, Dim, Speaker B, Mono, Mute FX, External Input;
- group membership and group links;
- snapshot, layout, preset, and Reset Mix actions;
- scene apply and export;
- undo and redo;
- engine intents;
- unit switch;
- settings reads and writes;
- dialog answers (§11).

Enforcement lives in TCS at the apply point.
A scoped write outside the scope is refused before any law runs.
The refusal Ack names the scope as the reason.
Enforcement is identical for every client surface that carries a scope.

Reads are not filtered in this version.
A scoped client receives the full snapshot, all deltas, and all meter frames.
The GUI presents the state read-only outside the scope
([`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md) §18).

A unit switch revalidates the scope against the incoming unit's profile.
A scope pair that does not exist on the incoming unit
closes the session instead of widening it.
Pairs that exist stay in the scope.

Rights and binding capability are separate axes.
Rights authorize a session.
The binding bounds what a session can express.
Full rights on the Remote binding are not full access to the mixer:
the Remote binding carries no group-membership edit,
because membership is host state the Remote protocol never serves
([`TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](TOTALMIX-REMOTE-PROTOCOL-SPEC.md) §4.7.1).
The link binding carries the group actions of §5.
A full link client edits membership.
A full Remote client does not.

Selection is view context on every binding.
The selected submix is per-session presentation state
([`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §6.9).
No binding writes selection into mixer state.
Two clients may show different submixes at the same time.
The Remote binding additionally serves the last output-fader
selection as block-5 property `0x0032` for clients that follow the host.

The same rights bind RME Remote sessions.
TCS validates the Remote token against the user list
([`TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](TOTALMIX-REMOTE-PROTOCOL-SPEC.md) §3.2).
A Remote session carries its user's rights.
A Remote set outside the user's rights is acked and not applied.
It produces no delta.

The Remote server enable flag gates every Remote fetch.
A disabled server refuses the fetch.
With user management off, every fetch carries full rights.
The user list has no effect then.
With user management on, the fetch token must match a listed user.
An empty user list accepts no Remote fetch.
Disabling the server drops the live Remote sessions.
Enabling user management drops the live Remote sessions.
The `remote_clients` page serves each user by name, rights and pairs, plus whether a password is set.
A full session also receives the stored plaintext token when TCS stores one.
A hash-only legacy entry serves an empty token.
No hash is ever served.
The served submixes follow TC display order.
Each served pair stays the stored internal pair index.
The `osc` and `remote_clients` pages serve `our_ip`: the TCS host's IP address and host name in one string.
TCS computes the value on the TCS host.
A client renders it as an information-only readout and never computes its own address for it.
The value carries no port suffix.

## 11. Dialog plane

TCS owns every dialog's state and transition.
A client presents dialogs. TCS decides.

| Frame | Direction | Meaning |
|---|---|---|
| `DialogShow` | TCS → client | Offer one dialog instance, by id: the startup mismatch, or one settings page. |
| `DialogAccept` | client → TCS | Accept presentation of one dialog instance. |
| `DialogDecline` | client → TCS | Decline presentation of one dialog instance. |
| `DialogAnswer` | client → TCS | Return the user's answer for the presented dialog instance. |
| `DialogClosed` | TCS → client | The dialog instance ended: answered, presenter lost, or superseded. |
| `OpenDialog` action | client → TCS | Ask TCS to open one settings page in this client. |

Rules:

- Every capable full session may present a dialog instance.
  TCS offers one dialog instance to every capable full session.
  A presenting client raises its window on the offer.
  TCS offers the dialog as soon as the question is published.
  No grace period precedes the offer.
  The first valid answer wins; TCS then sends `DialogClosed` (reason
  `answered`) to every session, closing the dialog on the others.
- A client claims presentation only when its window is visible.
  Visible means: a window exists, it is not hidden, and the
  compositor confirms it is not minimized.
  A client whose window is not visible does not accept the offer.
  It retains the offer.
  It claims on regaining visibility.
  The first claim wins.
  TCS closes the instance on every other session (reason
  `superseded`).
- An answer names its dialog instance id.
  TCS refuses an answer for a closed or unknown instance, and closes the
  dialog on a session whose answer arrives after another session's.
- If the presenter disconnects with a dialog outstanding,
  TCS offers the same dialog instance to the next capable client.
  The question itself survives the presenter.
- Only a full client presents or answers a dialog.
  TCS sends no `DialogShow` to a scoped session.
- The startup mismatch question is answered only through this plane
  or through the settings socket.
  All surfaces submit to the same TCS transition.
  The tray shows the pending state. It does not answer.
- A settings page presented in a client reads and writes through §9.
  Closing the page is client-local.
    - With no presenter, TCS keeps the question pending.
  The unit is not advertised while a mismatch is pending.
  The link sends the TCS-state snapshot at connect
  as the visual reference even while a question is pending.
  Deltas are withheld while the question is pending.
  A fresh snapshot follows the answer.
  The mismatch is presented as two sequential dialogs:
  Channel and FX settings first, Mixer state second.
  Writes, actions, and settings sets are refused with the
  `startup question pending` reason.
  Meters and engine status continue: they report the device, not
  the unapplied state.

## 12. Mirroring between clients

The serving process holds one mixer state. Clients of two classes read and write it: TotalControl GUI clients on this link, and TM Remote clients on the Remote protocol. This section states what mirrors for each class.

### 12.1 TotalControl clients — complete synchronization

Every TotalControl GUI client holds identical mixer state. A mixer-state change made in any TotalControl GUI client appears in every other TotalControl GUI client. The origin of a change does not affect the result. Every setting that is not listed in §12.4 and is not a live meter frame is synchronized mixer state under this section.

A rename in a TotalControl GUI client writes the served channel name records. The served name is the one label store for channel names. A GUI-local user label is a cache of the locally entered name. It never replaces the served name for another client.

Stored groups synchronize as they are built. Membership is per destination cell: each membership click during a group-edit session writes the group's served membership at the session's selected submix destination at once. A link toggle writes the served group flag at once. Clearing writes empty memberships across every destination and off flags for every kind and slot. Another TotalControl GUI client adopts the served per-destination membership masks and link state; its membership display and edit session read the mask at its own selected submix. The temporary fader group synchronizes the same way: each shift-click membership toggle and each gang toggle writes the served free-group membership at the selected destination and the flag at once. Group domains follow the host Groups card: a mute group holds hardware inputs and software playbacks, or hardware outputs, never both; a solo group holds hardware inputs and software playbacks only; a fader group spans all three rows. Clearing is per storage place: arm clear, then click the place. Clearing a mute group unmutes its members. Joining a group by an edit click is additive. The strip keeps its other memberships for mute and solo. A fader cap already in a stored fader group cannot join another stored fader group. The click changes no mute or solo state. A click that does not fit the place empties the pending membership. A channel already in the global master set stays in that set as well. Turning the free fader group off clears its served membership on every client.

### 12.2 TM Remote clients — compatibility with the RME host

A TM Remote client receives the behaviour of a host serving TotalMix Remote clients, as specified in `TOTALMIX-REMOTE-PROTOCOL-SPEC.md`. Connection and session behaviour follow that specification. Record order and scales follow that specification. Per-session submix selection and meter frames follow that specification. A divergence from the specified host behaviour is a defect.

The host selection is served state as block-5 property `0x0032`. A TotalControl GUI client's selection writes that property for TM Remote followers. A TotalControl GUI client never adopts it. A TM Remote client's own selection is per-session state.

A channel name record is empty unless the channel carries a custom name. A custom served name replaces the client's default name. A rename in a TotalControl GUI client writes the served name records and reaches TM Remote clients. A rename from a TM Remote client writes the served name records and reaches TotalControl GUI clients as the served channel name. A TotalControl GUI user label takes display precedence over the served name in that GUI.

Stored groups are published to TM Remote clients. Membership of every kind rides the served masks. Every kind rides its block-3 enable flag. A TM Remote client writes enable flags only. It does not write memberships.

Channel hide state and layout masks are served host state. TM Remote clients apply the served hide state to their view.

### 12.3 Per-element mirroring

| Element | TC GUI to TC GUI | TC GUI to TM Remote | TM Remote to TC GUI |
|---|---|---|---|
| Names and user labels | Mirrored | Mirrored as served name records | Served name records; user label keeps display precedence |
| Mute, solo, PFL, cue and cue target, pan/balance, link state | Mirrored | Mirrored | Mirrored |
| Fader levels, Main sends, FX send and return | Mirrored | Mirrored | Mirrored |
| Trim, EQ, dynamics | Mirrored | Mirrored | Mirrored |
| Control Room assignments, states and settings | Mirrored | Mirrored where the protocol carries the field | Mirrored where the protocol carries the field |
| Stored groups | Mirrored as built | Masks and flags served | Enable flags only |
| Mute/solo global masters | Mirrored | Enable flags `0x0001`/`0x0002` served; the pause face derives per client from the enable and the selections | Enable flags only |
| Temporary fader group | Mirrored as built | Free-group mask and flag served | Free-group mask and flag |
| Snapshots and snapshot names | Mirrored | Mirrored | Mirrored |
| Audio settings | Mirrored | Mirrored where carried | Where carried |
| Selected submix, routing mode, row mode, layout presentation, live meter levels | Local (§12.4) | Host selection served as `0x0032`; client selection per-session | Client selection per-session |

### 12.4 Per-client presentation state

The following state is local to each TotalControl GUI client. It is never written to served state by a TotalControl GUI client. It is never adopted from another TotalControl GUI client.

| State | Rule |
|---|---|
| Window position, window size and fullscreen state | Local to each GUI. |
| Two-row / three-row view mode | Local to each GUI. |
| Slideout state: which panel is open on which strip, expand and collapse of slideouts | Local to each GUI. |
| Channel minimized/collapsed state per strip; active layout indicator | Local to each GUI. A layout recall requested in this GUI adopts the served hide state once, in this GUI only. |
| Mixer layout slot contents and slot names | TCS-state, served to every client. A layout store requested in this GUI first establishes this GUI's collapsed set as the served hide state, then stores the slot on the server. |
| Submix/free routing-mode presentation, including per-strip free targets | Local to each GUI. Values written through it are mixer state and synchronize. |
| Selected submix and selected side; Main-display flag | Local to each GUI. |
| Sidebar state: open/closed, panel-open flags, sidebar zoom, mixer scroll position | Local to each GUI. |
| View tab (Quick/Mixer/Matrix); Quick View channel selection | Local to each GUI. |
| Matrix mono-mode presentation toggle | Local to each GUI. |
| FX panel open/closed | Local to each GUI. |
| Channel template document (`gui-layout.json` geometry, visual tokens, colours and templates) | Local to each machine. It carries no mixer values. |
| Show-original-names display toggle | Local to each GUI. |
| Numeric meter readout source (peak/RMS) | Local to each GUI. |
| Hover, keyboard focus, selection anchor, text-editing and rename-in-progress buffers, drag state, group-edit session (including its target destination), Assign-menu state, Control Room settings dialog open state | Transient per-GUI state. A commit of an edit is mixer state and synchronizes. |

Live meter levels are telemetry in both classes. Meter frames carry no mixer state. Per-GUI VU ballistics and release rate are presentation state.

## 13. Implementation status

| Item | Status |
|---|---|
| Remote listener (RME wire format) | implemented |
| Settings socket (`get`, `set`, `switch`, `engine`, `mismatch`) | implemented |
| Link transport (Unix), handshake, snapshot and delta | implemented: server listener, GUI `--connect` client. TCP follows in slice 7. |
| Link sets and Acks | implemented: atomic batches, journal deltas broadcast to every session including the originator, superseded and deduplicated requests. Cross-reconnect dedupe by (instance id, request id). |
| Served-unit selection | implemented: HelloAck and `units_changed` events carry the present list plus the mock device; the `switch_unit` action serves any listed unit, mock included. Mock state is discarded on switch away. |
| Link actions | implemented: reset, snapshots, layouts, presets, group membership/link, trim, audio settings, scene apply/export, undo/redo. |
| Undo journal | implemented in TCS: gesture-grouped scene-document entries, cap 50. The Remote undo and redo records execute it. |
| Layout slot names | Slot names are the served block-5 name buffers. TotalControl clients show generic slot labels. |
| Meter frames on the link | specified, not implemented |
| Engine status and intents on the link | implemented: TCS audio-path service (copied from the GUI), status frames with server-computed latency, intent actions, surround bridge and audio-performance holder in TCS. The GUI service copy retires in slice 7. |
| Settings plane | implemented: audio device, audio engine, startup (policy, OVR count, audio performance), OSC and MIDI configuration, remote/clients info. Whole-request atomic. The `arc` page emits a menu definition (§9.1, §9.1.5) and validates assignment writes against it. |
| Dialog plane | implemented: GUI-presented sequential mismatch dialogs over the TCS-state reference snapshot sent at connect, first visible full GUI claims at offer and raises its window, takeover on disconnect. Settings pages present from settings-plane data in the GUI. |
| User list, rights and submix scope | implemented: TCS user list in settings, TCP challenge-response, submix-scoped write enforcement on the link and on Remote sessions, token validation at `?t=all`. |
| Remote-protocol redo record | implemented in TCS (§6); real-client capture open (§14) |

## 14. Open items

| Item | Condition |
|---|---|
| Remote-protocol redo record | One captured redo gesture from the real Remote client against a host, with the set frame and the answering delta. |
| Undo origin on the RME host | One captured sequence: Remote-only change, Remote undo, host delta reverting that change. Decides whether vendor-host undo reverts Remote-originated sets. TCS journal behavior (§6) does not depend on the answer. |
| Meter value encoding | Fixed-point tenths of dB, or float. Decided by the first bandwidth measurement; the frame kind does not change. |
| Remote refusal form for out-of-rights sets | One captured out-of-scope set from a rights-limited Remote user against a vendor host, with the host reply. TCS behavior is defined in §10 pending the capture. |
| Filtered read projection for scoped clients | A snapshot containing only the scope and the meter sources. Deferred; §10 reads are unfiltered in this version. |
| Talkback from a scoped client to the engineer | A talkback direction from a stage input to the engineer output. Not in the current monitor model. |
| Journal persistence | Whether the journal survives a TCS restart. The entry count bound is 50. |
| Credential storage form | Token at rest in TCS settings: plain, or hashed. The challenge-response proof (§2) works over a hash of the token. |
| Transport encryption for non-loopback TCP | TLS for the link listener, or a deployment rule that requires a secure tunnel. §2 defines the trusted-network assumption until then. |
| Cross-GUI same-channel rename masking | A stale GUI-local user label masks a later served rename from another TotalControl GUI on the same channel. Decided by origin-aware label adoption in the link publish path. |
| Cumulative client record map removals | A delta cannot express a removed record. A membership-changing server transition can leave a stale field in a remote TotalControl GUI until the next snapshot. |
| Unlinked right-channel solo in the RME host | Observation from a vendor-host experiment: right input channels, when unlinked, do not solo. The projector follows per-channel solo flags as served. |
| Exhaustive TC widget census | The settings-app widget inventory outside `controllers/map.rs` is by example. Completed before the element catalogue is declared frozen. |
