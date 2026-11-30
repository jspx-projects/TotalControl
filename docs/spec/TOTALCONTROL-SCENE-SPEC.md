# Scene

This specification defines the scene: the complete state the device service
restores and the snapshot and workspace refer to. It carries the mixer state
and the recallable device settings. Device settings are defined in
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md) and the device
protocol specifications.

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| Scene | JSON object | The complete live state TD controls and that is meaningful to save and recall: channels, matrix overrides, mixer settings and the recallable device settings. |
| Scene file | `scene-<unit-key>.tcscene` | The live scene owned by the device service. |
| Unit key | `<model>-<serial>` | File-safe identity of one unit. |
| Snapshot | Scene copy | A saved scene stored by the workspace or the scene service. |
| Device setup | Unit memory slot | A scene plus the device-held settings the scene does not carry, stored in the unit and recallable from its front panel. |
| Device settings | Unit state | Preamp gain, 48 V, PAD, Inst, input and output reference levels, the `0x17` switch register, clock source and rate. The unit owns the physical value. Gain, 48 V, PAD, Inst, references and the switch register are recallable and live in the scene's `device` section; clock source and rate are device state, not scene state. |
| Device service | Process | The process that holds the device and is the only scene writer. |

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
| Control Room | Main Out pair, Main Out B pair, Phones assignment, Speaker B pair, Speaker B link, Speaker B active, Dim and amount, Recall level, Cue target, Mono, Mute FX, External Input and its channel/gain, Talk channel, Talkback |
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
| Live scene | The device service | Memory |
| Scene file | The device service | `scene-<unit-key>.tcscene` |
| Snapshots | The workspace | `.tcws` scene copies |
| Workspace and GUI state | TotalControl | `.tcws` |
| Device settings | The unit | Unit memory; recallable values mirrored in the scene's `device` section |
| Device read-back | The device service | Transient, for comparison |
| Device setups | The unit | Unit memory |

The device service is the only scene writer. TotalControl restores a snapshot
by sending the scene to the device service; it does not write the scene file.
A field that TD controls and that is meaningful to save and recall is scene
state, including the recallable device settings. A field that only the
TotalControl GUI can change is workspace state. Clock source, sample rate and
pitch, device identity, the six setups and telemetry are device state, not
scene state. No field is persisted by both the scene and the workspace.

## 5. Persistence

The scene file is `<data>/scenes/scene-<unit-key>.tcscene`, a JSON object with
a schema version and the scene. Writes are atomic through a sibling temporary
file and a rename.

The scene is marked dirty on every accepted change: a client write, a
front-panel event that changes the model, or a restored scene. A 60-second
periodic check writes a dirty scene. The write is forced on device disconnect,
on clean shutdown and on the session-end signal. A clean scene is not
rewritten.

A scene is validated before it is applied: the model must match the connected
unit, the channel counts must match the profile, and every level and balance
must be inside its range. A scene that fails validation is rejected without
changing the device or the live scene.

## 6. Startup sync

The device service compares the live scene with the unit where the unit can
report state.

| Model | Comparison | Prompt |
|---|---|---|
| UC | No mixer readback. Write the scene, then read the device settings and the queued front-panel output levels. | None |
| UCX | Compare the decoded pre-connect dump subset with the scene. | Show the mismatch dialog when the subset differs. |

The dialog offers the workspace scene, the device state, or always the scene.
The choice is stored in the per-unit host settings and is used when no UI is
attached.

## 7. Open items

| Item | Condition | Missing |
|---|---|---|
| Scene file and API | Device service | The file, the `get_scene`/`apply_scene` interface and the autosave are implemented in the device-service work |
| Default Control Room values | Model | The exact default assignments for each model are taken from its factory state |
