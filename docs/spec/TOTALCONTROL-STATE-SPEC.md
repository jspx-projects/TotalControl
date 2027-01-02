# State, settings and persistence

This specification defines where TotalControl keeps its state, which file is
authoritative, how the state is written and restored, and the boundary
between TCS-state, TCS settings, GUI config and the GUI layout document.

Visible behaviour is in
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md); device profiles and
host operations are in
[`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md);
the mixer state model is in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md).

## 1. Terms

| Term | Meaning |
|---|---|
| TotalControl | The server product: the process and tray surface that owns the device, TCS-state, TCS settings, the Remote listeners, OSC, MIDI and the startup dialogs. TCS survives only in the compound identifiers TCS-state and TCS settings. |
| TotalControl GUI | The native mixer client. It owns only its GUI config. |
| TC | The suite of TotalControl and its GUI clients. |
| Device state | The unit's own settings and its six device setups. The unit is the physical owner. |
| TCS-state | The complete state TotalControl owns for one unit: the mixer, Control Room, snapshots, layouts, groups and masters, labels, the opaque Remote records and the optional device observation. TotalControl is the owner. |
| TCS-state file | `state-<unit-key>.tcstate`, TotalControl's persistence of TCS-state. |
| TCS settings | Global and per-unit operational settings that change TotalControl behaviour: selected unit, Remote listener, OSC, MIDI, audio engine, meter OVR and the per-unit startup policy. TotalControl is the owner. |
| Tray config | Desktop and tray behaviour: autostart, keep-in-tray and popup preferences. The TotalControl tray surface is the owner. |
| GUI config | The presentation state of one GUI client: window, view, selection, panels, zoom, last file folder, VU display and the configuration name. Each GUI is the owner. |
| Scene | A saved projection of TCS-state that is meaningful to recall: the mixer values and the recallable device settings. |
| Scene file | `scene-<name>.tcscene`, a saved scene. TCS-state is not a scene. |
| Snapshot | A scene stored in a slot. The slot and its name are TCS-state; the data is a scene. |
| GUI layout | The presentation definition: geometry, colours and strip templates, with a global default and optional per-device overrides. Each GUI is the owner. |
| Device settings | Unit-owned values: preamp gain, 48 V, PAD, Inst, reference levels, clock source, rate and the switch register. The recallable values are in a scene's device section; the unit remains the physical owner. |
| Device read-back | A transient snapshot of the unit's current settings, read at connect and on a device change, used for comparison and mismatch detection. |
| Device setup | A scene plus the device-held settings the scene does not carry, stored in a unit memory slot. |
| Device profile | Static capabilities, ranges and omissions for one model. |
| Telemetry | Meters, status flags, meter calibration and the state sequence. It is not persisted. |

## 2. Single source of truth

TCS-state is the only source of the mixer, Control Room, snapshots, layouts,
groups, masters, labels, opaque Remote records and device observation. TotalControl
settings are the only source of global and per-unit TotalControl behaviour, including
the startup policy. Each GUI config is the only source of that GUI's presentation
state. The TCS settings file, tray config, GUI config and GUI layout document
do not duplicate TCS-state.

A field that TotalControl controls is TCS-state, whether or not it is recallable. A
field that only a GUI can change is GUI config. Clock source, sample rate and
pitch are not scene state; the device specification defines whether the unit
or TotalControl owns each. Device identity, the six unit setups and telemetry are
device state. None of these is TCS-state.

No field is persisted by both TCS-state and a GUI config. No field is
persisted by both TCS-state and TCS settings.

The reference groups are device settings in TCS-state. On the UCX they are
`line_in_ref_58` for inputs 5-8, `line_out_ref` for AN 1/2, AN 3/4 and
AN 5/6, and `phones_ref` for the Phones pair. Their per-channel
`ReferenceLevel` leaves are the group projection. A write to any member
updates the whole group. The startup mismatch reports each group once. Inputs
3 and 4 keep one reference leaf per channel. On the UC they are
`line_in_ref` for the line inputs, `line_out_ref` for the line outputs and
`phones_ref` for the Phones pair.

The Reverb and Echo blocks are monitor fields in TCS-state. They are the
UCX block-3 properties `0x2c..0x40` and the requested dump words
`0x3c00..0x3c0d` and `0x3c20..0x3c26`. The UC has no effect block.

A typed document carries a defaults version. When a field is introduced after
that version, the first start takes the unit value from the connect snapshot
and saves it. A field that existed at the document version and is absent keeps
its model default. The snapshot is the baseline for absent new fields; it does
not hide a difference in a field the document carries.

TotalControl works with no GUI process attached. A GUI receives the current TCS-state
when it connects. A GUI config stores no copy of TCS-state and no reference to
a stored TCS-state.

### 2.1 Representations and owners

State has one persisted owner per field:

| Representation | Contents | Persisted |
|---|---|---|
| The unit | Device settings the unit holds: preamp gain, 48 V, PAD, Inst, references, clock/rate and the six setups | In the unit |
| TCS-state | Every value TotalControl controls: the mixer, Control Room, snapshots, layouts, groups and masters, labels, the opaque Remote records and the optional device observation | TCS-state file |
| Scene | A saved projection of TCS-state: the mixer values and the device settings a scene recalls | Snapshot slot or `.tcscene` file |
| GUI config | Window, view, selection, panels and the other presentation-only fields | GUI config file |
| Device read-back | The unit's current settings, read at connect and on a device change | Transient, for comparison |
| Device observation | Last-known device values, timestamp and firmware, for diagnostics | Optional in the TCS-state file |
| TCS settings | Global and per-unit operational settings that change TotalControl behaviour, including the startup policy | TCS settings file |
| Tray config | Desktop and tray behaviour | Tray config file |
| Device profile | Static capabilities, ranges and omissions | Profile |
| Telemetry | Meters, status flags, meter calibration and the state sequence | Not persisted |

The device read-back is ground truth for startup comparison and mismatch
detection. It is not a second persisted model of TCS-state. TCS-state may
carry the last-known device observation with its timestamp and firmware. It is
diagnostic; it is never authoritative and never authorizes a write. A scene
load writes the recallable device settings it carries; a scene does not change
the clock source, the sample rate or the pitch. A scene load recalls preamp
gain and 48 V. A scene that omits the `device` section leaves the unit's
device settings unchanged.

The former `auto.json`, `gui.json`, `Mix <n>.json`, `Layout <n>.json`,
`host-settings.json` and `.tcws` files are migration inputs only. They are not
read or written once the TCS-state, TCS settings and GUI config exist.

## 3. Stores

TCS-state is per unit and is keyed by `unit-key`. `unit-key` is derived from
the unit identity: the canonical model and serial when a serial is available,
otherwise the canonical model.

| Store | Owner | File |
|---|---|---|
| TCS-state | TotalControl | `<data>/state/state-<unit-key>.tcstate` |
| TCS settings | TotalControl | `$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json` |
| GUI config | TotalControl GUI | `<data>/gui/current-<unit-key>.tcgui` |
| Tray config | TotalControl tray surface | `$XDG_CONFIG_HOME/totalcontrol/tray.json` |
| GUI layout | TotalControl GUI | `$XDG_CONFIG_HOME/totalcontrol/gui-layout.json` |

TCS-state carries:

| Field group | Contents |
|---|---|
| Mixer | Channels, matrix cells, fader values, links and the derived Main row |
| Control Room | Assignments, monitor paths, monitor globals and Cue target |
| Libraries | Eight snapshots and their names, six layout slots, four mute, four solo and four fader groups, the global fader group and the mute/solo masters |
| Names | Channel labels and name buffers |
| Host stores | Cell leaves, hidden sides, link leaves, block 5, effect presets, remembered preset-menu selections, opaque records and runtime Control Room values |
| Device observation | Last-known device values, timestamp and firmware, for diagnostics |

TCS-state does not carry GUI presentation, global TCS settings or device-owned
clock, rate and preamp values.

The GUI config contains:

| Field group | Contents |
|---|---|
| View | View, row mode, routing mode and free targets, sidebar, panels, FX panel, UI scale, quick channel, matrix mode |
| Window | Size, position, fullscreen/maximised state and scroll positions |
| Panels | Open channel panels/flyouts and collapsed strips |
| Selection | Selected output and split side, focused strip and temporary selection |
| Monitoring | Control Room panel open state; the Control Room mixer settings are TCS-state |
| Names | Whether original channel names are shown |
| Meter display | The VU fallback release rate and the numeric readout source (peak or RMS) |
| Files | The last file-dialog folder |
| Name | The GUI configuration display name |

The GUI config does not carry the mixer, Control Room settings, snapshots,
layouts, groups, masters, channel labels, effect presets, startup policy or
the OVR full-scale sample count. It carries no copy of, and no reference to, a
stored TCS-state.

The sample rate is read from the device and is not part of any host store.
The host graph quantum and the source-rate lock are TCS settings, not
TCS-state or GUI config.

TCS-state does not store active Talkback or Listenback, audio meters, fader
animations, pointer hover/drag state, modal dialogs, notices, undo/redo
history or the actual window-hidden state.

## 4. Autosave

TotalControl marks TCS-state dirty on every accepted change: a client write, a
front-panel event that changes the model, a restored scene or an accepted
mismatch choice. Meter updates and other transient readouts do not dirty it.

A 60-second periodic check writes a dirty TCS-state. There is no user setting
for this interval; a change can wait up to 60 seconds for the periodic write.
The check runs while TotalControl is running, with or without a GUI.

The write is also forced immediately on:

- device disconnect, before the device handle is released;
- device switch, for the outgoing unit;
- mismatch adoption of device values;
- scene load, for the outgoing state and the loaded state;
- explicit scene Save;
- clean shutdown on `SIGTERM` or `SIGINT`;
- system session end when the process receives it.

A clean TCS-state is not rewritten. At most one write is in flight; a write
failure leaves it dirty and is retried at the next interval or event. A write
failure is visible to the tray. The write is atomic and does not run on the
audio path.

`SIGKILL` cannot be handled. The last successful save is the recovery point.

Each GUI saves its own GUI config while dirty. TotalControl never writes a GUI config.
A GUI config write failure leaves it dirty and is retried by that GUI.

TCS settings are saved atomically on change and at clean shutdown. Tray config
is saved on change.

Mock and development sessions use a temporary location and never overwrite a
real unit's TCS-state or GUI config.

## 5. Restore

### 5.1 TotalControl start

TotalControl starts without any GUI. It selects a unit from TCS settings and from the
available units, then restores that unit's TCS-state.

If TCS-state is missing, TotalControl builds the default TCS-state for the unit. If
TCS-state is invalid or does not match the unit, TotalControl rejects it without
writing the unit and starts from the default TCS-state. TotalControl records the reason
and continues.

Within one TCS-state, TotalControl applies Monitor assignments, then mutes, then pair
links, then cell pans and cell levels. The assignment runs first so a link
record is evaluated against the pair the saved state assigns. A mute runs
before the sends so a muted source receives no device send. A split rewrites
the mono pans hard left/right; applying the saved cells afterwards leaves the
restored mix independent of the record order in the file. A refused Monitor
pair split stops a clean load and is reported.

When a GUI connects, TotalControl pushes the current TCS-state. The GUI restores its
own GUI config for that unit. The GUI config does not restore mixer values.

On every load path (typed document and legacy record blob), TotalControl clamps each
restored cell level into its leaf range before the level reaches the cell store, the
model or a device write. The lower bound is the cell off level, −300 dB. The upper
bound is the cell's own maximum: +6.02 dB, or +12.04 dB for a linked source pair at a
split destination. TotalControl clamps each restored cell pan into [−1, 1]. The same
clamp applies when a document is written: the host cell store and the persisted mixer
cells carry only in-range levels and pans. A client write during operation keeps the
live store law; the next save and the next load sanitize its result at those
boundaries.

### 5.2 Device reconnect

A reconnect while TotalControl is running keeps TCS-state in memory. TotalControl applies it to
the device under the startup sync rules. It captures the unit's pre-connect
state for the comparison; the read-back is transient and does not replace
TCS-state. The files are not reread, so a file from an earlier save cannot
replace newer in-memory changes.

At connect the pre-connect dump establishes the unit's pair links before any
saved link is applied. The saved link leaves are written from the unit's
current pair links, so a link changed on the unit is in the next TCS-state.

The same mismatch transition runs after a USB reconnect as after a cold start.

### 5.3 Device switch

The outgoing unit's TCS-state is saved first. The incoming unit's TCS-state is
loaded if it exists; otherwise the default TCS-state is started for that unit.
Per-unit TCS settings follow the incoming unit.

### 5.4 Scene load and Save

A scene load sends the scene to TotalControl. TotalControl validates it, applies it through the
same semantic actions as a client write, and saves the resulting TCS-state.
A snapshot copies the current TCS-state into a slot; it does not read a file.

A snapshot payload carries mixer values only. It excludes the layout
fields (`0x0030`, `0x0031`, `0x0032` and the computed `0x0033`) and the
host-only channel trim. A recall preserves the current values of those
fields. A recall also preserves the current groups and the current
Record/Play values on input and output channels. The Include
Record/Play preference turns the Record/Play preservation off: on, a
recall applies the stored Record/Play values. The Include Groups
preference turns the group preservation off: on, a recall applies the
stored groups and per-cell group bits. The Include Room EQ preference
works the other way: on (the default), a recall applies the stored
output Room EQ fields (block 2, properties `0x34`–`0x54`); off, a
recall preserves the current Room EQ fields. The Do not load preference
adds a Control Room preservation: `Main Volume` keeps the current Main
monitor level, `Main/Phones volume` also keeps the current Phones
monitor levels, and `Control Room settings` keeps all Control Room
state. Record/Play and Groups default to off. Room EQ defaults to on.
Do not load defaults to off (`—`, load everything). All four preferences
are GUI-local settings sent as parameters of the recall that uses them.
They are never snapshot content and never TCS-state. A recall with no
parameters (a Remote recall) uses the defaults.

The current snapshot slot is shared TCS-state. A store or a recall from
any client sets it, and TCS serves it to every GUI. Every GUI reads the
same current slot. Only the load preferences and the transient store
target are GUI-local.

A scene Save writes the chosen scene to a `.tcscene` file. TotalControl owns the scene
format and the write.

There is no combined workspace file or command. The Scene menu saves and
loads scenes through TotalControl, and each GUI saves its own GUI config. The two parts
remain separate files with separate owners.

### 5.5 Complete client record set

TCS-state is complete relative to the Remote client state. TotalControl persists every
record a client can change. A mapped record updates the model; a block 3 or
block 5 record the model does not interpret is stored opaquely with its value.
Both are part of TCS-state and are autosaved.

On startup TotalControl restores TCS-state and serves the stored records in the state
blob. A client change therefore survives a TotalControl restart, including user names,
preset and layout tables, and Control Room static fields. A change is not lost
because the model has no field for it.

The factory block 3 defaults and block 5 name tables are served when neither
TCS-state nor a profile supplies a value. A profile supplies the block 3 and
block 5 records the model does not generate; TCS-state and the profile take
precedence over the factory defaults.

TCS-state is the per-unit store. It carries the same complete record set as
the scene projection, so the scene layer changes the representation, not the
record coverage.

Host-only state that the Remote protocol does not carry is persisted in the
same TCS-state file as private records. The effect preset pool is the first
such state: a store or recall changes it, but a client never receives it. A
private record is filtered out before a client load and is never served in the
state blob.

Group membership and the group enable flags are host control state in
TCS-state. The typed host store carries `groups` and `free_fader`. Each of the
four mute, four solo and four fader groups stores its own set of stable
channel identities and its enable flag. The shift-click global fader group is
carried as `global_fader_members` and `global_fader_enabled`. The block-3
group flags are served records. Membership is served in the cell and
fader masks (§7.5 of the mixer-state specification).

One channel field is host-only TCS state with no served record: the
channel trim. TCS-state persists it as a typed channel field, and TC
GUIs receive the non-zero trims on the link status plane
([`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §8).
The controller-visibility mask document is TCS-state in the same
host document: one entry per channel that differs from the
all-visible default, plus a published flag. The flag is set on the
first publish only, so “never published” differs from “published
empty”. A snapshot recall preserves the document. The document is
never served as a Remote record, and an inbound Remote set of leaf
`0x31` is consumed and dropped. A layout slot member stores the
channel's hide value only.

