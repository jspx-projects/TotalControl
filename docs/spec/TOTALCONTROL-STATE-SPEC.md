# State, workspace and persistence

This specification defines where TotalControl keeps its state, which file is
authoritative, how the state is written and restored, and the boundary
between live state, GUI state, host settings and the GUI layout document.

Visible behaviour is in
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md); device profiles and
host operations are in
[`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md);
the mixer state model is in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md).

## 1. Terms

| Term | Meaning |
|---|---|
| Device state | The unit's own settings and its six device setups. The unit is the physical owner. |
| Live state | The complete current host state managed by TD: the mixer, Control Room, snapshots, layouts, groups and masters, the opaque Remote records and the optional device observation. TD is the owner. |
| GUI state | The TC-owned presentation state: window, view, selection, panels, zoom and the other GUI-only fields. |
| Workspace | The complete host state for one unit: the live state plus the GUI state. It is an umbrella term, not a third owner or store. |
| Current workspace | The workspace in use for the active unit. The live state and the GUI state are read from their own owners. |
| Explicit workspace | A `.tcws` portable bundle of the current live state and GUI state. |
| Scene | A saved projection of the live state that is meaningful to recall: the mixer values and the recallable device settings. |
| Scene file | A saved scene. The live state is not a scene. |
| Live state file | `state-<unit-key>.tcstate`, TD's persistence of the live state. |
| Snapshot | A scene stored in a slot. The slot and its name are live state; the data is a scene. |
| Host settings | Installation, transport and per-unit operational settings that are not live, GUI or scene state. |
| GUI layout | The presentation definition: geometry, colours and strip templates, with a global default and optional per-device overrides. |
| Device settings | Unit-owned values: preamp gain, 48 V, PAD, Inst, reference levels, clock source, rate and the switch register. The recallable values are in a scene's device section; the unit remains the physical owner. |
| Device read-back | A transient snapshot of the unit's current settings, read at connect and on a device change, used for comparison and mismatch detection. |
| Device setup | A scene plus the device-held settings the scene does not carry, stored in a unit memory slot. |
| Device profile | Static capabilities, ranges and omissions for one model. |
| Telemetry | Meters, status flags, meter calibration and the state sequence. It is not persisted. |

## 2. Single source of truth

The live state is the only source of live state. The GUI state is the only
source of GUI state. The workspace is their union and has no separate owner
or file.

The live state is the device service's document, defined in
[`TOTALCONTROL-SCENE-SPEC.md`](TOTALCONTROL-SCENE-SPEC.md). A scene is a saved
projection of that live state. The host settings file and the GUI layout
document do not duplicate live state.

A field that TD controls is live-state state, whether or not it is
recallable. A field that only the TotalControl GUI can change is GUI state.
Clock source, sample rate and pitch are not scene state; the device
specification defines whether the unit or the host owns each. Device
identity, the six unit setups and telemetry are device state. None of these
is live state.

No field is persisted by both the live state and the GUI state.

### 2.1 Representations and owners

State has three representations and one persisted host owner per field:

| Representation | Contents | Persisted |
|---|---|---|
| The unit | Device settings the unit holds: preamp gain, 48 V, PAD, Inst, references, clock/rate and the six setups | In the unit |
| Live state | Every value TD controls: the mixer, Control Room, snapshots, layouts, groups and masters, the opaque Remote records and the optional device observation | Live state file |
| Scene | A saved projection of live state: the mixer values and the device settings a scene recalls | Snapshot slot or explicit workspace |
| GUI state | Window, view, selection, panels and the other presentation-only fields | GUI state file or explicit workspace |
| Device read-back | The unit's current settings, read at connect and on a device change | Transient, for comparison |
| Device observation | Last-known device values, timestamp and firmware, for diagnostics | Optional in the live state file |
| Host settings | Installation and per-unit operational settings that are not live, GUI or scene state, including the host transport rate and mode | Host settings file |
| Device profile | Static capabilities, ranges and omissions | Profile |
| Telemetry | Meters, status flags, meter calibration and the state sequence | Not persisted |

The device read-back is ground truth for startup comparison and mismatch
detection. It is not a second persisted model of the live state. The live
state may carry the last-known device observation with its timestamp and
firmware. It is diagnostic; it is never authoritative and never authorizes a
write. A scene load writes the recallable device settings it carries; a scene
does not change the clock source, the sample rate or the pitch. A scene load
recalls preamp gain and 48 V. A scene that omits the `device` section leaves
the unit's device settings unchanged.

The former `auto.json`, `gui.json`, `Mix <n>.json` and `Layout <n>.json`
files are migration inputs only. They are not read or written once the live
state and the GUI state exist.

An explicit workspace is a portable bundle of the current live state and GUI
state. Saving does not change which state is live; loading sends the live part
to TD and restores the GUI part.

## 3. Current workspace stores

There is one current workspace per unit, assembled from two owners:

| Part | Owner | Store |
|---|---|---|
| Live state | TD | `<data>/state/state-<unit-key>.tcstate` |
| GUI state | TC | `<data>/workspaces/current-<unit-key>.tcgui` |

`unit-key` is derived from the unit identity (canonical model and serial when
available). The active `unit-key` is recorded in the host settings.

The current workspace is the union of the two. It is not a third file and has
no separate owner.

The GUI state file contains:

| Field group | Contents |
|---|---|
| Temporary group | The `F` membership and its ganged flag |
| View | View, row mode, sidebar, panels, FX panel, zoom, quick channel, matrix mode |
| Window | Size, position, fullscreen/maximised state and scroll positions |
| Panels | Open channel panels/flyouts and collapsed strips |
| Selection | Selected output and split side, focused strip and temporary selection |
| Monitoring | Control Room panel open state; the Control Room mixer settings are live state |
| Names | Whether original channel names are shown |
| Name | The workspace display name |

The live state file carries the mixer, Control Room settings, snapshots, the
snapshot slot names and copies, groups, layouts, channel labels, masters and
the virtual-surround state. The GUI state file carries only presentation
state.

The sample rate is read from the device and is not part of the workspace.
The host graph quantum is a host setting, not live or GUI state.

The file does not store the source workspace path. After a recovered start,
Save uses Save As until the user chooses a file.

The file does not store active Talkback or Listenback, audio meters, fader
animations, pointer hover/drag state, modal dialogs, notices or undo/redo
history.

## 4. Autosave

The application marks the GUI state dirty on every GUI change. TD marks the
live state dirty on every live-state change. Meter updates and other transient
readouts do not dirty either.

A 60-second periodic check writes the GUI state when it is dirty. There is no
user setting for this interval; a change can wait up to 60 seconds for the
periodic write. The check runs while the application is running, including
while its window is hidden in the tray.

The write is also forced immediately on:

- quit;
- window close;
- hide to the system tray;
- device disconnect, before the device handle is released;
- device switch, for the outgoing unit;
- workspace load, for the outgoing unit and for the loaded state;
- explicit workspace Save;
- system session end when the process receives it.

A clean GUI state is not rewritten. At most one write is in flight; a write
failure leaves it dirty and is retried at the next interval or event. The
write is atomic and does not run on the audio path.

The live state has its own autosave, owned by TD. The live state file is
written under the rule in the Scene specification. The GUI autosave never
writes the live state file.

Mock and development sessions use a temporary location and never overwrite a
real unit's live state or GUI state.

## 5. Restore

### 5.1 Application start

TD restores the live state from its state file under the Scene
specification. The application loads the GUI state for the active unit and
restores the GUI fields as saved. If no unit is connected at start, the last
active unit's GUI state is loaded and is applied when that unit appears; a
different unit switches to its own current GUI state.

If no live state exists, TD starts from the default live state. If no GUI
state exists, the application builds one from the old `auto.json`,
`gui.json`, `Mix <n>.json` and `Layout <n>.json` state when present, then
writes it. If none exists, it starts from a new GUI state.

Within one live state, TD applies the pair links before the saved cells,
pans and levels. A split rewrites the mono pans hard left/right; applying the
saved cells afterwards leaves the restored mix independent of the record
order in the file.

If the GUI state is missing or invalid, the migration/default path is used
and the file is replaced on the next write. If the live state model does not
match the connected unit, TD rejects it without writing the unit and starts
from the default live state.

### 5.2 Device reconnect

A reconnect while the application is running keeps the live state and the GUI
state in memory. TD reapplies its live state to the device under the startup
sync rules. It reads the unit's settings for the comparison; the read-back is
transient and does not replace the live state. The files are not reread, so a
file from an earlier save cannot replace newer in-memory changes.

### 5.3 Device switch

The outgoing unit's live state and GUI state are saved first. The incoming
unit's live state and GUI state are loaded if they exist; otherwise a new
live state and GUI state are started for that unit. TD restores the incoming
unit's live state. Device-specific host settings follow the incoming unit.

### 5.4 Workspace load and Save

Loading an explicit workspace saves the outgoing live state and GUI state,
sends the workspace's live part to TD, replaces the GUI state and writes both
parts to their current stores. The workspace bundle carries the current host
rate setting. Loading applies the stored rate while no stream runs; a running
stream keeps its rate.

Save writes the current live state and GUI state to the chosen `.tcws`
bundle and to their current stores. A snapshot copies the live state from TD;
it does not read a file.

### 5.5 Complete client record set

The live state is complete relative to the Remote client state. The device
service persists every record a client can change. A mapped record updates
the model; a block 3 or block 5 record the model does not interpret is stored
opaquely with its value. Both are part of the live state and are autosaved.

On startup the device service restores the live state and serves the stored
records in the state blob. A client change therefore survives a daemon
restart, including user names, preset and layout tables, and Control Room
static fields. A change is not lost because the model has no field for it.

The factory block 3 defaults and block 5 name tables are served when neither
the live state nor a profile supplies a value. A profile supplies
the block 3 and block 5 records the model does not generate; the live state
and the profile take precedence over the factory defaults.

The live state file is the per-unit store. It carries the same complete
record set as the future scene projection, so the scene layer changes the
representation, not the record coverage.

Host-only state that the Remote protocol does not carry is persisted in the
same live state file as private records. The effect preset pool is the first
such state: a store or recall changes it, but a client never receives it. A
private record is filtered out before a client load and is never served in the
state blob.

Group membership and the group enable flags are host control state in the live
state. The typed host store carries `groups` and `free_fader`. Each of the four
mute, four solo and four fader groups stores its own set of stable channel
identities and its enable flag. The shift-click global fader group is carried
as `global_fader_members` and `global_fader_enabled`. The block-3 group flags
are served records; the membership is never served.

## 6. Complete GUI state

The GUI state restores the durable presentation state:

- window size, position, fullscreen/maximised state;
- scroll positions;
- view, row mode, sidebar state and width;
- open sidebar panels, FX panel and channel panels/flyouts;
- collapsed strips;
- zoom/UI scale;
- selected output and split side, quick channel and matrix mono mode;
- active snapshot and active layout references;
- whether original channel names are shown;
- the temporary fader group;
- Control Room panel open state;
- the meter VU fallback release rate.

The following is transient and is not restored:

- audio meters and peak holds;
- fader and panel animations;
- pointer hover, drag and pending click state;
- modal dialogs and notices;
- active Talkback and Listenback;
- the actual hidden/tray state (a normal launch opens the window; the session
  autostart entry starts hidden);
- undo and redo history.

### 6.1 Adding a durable GUI preference

A durable GUI preference is GUI state. It is a normal setting stored
as a value with a default, not host settings (§7) and not an override layer
on top of device state. An `Option` whose `None` means "use the device or
factory default" is a normal setting, like the forced rate.

Wire a new preference through the same path as the existing ones:

| Step | Where |
|---|---|
| State field | the application state, initialized to the default |
| Workspace field | the workspace schema, with a serde default so older files load |
| Capture | `capture_workspace` copies the state field into the workspace |
| Restore | the workspace-load path copies it back and applies it |
| Dirty marking | the message is listed in `changes_prefs`, so the workspace autosaves |
| Control | the settings UI; the message sets the state field and applies it |

The stored value is validated against the choices the control offers; a
hand-edited file cannot select a value the UI cannot reach. Device-specific
defaults (for example the measured meter ballistics) come from the device
profile or ballistics, not from a second copy in the preference.

Explanation belongs in the manual and in control tooltips, not in GUI help
text.

## 7. Host settings

Host settings are stored in:

`$XDG_CONFIG_HOME/totalcontrol/host-settings.json`

They are saved atomically on change and at application exit. They contain no
mixer scene, labels, groups, snapshots, layouts or window layout.

### 7.1 Global

| Setting | Contents |
|---|---|
| Active unit | Last selected unit key |
| OSC | Enabled, dialect, ports and feedback destination address |
| MIDI controllers | Enabled, debug log, per-device input/output enable and protocol, option values per protocol, key assignments per protocol |
| Engine | Current rate, rate mode, audio-performance preference and host graph quantum. These are installation settings for the host engine. While a host stream runs, its running graph rate and quantum win and are used for the period pin and the cushion. The legacy playback-mode key is read, ignored and written back unchanged. |
| Meters | OVR full-scale sample count (global, 1–15, default 3) |
| Startup | Session autostart (starts hidden in the tray) and keep in tray |
| Files | Last workspace folder |

The OSC receive port defaults to 7001 and the send port to 9001, matching
the host application. A MIDI controller instance is one enabled input port
with its protocol; its navigation state (row, window, submix, trim) is
runtime state, not persisted. The device key is `device:<i>` for the open
unit's ports and `<card_id>:<i>` for a separate USB card. The controller
model is in
[`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md).

