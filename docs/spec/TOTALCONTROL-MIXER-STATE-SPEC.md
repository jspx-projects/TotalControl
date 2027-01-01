# Mixer state model

This specification defines the device-independent mixer state model and the
layers that read and write it. It is the owning specification for the field
registry, the device profile, the mixer state, the action and write-plan
layers, and the failure matrix.

It defines a model, not a protocol encoding and not a file format. The
TCS-state file and GUI config remain owned by
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md); the scene remains
owned by [`TOTALCONTROL-SCENE-SPEC.md`](TOTALCONTROL-SCENE-SPEC.md); the
visible controls remain owned by
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md).

The field registry data, the UCX and UC profiles, the protocol maps, the read
projection and the typed TCS-state document are implemented. The
authoritative model owns the input mute and input phase fields end to end:
model transition, write plan, device write, read-back reconciliation, served
state and typed persistence. The law application model is §12. Every
transition kind resolves its row, compiles the declared law order and
validates a typed change set against the row's write patterns. The Cell row is
split into its store, mirror, Main and reconcile laws. The other rows delegate
their law bodies to the existing semantic helpers; their device plans remain
per action until the differential gate passes. The matrix rows that remain
open for evidence are named in §14.

## 1. Terms

| Term | Definition |
|---|---|
| Family | One channel address space: input, playback or output. |
| Channel | One addressable channel inside a family. |
| Channel field | One property of one channel. |
| Field | A semantic property with one global identity. |
| Cell | One matrix crosspoint, addressed by source and destination. |
| Device cell array | The device storage for cell leaves, addressed by destination row and source column. It holds the matrix cells, the Main display row and the fader column. |
| Cell field | One of level, pan or flags on a cell. |
| Source | A channel used as a matrix input. The fader column is not a source. |
| Destination | A hardware output row or the Main destination. |
| Main bus | The Main destination row 0. It is a destination, not a source. |
| Fader column | The per-destination matrix column that stores the served output fader. It is not a source. |
| Main display | The derived source-fader value at the Main destination address. It is the host projection of the device row-0 cell; the device Main fan-out reads that same cell. |
| Output fader | The served per-output level and balance. |
| Output strip level | The internal output-strip DSP leaf, separate from the served output fader. |
| Monitor | The control-room and monitoring paths. |
| Processor | A semantic label for a group of effect fields. It is not a state scope. |
| Preset pool | Saved effect parameter values in the library or device store. |
| Scope | An address-space kind: channel, cell, monitor or setting. |
| Address | A scope instance plus a field identifier. |
| Address pattern | An exact address or a declared scope: every cell, the Main row, a channel field in one or every family, a monitor field or a setting. |
| Field registry | The global semantic field definitions. |
| Device profile | Model-specific topology, ranges, defaults, names, capabilities and semantic annotations. The profile table and selection are defined in the device-profile specification. |
| Device instance | One physical unit: profile, serial, firmware, configuration and sync state. |
| Device settings | Unit-owned values: preamp gain, 48 V, PAD, Inst, references, clock source, rate and the switch register. |
| Device read-back | A transient snapshot of the unit's current settings, read at connect and on a device change. |
| Device mirror | The last applied device values kept in TCS-state for comparison and mismatch detection. |
| Mixer state | The live mixer model: channels, cells, monitor, settings and host-owned values. |
| TCS-state | TCS's complete current state for one unit. It contains the mixer state, host stores, opaque records and the optional device observation. TCS-state is owned by the state specification. |
| Action | An operation with a precondition, a transition, a write plan and a postcondition. |
| Transition | The semantic change an action performs. A raw record is an input to a transition, not a transition. |
| Law | One state derivation or one declared postcondition. A law never writes the device. |
| Law row | The ordered law ids that apply to one transition kind, direction and context, with the write set and postcondition. |
| Law matrix | The total, ordered set of law rows and the resolver that fails closed on an unknown transition. |
| Law application point | The one traversal that resolves a transition to a row and runs the row's laws once. |
| Change set | The typed log of addresses a law or an action changed. It is output, not a new transition. |
| Write intent | One semantic device operation produced by the planner. The driver map encodes it. |
| Event law | A law that applies a one-time state change for a transition. It runs once per transaction. |
| Derivation law | A law that recomputes a declared target from its dependencies. It runs when a dependency is dirty. |
| Validation law | A law that checks a postcondition without changing state. |
| Dirty set | The bounded set of addresses whose dependencies changed in a transaction. |
| Refused | A transition the device or model forbids. It is reported, never counted as success. |
| Partial | An action that applied a prefix of its plan and stopped. It is not a clean transition. |
| Write plan | The ordered semantic writes an action needs. The driver map encodes them into physical writes. |
| Scene | A saved projection of TCS-state, optionally sparse. |
| Snapshot | A scene stored in a TCS-state slot. |
| Presentation state | The GUI-owned layout, selection, colours and ordering. It is GUI config. |
| Library | TCS-state snapshots and preset slots, plus explicit scene files. |
| Device store | Device-resident saved state. |
| Session | Per-connection server and client state. |
| Protocol map | One protocol's projection of state to its own codes. |
| Remote code | The property number used by the TotalMix Remote protocol. |
| View context | Client-local view input, for example the selected submix. |
| Opaque record | A TCS-state record whose field the model does not interpret. It is stored and served unchanged. |
| Hazard | A field whose wrong value can cause hearing, physical or safety harm. |

One term names one concept. Family is the only name for the three channel
address spaces. Block appears only in a protocol map. Property appears only in
a protocol map. Served appears only in a protocol map. Field value is the value
of a field.

## 2. Model boundary

The model separates five layers:

| Layer | Owner | Role |
|---|---|---|
| Device profile | Model data | Declares topology, presence, ranges, defaults, names, capabilities and reset-table reference. |
| Mixer state | TCS | Holds the live mixer values with per-field authority. |
| Action | TCS | Validates and performs a transition over mixer state. |
| Write plan | TCS | Orders the semantic write intents an action needs. The driver map encodes them. |
| Protocol map | Each protocol | Projects mixer state to codes and redirects writes to actions. |

The mixer state contains the mixer only. The following are separate and are
persisted in the TCS-state file or their own stores:

- snapshots, layouts, the preset pool and explicit scene files;
- group membership and mute/solo masters;
- temporary group state and presentation state in the GUI config;
- session state;
- device settings and the device read-back;
- opaque records.

A protocol code is not a field identity. A remote code, an OSC address, a MIDI
control and a device register are external. The field registry is
protocol-independent.

TCS-state uses one value per field. A field never has two owners. The
authority axis records whether the device or TCS is the source of truth.

## 3. Identity and address

### 3.1 Field identity

`FieldId` is globally unique and is the semantic identity of one field. It is
never renumbered and never reused. A deprecated field stays defined and is
marked deprecated.

A field keeps the same kind, unit, domain, coupling and hazard in every
address. Differences in range, default, presence, code and write capability
live in the device profile and the protocol maps. A different meaning requires
a new `FieldId`.

The registry key is the persistence key. It is a stable ASCII identifier,
unique and never reused. The human-readable name is not the persistence key.
The Rust variant name and the numeric order are not persistence keys.

### 3.2 Address

```
Scope = Channel | Cell | Monitor | Setting

Address =
    Channel(family, channel, FieldId)
  | Cell(source, destination, FieldId)
  | Monitor(path kind, path, FieldId)
  | Setting(FieldId)

Source = Channel(family, channel)
```

The Main bus is a destination. The fader column is a separate
per-destination field set. A channel identity is `(family, port, lane)`. Port
and lane survive a configuration change; transport mode, rate band and wire
index are configuration properties.

An address is valid only when the registry declares the field for its scope
and family. An address that fails validation is a model error.

## 4. Field registry

A registry row defines one field:

| Column | Meaning |
|---|---|
| `FieldId` | Global semantic identity |
| `key` | Stable ASCII persistence key, unique and never reused |
| `name` | Human-readable name |
| `kind` | Bool, dB, pan, enum, integer, number, status or label |
| `unit` | dB, linear, hertz, seconds, milliseconds, ratio, code or none |
| `domain` | Level, pan, frequency, time, ratio, code or label |
| `scopes` | The address scopes the field applies to |
| `families` | The channel families the field applies to |
| `coupling` | State-level law between fields, or identity |
| `semantic_role` | Config, Telemetry or Identity |
| `hazard` | None, Hearing, Physical or Safety |

The registry does not contain device ranges, defaults, presence, addresses,
encodings, remote codes, reset behaviour, persistence policy or display order.

`semantic_role` describes what a value is, not who owns it:

- **Config**: a value that describes the current mixer configuration.
- **Telemetry**: a measured or observed value.
- **Identity**: model, serial, firmware or another object identity.

A derived value keeps the role of its source. Derivation is conveyed by
authority and storage in the mixer state.

Every served field, every writable field and every status field has one
registry row. The profile declares which addresses are present.

## 5. Device profile

A device profile is model-specific and versioned. It is authored as defaults
plus overrides and expanded with a device configuration. It is declarative
data; guards are predicates, not code.