## 6. GUI config

The GUI config restores the durable presentation state:

- window size, position, fullscreen/maximised state;
- scroll positions;
- view, row mode, routing mode and free targets, and sidebar state;
- open sidebar panels, FX panel and channel panels/flyouts;
- collapsed strips;
- UI scale, as the value for frames before the first window-size
  event; the scale is derived from window height and row mode after
  that event (GUI spec §2.8.2);
- selected output and split side, quick channel and matrix mono mode;
- active layout reference;
- whether original channel names are shown;
- Control Room panel open state;
- the meter VU fallback release rate, the peak-hold time and the RMS
  +3dB choice, and the numeric readout source (peak or RMS);
- the snapshot load preferences: Include Record/Play, Include Groups,
  Include Room EQ and the Do not load level;
- the settings-dialog text size (GUI-SPEC §16.11.1);
- GUI-owned controller configuration: this host's host-domain
  controller pages — the USB MIDI ports and ARC USB of this GUI's own
  host, in every mode
  ([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1, §10);
- the standalone GUI's local controller-visibility mask document;
  a linked GUI's copy is the one-time seed source for TCS-state
  and is superseded by the published document (§5.5);
- the assigned name-field colour of every channel;
- the last file-dialog folder.

Restoring GUI config applies its saved window size, position and fullscreen state to the live window. This covers opening a workspace file, the startup restore, a device switch and a served-unit change.
A restore applies the mode first, then the size, then the position.
The GUI confirms the size against the live window.
A refused size retries the whole transition with growing settle delays.
The retries are bounded.
On final refusal the layout adopts the live size.
The saved size stays the requested size until a real resize supersedes it.

The GUI saves its config on a window quit and on SIGTERM or SIGINT, before exiting. The save is GUI-host-local. It runs identically with and without TCS. A launch that restored no config merges only the live window geometry into the active unit's existing local config file. Every other field of that file is preserved.

The following is transient and is not restored:

- connected state. It is derived live from whether a unit is served. It is never saved.

- audio meters and peak holds;
- fader and panel animations;
- the sidebar hide/show slide;
- pointer hover, drag and pending click state;
- sidebar zoom and the Ctrl+wheel zoom factor;
- modal dialogs and notices;
- active Talkback and Listenback;
- the actual hidden/tray state (a normal launch opens the window; the session
  autostart entry starts hidden);
- undo and redo history.

### 6.1 Adding a durable GUI preference

A durable GUI preference is GUI config. It is a normal setting stored as a
value with a default, not a TotalControl setting and not an override layer on top of
device state. An `Option` whose `None` means "use the device or factory
default" is a normal setting, like the forced rate.

Wire a new preference through the same path as the existing ones:

| Step | Where |
|---|---|
| State field | the GUI application state, initialized to the default |
| GUI config field | the GUI config schema, with a serde default so older files load |
| Capture | the GUI capture path copies the state field into the GUI config |
| Restore | the GUI config load path copies it back and applies it |
| Dirty marking | the message is listed as a GUI preference change, so the GUI config autosaves |
| Control | the settings UI; the message sets the state field and applies it |

The stored value is validated against the choices the control offers; a
hand-edited file cannot select a value the UI cannot reach. Device-specific
defaults (for example the measured meter ballistics) come from the device
profile or ballistics, not from a second copy in the preference.

Explanation belongs in the manual and in control tooltips, not in GUI help
text.

## 7. TCS settings

TCS settings are stored in:

`$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json`

They are saved atomically on change and at clean shutdown. They contain no
mixer scene, labels, groups, snapshots, layouts or window layout.

### 7.1 Global

The audio-path authority and the semantics of the desired rate, the desired
quantum or period and the source-rate lock are in
[`TOTALCONTROL-AUDIO-PATH-SPEC.md`](TOTALCONTROL-AUDIO-PATH-SPEC.md).

| Setting | Contents |
|---|---|
| Selected unit | The model and serial of the unit TotalControl serves. A successful unit switch records it. Selection priority is: the unit served in this process, the command-line identity, the stored selected unit, the tray last-requested hint, then the only present unit |
| Remote | The Remote server enable flag (default on), the user-management enable flag (default on), and the stored Remote listener port. The port binds at the next TCS start. An explicit `--http` or `--udp` address wins over the stored port |
| Users | The user list: name, password token, and rights (full, view-only, or scoped to a set of submix pair indices). One list binds the link clients and the RME Remote sessions. Defined in [`TOTALCONTROL-CLIENT-SPEC.md`](TOTALCONTROL-CLIENT-SPEC.md) §10. Each entry stores the plaintext token beside its hashes when written through the settings plane. A full settings session receives that stored token for editing. A hash-only legacy entry serves an empty token. A blank password on save keeps the existing credential. |
| MIDI controllers (TCS-owned) | Enabled, debug log, the device-domain slot pages' input/output ports and protocol, per-slot option values, per-slot key assignments, for the unit's own ports |
| OSC | Enabled, dialect, receive port, send port, feedback destination. TCS binds the listener and runs it with or without a GUI. |
| Engine | `desired_rate`, `desired_quantum` and `source_rate_lock`. The desired values are the idle/default rate and the quantum or period; the desired quantum is at or above the pitch-safe minimum. The source-rate lock follows the active playback source's rate and applies a fallback force only while a running PCM stays elsewhere; it is off by default. These are installation settings for the host engine. While a host stream or conductor sets the rate or quantum, its running value wins and is used for the period pin and the cushion; a desired change is stored as the pending default. The legacy playback-mode key is read, ignored and written back unchanged. |
| Meters | OVR full-scale sample count (global, 1–15, default 3). TotalControl owns it because every client must observe the same OVR rule. The store range covers every value a device can report. The GUI selection offers 1–9. |

The OSC receive port defaults to 7001 and the send port to 9001.
OSC configuration is a TCS setting (the `osc` settings page), not GUI
config.
A MIDI controller instance is one enabled slot page with its protocol; its
navigation state (row, window, submix, trim) is runtime state, not persisted.
TCS runs the device-domain pages; the GUI on each host runs that host's
host-domain pages ([`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md) §2.1).
The device key is `device:<i>` for the open unit's ports and `<card_id>:<i>`
for a separate USB card.
`device:<i>` counts the unit card's ports only, in rawmidi order.
It never counts a USB card.
`<card_id>:<i>` counts that card's ports only.
The controller model is in
[`TOTALCONTROL-CONTROLLER-SPEC.md`](TOTALCONTROL-CONTROLLER-SPEC.md).
The `visibility` settings page is the write path for the
visibility-mask document (§5.5): a GUI publish replaces the
document in TCS-state and bumps its generation for autosave. It is
not a TCS-settings field.

### 7.2 Per unit

| Setting | Contents |
|---|---|
| `startup_sync` | The startup policy for both dialog groups: `ask` (compare and present the question) or `totalcontrol` (write TCS-state without asking). Stored values from older files (`device`, and the retired per-group mixer field) read as `ask`; the mixer field is dropped on load |
| State key | The unit key that names the TCS-state file |

TCS settings may carry other unit-specific operational values. They must not
duplicate TCS-state or a GUI field listed in §6.

### 7.3 Tray config

The tray config is stored in `$XDG_CONFIG_HOME/totalcontrol/tray.json`. It
carries:

| Setting | Contents |
|---|---|
| Autostart | Start TotalControl with the session, hidden in the tray |
| Keep in tray | Keep the tray process running when its window closes |
| Show GUI | Whether the same-host GUI window shows. The GUI process runs while TCS runs on this host either way; this preference governs the window only. Default on. A stored `run_gui` value from an older tray config folds into this preference on load and is dropped on the next save |
| Last requested unit | A hint for the unit the tray last asked TotalControl to serve |

The last requested unit is not authoritative. TCS settings own the selected
unit.

### 7.4 Startup visibility

A normal launch opens the tray popup. The session autostart setting installs
an autostart entry that starts TotalControl hidden in the tray at login. An explicit
`--minimized` also starts hidden. With no tray, the status surface is shown.

The actual window-hidden state is runtime state. It is not saved in GUI
config or TCS-state.

## 8. GUI layout document

The layout definition is a separate GUI-owned file:

`$XDG_CONFIG_HOME/totalcontrol/gui-layout.json`

It defines geometry, visual tokens, colours and strip templates. It is not
TCS-state or GUI config and is not copied into scene files.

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
back. Unsupported elements are not drawn and have no action. A device template
may arrange the supported elements; it cannot add an unsupported one.

TCS-state stores the layout presets (their contents and names). The active
layout reference is GUI config.
Each GUI stores its own collapsed-strip state in its GUI config. Two GUIs
connected to one unit therefore keep independent collapse presentations.
The layout document supplies the templates those presets render with; it is not another state store.

## 9. Migration

The migration is performed when TCS-state, TCS settings or the GUI config does
not yet exist:

1. Read the old auto scene, GUI preferences, snapshot slots, layout slots,
   the tray document (`tray.json`, with its legacy
   `totaldaemon.json` name) and `.tcws` workspace.
2. Build TCS-state, TCS settings, the tray config and the GUI config for the
   active unit.
3. Write the new stores under their unit keys.
4. Write the tray config to `tray.json`; once it is written, remove the legacy
   `totaldaemon.json`.
5. Keep the old stores untouched as a fallback for that release.

After migration TotalControl reads and writes only TCS-state, TCS settings and the tray
config. A GUI reads and writes only its GUI config and layout document. The
old files remain on disk as backups and are not a source. The TUI reads
TCS-state from TotalControl; it has no separate auto scene.

A `.tcws` workspace is split into a `.tcscene` scene and a GUI config. There is
no combined workspace file after migration.

`host-settings.json` is not read by any component.
TCS settings and the GUI config start from defaults when their stores do
not exist.

## 10. File summary

| File | Role | Required |
|---|---|---|
| `<data>/state/state-<unit-key>.tcstate` | TCS-state for one unit, owned by TotalControl; includes snapshots, groups, layouts, the optional device observation and the opaque Remote records | yes |
| `$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json` | Global and per-unit TCS settings | yes |
| `<data>/gui/current-<unit-key>.tcgui` | GUI config for one unit; autosaved by that GUI | yes |
| `$XDG_CONFIG_HOME/totalcontrol/tray.json` | Tray config | yes |
| `$XDG_CONFIG_HOME/totalcontrol/gui-layout.json` | Presentation/layout definitions | no |
| User `.tcscene` files | Exported scenes | no |

A `.tcgui` file carries a format version (`format_version`).
A file without the field reads as version 1.
Loading a file with a version above the current format version fails.
Loading an older file runs the migration steps in version order.
A migrated config reads at the current format version.
A change to a stored field's meaning ships as a migration step.

The unit's six device setups and its own settings remain device state. The
recallable device settings are mirrored in TCS-state and in a scene's device
section. The device read-back is transient. Clock source, sample rate and
pitch are not scene state.

## 11. Implementation status

| Item | Status |
|---|---|
| Product vocabulary and visible names use TotalControl and TotalControl GUI; compatibility identifiers keep their historical names | implemented |
| TCS-state uses `state/state-<unit-key>.tcstate`; the legacy `remote/<name>.bin` file is a migration input | implemented |
| Default TCS-state on first run and invalid-state recovery | implemented |
| One-owner stores: TCS settings, tray config (`keep_in_tray`) and GUI config (`.tcgui`); `host-settings.json` is not read | implemented |
| Snapshot dirty flag: TCS computes it under the default recall scope and serves it on the engine-status plane | implemented |
| Visibility mask (leaf `0x31`): TCS-state document per unit, published by the editing GUI and adopted by every linked GUI; never served as a Remote record | implemented |
| Snapshot load preferences: GUI config only; TCS stores neither | implemented |
| Store names `tcs-settings.json`, `tray.json` and `gui/` | implemented |
| TODO: confirm the remaining UI labels (`SCENE` menu, `Startup` tab) during code migration | not implemented |
| OVR full-scale samples in TCS settings (store 1–15, the device-reportable range); the GUI holds a live copy fed by the `startup` page and selects 1–9 | implemented |
| Store snapshots, layouts and groups in TCS-state | implemented |
| Per-unit startup policy in TCS settings | implemented |
| Startup mismatch: channel/FX group and pending tray question | implemented |
| Startup mismatch: hardware-input mixer-send group | implemented |
| Defaults-version migration and seeded startup baseline | implemented |
| `.tcgui` format version and load migration | implemented |
| Controller ownership: TCS-host USB MIDI, co-hosted GUI deferral, shared engine library (CONTROLLER-SPEC §2.1) | specified, implementation pending |