### 7.2 Per unit

| Setting | Contents |
|---|---|
| Current unit | The unit's live state and GUI state stores |
| Startup sync | Sync direction and "Always init the device with TotalControl settings" |

Host settings may carry other unit-specific operational values. They must not
duplicate the live state or a GUI field listed in §6.

### 7.3 Startup visibility

A normal launch opens the window. The session autostart setting installs an
autostart entry that launches the application with `--minimized`, which starts
it hidden in the tray at login. An explicit `--minimized` also starts hidden.
With no tray the window is always shown.

The actual window-hidden state is runtime state. It is not saved in the GUI
state; the next normal launch opens the window.

## 8. GUI layout document

The layout definition is a separate file:

`$XDG_CONFIG_HOME/totalcontrol/gui-layout.json`

It defines geometry, visual tokens, colours and strip templates. It is not
live or GUI state and is not copied into workspace files.

The document has a global default and optional per-device overrides:

| Level | Contents |
|---|---|
| Default | The layout for any unit without an override |
| Device | An optional partial override keyed by canonical model or device family |

The effective layout is the default merged with the matching device override.
The built-in layout applies when the file is missing or invalid.

Device capabilities are authoritative. A template may contain only elements
the connection can actually use: a unit without the FX bus, EQ or Dynamics
uses a template without those elements, and a layout override cannot add them
back. Unsupported elements are not drawn and have no action. A device template may
arrange the supported elements; it cannot add an unsupported one.