The concrete profile is one object with two specification layers. The profile
table, selection, transport, host operations, preamps, meters, layout and
scene compatibility are owned by
[`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md).
This section defines the semantic layer the mixer model consumes: field
applicability, ranges and defaults, write capability, topology identity,
reset-table reference, evidence and hazard policy.

### 5.1 Identity and configuration

The profile carries model name, product id, model class, capability version
and firmware constraints.

`expand(profile, configuration)` produces the flat channel and field table.
The configuration carries sample rate and rate band, clock source, optical
input and output mode, ADAT mode, MADI frame mode and other transport modes
that change channel count or presence.

A channel that is absent at a rate keeps its identity and its value as hidden
state. It is inactive, not renumbered or cleared.

### 5.2 Channel topology

The channel row schema is in the device-profile specification. The mixer model
consumes the row identity, kind, pair structure and presence.

The profile declares:

- channel count per family;
- channel kind per channel: microphone preamp, instrument, line, digital
  transport, phones or software;
- digital transport per digital channel: S/PDIF, ADAT, AES or MADI;
- channel grouping and pair structure;
- presence, readability and write capability per field.

### 5.3 Access, persistence and write capability

These axes are independent per address:

| Axis | Values |
|---|---|
| `present` | True or false |
| `exposed` | True or false: the profile offers a control for the address |
| `readable` | True or false |
| `writable` | Always, Never or When(guard) |
| `write_path` | DirectRegister, DspParameter, VendorCommand, ActionOnly(action), HostDerived or Unsupported |
| `readback` | True or false |
| `persistence` | Snapshot, Reset, Device or Never |

`device_writable` is derived: true for every write path except HostDerived and
Unsupported. It is not authored twice.

Guards have signatures and reference state fields:

- `WhenClockMaster`
- `WhenVarispeedEnabled`
- `WhenInputKind(kinds)`
- `WhenEffectEnabled(field)`
- `WhenPairLinked(pair)`
- `WhenConfigurationBand(band)`

A guard is evaluable from state alone and references only fields present in the
same configuration.

Legal combinations:

| Rule | Requirement |
|---|---|
| `present` false | `exposed` false, `readable` false, `writable` Never |
| `writable` not Never | `present` true |
| `write_path` HostDerived or Unsupported | `device_writable` false |
| `semantic_role` Telemetry | `writable` Never, `persistence` Never, not in reset |
| `persistence` Device | DeviceStore capability required |
| `hazard` not None | No write from a profile default; safe bound on cross-model apply |

### 5.4 Matrix topology

The matrix shape schema is in the device-profile specification. The mixer model
consumes the source and destination identity, the Main row, the fader column
and the Main display scan set.

The profile declares source kinds and counts, destination count and base, the
Main destination row, the fader column, the Main display row, routable
destinations, the Main display scan set, the hidden destination rule and cell
field presence per source and destination.

The fader column is a per-destination field set. It is not a source. The Main
display row is a derived mirrored cache. The Main bus is a destination.

### 5.5 Monitor topology

The monitor path rows are profile data. The mixer model consumes the path
identity and field set.

The profile declares path count, path kinds (Main, Main B, Phones 1..4 and
model-specific paths), per-path fields, control-room assignments, the Phones
mirror rule, Dim, Mono, Talkback, Listenback, Solo scope and global monitor
fields. Each path carries a `MonitorAssignment` field whose value is the
internal output pair, or `-1` when unassigned. The served block-3 assignment
is the base display channel of that pair. Main Out is always assigned on the
wire: when the stored Main assignment is `-1`, the served value is the
profile factory pair's display channel. The stored field itself stays `-1`
until an assignment is made. The projected Main level follows the effective
pair (the stored assignment, or the factory pair when unassigned). A clear
request for Main Out is refused.

Monitor is defined by its function, not by the Remote block 3 encoding.
A monitor path is stereo. Assigning a path to an output pair relinks the pair
when it is split, so the path identity never depends on the output pair's
mono/stereo link state. The link write and the assignment are one transition.

### 5.6 Effects and presets

Effect parameters live in their real address spaces:

- per-channel EQ, dynamics and low cut are channel fields;
- Reverb, Echo and other global effects are monitor fields;
- Room EQ is a per-output channel field range on models that have it.

The model has no separate processor scope. Factory presets are profile data;
user presets are library data; device presets are device-store data. A preset
recall writes the effect fields in their address spaces.

The effect fields and their wire words:

| Block-3 property | Field | Dump word |
|---|---|---|
| `0x2c` | `ReverbEnabled` | `0x3c00` |
| `0x2d` | `ReverbType` | `0x3c01` |
| `0x2e` | `ReverbPreDelay` | `0x3c02` |
| `0x2f` | `ReverbLowCut` | `0x3c03` |
| `0x30` | `ReverbHighCut` | `0x3c08` |
| `0x31` | `ReverbAttack` | `0x3c05` |
| `0x32` | `ReverbHold` | `0x3c06` |
| `0x33` | `ReverbRelease` | `0x3c07` |
| `0x34` | `ReverbRoomScale` | `0x3c04` |
| `0x35` | `ReverbTime` | `0x3c09` |
| `0x36` | `ReverbHighDamp` | `0x3c0a` |
| `0x37` | `ReverbSmoothness` | `0x3c0b` |
| `0x38` | `ReverbVolume` | `0x3c0c` |
| `0x39` | `ReverbWidth` | `0x3c0d` |
| `0x3a` | `EchoEnabled` | `0x3c20` |
| `0x3b` | `EchoType` | `0x3c21` |
| `0x3c` | `EchoDelay` | `0x3c22` |
| `0x3d` | `EchoFeedback` | `0x3c23` |
| `0x3e` | `EchoHighCut` | `0x3c24` |
| `0x3f` | `EchoVolume` | `0x3c25` |
| `0x40` | `EchoWidth` | `0x3c26` |

The block-3 value and the dump word use different units for reverb time,
reverb width, echo delay and echo width. The field stores the block-3 unit.
The dump decoder converts the dump unit before the comparison.

The reverb algorithm field stores the model-leaf index.
The device register `0x3c01` stores the UI/wire index.

Two reverb generations exist.
The **current generation** has a 15-entry picker table.
The current generation applies the leaf↔wire permutation.
Leaf to wire: 4..6 gain 8, 7..14 lose 3, all other values are unchanged.
Wire to leaf is the inverse permutation.
The **legacy generation** has a 7-entry picker table.
Leaf and wire indices coincide in the legacy generation.

The generation is selected by product id and DSP-software version word.

| Product id | Model | Current generation from version |
|---|---|---|
| 4 | UFX | ≥ 160 |
| 6 | UCX | ≥ 25 |
| 7 | HDSPe MADI FX | ≥ 24 |
| 8 | MADIface XT | ≥ 36 |
| 10 | FF802 | ≥ 8 |
| any other | — | always |

On the UCX the version word is the high byte of dump word `0x3f00`.
Before any dump arrives, the version word holds the host constructor default 1000.
The default selects the current generation on every product.
The server serves the version word at block-5 property `0x0002`.
The served value occupies the low 16 bits of the record word.
Remote clients select the same generation from that record.
The GUI picker keys on the same product and version word.

No other effect list varies by product or version.
Echo type and echo high cut are fixed tables with no permutation.
EQ band types, low-cut slopes, reference-level names, sample-rate indices and cue targets are fixed tables.
Preset slot counts are protocol constants.
Room EQ field presence is per device class.
Room EQ band type codes are band-relative.
Band 1 codes are Bell, Shelf, High Pass and Low Pass.
Band 8 and band 9 codes are Bell, Shelf, Low Pass and High Pass.

Selecting an algorithm restores the remembered room scale and high
cut for that algorithm.
Writing room scale updates the current algorithm's remembered room
scale.
Writing high cut updates the current algorithm's remembered high cut.

Initial remembered values, by leaf algorithm 0..14 and by reverb
generation. The legacy generation reaches leaves 0..6 only.
The dump seed reseeds the whole room-scale table for the unit's
generation before the dumped word overwrites the current
algorithm's entry.

| Algorithm | 0 | 1 | 2 | 3 | 4 | 5 | 6 | 7 | 8 | 9 | 10 | 11 | 12 | 13 | 14 |
|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|---|
| Room scale, current | 1.5 | 2.0 | 2.0 | 1.5 | 2.0 | 1.5 | 1.7 | 2.0 | 2.0 | 1.0 | 1.0 | 2.0 | 2.0 | 1.5 | 2.0 |
| Room scale, legacy | 1.5 | 2.5 | 3.0 | 1.5 | 2.0 | 1.5 | 1.7 | 3.0 | 2.0 | 1.0 | 1.0 | 3.0 | 3.0 | 1.5 | 2.0 |
| High cut (Hz) | 8000 | 8000 | 6000 | 10000 | 10000 | 8000 | 12000 | 12000 | 16000 | 18000 | 18000 | 18000 | 10000 | 14000 | 12000 |

Leaf 4 is Envelope.
Leaf 5 is Gated.
Leaf 6 is Space in the current generation.
The legacy picker names leaf 6 Classic.
Every other leaf is a room algorithm.

The UC has no effect block and no field in this table.

### 5.6.1 Reference group projection

A reference group is one device setting. The UCX has two output groups and
one input group above input 4. The UC has the same two output groups and one
input group over its eight analog inputs. The group setting is the authority;
every member channel's `ReferenceLevel` leaf projects the group value. On the
UCX, inputs 3 and 4 keep one leaf per channel. A write to a member runs the
group transition and updates every member leaf.

### 5.7 Defaults and provenance

| Provenance | Meaning |
|---|---|
| Factory | The value the model ships with |
| Reset | The value a reset selector produces |
| InitialModel | The value the host uses before first sync |
| Unknown | No value observed |

One `default` does not mean all four. The reset action table references its
own defaults.

### 5.7.1 Typed-load baseline and version

A typed document carries a `defaults_version`. A field introduced after that
version, and absent from the document, takes its value from the unit's connect
snapshot. The saved document advances to the current version. A field that
existed at the document version and is absent keeps the model default.

The connect snapshot is the full unit state at open. The comparison applies
it to the offline unit before the saved document. A field the document carries
always wins. A cell that is absent remains off; cells are the explicit mixer
store, not a defaulted field.

A typed load writes every field the document carries. The model cache is not a
write precondition; a write may be skipped only when the device read-back
confirms the value. This is the same rule for a cold start, a scene apply and
a recovery.

### 5.8 Names and display order

Factory channel names per family and channel, factory effect and preset names,
display order per family and default colours are profile data. A user channel
label is a live channel field. The mixer row order is the concatenation of the
per-family display orders.

### 5.9 Device write capability

The profile declares whether a write path exists and what kind it is. The
driver map declares the address, encoding, sequence and handshake. The action
layer constructs the write plan. The profile must validate without invoking
driver or protocol code.

### 5.10 Reset table

The profile references a versioned reset action table for its model class and
configuration expansion. Reset tables are not shared because two models look
similar.

### 5.11 Meters

The profile declares bank counts, channel order and calibration. Meters are
telemetry. They are not persisted and not part of the mixer state.

### 5.12 Device store and persistence

`persistence` and `device_store` are separate:

| Capability | Meaning |
|---|---|
| `persistence` | The unit retains live values across power cycle |
| `device_store` | The unit has saved state the host can enumerate, read, write or restore |

Device store capabilities are separate booleans: exists, host_enumerate,
host_read, host_write and host_restore.

### 5.13 Evidence and confidence

Every profile row carries a confidence: Verified, Provisional, Conflict or
Unknown. The evidence column points to a committed specification section.
Desk-local artifacts are provenance, not a runtime dependency.

### 5.14 Hazard policy

| Class | Examples |
|---|---|
| Hearing | Phones level, main output level, monitor path level |
| Physical | Phantom power, preamp gain |
| Safety | Any field the profile marks harmful at an extreme |

Rules:

- no action writes a hazard field from a profile default;
- no action writes a hazard field while its value is Unknown or during
  reconnect;
- a cross-model scene apply clamps a hazard field to the profile safe bound;
- a hazard write requires an explicit user action, not an inferred default;
- the failure matrix includes the no-write-on-Unknown and safe-bound checks.

Implemented behaviour:

- a hazard field is always stored explicitly in the sparse TCS-state
  document; the reader never materializes a hazard default;
- a hazard action is rejected while the device state has not been reconciled
  or the field value is `Unknown`;
- a saved input gain is clamped to the target profile range on load, and the
  action clamps it before the write;
- an input gain on a channel with a gain floor drops to zero when written
  strictly between zero and the floor, and rises to the floor when written
  below it while the instrument input is active (`ProfileId::gain_floor_db`:
  bit 2 → 10 dB, bit 1 → 9 dB, bit 15 → 8 dB, bit 27 with instrument active
  → 8 dB; MADIface XT bit 1 below version 0x35, bit 27 at and above it);
- the output-fader and monitor hearing fields take the same rule when their
  actions are implemented.

## 6. Mixer state

### 6.0 State roles

The live state has three roles:

| Role | Type | Meaning |
|---|---|---|
| Desired and host state | `MixerState` | The live mixer model in §6.2. It carries per-field authority. |
| Device read-back | `ObservedMixer` | A compact, transient snapshot of the confirmed device state. It is read-only to laws. |
| Served view | Protocol projection | A read projection of the read-back plus host-owned fields and derived caches. |

A law receives `&mut MixerState` and `&ObservedMixer`. It does not read the
device, the server or a global cache.

`ObservedMixer` is updated after a device poll or read-back, after a confirmed
write for the changed leaves, at connect capture and when the startup mismatch
is compared. It contains only the fields the device actually reports; it is not
a full mirror of the desired state. It is not rebuilt for every law and not
rebuilt for every desired state change. It is not persisted as an authority;
the optional persisted device observation in §9.1 remains diagnostic.

Every observed leaf has a revision. The device service owns one monotonically
increasing generation. A poll, a confirmed write and a partial reconcile each
carry the generation at which they were observed or confirmed.

A per-leaf override records the generation at which the leaf was confirmed or
reconciled. An older observation cannot overwrite a newer override. A full
read-back may collapse overrides only when its generation is at least the
generation of every override it would replace.

A leaf is fresh for a transaction when its revision is the one the transaction's
precondition established and no later write or poll has invalidated it.

A stale or unknown leaf is not proof that the device already equals the
candidate. The planner must not suppress a write from a stale observation. It
writes, refreshes the leaf, or marks the result unverifiable. The device
service serialises polling, writes and reconciliation, so an older queued
observation cannot overwrite a newer confirmed write.

The ordering rules are tested directly: a stale poll cannot erase a confirmed
write; a full read-back collapses overrides only when it is newer; two writes
are ordered by generation; and a partial reconcile leaves the newer evidence
for every leaf it did not touch.

### 6.1 Value axes

Four axes are independent:

| Axis | Values | Question |
|---|---|---|
| Authority | Device, Host, Derived, None | Who wins on conflict? |
| Sync | Unknown, Reported, InSync, Pending, Divergent, Unverifiable | What is the relationship to the device? |
| Storage | Primary, MirroredCache, Transient | Is the value stored or cached? |
| Persistence | Snapshot, Reset, Device, Never | What captures or resets it? |

The field registry and the device profile declare authority, storage and
persistence. They are not stored beside every value. A derived cache carries
its declared derivation rule; it is not a second metadata copy.

Sync is a transient runtime status. It is kept in a compact status table for
fields with an active write, a divergence or an unverified result. A field
without such a status is `InSync` by its declared relationship or `Unknown`
before the first read-back. Sync is never persisted.

The first slice keeps both the declared authority and the compact sync table.
Removing one is a later simplification only if tests show that it is redundant
and that reconciliation does not weaken.

A write outcome is an event, not a value status:

```
WriteOutcome = Pending | Acked | Confirmed | Rejected | TimedOut
```

`Confirmed` requires device evidence: a readback or an observed device effect.
A specified law produces `Expected`, not `Confirmed`. `Unverifiable` covers a
field with no readback and no observable effect. It is not a pass.

Legal authority and sync combinations:

| Authority | Allowed sync | Meaning |
|---|---|---|
| Device | Unknown, Reported, Pending, InSync, Divergent, Unverifiable | The device is the source of truth. A host write is a request. |
| Host | Unknown, Reported, Pending, InSync, Divergent, Unverifiable | The host owns the value. A device report is advisory. |
| Derived | Unknown, InSync, Divergent, Unverifiable | Computed from declared sources. No direct write. |
| None | Unknown | No value is known. |

Transitions:

- a device report moves Unknown to Reported, and Reported to InSync when the
  host model is reconciled;
- a host write moves a writable value to Pending;
- a readback or an observed device effect moves Pending to InSync;
- a timeout moves Pending to Unverifiable or Divergent;
- a derivation moves a cached value to InSync or Divergent;
- a derived value cannot be Pending;
- a value with authority None is Unknown.

### 6.2 Shape

```text
MixerState
  channels[ChannelId].fields[FieldId] = FieldValue
  cells[(Source, Destination)].{level, pan, flags} = FieldValue
  monitor.paths[PathId].fields[FieldId] = FieldValue
  monitor.global.fields[FieldId] = FieldValue
  settings.fields[FieldId] = FieldValue
```

The runtime stores the value. Authority, storage and persistence come from the
registry and profile. Sync comes from the compact status table. Values are
bool, number, text or the raw cell flag word.

Host-owned values share the channel address space and carry authority Host.
They are part of the mixer state; they are not device state.

The shape above is the logical model. The runtime uses a compact indexed form
with the same meaning:

```text
ChannelStorage
  channels: Vec<ChannelState>     // stable channel slot
  channel_slot: map ChannelId -> index
  field_slot:   map FieldId -> index      // per profile, compiled once

CellStorage
  source_count: usize
  destination_count: usize        // hardware destinations only; Main is not in cells
  cells: Vec<Cell>                // source-major: source * destinations + hardware destination
  cell_slot: map (Source, Destination) -> index

DerivedDisplay
  main: Vec<Cell>                 // one per source

OutputFaderStorage
  faders: Vec<FaderCell>          // fader column, not a matrix source

Cell {
  level: f32,
  pan: f32,
  flags: u32,
  materialised: bool,
}
```

The matrix is dense in memory and sparse in the document. A cell at its
default is the normal cell value; there is no per-cell allocation. The fader
column and the Main display are separate from the primary cell matrix. The
Main display is a derived cache.

`CellStorage.cells` contains only primary routable source-to-hardware
destination cells. It does not contain the Main row. `DerivedDisplay.main`
contains exactly one derived display record per source. The semantic address
`Cell { destination: Main }` resolves to `main_display`, never to `cells`.

The device cell array contains a Main destination row. The device adapter maps
the derived display to that row when it reads or writes the device. The
adapter's Main row is a projection of `main_display`; it is not a second
canonical Main value.

The typed key is the `Address` of §3.2 plus a `FieldId`; there is no second
typed key type. The Main row is `Destination::Main`. Opaque records remain
host-store records, not addresses.

Channel fields use a profile-compiled slot per `FieldId`. Common hot fields
may be mirrored in dedicated typed columns only when a benchmark shows a
measurable gain. The slot table is the default because it keeps one storage
mechanism instead of a bespoke field per hot path.

The exact matrix order is an implementation choice. Source-major storage is the
default because the Main display scans a source across destinations. A profile
bounds the source and destination counts, so the dense allocation is bounded
and resized only on reconfigure.

The runtime layout is not the persistence schema. The document in §9 remains
sparse and semantic.

### 6.3 Channels

A channel is selected by `(family, channel)`. It carries the fields declared
by its kind and configuration, the user label as a channel field, host-owned
fields such as channel trim, and hidden-side values where the device keeps
state that is not displayed.

Hidden-ness is derived from link state and configuration. It is not a static
profile flag and not a separate store.

Output phase and output FX return are model-owned scalar actions. The record
channel is a display index; the action converts it to the internal output
channel. Phase is per side. FX return is pair-wide on a linked pair, and the
action writes both sides. A write is `InSync` with the requested value on an
acknowledged device write; a lagging immediate read-back does not diverge it.
The poll reconcile remains the authority for genuine divergence. A clamp or
failed write is `Divergent`. Writing the Main Out or Speaker B pair's FX
return above −65 dB while Mute FX is on clears Mute FX; a write at −65 dB
does not.

Playback phase is host-owned. It has no device register; the action writes the
device model that the projection reads and stores the field with authority
Host. A linked pair keeps one phase value per channel.

Output mute is model-owned and pair-wide on a linked pair. The action writes
both sides and preserves the stored output level.

Output fader level is model-owned. The fader record writes the output volume
words and the fader-derived word; it does not rewrite the output strip leaf.
The output strip level leaf (property `0x0004`) is independent in both
directions: a strip-leaf write does not move the fader record, and a fader
write does not move the strip leaf.

Playback width, M/S and FX send are model-owned device actions. Width and
M/S are stored per channel with no pair-state gate: a split pair member
accepts its own width and M/S writes. A join re-initialises the pair width
to 1.0 on both members, discarding the split members' widths. Each of the
three rewrites the device send coefficients only; the stored cell leaves
do not change. A batched load queues its plan and executes it after the
primary pass, so the load does not refresh from the device: the queued
plan has not run and the stored cells are authoritative. The stored cells
remain authoritative for the rest of the load.

Input reference level is model-owned. The UCX has two forms. Inputs 3 and 4
carry one code per channel (`0x0208`, `0x0308`). Inputs 5-8 carry one code for
the whole group (`0x0407`..`0x0707`), stored as `line_in_ref_58`. A write to
any of the four writes every member and the group register. The four channel
leaves are the projection of the group. A unit whose reference levels are
hardware-only refuses the leaf.

Playback mute is model-owned. It zeroes the channel's sends on the device and
restores them on unmute. The stored cell leaves do not change. A linked pair
mutes both sides.

Playback and output record are host-owned. A Record write is gated
by the profile record-arm capability: a unit without the record-arm
feature refuses Record writes in both directions on every family. The
UCX carries the feature; the UC does not. Record arm is distinct from
DURec storage, which neither unit has. Output talkback select is host-owned
and pair-wide on a linked pair.

### 6.4 Matrix

A cell is selected by source and destination and carries level, pan and flags.
The model stores the mono cell leaves as the device stores them, including the
pair-sum offset and the hard split pans.

A client write of an input or playback hardware cell runs one set action.
The model cell moves to `Pending`, the write plan executes the matrix step, and
an acknowledged plan confirms the written leaf. A failed step replaces the
leaf with the device projection and marks the field `Divergent`. Typed
TCS-state persists those cells in the mixer map.

A field action that rewrites sends (playback width, M/S and FX send) changes
the device coefficients only. The stored cell leaves are unchanged and
remain authoritative; the plan's own steps remain the addressed action.

The Main display derivation and the link/split rebuild read the working cell
leaves. The model is reconciled from those leaves after the transition.

A linked source pair stores both mono source columns; the odd side mirrors the
even side. A split output pair stores both mono destination rows. A join writes
the folded cell to the even row only. The folded leaf is stored verbatim:
a matrix level leaf carries no maximum, so a fold average or energy sum
above the fader maximum is stored as computed. The folded cell takes the odd row's
flags leaf. A mono fold of two silent rows keeps the even row's pan, or
centres it under the ResetBalPan preference. The odd row keeps its stored
level, pan and flags. The read projection hides the odd row while the pair is linked,
except a mono odd source's parity row, which is served as that source's
send cell. A
later split reveals all stored odd leaves again. The split body rewrites the
row levels and preserves the row pans.

A split destination has one mono cell per side. The served key names the
source pair base: a linked source pair is served by its even column, and the
odd column is hidden. The even cell at the left row carries the even source's
value; the same base cell at the right row carries the odd source's value.
A client write stores the addressed value in the base column at the addressed
row. The device write is separate: it addresses the side's source, the even
source on the left block and the odd source on the right block. A split
destination's cell pan is a stored value and writes no device pan; the side
is the pan. The displayed level of a linked source pair is the device gain
plus 6.02 dB.

A stored cell level above the fader maximum is written at the maximum and
stored at the matching display value. The fader maximum is linear `2.0`,
`+6.02 dB`; a split destination with a linked source stores `+12.04 dB`. An
out-of-range stored level cannot stop the write plan.

The split shape of an output pair is two materialised destination rows with
different pans. The joined shape serves only the even row. The stored model
keeps both rows in either shape.

A split or re-link of an output pair writes the cells of that pair's
**display** destinations, `2 + 2p` and `3 + 2p`. The internal device pair is
mapped through the output display order first. The monitor output pair keeps
its link: a split write there is acknowledged and the served link stays at 1.

The cell pan of a split destination is stored but not written to the device;
the side is the pan. A split cell level write updates the Main display level
and pan. A split cell level write does not change the cell pan leaf. Only a
split cell pan write changes the pan leaf.

The Main destination is always represented. It is the derived `main_display`
entry, not a primary cell in `cells`. The fader column is a separate
per-destination field set. It stores the served output fader.

Only the solo bit of the cell flag word is modelled. The model preserves the
raw flag word.

### 6.5 Main display

The Main display is a derived mirrored cache at the Main destination address.
It is stored in `main_display`, not in the primary cell matrix:

- semantic role: Config;
- authority: Derived, never above its sources;
- storage: MirroredCache;
- persistence: Never; reconstruct from the matrix.

The display level is the maximum over the scanned hardware destinations,
floored at -65 dB. A destination contributes when its level is above -200 dB
and its output strip No Trim field is off. A linked output pair is represented
by its even side; a split pair contributes both sides. The display pan is the
mean over the destinations that contribute a pan: a linked destination pair or
a linked source pair. A split source into a split destination contributes to
the level but not to the pan. Device cell-array row 1 has no wire record and is
not modelled. The scan also counts a pan contributor at a destination
outside the present set.

A source-pair split addressed to the odd member derives both Main rows from
the odd member's scan. During that derivation the source pair still reads
linked, because only the odd member's link leaf has been stored. Pan hits
therefore count at every contributing destination. A split addressed to the
even member derives each member from its own scan.

A link normalisation stores the display-only `+6.02 dB` pair-sum offset in a
linked source's cell leaf at a split destination. The Main display reads the
cell leaf directly. An output split re-derives the Main row with the split
projection. A linked source pair derives before the split rewrites its cells;
a split source pair rewrites first, then derives. An output join re-derives the
Main row and folds the cells. The join order follows the source-pair link
state:

- a linked source pair re-derives Main from the pre-fold even cell, then
  folds;
- a split source pair folds first, then re-derives Main from the folded even
  cell.

The fan-out destination loop skips the hidden odd row of a linked output
pair, except a mono odd source's parity row, which carries that
source's send. The hidden row otherwise keeps its stored level and pan
until a later split. A mono odd source's parity row is served; the
client projection reads a mono source's pair level at a linked
destination as the maximum of its two rows.

The scan set is the present output pairs at the device sample rate. The UCX
scans nine pairs at 1x, seven at 2x and six at 4x, so the wire boundary moves
with the rate. At 1x every output pair contributes; at 2x the last two pairs do
not raise the display; at 4x the last three do not. After Reset 2000 a routed
send outside the present set keeps the -65 dB Main display.

Every level or pan cell write recomputes the display from the scanned leaves.
The write never assigns the display level or pan. A write to the reference
submix (display output pair 0) follows the same maximum over the scanned sends
as any other write; a quieter send there leaves a louder send's value in
place. A first routing moves the source's other sends through the separate
`cell_followup` law. The display change is silent in the action delta: the
served state changes and the delta does not carry the Main record.

A level write to the Main display is a master shift over the routed sends.
The host adds the difference between the written value and the old display
level to every routed cell level, clamped to the field range, then rebuilds
the display. A pan write shifts every routed send by the difference between
the written pan and the old display pan, clamped to the field range, and
re-derives the display pan as the mean of the shifted sends. The served
display level is the scan maximum. A source with no routed send has no cell
to change and keeps the default display.

A strip field on a linked pair is pair-wide. A write to either member writes
the same value to the partner, for every strip field below `0x36` except link
(`0x00`) and phase (`0x07`). Gain is per channel on this model family. The
rule applies to every write path, including the typed semantic input actions
(mute, solo, M/S, pad and the other input booleans), not only to the generic
strip setter.

The display is a derivation. It is never a write target. A divergence between
the device-reported value and the host recomputation is reported; neither
value silently wins.

The served Main row is the model's derived Main cell. Every recomputation of
the display updates that cell; no independent Main value is served.

A Main display write is a protocol operation that redirects to the matrix. Its
old value is the row-0 cell of the source, which is also the served Main
record. The write shifts the routed sends and then re-derives the row-0 cell;
there is no independent Main value.

### 6.6 Output fader and output strip

The output fader is stored output-channel state and a model-owned action. A
fader write updates the output volume words and the fader-derived word. It
does not rewrite the output strip leaf; the served fader and the strip leaf
are independent fields in this state. The strip leaf fields 4, 5 and 6 remain
a separate internal DSP leaf.

The fader balance is host-held and pair-wide on a linked pair. A split pair
keeps one balance per side. A balance write does not rewrite the strip leaf.

An output pair has an even (left) member and an odd (right) member. While the
pair is linked, the served fader volume and balance are the even member's
values; the odd member has no served fader record.

A join copies the even member's fader volume and balance to the odd member.
The odd member's values from the split state are discarded. A split copies
the pair's fader volume and balance to both members. The balance leaf is
neither derived from the two volumes nor folded into them. The rule is
verified on the UCX with a settled Remote write after each transition.

A balance write to a split pair writes the addressed mono member only. A
balance write to a linked pair writes both members.

The UC has no balance leaf. Its linked balance is the difference between the
two channel volumes. A join derives the pair balance from the two volumes and
uses the louder volume as the balance reference; the served pair fader is
the even member's split volume. A split copies the joined pair values to
both members. A split otherwise leaves the two volumes as
the balance representation.

Output reference level is a group on the UCX. AN 1/2, AN 3/4 and AN 5/6 share
one code (`0x1208`..`0x1708`), stored as `line_out_ref`. The Phones pair has
its own code (`0x1808`, `0x1908`), stored as `phones_ref`. A write to any
member writes the group register and every group leaf. The startup comparison
reports one item per group.

#### 6.6.1 Reference-level groups (UCX)

| Group | Members | Device registers | Stored value |
|---|---|---|---|
| Input 5-8 | inputs 4..7 | `0x0407`..`0x0707` | `line_in_ref_58` |
| Line outputs | AN 1/2, AN 3/4, AN 5/6 | `0x1208`..`0x1708` | `line_out_ref` |
| Phones | Phones L/R | `0x1808`, `0x1908` | `phones_ref` |

A write to any member writes every member and the group register. The group
transition is shared by a live Set, a typed load and a scene apply. The group
is one startup comparison item. Inputs 3 and 4 keep their per-channel
registers (`0x0208`, `0x0308`); a typed load mirrors the even member to the
odd through the pair mirror.

The group rewrite is:
field `0x04` on an input at or above 4 rewrites inputs 4..7, and field `0x04`
on an output below 6 rewrites outputs 0..5. Inputs 3/4 are the per-channel
form. The device registers are the UCX reference group registers in
`FIREFFACE-UCX-PROTOCOL-SPEC.md`. The rewrite covers exactly the six
AN members. No Phones leaf is rewritten. The Phones group is a
TotalControl model statement.

### 6.7 Monitor and effects

Monitor is a distinct live address space with paths and global fields. It is
not a flat bag of Control Room fields and not the Remote monitor encoding.

A monitor path carries its assignment, level and mute. The level is the
assigned output pair's fader level and the mute is that pair's output mute;
the device has no distinct monitor level or mute register. A monitor path
action resolves the assigned internal pair and writes both output sides.
Dim, mono, mute FX, external input, talkback, listenback, cue/PFL and the
assignments are monitor global fields. Talkback on/off is the host-owned
`TalkbackEnabled` field. It is stored from the device result and served as
block-3 `0x0027`. Dim is block-3 `0x001a`. A dim write engages the dim in
the Main display: the Main fader value moves by the dim level (block-3
`0x001b`). A dim engage saves the assigned Main cell level. A dim release
restores the saved level. A Talk source move while Talkback and Dim are engaged follows
the Talk source-cell law unchanged. A Talk or Listen source selection
splits the selected input pair when it is linked. An external-input
enable with no source assigned (block-3 `0x0025` unset) is forced to 0. A talkback
enable is forced to 0 only when Talk and Listen are both unset. A
Speaker B enable is forced to 0 when either Main assignment is unset.
A block-3 monitor action refreshes the `MonitorState` path
and global fields from the device result, so the model owns the value between
polls.

An assignment write for properties `0x13`..`0x16` also rewrites Phones strip
leaf `0x11`. The previous assignment value 0.0 and the new
value 1.0 are stored there. TotalControl serves the base projection of that leaf.

Effect parameters are fields in the address space they belong to. There is no
separate live processor store.

### 6.8 Settings and host-owned values

Clock, rate, pitch, word clock, S/PDIF and optical format are device settings.
Settings reconfigure mixer topology. Mixer reset does not touch settings.

Host-owned values live in the same address space with authority Host. The
dependency direction is settings → topology → mixer. A mixer action does not
write settings.

### 6.9 Selection and session

The selected submix and the selected channel are view context for the captured
client. They are not mixer state. Selection is a `ViewContext` input to
protocol views and the GUI. No state derivation references `ViewContext`.

If a protocol synchronises selection, it is per-connection session state beside
presentation state, not a mixer-state scope.

## 7. Actions

An action changes mixer state. An action defines a precondition, an ordered
transition, a write plan and a postcondition. Every client and restore path
uses the same actions.

Every action applies the laws of the transition it performs in the declared
order and confirms the postcondition from the device. A state-first action
derives the candidate state before its write plan. A scripted action does so
for each declared step. A link write runs the join or split law only when the
device link changes. After a set, a device poll or a load, every link leaf is
reconciled from the device read-back, so a cache cannot keep a link the device
does not have. A repeated write at the stored value changes no derived state.

### 7.1 Set

Set a channel field, a cell field or a monitor field. Effect fields use the set
action of their address space.

A level field with an off sentinel preserves the sentinel across a write. The
input FX send stores `-300 dB` for off and clamps a live send to `-65..0 dB`.
The device reports the off send at `-65 dB`. The startup comparison treats
`-300 dB` and `-65 dB` as the same off state.

The dB-to-linear conversion maps a level at or below `-65 dB` to `0`, a level
at or above `+6 dB` to `2.0`, and every other level to `10^(dB/20)`. The
conversion carries the boundary law itself; callers do not clamp first.

### 7.2 Link and split

An input or playback pair link or split writes the link through the write
plan and rebuilds the derived cells, pans, flags and the Main display. An
input-pair link or split writes the two input link registers `0x0402` and
`0x0502`. The host cell rebuild then runs for every destination row. Device
matrix coefficients follow the rebuilt cells through the write plan.

The model owns the link leaves of the input, playback and output families,
including the hidden odd side, and the rebuilt cells. A link write is `InSync`
with the requested value on acknowledgement; a lagging immediate read-back
does not diverge it, and the poll reconcile remains the authority. A failed
write is `Divergent`. The served link record is the even
base while the pair is linked and both channels while it is split.

A join stores the written member's link leaf first. The pair mirror then
copies the written member's cells to the partner: level, pan and flags
leaves. The join normalisation itself writes only level and balance leaves.
On an even-addressed join the mirror direction is even to odd. On an
odd-addressed join it is odd to even, for strip fields and cells alike.

A cell write addressed to the odd member of a linked source pair stores on
the even member's cell when the destination pair is linked. At a split
destination the addressed member stores its own side. The pair mirror copies
the even cell's flags leaf to the odd member at every destination, split
destinations included. Level and pan mirror only at linked destinations.

### 7.3 PFL

An input or playback PFL record runs the shared Cue/PFL action. The field is
host-owned: the device has no PFL flag, and the channel's solo scope carries
the monitoring state.

The Cue/PFL target is a selector, not an output channel. The target record
value 0 selects the current Main Out assignment; values 1..4 select the
Phones 1..4 assignments. The assignment branch writes no cue leaf.
Whether target 0 follows a Main Out reassignment stays open in §14.1. In Full Mode a cue-channel write stores
the selector leaf only. It rewrites no cell. In DAW Mode the same write
sets the PF Listen field of the selected input and clears it on every
other input.

The on transition rewrites the assigned Cue/PFL target pair to contain only
the active PFL channels at unity. Every other input and playback cell in the
pair is written to zero, and the pair's FX returns are set to `-65.0 dB`.
The pressed channel's cell flag leaves carry the solo flag on the hardware
destination cells. The Main display row is a derived display and is not a solo
scope. The off transition restores the pair and its FX returns from the cell
store and clears the solo flag. Under exclusive PFL a second channel pair
replaces the active pair in the target; the target stays cued and the FX
returns stay at `-65.0 dB` until the last PFL channel is released.

PFL and Solo are independent stored states. Every input and playback strip
owns a PFL field and every destination cell owns a Solo flag. Both persist.

PFL Mode selects the control each input and playback strip presents: the Solo
button or the PFL button. Changing PFL Mode does not convert, save, clear or
restore either state. PFL Solo Exclusive (block-3 `0x0041`) alone selects the
PFL clear path. PFL Mode (block-3 `0x0023`) does not select the clear path.
The stored result of an exclusive engage is one active control in its kind.
No engage-direction wire order is stated. The net effect
comes from the final stored state.

PFL Solo Exclusive applies to both kinds independently. Engaging a PFL clears
the PFL field on every other input and playback. Engaging a Solo clears the
solo flag on every other source cell of its destination. Several PFL controls
and several Solo controls may be active at once while exclusive is off. The
law is `SoloPflExclusive`, applied by the Set row for the strip field and by
the Cell row for the cell flag.

The PFL master cancels the active PFL.
The cancel clears the PFL field on every input and playback that has it on.
The clears apply as one batch.
The cancel is one journal entry.
A second press restores nothing.

The playback PFL target mapping is open in §14.1.

### 7.4 Main

Main assignment, Main display update and output fader are separate actions.
They are not one field.

### 7.5 Group

Group membership and enable flags are host control state outside `MixerState`.
The store carries four independent memberships for each kind: Mute, Solo and
Fader. A member is a stable `ChannelId`. The block-3 flags `0x0003..0x000e`
enable a group; `0x000f` is the Free FaderGroup flag. The flags are served
records. Membership rides the served cell and fader masks (bits 1..4 mute,
7..10 solo, 12..15 fader, 16 free).

Membership is carried by the leaf flag bits themselves, and the served
records carry the stored leaves verbatim. No served record carries an
effective value: clients compute effective mute, solo and fader
membership from the stored bits and the block-3 enable leaves, exactly
as the resolver law states. A source channel carries its bits on
individual destination cells. Assigning a channel writes the bit on the
one cell at its active submix destination, including the selected side
of a split output pair. A stored-group assignment with Main as the
active submix writes no record for an input or playback strip. A
free-group assignment with Main active writes the destination-0 cell. A
destination-scoped membership edit compares and changes only that
destination row: a member at another destination is neither removed nor
copied into the edited destination. An explicit clear of a group clears
every destination row of its removed channels. An output channel
carries its bits on its fader property (one channel-wide leaf). While a
source pair is linked, a flag write to either half is mirrored to the
partner half at the same destination, so both halves carry the same
bits there. The host membership sets are a union projection of the
leaves: a channel is a member exactly when any of its leaves carries
the bit. Every write path that changes a leaf refreshes the projection
and the served typed state in the same transaction, so the stores cannot
diverge.

A group enables only while it has members. An enable write to an empty
group is consumed without setting the flag, so the served flag stays 0.
Membership is read from the leaf bits. Every origin runs the one
group-flag transition, so the rule holds for the TotalControl GUI, a
Remote client, OSC and MIDI alike. Turning an enabled group off is always
allowed. A client's group highlight is the served enable flag, so an empty
group is never highlighted. Each client owns its group-edit session and
pushes the resulting membership and enable to the server; the server keeps
no edit state.

A mute group is a per-destination cell override. The channel's stored and
served Mute field is the individual value. The device holds the individual
value gated by the Mute Global enable; an individual mute acts on every
routing of the channel. An enabled mute group silences each member cell
whose flag word carries the group bit at its destination row, so the mute
applies only to the submixes where the channel is a member. The stored cell
level and the served individual records stay unchanged. The group term is
gated only by its own group enable, never by the Mute Global enable, so an
enabled mute group keeps its member cells silent while the Mute Global
master is suspended. An output channel has no per-submix routing; an
enabled mute group mutes the output channel through its fader property
leaf. Turning a group on or off, changing its members, or writing a flag
word re-applies the per-cell effective-send override. An individual mute
write while the group is enabled stores the individual value and writes
the gated individual mute. A device channel read-back that contradicts the
individual effective value is `Divergent`; the individual value and the
per-cell override are retained.

The mute and solo global masters are the block-3 enable leaves `0x0001`
and `0x0002`. The selection lives on the channel leaves: the individual
Mute field for mute, the cell Solo bit at the selected submix for input
and playback solo, the output solo leaf for output solo. The device holds
the effective value: the individual selection gated by the master enable,
OR an enabled group override. The master enable gates only the individual
term; an engaged group keeps its members effective across the suspend,
gated only by its own group enable. A press to
suspend clears the individual effective state on every selected channel
and keeps the selections. A press to engage re-applies every selection through the
same semantic setters and cell-flag laws a client write uses. An
individual write while the master is suspended stores the selection and
writes the gated effective value. The master's member set derives from
the selections. The enables persist with the host document; the
selections persist as channel state.

A fader group moves relatively. The addressed cell's own leaf mask
selects the group, read before linked-pair normalization substitutes the
even base cell. A stored bit selects only while its block-3 enable leaf
is on. The free bit is unconditional in the resolver; its block-3
`0x000f` leaf is not tested by the fan-out scan, and the member leaves'
bit 16 is the membership gate. The scan covers every source cell at every
hardware destination and every output fader whose leaf shares a selected
bit. The right destination row of a linked output pair is skipped; the
pair mirror carries it. The written cell and its linked partner cell at
the written destination are skipped as candidates. Output members move
their output fader level.

The delta is the raw written cell level change in dB. The mover's old leaf
and the written value are differenced without clamping, and the follower's
new level is stored verbatim with no further clamp. A silent member at −300
lands at −300 + Δ, and a member can land above +6 or below −65 in the
leaf; the device clamp applies only at the hardware write. One exception
applies to direct cell writes (hardware cells and output fader records):
when the written cell rises by more than 130 dB and the member's old level
is strictly above −130, the member lands at `old − (−65 − written_new)`
instead of `old + Δ`. A pan write clamps the stored pan leaf into [−1, 1].
A written value within 0.006 of the stored leaf stores the leaf and runs no
mirror, group or Main follow-up and marks no device write dirty; load and
scene-apply replay write leaves directly and are not deadband-gated.

A direct hardware write and an output fader write scan one group only:
the first qualifying group in Fader Group 1..4, free order. The free group
follows only same-family source cells (input move to inputs, playback move
to playbacks, output move to output faders), and a candidate carrying any
enabled stored-group bit is excluded from free moves. Stored groups cross
families. An output fader record is a block-2 kind-1 field-0 cell write
and takes that same cell follow-up law. After the
follow-up, the Main/MainB Speaker B link cross-writes the other monitor
pair's fader only when the two fader leaves do not already share an
enabled stored group or the free group; a direct rise over 130 dB on a
member above −130 lands at `old + 2.0` in that cross-write.

Enabling a stored fader group re-applies each member cell's level as
`min(level, +6)`, with any result at or below −200 rewritten to −300, at
every destination row including Main; unchanged levels emit no record.
A Main-row write shifts every routed hardware send of the source whose old
level is above −200 and whose destination is not a No Trim output by the
raw Main delta, then enters the fan-out from each shifted send's own leaf.
The pan shift carries the same gates: a No Trim destination keeps its pan,
and the hidden odd row of a linked output pair is skipped for every source
with no source-parity exception. The mover's own source cells are
excluded; the destination-0 leaf carries no group bit and gates nothing.
The large-rise exception above applies
only to a direct write, not to the Main loop.

Destination groups are a separate coupling. An output channel whose
MirrorTo strip field reads above 0.5 unions its destination row with
the row the field names; a linked pair is visited at its even channel
only. The MainA and MainB assignment rows union whenever both
assignments are set. A direct cell write at a hardware destination
copies the written field verbatim — level, pan and flags alike — to
the same source's cells at every other destination in its group, and
to the linked partner source when the source pair is linked. The
copy runs after the fader-group fan-out and does not gang a second
time. No law is gated on the device model: every profile supplies
only counts, links, display order and assignments through the trait.

Three FX-send follow laws apply only for products in the host predicate
set. The profile supplies the product value; no device branch sits in the
laws. Every shift drops deltas below 0.1 dB, requires the FX send to read
above −200, and writes the same absolute send to a linked partner source.

Under the LinkRevMain preference (default off), a level or pan write at
the MainA or MainB destination shifts the written source's FX send. A
fader-group follower landing on a Main row shifts its FX send the same
way. The shift is the written field's change with both endpoints clamped
to [-65, +6]; for a pan write the endpoints are the pan values.

A Main-row (destination-0) level or pan write shifts the mover's own FX
send by the raw delta, with no preference gate, when the source counts at
least one routed, displayed, non-No Trim destination. A Listen source
never counts.

Under the LinkRev preference (default on), a Main-display recompute
shifts the source's FX send by the display change. The follow runs on the
final recompute of a hardware write only: never on a scene apply or a
load, and never for a group follower write. When LinkRevMain and LinkRev
are both on, a Main-row hardware write shifts the FX send by both
deltas.

The shift-click global fader group is a host selection. Shift-click toggles a
channel's membership. The first member turns the global `F` master on; `F`
off deletes the memberships; removing the last member turns
`F` off. It is level-only and strictly per family: an input move gangs
input members only, a playback move gangs playback members only, and an
output move gangs output members only. A candidate cell carrying any
enabled stored bit is excluded from free moves. Stored moves apply
regardless of free membership. It is independent of the stored fader
groups 1..4. The host store carries `global_fader_members` and
`global_fader_enabled`.

The global fader master is the free-group enable. It is one state: the host
master and the served block-3 `0x000f` record. Enabling the master serves
`0x000f = 1`; disabling it serves `0x000f = 0`. A member's fader property-2
mask carries bit 16 only while the master is on. Turning the master off
clears bit 16 from every leaf.

A client sends the fader group mask in fader property 2. Bits 12..15 are
Fader Groups 1..4; bit 16 is the free (quick) group. The server stores the
membership, serves the full mask back and gangs an enabled stored group. A
fader click also updates block-5 `0x0032`, the page scalar; the server keeps
it as host state and serves it back without deriving the mixer from it.

A solo group is a resolver override, per cell, on the same destination
scope as a mute group: a member cell is soloed only at the destinations whose
flag word carries the bit. A cell's effective solo is its individual solo bit
OR any enabled solo-group bit on its own leaf.
Individual solo records stay individual, and the served records carry
the stored leaves verbatim: bit 6 in a served flag word is the
individual bit, never the effective value. Clients compute the effective
solo for display from the stored bits and the served enable leaves.
Effective solo drives the device send. Enabling, disabling or assigning
a solo group rewrites the device effective solo of the affected cells.
No solo flag is copied between cells. While the solo-exclusive host
preference is on, toggling solo group 1 clears the individual solo bit
on every cell at the written destination.

### 7.6 Reset

Reset is an action table per semantic scope, profile and configuration
expansion:

```
ResetAction {
    scope: ResetScope,
    steps: [ResetStep],
}

ResetScope =
    ResetMix | ResetEffects | ResetAll | ResetNames | ResetRouting | ...

ResetStep =
    ApplyDefaults(field set, scope, channel range)
  | ClearCells(destination range, value)
  | SetLinks(...)
  | MonitorPass(...)
  | Names(...)
  | Effects(...)
  | Main(...)
```

The action defines the complete postcondition of the affected scope, including
hidden values and derived state. A default value is one input, not the whole
reset.

Reset is fixed and preprogrammed. The reset dispatches
on `(family, selector)` and runs a fixed helper order: field pass, settings,
link transition, routing, matrix clear, width, straight playback, monitor pass,
linked copy and group rebuild. The action table is the semantic form of that
dispatch. The Reset row's body is the action script; the `Reset*` laws name its
phases and postconditions. The script is not decomposed into per-field laws.

A Reset Mix command is an action, not state. The command travels as a set
record and is not stored. The served state can still carry the
action-scalar record at its previous value; that record is an echo, not state,
and the comparison counts it separately.

The selector 4/5/6 link passes compare playback pairs in the output display
domain. A monitor output pair keeps its link on the selector 4 split pass.
Selector 5 skips a Talk or Listen input pair on its join pass.
Selector 6 splits every input pair.

The field pass writes the individual defaults to the device. The model adopts
the individual mutes from the device before the settings pass. The settings
pass rewrites the block-3 mute-group flags, and the group derivation then
recomputes each effective mute as `individual OR enabled-group membership`.
The model therefore supplies the reset value to that derivation. A client mute
does not survive the reset through the settings pass.

Total Reset restores the profile's factory link set before it clears the
matrix. On the UCX inputs 1/2 and 3/4 are split, the other input pairs are
linked, and every playback and output pair is linked. A pair that was split
before the reset is linked again. The matrix clear and factory routing then
write the cells; the resulting pans are the factory pans, not the pans of the
previous mix.

A reset transition applies its declared steps once and then confirms the
postcondition from the full served state. The postcondition is the factory
link set and the action's cell/routing result, not "the set was acknowledged".
A failed postcondition is logged with the failing scope. The command is not
retried: the declared steps are the law, and a repeat would hide a defect.

The server implements one action per Remote opcode in `reset_action.rs`. The
ordered steps are defaults, settings, links, routing, monitor, Main recompute,
solo clear, Main send and reconcile. The postcondition is read from the
device: link state, the routing diagonal, output levels and solo flags. The
steps are idempotent. A reset is applied once; a failed postcondition is
logged with the failing scope and is not retried.

Selectors `1`, `4`, `5`, `6` and `7` are family 0. The reset returns to the
tail directly after the field pass or link transition: no routing pass and no
Main pass. The Main row changes only through the link transition's pair
recompute. The reset row for those selectors runs the field or link pass and
the model reconcile, without a Main step.

Total Reset clears the four stored memberships and enable flags of every kind,
which clears the Groups card. The shift-click quick group is not a stored
group: its members and `F` state stay.

The solo step clears the raw cell flag word in the working store and in the
model. The Main display row is included, because it has no hardware
destination cell for the destination reconcile to cover. The settings step
writes block-3 `0x0018 = -1`; it releases the active cue and clears the served
cue channel.

Remote selector codes live in the Remote map. The action table uses semantic
scopes.

### 7.6 Scene apply

A scene is a declarative set of state values, optionally sparse. Apply has a
defined evaluation order:

1. validate the scene against the profile and configuration;
2. write primary Config values in canonical address order with derivation
   suppressed;
3. run derivations in topological order over the declared dependency graph;
4. coalesce the resulting changes into a write plan and emit it.

Derivations terminate by construction. The dependency graph is acyclic. There
is no fixpoint iteration. A cycle or an open law fails the apply as
`Unresolved`.

The typed TCS-state load validates before it writes. Every present channel,
cell, setting and monitor field is checked against the profile and the field
registry. A document that names a channel or destination outside the profile,
uses a field in the wrong scope or family, or carries a non-finite number is
rejected whole; no device write starts.

The document carries the device model it was written for. A load into a
different model is rejected whole. The two Fireface models share one channel
port list, so a model check is required in addition to the channel validation.

The typed load writes the primary cells with the Main derivation suppressed,
then runs one Main derivation pass from the restored cells. The Main cache is
not persisted in the typed host store; a saved Main row is a legacy-blob
input only.

The typed load applies channel and fader records through the same semantic
actions as a client write. Output EQ, dynamics and low cut use the output DSP
action. Output fader level and balance use the output fader action. Output
reference level is host state stored in the model. The legacy record replay
remains for labels, status records and opaque records; no live output DSP or
reference field uses it. The record-write operations of a load are collected
into one plan and executed after the primary pass, before the Main
derivation.

A captured UCX served state replays with no missing, extra or different record
for the baseline and for resets `4`, `5` and `6`. The resets run in capture
order: baseline, then `4`, then `5`, then `6`. A reset applied to a different
precondition is a different transition: a pair already split keeps its stored
pan instead of taking the fresh-split pan.

A scene apply uses the same typed path. A record whose value equals the live
state is not a change and is skipped. Validation runs before any write. The
first rejected change stops the apply; the report carries the applied prefix
and the failed address. The device is not rolled back. The configuration
source calls `note_configuration` when it samples a different present set;
that runs one reconfigure: retain the absent addresses, restore the returning
ones, and rebuild the Main row.

A configuration shrink moves the state of absent channels and dormant cells
into the optional `retained` section of the host stores. Retained state is not
served and not written. When the address is present again the state returns.
A cell, link or assignment whose target is absent is dormant: retained, not
applied, and restored with the target.

A scene apply skips a record whose channel or destination is absent from the
current configuration. The retained value stays in the retained section. The
UCX optical port exposes six ADAT channels named ADAT 3..8: all six at 1x,
ADAT 3/4 at 2x and none at 4x. The SPDIF pair stays present at every rate.

A set on field X changes only X's declared dependency cone. That is the frame
law.

A guard-false write is declared reject or ignore. Coupled writes either
commute or declare their order. Device writes are not transactional; partial
completion produces a divergence report.

### 7.7 Reconfigure

Configuration is live settings state. `Reconfigure` is an action with
preconditions, ordered steps and postconditions:

- validate the new configuration;
- retain absent channels and destinations as hidden state;
- resolve dangling references: Main assignment, monitor paths, routable
  destinations and client selection;
- rebuild the expanded topology;
- confirm the new configuration from the device.

`Reconfigure` is staged and best-effort. The stages are validate, retain,
resolve references, rebuild and confirm. A failed stage produces a divergence
report. Device writes are not rolled back; the host reports the reached stage
and the unresolved references.

A Main assignment, monitor path, routable destination or selection that is
inactive is retained and reported; it becomes usable again when the target
returns. A target removed by a profile change is cleared and reported. A
selection that points at an absent destination resets to the first valid
destination.

Before first sync the configuration is Unknown. No device write is emitted
until the configuration is Confirmed. This is `InitialConfiguration`.

## 8. Derivations, read projections and write redirection

Three relationships are separate concepts with separate laws. They may share
implementation machinery and are validated separately.

### 8.1 Derivation

A derivation maps state to state:

```
Derivation {
    id,
    guard,
    target,
    source expression,
    precedence,
    evidence,
}
```

Laws:

- a derivation is never a primary write target;
- `derive(derive(s)) == derive(s)`;
- derivations terminate by construction;
- the dependency graph is acyclic;
- an open law fails the check as `Unresolved`;
- when two derivations target the same address, precedence is total and
  declared.

Examples: link pair mirror, Main display reconstruction, Main display mirror
into the assigned pair, phones mirror, pair balance where derived.

### 8.2 Read projection

A read projection maps state and view context to a protocol code or control:

```
ReadProjection {
    id,
    guard,
    target code or control,
    source expression,
    read mapping,
    representable domain,
    quantization,
    evidence,
}
```

Laws:

- a read projection is read-only;
- it returns Unknown when a required source is Unknown;
- quantization and representability are declared;
- no state derivation references `ViewContext`.

### 8.3 Write redirection

A write redirection maps a protocol write to a canonical set action:

```
WriteRedirection {
    id,
    guard,
    accepted protocol write,
    target set action,
    partial: bool,
    canonicalization,
    evidence,
}
```

Laws:

- a write redirection never writes a derived cache;
- it produces a set action, not a direct field write;
- a partial redirection reports the values it could not map;
- a write to a projected destination is redirected, not treated as directly
  writable;
- the target set action follows the action laws.

### 8.4 Fader view

The fader is not one field and not one projection:

| Family | Fader view | Evidence |
|---|---|---|
| Input | Cell from the input to the selected submix | Verified; a fader move writes the cell and the separate `0x12e4`/`0x13e5` level/pan record. The cell is the served fader; the fader record is a device leaf. |
| Playback | Cell from the playback to the selected submix | Verified |
| Output | Fader column for the destination | Verified |

Each view defines source address, view context, read mapping, write mapping,
quantization, representable domain and behaviour when the source is Unknown.
The selected submix is view context. It is not in the state key.

Each fader control is a read projection plus a write redirection. The output
fader is stored in the fader column, and a fader set writes that column. The
input and playback controls redirect to a cell.

## 9. Stores and ownership

| Store | Content | Owner | Definition |
|---|---|---|---|
| Mixer state | Live mixer model | TCS, with per-field authority | This specification |
| TCS-state | Mixer state, host stores, opaque records and optional device observation | TCS | State specification |
| TCS settings | Global and per-unit operational settings that change TCS behaviour | TCS | State specification |
| Device settings | Unit-owned clock, rate, pitch, preamp and reference values | Device | State and device specifications |
| Device mirror | Last applied device values for comparison and mismatch detection | TCS | State specification |
| Library | TCS-state scenes, snapshots, presets and explicit scene files | TCS | State and scene specifications |
| Presentation | GUI layout, selection, colours and ordering | TotalControl GUI | GUI and state specifications |
| Device store | Device-resident saved state | Device | This specification and the device specifications |
| Session | Per-connection server and client state | TCS and client | Protocol specifications |

The TCS-state file persists the mixer state, the host stores, the opaque
records and the transient device observation. The per-unit startup policy is
a TCS setting.
The typed document is defined here; the host-store contents are defined by the
state and scene specifications.

### 9.1 Typed TCS-state document

TCS-state is a JSON object with a schema version. The mixer section is the
typed `MixerState`; the host stores are carried beside it.

| Field | Contents |
|---|---|
| `schema_version` | Integer schema version. The current version is 3. |
| `profile` | Model name, profile id and capability version. |
| `configuration` | Rate band, clock source and transport configuration. |
| `mixer` | The typed `MixerState` document. |
| `host` | The typed host stores: cells, host fields, link leaves, block 5, presets, opaque records, runtime and sequence. |
| `defaults_version` | Integer baseline version of the sparse mixer. Zero marks a full document. |
| `device_observation` | Optional last-known device values for diagnostics. It is not authoritative and is never used to authorize a write. |
| `extra` | Unknown top-level fields, preserved on read and write. |

A sparse document is relative to a baseline. The baseline identity is the
profile id, the profile version, the defaults version and the configuration or
topology identity. A reader rejects a document whose baseline is unknown or
incompatible. A default change does not silently reinterpret an old sparse
document; it is a new baseline with a migration path.

The `host` section carries the stores the mixer owns:

| Section | Contents |
|---|---|
| `cells` | The host leaf store for hardware cells and hidden sides, including the materialised flag. The Main row is derived, not stored. |
| `host_fields` | Host-only channel fields by block, channel and property. |
| `link_leaves` | The per-channel link leaf, including hidden sides. |
| `block5` | Committed 32-byte slot buffers. This is the Remote protocol representation; the semantic label, preset and layout stores replace it. |
| `presets` | The private effect preset pool: family, slot, property and value. |
| `opaque` | Records the model does not interpret, keyed by protocol key. |
| `runtime` | Control Room runtime values: External Input and the PFL mode flags. |
| `sequence` | The served state sequence. |
| `retained` | State for channels and destinations absent from the current configuration, as a sparse mixer document. It is not served. |

The snapshot, layout, group and master libraries are separate TCS-state
stores. They are not mixer-state fields and are migrated separately.


The mixer document has four maps:

| Map | Key | Value |
|---|---|---|
| `channels` | `family:port:lane` | A channel state: field key to field value. |
| `cells` | `source → destination` | Level, pan and flags. |
| `monitor` | path id or `global` | A channel state. |
| `settings` | field key | A field value. |

The mixer maps are sparse. A channel field whose value equals its versioned
default is omitted, except a hazard field, which is always stored explicitly.
A non-Main cell at its structural default (silence, centre pan, no flags) is
omitted. Main cells are always stored because the Main display is derived from
the routing. The reader materializes the versioned defaults before it uses the
model, so the in-memory model is complete; it never materializes a hazard
default.

A field value is one of:

| Value kind | JSON form |
|---|---|
| Bool | Boolean |
| Number | Number |
| Text | String |
| Flags | Integer raw flag word |

`authority`, `storage` and `persistence` are derived from the field registry
and the profile; they are not stored. `sync` is transient and is established
by the device read-back at startup.

An opaque record carries the 4-byte key, the 4-byte value and its provenance
(a Remote record or a seed record). It never overrides a typed field. A typed
write removes the matching opaque record.

### 9.2 Versioning and migration

- `schema_version` is a positive integer. A reader accepts the current version
  and every older version it has a migration for.
- A reader rejects a newer version without writing the device or the file. It
  reports the version mismatch.
- `defaults_version` zero marks a full mixer document. A nonzero value marks a
  sparse document encoded against that default baseline.
- A change to a default value or to the set of defaults bumps
  `defaults_version`. The previous baseline remains available for migration.
  A reader rejects an unknown or newer baseline without writing the device or
  the file.
- A new field is additive and has a default so an older file loads. A field
  that is removed keeps its old name reserved and is never reused.
- Unknown top-level fields are preserved in `extra`. Unknown mixer fields are
  stored as opaque records, not dropped.
- The record blob is a read-only migration input and a Remote export. A reader
  that finds the legacy blob loads it, builds the typed model, and writes the
  typed document on the next save.
- A schema-1 document carried the whole record set in `host_records`. It is
  accepted as a migration input and rewritten as the current schema on the
  next save. A schema-2 document is a full typed document; it is accepted and
  rewritten as a sparse schema-3 document on the next save.
- A write is atomic through a sibling temporary file and a rename. A failed
  write leaves the previous complete document.
- The `device_observation` timestamp, firmware and configuration are
  diagnostic. They do not replace the transient device read-back and never
  authorize a write.

Snapshots store scenes. GUI config stores presentation state. A snapshot,
layout or preset is not a mixer-state field.

A record the model does not interpret is an opaque record. It is persisted and
served unchanged. It never overrides a typed field and never enters a snapshot
as a typed value.

## 10. Protocol maps

Each protocol owns its map:

- Remote: block enum, remote code per address, fader view, name view, Main
  display and Main bus view, monitor view, session and framing rules,
  selected-submix handling in write keys.
- OSC and MIDI: their own codes and views.
- Driver map: device addresses, encodings, sequences and handshakes.

The remote code is external and persisted. A host descriptor index is not a
remote code. A protocol map reads the mixer state through a read projection
and writes through a write redirection. It does not own state.

The served state is a read projection of the mixer state plus the seed/status
records the model does not interpret. The served state is not TCS-state. A
cached served projection is versioned and invalidated from the committed change
set. It is not an independently mutable authority.

## 11. Write plan

The write boundary is explicit:

```
semantic change
    -> state transition
    -> WritePlan (ordered semantic intents)
    -> DriverMap (physical encoding of channel intents)
    -> device gate (submit / submit_now)
    -> transport journal
```

A write plan is the ordered intent list of one action. Execution stops
at the first step that does not reach its postcondition. The outcome and
the failed step index are the divergence report; the action reconciles
the affected fields from the device read-back.

A write intent is one semantic device operation. Every server device write
is a `WriteOp` executed by the device gate: a collected plan runs through
`submit`, and an immediate operation runs through `submit_now` at its
call site's position in the action. The closed intent inventory is:

| Intent | Operations | Meaning |
|---|---|---|
| `SetField` | `Channel` (through its driver row), `Mute`, `InputGain`, `InputPhantom`, `InputPad`, `InputInstrument`, `Autoset`, `InputMsProc`, `PlaybackMsProc`, `Phase`, `OutputPhase`, `RefLevel`, `ChannelWidth`, `ChannelFxSend`, `Trim`, `NoTrim`, `OutputVolume` | One typed channel field set. The driver map resolves a `Channel` operation's address and field. |
| `SetMatrixCell` | `MatrixCell`, `SplitSourceFader`, `MatrixCoefficient`, `PairVolume`, `PairPan` | One matrix send: a mono block, a split-source fader record, a pair level or a pair pan. |
| `SetLink` | `Link` | One pair link. |
| `SetSoloScope` | `Solo`, `SoloLeaf`, `SoloAt` | One per-submix solo scope (`Solo`, `SoloAt`) or the exclusive solo leaf (`SoloLeaf`). |
| `SetMonitor` | `Dim`, `DimWith`, `Mono`, `MuteFx`, `MainRecall`, `SpeakerB`, `SpeakerBLinked`, `PflMode`, `Talkback`, `ExternalInput`, `CueTarget`, `Cue`, `Pfl`, `ClearPflExcept`, `MainOut`, `MainOutB` | One Control Room switch, assignment or PFL operation. |
| `SetFxBlock` | `Reverb`, `Echo`, `ApplyInputEq`, `OutputEq`, `DynamicsBlock` | One whole effects block write. |
| `SetDeviceSetting` | `ClockSource`, `SampleRate`, `Pitch`, `LineInRef`, `LineInRef58`, `LineOutRef`, `PhonesRef`, `Width`, `An12`, `InputLink`, `EqForRecord`, `OpticalSpdif`, `WordClockTermination`, `WordClockSingleSpeed`, `SpdifProfessional` | One device setting or clock word. |
| `ResetStep` | `ResetNames`, `ClearAllRoutings` | One reset-scope device operation. |
| `Barrier` | `Barrier` | Drain every earlier write before later steps run. |
| `ApplyScene` | `ApplyScene` | Apply a whole mixer scene to the device model. Used by the offline mismatch comparison on a mock backend. |

The inventory is complete for the implemented action set. `intent_name`
maps every `WriteOp` variant into exactly one intent group with an
exhaustive match, so a new variant cannot be added without choosing a
group. A coverage test checks that every group in the inventory is
produced by a representative operation. An operation that fits no group
is a specification gap, and the group table gains a row in the same
change. The driver map may expand one intent into several writes.

The driver map encodes a `Channel` intent into one or more writes. The
gate executes plan steps in plan order. A step with a readable device
leaf is confirmed after it executes. A read-back that differs from the
requested value is a failed step. A step that reports an error after its
effect landed is accepted when its own read-back matches. A failed step
stops the plan; the action reports the divergence and reconciles the
affected fields from the device.

The action layer builds each plan from its law bodies. A scripted
transition declares its ordered steps explicitly.

The transport journal coalesces plain state writes by device address. A
payload-bearing vendor request, a control read and a flush are barriers:
state sealed before a barrier is sent first, and no write crosses a
barrier segment. The `Barrier` intent is that flush, expressed in the
plan.

### Open items

- A state-first planner that diffs the candidate state against the Device
  read-back and emits only the changed intents. The implemented path
  builds plans in the law bodies.
- Per-field delta writes against the authoritative cell store for PFL,
  Solo and reset rewrites (TODO D13).

## 12. Law application

### 12.1 Status and scope

The per-action law path in §7 is implemented. The law matrix in this section is
the application point for every transition. The pure `totalcontrol-mixer`
crate owns the row table, the resolver, the transaction, the change set, the
observed read-back, the planner and the compiled law order. Every transition
kind resolves its row and compiles its order through the server's single bridge.
A state transition runs its compiled laws in order. A scripted transition
(typed load, scene, reset) executes the declared action script and the compiled
row supplies its laws and postcondition.

The Cell row carries separate store, mirror, group-solo, group-fader,
Main-scan, Main-mirror, Main-send and reconcile laws. The server Cell
transition records the previous value of every touched cell, builds the typed
change set, validates it against the row's declared writes and plans the
resulting write intents.

`SoloPflExclusive` appears in the Set row for the PFL strip field and in the
Cell row for the Solo cell flag. It runs before the addressed value is stored.

The Link, Set, Main, Output, Monitor, Group, InputMix, Reset, Scene, TypedLoad
and Reconfigure rows declare their law reads and writes and compile a
deterministic order. Each transition builds a typed change set from the
committed view before and after its traversal, validates it against the row
and plans the write intents. Their law bodies call the existing semantic
helpers. Device writes remain in those action bodies until the per-family
differential gate passes. A changed address outside the row's declared writes
is a defect and is counted as a law violation.

The link device write and its leaf reconciliation run inside
`SourceLinkNormalise` and `OutputLinkNormalise`. The Main row runs `MainScan`,
`MainMirror` and `MainSend`. Each output field dispatches to
`OutputFaderColumn`, `OutputStripLeaf` or `OutputReference`. `GroupMute`
applies the mute-group override after the flag or membership law.

A block-3 monitor assignment or cue target runs the Monitor row. A group flag
runs the Group row. A Reverb or Echo property runs the effect setter. Every
other block-3 global is a `Set` on a monitor field: `SetFieldStore` stores the
field and `SetDerivedReconcile` applies the device side effect and reprojects
the monitor state.

The Set row runs three separate bodies for every input and playback scalar
set. `SetFieldStore` validates, stores and writes the addressed field.
`SetLinkedMirror` writes the partner of a pair-wide field. `SetDerivedReconcile`
refreshes the playback matrix projection and the PFL destination flags.

The InputMix row splits its four bodies. `InputMixForward` produces the record
words from the stored cells and feeds `InputMixCompare`. `InputMixInverse`
solves the unit records into the values to store and changes no state.
`InputMixAdopt` stores those values and rebuilds the Main row.

The matrix is a total function from one transition to one ordered derivation.
It is not a rewrite relation. A change set is output, never a new transition.

### 12.2 Single-pass contract

```text
apply(transition, mixer, readback):
    row = resolve(transition)          // fail closed if absent
    tx = mixer.begin()                  // records previous values
    for law in row.laws:               // one pass, generated order
        law.apply(&mut tx, readback)
        tx.collect(law.changes)
    tx.validate()
    plan = planner.diff(tx.state, readback)
    execute_and_confirm(plan)
    tx.commit()
    publish(derived)
    check postcondition once
```

A scripted transition applies this function once per declared sub-transition.
The script itself is finite and is not a second application of the matrix.

There is no `while changed` loop.

The transaction records the previous value of every changed address and the
resulting change set. A law mutates the transaction state directly. `commit`
publishes the validated change set. A failed validation rolls back from the
recorded previous values. A bulk transition may use a candidate copy instead of
the undo log; the observable contract is the same.

The transaction has exclusive mutation ownership of the working state. An
uncommitted value is not visible to a protocol projection or a published
snapshot. Readers consume the last committed view, which is immutable, shared
and versioned. The writer builds the committed view at commit and readers keep
the previous view without blocking the writer. Device I/O does not hold a lock
that readers need.

The first implementation publishes an immutable committed snapshot through
shared ownership. Snapshot construction cost and memory churn are measured. If
a full snapshot becomes significant, copy-on-write or a versioned projection
cache replaces it; invalidation rules are not part of the first slice.

The undo log is host recovery. It is not a hardware rollback. After a partial
device plan, the action reconciles the affected fields from the device
read-back and publishes the actual state. It does not publish the requested
target and does not claim that the old hardware state returned.

| Outcome | Host state | Device | Published result |
|---|---|---|---|
| Clean | Commit the derived state | Postcondition confirmed | Clean change set |
| Refused before writes | Roll back the transaction | Unchanged | Refusal |
| Partial or failed after writes | Reconcile affected fields from the device read-back | May be partially changed | Divergence report |

A refused or partial load is never reported or persisted as a clean successful
apply. After partial completion the server publishes the reconciled actual
state. Clean save or serve completion remains gated on a clean report.

The three law kinds are:

| Kind | Runs |
|---|---|
| Event | Once per transaction. It performs a one-time state transition. |
| Derivation | When a declared dependency is dirty. It is idempotent. |
| Validation | On every traversal. It checks a postcondition and changes no state. |

An action validates its precondition from ground truth. It establishes its
primary changes.

A state-first transition runs the laws first, derives the candidate state, then
builds the write plan by diffing the candidate against the Device read-back.
The action executes the plan, confirms the device postcondition and commits.
An ordinary scalar set is state-first.

A scripted transition runs a declared sequence of sub-transitions. A
device-dependent step writes, reads back the observed result, and only then
runs the next law. Link, Monitor, reset and PFL are scripted. The script is
finite and each sub-transition is applied once.

The planner never treats an acknowledgement as confirmation. A confirmed
write reaches the commit; a failed write produces a divergence report.

Coupled changes are modelled in one of two ways, never by re-entry:

- more laws in the same row;
- a finite transition script, such as a typed load or a scene.

A law that changes a value another law read earlier in the same row is an
ordering defect. The dependency check rejects that row. A device retry re-runs
the same write plan with a declared bound. It does not re-run the laws.

### 12.3 Matrix shape

```text
Transition {
    kind:      TransitionKind,
    family:    Family,
    address:   Address,
    direction: Direction,
    context:   LawContext,
    read_path: ReadPath,
}

LawRow {
    kind:          TransitionKind,
    direction:     Direction,
    context:       LawContext,
    laws:          &'static [LawDescriptor],
    write_set:     WriteSet,
    postcondition: Postcondition,
    evidence:      Evidence,
}

LawDescriptor {
    id:            LawId,
    law_kind:      LawKind,        // Event | Derivation | Validation
    reads:         ReadSet,
    writes:        WriteSet,
    guard:         Guard,
    apply:         fn(&mut Transaction, &ObservedMixer),
    postcondition: Postcondition,
}

LawOutcome {
    applied: Vec<LawId>,
    skipped: Vec<LawId>,
    refused: Option<Refusal>,
    failed:  Option<Failure>,
}
```

`resolve(transition)` returns exactly one row or an error. A row may use
`Context::Any` only when every context variant has the same law list.

### 12.4 Resolution rules

- `kind` is the semantic change, not the wire record family.
- `direction` is `Join`, `Split` or `Any`.
- `context` is matched exact first, then `Any`.
- `read_path` selects the source of the values and the postcondition check. It
  does not select a different law list for the same state meaning.
- An absent channel or destination is a context. The row retains the value and
  writes nothing.
- A missing row, an under-specified context or a law id without a row fails
  closed.

A law returns a change set, unchanged, refused or failed. It never returns a
transition. A change set is never passed back to `resolve`.

A law declares the values it reads and writes. At startup each row compiles to
a deterministic topological order from those declarations. The compiled order
is the execution order; a manually authored array is not the order. A row is
rejected when the graph has a cycle, when two laws write the same value without
declared precedence, or when a read is not produced earlier or available from
the read-back.

The row remains the trigger and context authority. The dependency graph solves
order, not context selection. Device-plan phases and barriers are separate from
derivation order; a row may declare a phase for device order, and the order
within that phase is generated from the graph.

The action's primary change is the initial node of the compiled row and the
initial dirty set. A derivation that reads a primary address has an edge from
that node. The compiler therefore checks law-to-law order and primary-to-law
order in one graph.

Each derivation runs at most once in a compiled traversal. A law that dirties
an already-run dependency is an ordering error. It is reported and rejected; it
is not a reason to start another pass.

### 12.5 Law inventory

| Group | Law ids | Evidence |
|---|---|---|
| Link | SourceLinkNormalise, OutputLinkNormalise, MirrorLinkedSource, MonitorLinkRefusal | link rebuild; typed change-set validation |
| Cell | CellLevelStore, CellPanStore, CellFlagsStore, SoloPflExclusive, GroupSolo, GroupFader, MainScan, MainMirror, MainSend, CellReconcile | separate store, mirror, exclusive Solo, Main and reconcile laws; typed change-set validation |
| Monitor | MonitorAssignment, MonitorLink, MonitorCueTarget, MonitorProtection | factory Main Out fallback |
| Group | GroupFlag, GroupMute, GroupMembership, GroupGlobal | §7.5; `GroupSolo` and `GroupFader` are Cell-row laws |
| Reset | ResetLink, ResetRouting, ResetMonitor, ResetField, ResetSettings, ResetSolo, ResetPostcondition | §7.6 |
| Load | LoadOrder, LoadMuteGate, LoadRefusal, LoadPostcondition | §12.6 |
| Startup mixer | InputMixForward, InputMixInverse, InputMixCompare, InputMixAdopt | §12.7 |
| Output | OutputFaderColumn, OutputStripLeaf, OutputReference | §8.4; the output rewrite is decode-verified; the strip-leaf coupling remains open |
| Set | SetFieldStore, SetLinkedMirror, SetDerivedReconcile, SetPostcondition, SoloPflExclusive | §7.1; every input and playback scalar set and every block-3 global monitor field resolves and validates the Set row; the PFL field applies the exclusive law |
| Reconfigure | ReconfigureRetain, ReconfigureRestore, MainScan, MainMirror, MainSend | §7.7; retention, restoration and the Main derivation |

A law id without a row is a design error. A row whose write set is unknown is
not a row.

### 12.6 Restore and load transitions

The reset action table and the ordered load are the declared scripts for their
transitions. They run in their measured order. The row supplies the law
inventory and the postcondition. The script is the row body; a per-field law
decomposition is not required. The reset dispatch and the Windows
set-body wire order are the evidence for the script shape.

The Windows state blob is built as block-5 scalars, input strips, playback
strips, output strips, block-3 settings, matrix cells and block-5 names. The
set body is applied in wire order. The TCS load order below is a semantic
order, not a copy of the Windows sender order.

The load order is part of the law:

```text
1. Monitor assignments   block-3 0x0011..0x0016, and the factory fallback
2. Mutes                 input/playback/output mute records
3. Links                 input, playback and output link records
4. Cell pans             before cell levels
5. Cell levels           the primary sends
6. Derived Main          one pass over the restored cells
7. Main send             the Main bus to the assigned pair
8. Confirm               links, cells, Monitor paths and Main from the device
```

A Monitor assignment that relinks a pair is `MonitorAssignment` followed by
`MonitorLink` in the same row. The assignment runs before the link record.

`is_monitor_output_pair` includes the active Main Out, Main B, the four Phones
assignments and the factory Main Out fallback. The fallback is display channel
6 on the UCX and 0 on the UC. A Monitor pair is protected from a split.

A muted input or playback has no audible device send. The stored cell keeps
the saved send. The stored level still reaches the unit's send record while
the matrix coefficient stays silent. The startup
comparison compares the stored send level. Mute and solo state do not enter
the comparison. Adoption stores the record level like any other source.

The served state follows the pair link. A linked pair serves the even base and
hides the odd channel; the hidden odd channel carries only strip properties
`0x05`, `0x07` and `0x33`. A split pair serves both channels. A linked
destination serves the even row; a split destination serves both rows. The
hidden odd cells and strip leaves remain in the model and feed the link
normalisation.

The hidden odd cells mirror the even side. A join copies the written member's
strip onto the partner; a full load or reset normalises the even member onto
the odd. A split reveals the values the last join, load or pair-wide write
left on the odd member. A pair that has never been joined keeps its own
leaves; the sampled UCX state shows the descriptor defaults there (low-cut
slope code 1, EQ Q 1.0, EQ band types 1/1, FX send `-300` and input
reference level 1).

The server drains the queued control writes before it captures the confirm
dump. A load report is clean only after the device holds the queued state. On
a typed load, a linked source pair mirrors its hidden odd-side cell from the
even channel before the cells are served or compared.

A refused transition carries a `Refusal` with the transition and the reason.
A load report carries `changed`, `applied`, `failed`, `refused` and `status`.
A clean save or apply completion is gated on a clean report. A `Partial` or
`Refused` report reconciles the affected fields from the device read-back and
publishes the actual state with a divergence report. It is not persisted or
served as the requested target. A scene apply keeps the applied prefix; it does
not roll back the device.

A refused Monitor-pair split is reported as a load failure. It is not a
silent success. A direct join of the input pair holding the Talk or Listen
source is refused; a split proceeds. The selector-5 reset join pass skips
the same pairs.

The server cell store is the authority for `write_full_mixer`. The action
replays the complete source × destination matrix through the same cell rows
and write plan. An absent cell is off and is replayed with the off sentinel;
replaying only the stored cells leaves an old device send in place. A linked
destination has one pair fader: the even side is replayed and the odd side is
not replayed over it. A split destination has one primary cell per side. A
linked source pair stores both side cells under the even base source. The
replay selects the even base cell at each side. The odd source's own cell is
hidden state and is not replayed. The device write targets the side's physical
member. The UCX path does not return early. The UC path does not
write the device model instead of the server store.

The live matrix coefficient and the stored input-mix record are separate
spaces. The full write covers every primary hardware cell in both spaces. A
fresh `0x3f99 = 0x0812` upload is the postcondition and the field-by-field
comparison is the confirmation.

### 12.7 Startup input-mix law

Two startup dialogs are raised. The first is the channel/FX group. The
second is the mixer group.

The comparison source is the `0xa0`/`0xc0`/`0xe0` input-mix record in the
`0x3f99 = 0x0812` upload. The `0x4000` live matrix is not the source. The upload
carries 18 hardware inputs for each of the 9 output pairs and no
software-playback send.

| Field | Decode |
|---|---|
| normal record level | `signed16(level word) >> 4` tenths |
| normal record pan | `signed16(pan word) / 100` |
| split record marker | bit 3 of the level word is set |
| split record left | `signed12(level word >> 4)` tenths |
| split record right | `signed12(((level word & 0xF) << 8) | (pan word & 0xFF))` tenths |
| off | `-650` tenths |
| comparison level tolerance | `0.07 dB` |
| comparison pan tolerance | `0.007` |
| split destination, normal record | equal-power pan law, floor `-300 dB` |

The comparator reads the record shape and compares the stored cell display
value with the record. A normal record carries one level and one pan. A split
record carries two signed 12-bit tenths levels: the left side and the right
side. The split record has no pan. A normal record at a split destination is
parsed with the equal-power law. The pan comparison runs only at
linked destinations. Odd destinations of a linked pair are skipped. The
level comparison still runs at split destinations.

`InputMixInverse` is the same law read backwards: recover the source fader and
balance from the records, then rebuild the cells through the cell law.

The comparator and the inverse run in `CoreBackend` over the authoritative
cell store. The startup flow offers the Mixer group after the Channel/FX
group; the channel choice establishes the links, trims and No-Trim predicates
the cell law uses. An absent record carries no evidence for that send.
The comparison and the adoption skip an absent record. The stored send is
kept. A present record at the off encoding compares and adopts as off.
Phase A averages per-destination pan candidates over counted linked
destinations. A candidate outside [−1, 1] does not count. A non-zero count
writes the average to both pair pans when it differs from the stored pan by
more than 0.01. A zero count writes nothing. Adoption requires
|stored − device| above 0.1 dB. Either side must exceed −65 dB. Both sides
at or above 6 dB do not adopt. A stored level at or below −65 dB adopts as
−300 dB. A pan adoption requires the adopted level above −65 dB and a pan
difference above 0.01. Send and compare fold no trim in the record
form. TotalControl
untrims per record and trims on send.
Mute and solo flags do not enter the comparison. A
muted source compares and adopts on its stored send level.
A silent record adopts −300 dB into the live cell.

Adoption stores the display value the served cell carries:

| Source | Destination | Adopted cell |
|---|---|---|
| split | linked | level is the record level divided by the destination trim; pan is the record pan |
| linked | linked | one source level and one balance solved from both records. Each record side enters at its effective gain (equal-power pan law, untrimmed per record). With M/S coding on, the even record's two sides enter. With M/S coding off, the cross-record sides enter, selected by the host pair pan and divided by `1 ± pan`. The level is the doubled larger side. The balance is the side ratio. Both source cells take the level and the balance |
| linked | split | split-shape records solve per destination side from both records' same-side gains, untrimmed per record; with M/S coding on the level is the gain sum and the pan is the sum/difference ratio; with M/S coding off the level is twice the larger gain and the pan is the gain ratio; the solved level and pan set the even source cell at that destination. Crossed-off diagonal records — even record right side and odd record left side both off — keep the diagonal law: the even record left side sets the even source cell at the left destination and the odd record right side sets the even source cell at the right destination; each level carries the `+6.02 dB` display offset; pan is stored and not compared |
| split | split | the split record left side sets the even destination cell; the split record right side sets the odd destination cell; the cell keeps its stored pan, which is not compared |
| any, missing record | any | no adoption; the stored send is kept |

The split destination is a two-cell transition. Both side cells are compared
and adopted for a split source. A linked source writes the even source to the
left side and the odd source to the right side on the diagonal law.
Split-shape records outside the crossed-off diagonal solve per destination
side into the even source cells at the left and right destinations.
The solved pan is compared and adopted with the solved level.
The diagonal pan is a stored host value at a split destination.
The diagonal pan has no record field.

A linked source side write at a split destination writes both members'
fader contributions at that side's block.
The contributions are the inverse of the per-side solve.
A pan write rewrites the side contributions from the stored level and
the new pan.
Both side cells are stored under the even source member.

Equivalence of the shape round-trip is a differential-test claim, not a
design assumption. Every source/destination/link/trim/mute class needs a
captured or generated device response. A class without that evidence is blocked
from authoritative adoption and remains in §14.1.

The evidence order is:

1. split source into linked destination, which exercises trim and pan;
2. linked source into linked destination;
3. split destination cases.

Each class compares both the comparator verdict and the adoption result against
the device response. A class that is not proven stays non-authoritative.

| Source | Destination | Law |
|---|---|---|
| split | linked | record level is post-trim volume; pan is the source pan; invert to one cell |
| split | split | the split record left and right sides map to the two destination cells; each side is post-trim under that side's trim predicate; pan is stored and not compared |
| linked | linked | two records are the effective left/right; solve `(V,P)`; write both source cells |
| linked | split | split-shape records solve per destination side from both records' same-side effective gains; M/S on: gain sum level, sum/difference ratio pan; M/S off: twice-the-larger gain level, gain-ratio pan; the solved values map to the even source cells. Crossed-off diagonal records keep the diagonal mapping: the even record left side maps to the even source and left destination; the odd record right side maps to the even source and right destination; each side is post-trim under that side's trim predicate; each carries the `+6.02 dB` display offset |
| any | any, muted or soloed | compare and adopt the stored level; a silent record adopts as −300 dB |
| any | any, No-Trim | use the destination side's trim predicate |
| any | any, missing record | skip comparison and adoption; retain the stored send |

A linked source pair compares and adopts as one joint solve.
Mute state of either member does not skip the pair.

The group compares the hardware-input sends only. It does not compare playback
sends, the output fader, the output strip leaves or the Main row.

#### Packed-class startup mixer law

The packed classes carry their whole send matrix in the startup dump.
The matrix records are the comparison source for the UfxP, UsbH19 and
Hm (`0x08`) classes. The decoded dump seeds one device scene from the
records. The mixer group compares that scene's sends with the saved
sends, per source and per destination pair, including the odd
destination of a split pair where the device scene carries it.

The comparison and the adoption store matrix cells directly. A level
differs when the decibel delta exceeds 0.1 dB and the two levels are
not both at or above 6.0 dB and not both at or below -65 dB. A pan
differs when the delta exceeds 0.01 and the device pan lies in
[-1, 1]. A level at or below -65 dB is off. An adopted off send stores
the cell off encoding. Adoption writes the device level and pan into
the cell store for the compared source.

The UfxP class adopts at every source. The UsbH19 and Hm classes adopt
at an unlinked input source and at a playback source by the direct
store above. A linked UsbH19 or Hm input pair adopts by the pair
solve: both members' matrix records at a destination solve one send
(equal-power side gains from the record levels and pans, a width
average over the linked destinations, and a mid/side branch on the
pair's M/S flag). The pair compares once, at its even member. At a
linked destination both members take the solved send. At a split
destination the even member takes the solved send at each
destination. At a destination the dump addressed, absent records
read at the class cache's initial values. On Hm an absent level
record reads -65 dB and an absent pan
record reads -1 for the even member and +1 for the odd member; at a
split destination an absent even pan record reads both levels as
-65 dB. On UsbH19 an absent level record reads 0 dB and an absent
pan record reads 0. An off solved send stores no pan. The pair
solve is verified by analysis and covered by synthetic tests. It is
not yet measured on a unit. §14.1 carries the cross-check.

### 12.8 Coverage and tests

The matrix is accepted only when these gates pass:

1. Every transition kind has a row.
2. Every law id is used by a row.
3. Every row resolves from a concrete transition.
4. A second traversal is a no-op for every derivation law and does not re-run
   an event law.
5. A change set cannot be resolved as a transition.
6. Every law's reads are written earlier in the compiled order, or are
   read-back values.
7. The law dependency graph is acyclic.
8. Two laws that write the same value have declared precedence.
9. The changed keys are a subset of the row's write set.
10. The origin receives only derived records.
11. A typed load replays the same rows as a live write.
12. A refusal is visible in the load report and stops clean save and serve.
13. A partial plan keeps the applied prefix and reports the failed key.
14. A device retry re-runs the plan once with a declared bound.
15. Every implemented action emits only intents in the closed set of §11.
16. The existing suite is the behaviour gate.

The server counts a law violation when a transition changes an address outside
its row's declared write patterns. A server test drives the Cell, Set, Link,
Output, Monitor, Group, InputMix, Reset, Scene, TypedLoad and Reconfigure
transitions and asserts that the count stays zero. The Cell transaction also
rolls back its cell store when its change set escapes the row.

Input-mix cases: destination mapping; linked destination and split source with
trim and No-Trim; linked source and linked destination in both balance
directions; split destination and linked source; split destination and split
source; off sentinel and missing record; muted source; and a saved state →
dump → device choice → document → fresh comparison is clean.

Property tests cover derivation idempotence, set idempotence, the frame law,
disjoint commutation, declared link/split round-trip, canonicalization,
projection round-trip and the write-set bound. They run on the state engine
without a device and use `proptest`.

Deterministic table tests and captured-device regression cases remain the
primary gate. A minimized property failure becomes a deterministic regression
test. Randomized tests are not the only correctness gate.

Differential tests compare the new engine against the existing behaviour and
the captured device responses. The existing engine is the compatibility oracle
for each migrated action. The old path remains available until the new path
passes that action's differential suite. This is a release gate per action, not
only a mixer-state milestone.

Benchmarks cover one channel-field set, one cell set, a linked-pair change, a
split output pair, Main recomputation, a full scene apply, a full reset and
document save/read. Allocation count, average time and tail latency are
recorded. Mixer-state mutation and USB waits stay out of the audio callback. A
routine scalar set has bounded work; zero allocation is not a requirement.

### 12.9 Normative laws

1. Set idempotence: setting the current value leaves state unchanged. The
   device-write policy for a no-op is explicit.
2. Frame law: a set on field X changes only X's declared dependency cone.
3. Disjoint commutation: two sets with disjoint addresses and disjoint cones
   commute. Coupled writes either commute or declare their order.
4. Clamp idempotence: `clamp(clamp(x)) == clamp(x)`.
5. Protocol view round-trip: for an exact view, `read(write(x)) == x` on the
   representable domain; for a lossy view,
   `read(write(x)) == canonicalize(x)`.
6. Write redirection composition: redirection is transitive, terminates and
   composed redirection equals direct redirection.
7. Derivation idempotence: `derive(derive(s)) == derive(s)`.
8. Reset idempotence: the semantic result repeats. The physical write may
   resend.
9. Capture and apply: on the promised subset,
   `project(scope, apply(capture(s))) == canonicalize(project(scope, s))`.
10. Link and split round-trip is declared. It is not assumed to be identity.
11. Value equality is defined per kind. Float comparison uses a declared
    tolerance; no-op detection uses the same equality.
12. Derivation and read-projection precedence is total. The graph check fails
    closed on an open law.
13. Guard-false outcome is declared reject or ignore.
14. No state derivation references `ViewContext`.
15. No device write is derived from a profile default.

### 12.10 Law summary

The compiled row is the authority for the law order. This table defines each
law once: its kind, the state it writes, its postcondition and the evidence
that owns it. The row tables in `totalcontrol-mixer/src/laws.rs` carry the
same identities.

| Law | Kind | Writes | Postcondition | Evidence |
|---|---|---|---|---|
| `SourceLinkNormalise` | Event | linked-source cell levels, pans, flags | a source join/split leaves both source cells and every destination cell consistent | link rebuild tests |
| `OutputLinkNormalise` | Event | linked-destination cell levels and pans | an output join/split folds or unfolds the pair at every source | split/join differential |
| `MirrorLinkedSource` | Derivation | odd-source cells of every linked pair | the hidden odd cell equals the even cell at every served destination | typed-load mirror test |
| `MonitorLinkRefusal` | Validation | none | a Monitor output-pair split is refused and reported | refusal tests |
| `CellLevelStore` | Event | one cell level | an off value removes the route; a live value writes the send and stores the display leaf | differential tests |
| `CellPanStore` | Event | one cell pan | a linked destination writes one pair balance; a split destination stores the pan only | differential tests |
| `CellFlagsStore` | Event | one cell flag word | solo and fader-group bits keep their stored positions | group tests |
| `MainScan` | Derivation | one source Main level and pan | the Main display is the routed maximum level and the mean of the contributing pans | Main-display tests |
| `MainMirror` | Derivation | odd-source Main row of a linked pair | the hidden Main row equals the even Main row | mirror tests |
| `MainSend` | Event | Main bus coefficients at the assigned Main Out pair | the Main bus is sent to the assigned Main Out pair | monitor tests |
| `CellReconcile` | Derivation | served cell leaves | the served cell leaves equal the device read-back | read-back tests |
| `MonitorAssignment` | Event | block-3 assignment leaf and its pair link | the assignment, pair link and cue target agree with the device | monitor tests |
| `MonitorLink` | Event | assigned pair link | a Monitor output pair is linked | monitor tests |
| `MonitorCueTarget` | Event | cue target code and pair | the cue target follows the assignment code | cue tests |
| `MonitorProtection` | Validation | none | a Monitor pair is not split | factory Main Out test |
| `GroupFlag` | Event | one group enable flag | an enabled mute group re-applies its override | group tests; §7.5 |
| `GroupMute` | Event | member mute leaves | the device holds the OR of the individual mute gated by the Mute Global enable and the group override gated only by its own enable | group tests |
| `GroupMembership` | Event | one group member set | membership changes re-apply the enabled group | group tests |
| `GroupSolo` | Event | member solo cells | the solo flag is fanned out at the selected destination | group tests; Cell row |
| `GroupFader` | Event | member fader leaves | every member moves by the same dB delta; a direct write also copies verbatim to its destination group | group tests; Cell row; §7.5 |
| `GroupGlobal` | Event | global member set and enable | the shift-click group survives a stored-group reset | group tests |
| `ReconfigureRetain` | Event | absent channels and dormant cells | absent addresses move to the retained store | §7.7; reconfigure tests |
| `ReconfigureRestore` | Event | returned channels and cells | returned addresses are restored | §7.7; reconfigure tests |
| `ResetLink` | Event | pair links | the reset link mode is reached | reset tests |
| `ResetRouting` | Event | matrix cells and widths | the reset routing mode is reached | reset tests |
| `ResetMonitor` | Event | output fader levels and Main Out level | the reset monitor mode is reached | reset tests |
| `ResetField` | Event | channel default fields | the reset field range is at its defaults | reset tests |
| `ResetSettings` | Event | block-3 settings and stored groups | the settings pass is at its defaults | reset tests |
| `ResetSolo` | Event | cell and channel solo flags | every solo flag is clear | reset tests |
| `ResetPostcondition` | Validation | none | the reset mode, routing, monitor and solo postconditions hold | `reset_action` verification |
| `LoadOrder` | Event | every record in the declared order | Monitor assignments, mutes, links, cell pans and cell levels run in law order | §12.6; load tests |
| `LoadMuteGate` | Event | muted-source send writes | a muted source's matrix send stays silent while its stored level reaches the send record | muted-source load test |
| `LoadRefusal` | Validation | none | a refused link or a failed plan stops a clean save and serve | refusal tests |
| `LoadPostcondition` | Validation | none | the device holds the queued state after the drain | drain and load tests |
| `InputMixForward` | Event | normal and split record words | the input writer produces the record shape the device stores | capture and comparator tests |
| `InputMixInverse` | Event | source fader, balance and split sides | the records recover the source level, balance and both split sides | capture and linked-pair tests |
| `InputMixCompare` | Validation | none | the device record and the stored cell agree within `0.07 dB` and `0.007` for both record shapes | §12.7; comparator tests |
| `InputMixAdopt` | Event | hardware-input cell levels and pans | the chosen device record is stored, both split sides are adopted, and the Main row is rebuilt | §12.7; adoption and hardware tests |
| `OutputFaderColumn` | Event | output fader column level or balance | the served output fader is the matrix fader column | output fader tests |
| `OutputStripLeaf` | Event | output DSP strip leaf | the strip leaf follows its own write path | DSP tests |
| `OutputReference` | Event | output reference-level group | one code writes AN 1/2, AN 3/4 and AN 5/6 and every member; the Phones group is a TotalControl model statement | group tests |
| `ReferenceGroup` | Derivation | the other members of a reference group | every member and the group setting take the written code | group tests |
| `SoloPflExclusive` | Event | the other PFL fields of both source families, or the other Solo cells of one destination | an exclusive PFL or Solo engage leaves one control active in its own kind; Solo and PFL do not cross-clear | Exclusive alone selects it, §7.3; exclusive PFL and Solo tests |
| `SetFieldStore` | Event | one channel field | the addressed field takes the requested value | §7.1; channel set tests |
| `SetLinkedMirror` | Derivation | partner channel field | a linked pair keeps the pair-wide field equal, including every EQ and dynamics numeric field; reference levels use `ReferenceGroup` instead | linked-strip and linked-EQ tests |
| `SetDerivedReconcile` | Derivation | derived cells or Main row | a dependent send or display is refreshed | §7.1 and `Cell` row |
| `SetPostcondition` | Validation | none | the stored field and the device read-back agree | failure matrix |

`ReferenceGroup` is the shared body of `SetFieldStore` for inputs 5-8 and of
`OutputReference` for the line-output and Phones groups. It is a sub-law name,
not a separate `LawId`.

`SetDerivedReconcile` runs these monitor side-effect laws. Their names are
working sub-law names, not `LawId` values.

| Sub-law | Trigger | Writes | Postcondition | Evidence |
|---|---|---|---|---|
| `SetDimMainFader` | Dim `0x001a` | Main Out fader-column level; pre-dim cache | the Main Out fader reflects Dim on/off with the stored Dim level | `set_dim_with` tests |
| `SetMuteFxMainReturn` | Mute FX `0x0020` | Main A FX-return leaf; saved level | every monitor FX return is -65 dB while Mute FX is on; only the Main pair levels are saved, and on off the Main pair returns its saved levels while both Main B sides take the saved Main-left level | `cr-mutefx-fxret.pcap`; `cr-mutefx-move.pcap`; `ucx_mute_fx_mutes_both_monitor_pairs` |
| `SetExternalInMuteFx` | External Input `0x0024` | Main A FX-return leaf | External Input drives the same single-Main FX-return write as Mute FX, gated on Mute FX off; the release restores the Main pair from its saved levels and writes the saved Main-left level to both Main B sides | `cr-extin-2.pcap`; `ucx_external_input_routes_the_source_pair_and_sets_the_monitor_flag` |
| `SetMonitorAssignmentCopy` | Main Out `0x0011`; Main B `0x0012` | Main B destination-group cells; Main B FX-return strip | with both assignments set, the Main B cells equal the Main row cells and the Main B FX returns equal the Main strip; with either assignment unset, Speaker B is off | `assigning_main_b_copies_the_main_row_cells_and_fx_return`; `clearing_main_b_turns_speaker_b_off` |
| `SetCuePflListen` | Cue `0x0018` in DAW Mode | input PF Listen field `0x0a` | exactly one input keeps PF Listen after the cue change | cue tests |
| `SetTalkSourceCells` | Talk source `0x0028` | old and new source cells; both Main rows | the old Talk source has no routing and the new source is at unity | talkback tests |
| `SetListenSourceCells` | Listen source `0x0029` | old Main row; new source Main cell | the Listen source starts with a clean Main display | listenback tests |

`SetDimMainFader`, `SetMuteFxMainReturn` and `SetExternalInMuteFx` are
implemented by the core device setters. `SetMonitorAssignmentCopy`
runs in the backend Monitor link law on assignments and does not
run on a scene load or apply. `SetCuePflListen` applies only in
TotalMix DAW Mode and is not a TCS mode. DAW Mode is a
straight-playback routing mode: software playback routes straight to the
hardware outputs instead of through an input mix. In DAW Mode the served
state carries the straight assignments at 0 dB with every other playback
destination at -65 dB, input sends are absent, and input/playback cell
writes are refused. A cue-channel write of 200 plus an input index sets
that input's PF Listen field and clears it on every other input; a value
below 200 only stores the selector leaf. Both verified on the UC in DAW Mode. `SetTalkSourceCells` and
`SetListenSourceCells` are implemented: the old Talk source cells are cleared,
the new source is initialised to 0/0/0, and the Listen law updates only the
Main row.  A UCX device pass confirmed both laws on 2026-12-06.

A law id without a row is a design error. Every row resolves from a concrete
transition, compiles to a deterministic order and fails closed when a law is
missing. The open evidence items in §14.1 remain open for the rows they name.

## 13. Failure matrix

Every row carries `(expected, observed, verdict, reason)`.

| Check | Result |
|---|---|
| Present | pass, fail |
| Exposed | pass, fail, not-applicable |
| Readable | pass, fail, not-applicable |
| Directly writable | pass, fail, not-applicable |
| Write redirection | pass, fail, not-applicable |
| Device write | pass, unverifiable, unsupported |
| Readback | pass, unverifiable, not-applicable |
| Default | pass, fail |
| Minimum and maximum | pass, fail |
| Out-of-range | pass, fail; reason states clamp or reject |
| Set to state | pass, fail |
| Set to device | pass, unverifiable |
| Reset postcondition | pass, fail |
| Derived effect | pass, fail |
| Visibility | pass, fail; reason states published or silent |
| Guard false | pass, fail; reason states reject or ignore |
| Unknown status | pass, fail; reason states whether a write occurred |
| Hazard bound | pass, fail; reason states the bound |
| Reconfigure retention | pass, fail; reason states retained or discarded |

Every not-applicable row states its reason, predicate or guard. A coverage
assertion checks the generated row count.

Rows include settings, device store, action-only fields, projection redirects,
guard-false cases, Unknown values, hazard bounds and reconfigure retention.

Negative tests:

- an absent field write is ignored;
- a no-op write does not rebuild derived state;
- a hidden side is preserved and becomes visible on split;
- out-of-range follows the clamp or reject law;
- an action-only field rejects a plain set;
- a hazard field is not written from a default;
- a configuration-absent channel retains its value.

The generator names equivalence classes explicitly. It does not rely on an
implicit Cartesian product. Each class is defined by kind, field, predicate
signature, guard signature, destination kind, link state and configuration
band. The generator records a justification for every omitted combination.

The classes include every override and the boundary members: first and last of
each transport group, odd and even of each pair, the Main destination, the
assigned pair, and the first and last channel.

Semantic law tests and bench integration tests are separate suites. Even-parity
key handling is a Remote map test, not a state test.

## 14. Open items

These items need evidence. None changes the model shape.

| Item | Condition | Missing |
|---|---|---|
| Monitor mapping | Monitor scope | The Remote block-3 mapping is differential-verified (toggles, Dim, External Input and Talkback source guards). The host setter law is settled. The per-model device-API semantics remain to be captured. |
| Device store and power-cycle persistence | Device profile | The capabilities and hazard bounds are not captured for every model. |
| UCX ADAT and UFX III MADI presence | Configuration expansion | The channel presence at 2x/4x and 64/56 MADI is not captured. |
| Model profiles | Device profile | UC and UCX are implemented. UFX III, UCX II, UFX/UFX II and Babyface Pro are profile data to be captured. |
| Semantic name and preset stores | Host stores | The `block5` host section is the current protocol-shaped carrier. Channel labels, snapshot and layout names, and preset payloads need semantic sections; the raw 32-byte slots then belong only to the Remote map. |
| Library stores | TCS-state | Snapshot, layout, group and master libraries are not yet typed host sections. TODO. |

### 14.1 Law application open items

| Item | Condition | Missing |
|---|---|---|
| Read-back versus authority axes | Device-backed field | `ObservedMixer` and the per-field `Authority`/`Sync` axes both describe the device relationship. The first slice keeps both. Decide later whether device-backed fields drop the duplicate authority. |
| Adoption branch closed form | UCX input-mix record | The normal and split record shapes are implemented and verified on the UCX for linked-source and split-source classes at split destinations. Classes on other products have no capture and remain non-authoritative. |
| Pre-trim or post-trim host matrix | UCX input-mix record | TotalControl stores pre-trim fader levels and converts per record. Trim matrix variants pass on the UCX. |
| Solo interaction | Input-mix record | Adoption of a silent record writes −300 dB to the live cell. A muted source compares and adopts on its stored send level. |
| Comparator equivalence | Input-mix record | Shape round-trip is implemented and is the law. Equivalence is proven per source/destination/link/trim/mute class by differential tests. The classes without that evidence remain non-authoritative. |
| Packed linked-pair solve cross-check | UsbH19 or Hm linked input pair | The pair solve of §12.7 is verified by analysis and implemented with synthetic tests, including the per-class absent-record defaults and the even member's split-destination cells. A unit capture of the solve is missing as a cross-check on hardware. |
| Packed runtime send laws | UsbH19, UfxP or Hm mixer write | The strip, output triple, output-DSP, settings bank, selector, matrix ring and name-tail word laws run in the packed hardware backend (`fireface::packed_device`): one generic backend over the profile-driven model, snapshot-diff flush through the pure laws in `fireface::packed`, and live words adopted through the dump decoder. Binding scope is the stated send laws: every UsbH19 product, every UfxP product, and Hm product 8; the other Hm products and the Df class are refused, their sends run through the queued submit law (DIGIFACE-USB-PROTOCOL-SPEC §6) with no startup word dump to bind. Profile selection at open is by USB product id (`fireface::abi::packed_tmfx_product`). UfxP matrix cells send in the per-crosspoint form (FIREFFACE-UFX-II-PROTOCOL-SPEC §6); settings field `0x2d` sends the reverb algorithm leaf, permuted only in the fifteen-name generation (FIREFFACE-UCX-II-PROTOCOL-SPEC §6). UsbH19 playback FX sends emit at plane 1, destinations `0x1e`/`0x1f`, through the host pan law and the playback submit packing (FIREFFACE-UCX-II-PROTOCOL-SPEC §6). No unit capture verifies the backend yet. Open within the backend: the Multiface III USB product id `0x3f80` rests on elimination from the installer device-name table. |
| Playback send read-back | Remote map | The `0x0812` upload carries no software-playback send record: a controlled playback-send write changes exactly one dump word (`0x3f02`, an aggregate over device state) and no level word (verified on the UCX). The `0x4000` matrix is write-only, so playback sends have no readable source at startup. |
| `write_full_mixer` UC/UCX | Output reference | The server cell store is the writer. The UCX rewrite is settled. The exact UC path and the UCX early-return removal need a device test. |
| Planner-owned device writes | Every transition | Each row produces a validated intent list. The semantic device writes still execute in the action bodies; the planner does not yet own the device plan. The per-family differential suite decides the switch. |
| UC input reference level | Input reference level, UC | The UCX keeps and serves the leaf on every input. The UC hardware-switch path is not captured; the model refuses the leaf there. |
| Playback PFL target | Playback PFL | The input PFL target is captured. A playback PFL engage rewrites no target-pair cell in the served state, for the pair base and the odd member alike. The host target-pair mapping for playback (pair base to target left, odd to target right) remains a model statement for the device routing. |
| Multi-PFL wire records | PFL, exclusive off | Several PFL buttons can be active while exclusive is off. The second and later PFL wire records are not captured. |
| Exclusive Solo wire records | Solo, exclusive on | A wire cell-flag Solo write clears no other source's Solo bit, with PFL Mode on or off, at the Main row and at hardware destinations (verified on the UC). The clear path belongs to the strip action. |
| Group fan-out membership semantics | Fader-group cell write | Membership, enable, delta rule and constants are settled. Verified identically on UC and UCX. The exact family index arithmetic for the fan-out scan remains open. |
| UC mixer laws | UC cell, link and fader writes | The setters share one conversion and write shape (level ×32768 with ±0.5 rounding, device write through the model device object). Per class: FF800 stride 28, HDSP stride 64, Hm queued, UcBf stride 20, UcxUfx stride 32 with packed words, UsbH19 stride 42, Df presence predicate. The product-to-class binding for all 43 products is fixed. The UFX+ strip flush writes packed words through descriptor register indices; per-product flush branch enumeration is open. The UC output join rule, UC matrix level packing and UC phase storage in the cell law are not annotated. |

### 14.2 Review questions

1. Do the freshness-ordering tests cover every interleaving of poll, confirmed
   write, full read-back and partial reconcile?
2. What is the measured cost and memory churn of the immutable committed
   snapshot, and at what point does copy-on-write or a projection cache become
   justified?
3. Does every implemented action have a complete intent mapping, and does every
   emitted intent stay inside the closed set?
4. Which comparator classes are still unproven, and does the differential test
   compare both the verdict and the adoption result?
5. Does the existing suite cover every migrated action before its old path is
   removed?
6. Does every law row cite a capture, and is every unverified claim in
   this table?
