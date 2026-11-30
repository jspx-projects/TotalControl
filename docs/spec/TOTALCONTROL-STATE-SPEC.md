# State, workspace and persistence

This specification defines where TotalControl keeps its state, which file is
authoritative, how the state is written and restored, and the boundary
between workspace state, host settings and the GUI layout document.

Visible behaviour is in
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md); device profiles and
host operations are in
[`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md);
the mixer model is in
[`../TOTALCONTROL-ARCHITECTURE.md`](../TOTALCONTROL-ARCHITECTURE.md) §9.

## 1. Terms

| Term | Meaning |
|---|---|
| Current workspace | The live GUI workspace for one unit: GUI state, snapshots, layouts, groups and masters. It is the single source of truth for workspace state. The live mixer scene is a separate document. |
| Explicit workspace | A `.tcws` file the user saves or loads. It has the same schema as the current workspace. |
| Host settings | Installation, transport and per-unit operational settings that are not workspace or scene state. |
| GUI layout | The presentation definition: geometry, colours and strip templates, with a global default and optional per-device overrides. |
| Device state | The unit's own settings and its six device setups. The unit is the physical owner; it is not a host workspace file. |
| Scene | The complete live state TD controls and that is meaningful to save and recall: mixer values and the recallable device settings. The device service owns the live scene. |
| Scene file | `scene-<unit-key>.tcscene`, the device service's live scene. |
| Device settings | Unit-owned values: preamp gain, 48 V, PAD, Inst, reference levels, clock source, rate and the switch register. The recallable values are in the scene's device section; the unit remains the physical owner. |
| Device read-back | A transient snapshot of the unit's current settings, read at connect and on a device change, used for comparison and mismatch detection. |
| Snapshot | A saved copy of a scene, stored in the workspace. |
| Device setup | A scene plus the device-held settings the scene does not carry, stored in a unit memory slot. |
| Device profile | Static capabilities, ranges and omissions for one model. |
| Telemetry | Meters, status flags, meter calibration and the state sequence. It is not persisted. |

## 2. Single source of truth

The current workspace is the only source of workspace state. The live mixer
scene is the device service's document, defined in
[`TOTALCONTROL-SCENE-SPEC.md`](TOTALCONTROL-SCENE-SPEC.md); the workspace
refers to the scene and stores its snapshots. The host settings file and the
GUI layout document do not duplicate workspace state.

A field that TD controls and that is meaningful to save and recall is scene
state, owned by the device service. This includes the device settings TD
writes, for example preamp gain and 48 V. The unit remains the physical owner
of those settings; the scene is the host model and recall copy.

A field that only the TotalControl GUI can change is workspace state. Clock
source, sample rate and pitch are not scene state; the device specification
defines whether the unit or the host owns each. Device identity, the six unit
setups and telemetry are device state. None of these is scene state.

No field is persisted by both the scene and the workspace.

### 2.1 Representations and owners

State has three representations and one persisted host owner per field:

| Representation | Contents | Persisted |
|---|---|---|
| The unit | Device settings the unit holds: preamp gain, 48 V, PAD, Inst, references, clock/rate and the six setups | In the unit |
| Live scene | Every controllable, recallable value: the mixer values and the device settings a scene recalls | Scene file |
| Device read-back | The unit's current settings, read at connect and on a device change | Transient, for comparison |
| Host settings | Installation and per-unit operational settings that are not scene, including the host transport rate and mode | Host settings file |
| Device profile | Static capabilities, ranges and omissions | Profile |
| Telemetry | Meters, status flags, meter calibration and the state sequence | Not persisted |

The device read-back is ground truth for startup comparison and mismatch
detection. It is not a second persisted model of the scene. A scene load writes
the recallable device settings it carries; a scene does not change the clock
source, the sample rate or the pitch. A scene load recalls preamp gain and
48 V. A scene that omits the `device` section leaves the unit's device
settings unchanged.

The former `auto.json`, `gui.json`, `Mix <n>.json` and `Layout <n>.json`
files are migration inputs only. They are not read or written once the
current workspace exists.

An explicit workspace is a saved copy of the current workspace. Saving does
not change which state is live; loading replaces the current workspace with
the explicit file.

## 3. Current workspace file

There is one current workspace per unit:

`<data>/workspaces/current-<unit-key>.tcws`

`unit-key` is derived from the unit identity (canonical model and serial when
available). The active `unit-key` is recorded in the host settings.

The file uses the `.tcws` workspace schema. It contains:

| Field group | Contents |
|---|---|
| Snapshots | The eight Mix slots, their names, their scene copies and the active scene reference |
| Groups | The four mute/solo/fader groups |
| Layout slots | The six layout presets and the active slot |
| Labels | Channel-label copies and "show original names"; the live labels are scene state |
| Masters | The mute and solo master sets, including suspended state |
| Temporary group | The `F` membership and its ganged flag |
| View | View, row mode, sidebar, panels, FX panel, zoom, quick channel, matrix mode |
| Engine | The host graph quantum. Zero keeps the host/engine default; a running stream or conducting node wins. |
| Window | Size, position, fullscreen/maximised state and scroll positions |
| Panels | Open channel panels/flyouts and collapsed strips |
| Selection | Selected output and split side, focused strip and temporary selection |
| Monitoring | Control Room panel state; the Control Room mixer settings are scene state |
| Surround | Virtual-surround state |
| Name | The workspace display name |

The sample rate is read from the device and is not part of the workspace.
The host graph quantum is workspace state.

The file does not store the source workspace path. After a recovered start,
Save uses Save As until the user chooses a file.

The file does not store active Talkback or Listenback, audio meters, fader
animations, pointer hover/drag state, modal dialogs, notices or undo/redo
history.

## 4. Autosave

The application marks the current workspace dirty on every user change to
workspace state. Meter updates and other transient readouts do not dirty it.

A 60-second periodic check writes the current workspace when it is dirty.
There is no user setting for this interval; a change can wait up to 60 seconds
for the periodic write. The check runs while the application is running,
including while its window is hidden in the tray.

The write is also forced immediately on:

- quit;
- window close;
- hide to the system tray;
- device disconnect, before the device handle is released;
- device switch, for the outgoing unit;
- workspace load, for the outgoing unit and for the loaded state;
- explicit workspace Save;
- system session end when the process receives it.

A clean workspace is not rewritten. At most one write is in flight; a write
failure leaves the workspace dirty and is retried at the next interval or
event. The write is atomic and does not run on the audio path.

The live scene has its own autosave, owned by the device service. The scene
file is written under the rule in the Scene specification. The workspace
autosave never writes the scene file.

Mock and development sessions use a temporary workspace location and never
overwrite a real unit's current workspace.

## 5. Restore

### 5.1 Application start

The device service restores the live scene from its scene file under the
Scene specification. The application loads the current workspace for the
active unit and restores the GUI fields as saved. If no unit is connected at
start, the last active unit's workspace is loaded and is applied when that
unit appears; a different unit switches to its own current workspace.

If no current workspace exists, the application builds one from the old
`auto.json`, `gui.json`, `Mix <n>.json` and `Layout <n>.json` state when
present, then writes it. If none exists, it starts from a new workspace.

If the current workspace is missing or invalid, the migration/default path is
used and the file is replaced on the next write. If the scene model does not
match the connected unit, the device service rejects it without writing the
unit and starts from the default scene.

### 5.2 Device reconnect

A reconnect while the application is running keeps the live in-memory
workspace. The device service reapplies its live scene to the device under the
startup sync rules. It reads the unit's settings for the comparison; the
read-back is transient and does not replace the live scene. The current
workspace file is not reread, so a file from an earlier save cannot replace
newer in-memory changes.

### 5.3 Device switch

The outgoing unit's workspace is saved first. The incoming unit's current
workspace is loaded if it exists; otherwise a new workspace is started for
that unit. The device service restores the incoming unit's scene. Device-
specific host settings follow the incoming unit.

### 5.4 Workspace load and Save

Loading an explicit workspace saves the outgoing current workspace, sends the
workspace's snapshot scene to the device service, replaces the GUI state and
writes the loaded state to the current workspace. A workspace stores the
current graph rate. Loading applies the stored rate while no stream runs; a
running stream keeps its rate.

Save writes the current workspace to the chosen `.tcws` file and to the
current workspace file. A snapshot copies the live scene from the device
service; it does not read the scene file.

## 6. Complete GUI state

The current workspace restores the durable GUI state:

- window size, position, fullscreen/maximised state;
- scroll positions;
- view, row mode, sidebar state and width;
- open sidebar panels, FX panel and channel panels/flyouts;
- collapsed strips;
- zoom/UI scale;
- selected output and split side, quick channel and matrix mono mode;
- active snapshot and active layout;
- channel-label copies and name display; the live labels are scene state;
- all groups, master sets and the temporary fader group;
- Control Room panel state and surround layout; the Control Room mixer
  settings are scene state;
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

A durable GUI preference is workspace state. It is a normal setting stored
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
| Engine | Current rate, rate mode and audio-performance preference. These are installation settings for the host engine. The host graph quantum is workspace state (§3). While a host stream runs, its running graph rate and quantum win and are used for the period pin and the cushion. The legacy playback-mode key is read, ignored and written back unchanged. |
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
| Current workspace | The unit's current workspace file |
| Startup sync | Sync direction and "Always init the device with TotalControl settings" |

Host settings may carry other unit-specific operational values. They must not
duplicate the mixer scene or a GUI field listed in §6.

### 7.3 Startup visibility

A normal launch opens the window. The session autostart setting installs an
autostart entry that launches the application with `--minimized`, which starts
it hidden in the tray at login. An explicit `--minimized` also starts hidden.
With no tray the window is always shown.

The actual window-hidden state is runtime state. It is not saved in the
current workspace; the next normal launch opens the window.

## 8. GUI layout document

The layout definition is a separate file:

`$XDG_CONFIG_HOME/totalcontrol/gui-layout.json`

It defines geometry, visual tokens, colours and strip templates. It is not
workspace state and is not copied into workspace files.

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

The workspace stores layout presets, the active preset and the channel
visibility/collapse state. The layout document supplies the templates those
presets render with; it is not another workspace.

## 9. Migration

The migration is performed when the current workspace does not yet exist:

1. Read the old auto scene, GUI preferences, snapshot slots and layout slots.
2. Build the current workspace for the active unit.
3. Write the current workspace and host settings.
4. Keep the old files untouched as a fallback for that release.

After migration the application reads and writes only the current workspace,
the host settings file and the optional GUI layout document. The old files
remain on disk as backups and are not a source. The TUI reads the mixer scene
from the current workspace; it has no separate auto scene.

Explicit workspaces remain as user-saved copies.

## 10. File summary

| File | Role | Required |
|---|---|---|
| `<data>/scenes/scene-<unit-key>.tcscene` | Live scene for one unit, owned by the device service; includes the recallable device settings | yes |
| `<data>/workspaces/current-<unit-key>.tcws` | Live workspace for one unit; autosaved | yes |
| `$XDG_CONFIG_HOME/totalcontrol/host-settings.json` | Global and per-unit operational settings | yes |
| `$XDG_CONFIG_HOME/totalcontrol/gui-layout.json` | Presentation/layout definitions | no |
| User `.tcws` files | Explicit workspace saves | no |

The unit's six device setups and its own settings remain device state. The
recallable device settings are mirrored in the scene's device section, and the
device read-back is transient. Clock source, sample rate and pitch are not
scene state.