The live state stores layout presets and the active preset. The GUI state
stores the channel visibility and collapse state. The layout document
supplies the templates those presets render with; it is not another
workspace.

## 9. Migration

The migration is performed when the live state or the GUI state does not yet
exist:

1. Read the old auto scene, GUI preferences, snapshot slots and layout slots.
2. Build the live state and the GUI state for the active unit.
3. Write both stores and host settings.
4. Keep the old files untouched as a fallback for that release.

After migration the application reads and writes only the live state file,
the GUI state file, the host settings file and the optional GUI layout
document. The old files remain on disk as backups and are not a source. The
TUI reads the live state from TD; it has no separate auto scene.

Explicit workspaces remain as portable bundles.

## 10. File summary

| File | Role | Required |
|---|---|---|
| `<data>/state/state-<unit-key>.tcstate` | Live state for one unit, owned by TD; includes the optional device observation and the opaque Remote records | yes |
| `<data>/workspaces/current-<unit-key>.tcgui` | GUI state for one unit; autosaved by TC | yes |
| `$XDG_CONFIG_HOME/totalcontrol/host-settings.json` | Global and per-unit operational settings | yes |
| `$XDG_CONFIG_HOME/totalcontrol/gui-layout.json` | Presentation/layout definitions | no |
| User `.tcws` files | Explicit workspace bundles: current live state and GUI state | no |
| User `.tcscene` files | Exported scenes | no |

The unit's six device setups and its own settings remain device state. The
recallable device settings are mirrored in the live state and in a scene's
device section. The device read-back is transient. Clock source, sample rate
and pitch are not scene state.
