# Scene

This specification defines the scene: a saved projection of the live state,
used for recall. It carries the mixer state and the recallable device
settings. The live state is defined in
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md); the mixer state
model is in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md);
device settings are defined there and in the device protocol specifications.

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Live state | JSON object | The complete current host state managed by TD: mixer, Control Room, snapshots, layouts, groups and masters, opaque Remote records and the optional device observation. |
| Live state file | `state-<unit-key>.tcstate` | TD's persistence of the live state. |
| Scene | JSON object | A saved projection of the live state that is meaningful to recall: channels, matrix overrides, mixer settings and the recallable device settings. |
| Scene file | `scene-<name>.tcscene` | A saved scene, exported or stored as a user artifact. |
| Unit key | `<model>-<serial>` | File-safe identity of one unit. |
| Snapshot | Scene copy | A scene stored in a slot. The slot and its name are live state; the data is a scene. |
| Device setup | Unit memory slot | A scene plus the device-held settings the scene does not carry, stored in the unit and recallable from its front panel. |
| Device settings | Unit state | Preamp gain, 48 V, PAD, Inst, input and output reference levels, the `0x17` switch register, clock source and rate. The unit owns the physical value. Gain, 48 V, PAD, Inst, references and the switch register are recallable and live in a scene's `device` section; clock source and rate are device state, not scene state. |
| Device service | Process | The process that holds the device, owns the live state and is the only writer of live state and snapshot slots. |

## 2. Contents

A scene has these top-level fields:

| Field | Contents |
|---|---|
| `name` | User name of the scene |
| `model` | `RmeDevice::model_name()` of the unit that captured it; a scene applies only to a unit of the same model |
| `inputs` | Hardware input channels |
| `playbacks` | Software playback channels |
| `outputs` | Hardware output channels |
| `matrix_overrides` | Mono matrix cells that the per-pair model cannot express |
| `settings` | Mixer and Control Room settings |
| `device` | The recallable device settings: preamp gain, 48 V, PAD, Inst, input and output reference levels, and the `0x17` switch register |

A channel carries its name, level, pan or balance, mute, solo, phase, record,
PFL, width, EQ, dynamics, FX send or return, loopback, talkback receive, cue,
reference level and no-trim flag as the model supports them. A channel level
is linear gain, `1.0` = 0 dB.

A matrix override is one `(source, block, gain)` cell. `source` is hardware
input `0..17` followed by playback `0..17`; `block` is a physical output
block; `gain` is linear.

`settings` carries the mixer-wide and Control Room state:

| Group | Contents |
|---|---|
| Control Room | Main Out pair, Main Out B pair, Phones 1..4 assignments, Speaker B pair, Speaker B link, Speaker B active, Dim and amount, Recall level, Cue target selector, Mono, Mute FX, External Input and its channel/gain, Talk channel, Talkback |
| Effects | Reverb, Echo, width |
| Links | Input pair links, output pair links |
| Other | Mixer-wide flags that the model exposes |

The scene carries the recallable device settings in its `device` section. The
unit remains the physical owner of those settings; the scene is the host model
and recall copy. Clock source, sample rate and pitch are not scene state. A
scene load writes the recallable device settings it carries, and the device
read-back is transient. A scene that omits the `device` section leaves the
unit's device settings unchanged.

## 3. Default scene

The default scene is the result of TotalControl's
**Options > Reset Mix > Total reset**, captured on the connected model. It is
used when no scene exists. The reset rewrites the routing, playback, effects
and output levels of the current scene; the default is built on a clean model,
so mutes, solos and names also start at their factory state. The reset is
deterministic:

| Item | Value |
|---|---|
| Input sends | 0 on every output pair |
| Playback sends | 1.0 to the channel's own pair (straight playback), then 1.0 to Main Out |
| Matrix overrides | Empty |
| EQ and low cut | Off on every channel that has them |
| Dynamics | Off on every channel that has them |
| Reverb, Echo, width | Off, off, 0 |
| Mutes, solos | Off |
| Names | Factory names |
| Output volumes | Main Out and Speaker B pair −10 dB; every other output 0 dB |
| Control Room | Main Out pair 0, no Speaker B, no links, Dim off, Mono off, Mute FX off, External Input off |

The default takes its channel counts and capabilities from the model profile.
The UC has no EQ, dynamics, Reverb or Echo; those rows are absent rather than
written as off.

## 4. Ownership

| State | Owner | Where |
|---|---|---|
| Live state | TD | Memory and `state-<unit-key>.tcstate` |
| Snapshots and their slot names | TD | Live state; explicit workspace copies |
| Layouts, groups and masters | TD | Live state; explicit workspace copies |
| Scene | TD | A saved projection of live state; snapshot slot or explicit `.tcscene` |
| GUI state | TotalControl | `current-<unit-key>.tcgui`; explicit `.tcws` bundle |
| Device settings | The unit | Unit memory; recallable values mirrored in the live state and a scene's `device` section |
| Device read-back | TD | Transient, for comparison |
| Device setups | The unit | Unit memory |
| Remote block 3/5 records | TD | Live state |

TD is the only writer of live state and snapshot slots. TotalControl restores
a snapshot by sending the scene to TD; it does not write the live state file.
A field that TD controls is live state, whether or not it is recallable. A
field that only the TotalControl GUI can change is GUI state. Clock source,
sample rate and pitch, device identity, the six setups and telemetry are
device state, not scene state. No field is persisted by both TD and TC.

The live state is complete relative to the Remote client state. It also
carries the block 3 and block 5 records TD does not model, including user
names and preset/layout tables. Those records are persisted and served back
on startup. The snapshot, preset and layout libraries are live state; a scene
recall does not change them. A preset assignment that changes a channel value
is live state and can be part of a scene through that channel.

## 5. Persistence

The live state file is `<data>/state/state-<unit-key>.tcstate`. The typed
document and its versioning are defined in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) §9.
Writes are atomic through a sibling temporary file and a rename.

The live state is marked dirty on every accepted change: a client write, a
front-panel event that changes the model, or a restored scene. A 60-second
periodic check writes a dirty live state. The write is forced on device
disconnect, on clean shutdown and on the session-end signal. A clean live
state is not rewritten.

Snapshot data is stored in the live state's snapshot slots. An explicit
workspace carries a portable copy. A standalone `.tcscene` file is an
exported scene.

A scene is validated before it is applied: the model must match the connected
unit, the channel counts must match the profile, and every level and balance
must be inside its range. A scene that fails validation is rejected without
changing the device or the live state.

TD applies a scene as a typed document through the same semantic actions as a
client write. A record whose value equals the live state is not a change and is
skipped. The first change the device rejects stops the apply; the report carries
the applied prefix and the failed address, and the device is not rolled back.
The configuration source calls `note_configuration` when the present set
changes; a reconfigure retains absent addresses, restores returning addresses
and rebuilds the Main row before the scene values are applied.

## 6. Startup sync

TD compares the live state with the unit where the unit can report state.

| Model | Comparison | Prompt |
|---|---|---|
| UC | No mixer readback. Write the live state, then read the device settings and the queued front-panel output levels. | None |
| UCX | Compare the decoded pre-connect dump subset with the live state. | Show the mismatch dialog when the subset differs. |

The dialog offers the saved scene, the device state, or always the saved
scene. The choice is stored in the per-unit host settings and is used when no
UI is attached.

## 7. Open items

| Item | Condition | Missing |
|---|---|---|
| Live state file and API | Device service | The file, the `get_live_state`/`apply_scene` interface and the autosave are implemented in the device-service work |
| Default Control Room values | Model | The exact default assignments for each model are taken from its factory state |
