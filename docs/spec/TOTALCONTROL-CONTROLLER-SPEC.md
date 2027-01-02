# MIDI controller specification

This document defines what a MIDI controller is in TotalControl, how a
controller is described by a definition file, how the engine runs it, and
how the settings dialog presents it.

One engine runs every controller. The controller is a USB MIDI device the
user picks. The protocol is a definition file that describes the device's
messages. Mackie Control and the RME ARC USB differ in their wire values and
in their options, not in their machinery.

| Part | Status |
|---|---|
| Device discovery | implemented |
| Definition file format | implemented, schema 1 |
| Loader and search order | implemented |
| Engine | implemented, parity-tested against the Mackie codec |
| Settings dialog | implemented |
| Hosting domains (§2.1) | implemented: slot pages run in their domain executor (§10); the DIN bridge is implemented in the kernel driver (multi-substream fan-out/merge), hardware verification open (§13) |
| Shipped definition files | Mackie Control and RME ARC USB; the ARC live-unit verification is open in its protocol document |

## Contents

- [1. Terms](#1-terms)
- [2. Why a general model](#2-why-a-general-model)
- [3. Controller anatomy](#3-controller-anatomy)
- [4. Definition file format](#4-definition-file-format)
- [5. Device discovery](#5-device-discovery)
- [6. Where the files live](#6-where-the-files-live)
- [7. Loading](#7-loading)
- [8. Engine](#8-engine)
- [9. Settings dialog](#9-settings-dialog)
- [10. Persistence](#10-persistence)
- [11. Shipped definitions](#11-shipped-definitions)
- [12. Adding a controller](#12-adding-a-controller)
- [13. Open items](#13-open-items)
- [14. Code map](#14-code-map)

## 1. Terms

| Term | Shape | Definition |
|---|---|---|
| device | ALSA rawmidi port | A USB MIDI port the user selects: a card and one rawmidi device on it. |
| controller | device | A human interface that sends messages to TotalControl and receives feedback. |
| hosting domain | executor + store | The process that runs a controller instance and the store that keeps its configuration. Ownership follows the attachment host (§2.1). |
| device domain | TCS | The unit's own MIDI ports and the device-hosted ARC key channel. TCS runs these instances. |
| host domain | one GUI | The USB MIDI ports of a host machine, including an ARC USB on it. The GUI on that host runs them, whether its TCS is on the same host or remote (§2.1). |
| network domain | TCS | The OSC listeners. TCS binds the sockets and runs them with or without a GUI (§2.1). |
| transport domain | TCS | The MIDI bridge between the unit's DIN ports and host CC. TCS runs it (§2.1). |
| controller slot | one of eight slots | One dialog column: MIDI Controller 1..4 or OSC Controller 1..4 (§9.1). A slot is bound to one instance of its domain. |
| visibility mask | 10-bit mask per channel | Bit n set: the channel is visible to controller slot n. Bit clear: hidden from that controller. The RME leaf is `0x31` (§9.1). |
| protocol | definition file | The file that describes the messages of one controller model. |
| instance | one enabled input port | One running controller: a device, a protocol and its engine state. |
| match | string list | The device description fragments that preselect a protocol. |
| shipped file | file in the data directory | The file installed with TotalControl. |
| user file | file in the user data directory | A copy of a shipped file that the user edited; it overrides the shipped file. |
| engine | code | The shared code that opens, parses, dispatches, resolves and sends feedback. |
| action | name | A TotalControl operation a control can trigger, for example `dim`. |
| state | name | A model value a feedback entry carries, for example `strip.mute`. |
| parameter group | section | A heading in the dialog that collects the options of one area: Mapping, Keys, Encoder, Surface, Feedback. |
| presentation | object | How one option appears: a label, a checkbox, a radio row, a listbox or a heading. |

## 2. Why a general model

Mackie Control and the ARC USB share everything except their tables:

| Shared | Mackie | ARC |
|---|---|---|
| Device discovery | USB MIDI ports of a unit | its own USB MIDI card |
| Reader, parser, worker, reconnect | yes | yes |
| Dispatch to mixer messages | yes | yes |
| Toggle resolution against the model | yes | yes |
| Feedback diff and full sync | yes | yes |
| Debug log | yes | yes |

A controller therefore needs a definition file, not code. The engine runs one
path for every file.

### 2.1 Hosting domains

Where a controller is attached decides who runs it and who stores its
configuration. Interpretation runs beside the source. The store follows
the executor. Editing always happens in a GUI.

| Connection | Domain | Executor | Configuration store |
|---|---|---|---|
| The unit's own MIDI ports | device | TCS | TCS settings (the `midi` settings page) |
| The unit itself, no MIDI: ARC on the unit's remote-control socket (UCX mini-DIN) or ARC USB on a unit USB host port | device | TCS, through the device key channel (the unit forwards the key/encoder words) | TCS settings (the `arc` settings page); assignments per unit |
| A USB MIDI port or ARC USB on any host — the TCS host included | host | the GUI on that host | that GUI's GUI config |
| The network (OSC) | network | TCS | TCS settings (the `osc` settings page) |
| The MIDI bridge (unit DIN ↔ host CC) | transport | TCS | TCS settings |

The device domain and OSC run in TCS with or without a GUI. A controller
on the unit's ports keeps working while no GUI runs. A host-domain
controller runs only while the GUI on its host runs; on the TCS host that
GUI process runs for the server's lifetime, window shown or hidden
(SERVER-SPEC, GUI supervisor). On a remote host the GUI is started by hand
and the controller is silent while it does not run.
One owning process per port. Ownership follows attachment, so two
processes never open the same port.

The executor follows the attachment host. TCS opens the unit's own ports
and nothing else. The GUI on a host opens that host's USB MIDI ports —
Mackie surfaces, generic MIDI controllers and the ARC USB — whether its
TCS is on the same host or remote. A standalone GUI with no TCS runs
every domain locally. No co-hosting derivation decides ownership.

The driver forwards each unit DIN port to a host rawmidi device
(MIDI-SPEC §3, §4), so host software sees the DIN ports as ordinary MIDI
ports. The bridge law: whenever MIDI is enabled — with or without a
TotalControl controller on the port, and with or without the unit
firmware executing there — DIN input echoes to the host and host
writes echo to DIN, per the port selection. DIN input also reaches
host MIDI consumers while TCS runs a controller on that port, and
host writes to that port merge with the controller's feedback writes
on DIN out. A DIN port with no controller configured is not opened
by TCS; host software uses it directly. The driver implements the
configured case by fan-out and merge: each unit port carries several
input and output substreams (MIDI-SPEC §4), so a host consumer beside
a running TCS controller receives the same DIN input and its writes
merge with feedback. Hardware verification of that behaviour is the
open item in §13.

The unit firmware can execute a Mackie surface on DIN itself. The
standalone-MIDI gate enables that firmware execution in addition to
the echo law above: forwarding to the host happens with the gate on
and with it off. Gate on: the unit interprets the Mackie subset and
the channel-1 notes at DIN and sends LED/display feedback and notes,
and the same DIN traffic still reaches the host. Gate off: DIN input
reaches the host only, and host software executes it. A DIN port
therefore runs either the firmware execution or a host controller,
never both: configuring a TotalControl controller on a port whose
gate is on would execute one surface twice. The gate is a device word (UCX `0x3d43`, products 6 and 10;
[`FIREFFACE-UCX-PROTOCOL-SPEC.md`](FIREFFACE-UCX-PROTOCOL-SPEC.md)).
The UCX has no unit menu for this word; the host sets it (reference:
TotalMix FX `Options/Enable Stand Alone MIDI`). On products 6 and 10
the reference stores the value in the device word only: its settings
object caches the value (default on), marks it dirty on change and
flushes the word, and the upload decode reads the word back into the
cache. The FF800 family instead persists `DeviceSettings/StandAloneMidi`
in its settings file and packs the value into its device call; that key
does not apply to products 6 and 10. No other family in the reference
carries the gate: the USBH19, classic, UFXP, HM and CDF settings
classes have no standalone field.
Display models also expose it in the unit menu.
TotalControl edits the gate on the `midi` settings page (§9).
The gate is device-owned: the backend writes the family gate word
(UCX `0x3d43` through the word-pair backend; Fireface 802 product
`0x0a` through packed word `0x3d43`), the model reads it back at
open and from live mirror words, and a scene apply never moves it.
The capability reports the gate only where the word is decoded;
elsewhere the checkbox is grayed. The echo law above settles the
forwarding question: DIN input forwards to the host with the gate
on. Hardware verification (one fader move executing once with the
gate on and no host controller configured) is the open item in §13.

One GUI runs per host. Several GUIs may connect to one TCS, each on a
different host. Their controllers attach to different hosts, so ownership
never overlaps and no GUI-versus-GUI port arbitration is needed.

#### The port menu

The GUI always presents the full port menu and every controller option.
The GUI is the surface the user sees. Ownership and hosting are invisible
to the user. Two discovery sources feed the one menu: TCS-derived ports
(the unit MIDI ports) and GUI-local ports (the GUI host's own USB MIDI,
the ARC USB included).

One unified controller menu lists every port and states the domain of
every entry. A device-domain entry is marked as a unit port. A host-domain
entry is marked as a local port.
The reference shows one unmarked list on both machines. Each machine's
list holds only its own ports, without saying so.

#### Storage and editing

A controller slot (§9.1) belongs to one domain. Its configuration follows
the owner: TCS-owned controllers are stored in TCS settings, GUI-owned
controllers in that GUI's GUI config.

The settings dialog (§9) presents every port. Edits to a TCS-owned entry
go to TCS over the settings plane and every GUI sees the change. Edits to
a GUI-owned entry stay in the editing GUI.

The engine that runs an instance is one shared implementation linked into
both TCS and the GUI (§8). The processes differ only in which ports they
open.

#### Controller writes are normal actions

A controller instance dispatches the same mixer actions as a GUI gesture.
The link carries no controller-origin marker. A remote GUI interprets its
own controller locally and sends the resulting actions over the link. TCS
applies each to the addressed channel exactly as any other write. TCS
cannot tell the action came from a controller.

## 3. Controller anatomy

A definition names one shape. The shape selects the engine machinery, never
which actions exist.

| Shape | Definition | Example |
|---|---|---|
| `remote` | Independent controls, each firing one action. No channels, no navigation. | RME ARC USB |
| `surface` | Channel strips over a window of channels, with navigation, a master control and a screen. | Mackie Control |
| `keys` | Raw messages mapped to actions, with no feedback and no window. | A pad or foot controller |

## 4. Definition file format

The file is UTF-8 JSON. Schema 1 is the only syntax; a line-oriented layout
syntax is deferred (§13).

### 4.1 Top level

| Key | Type | Required | Meaning |
|---|---|---|---|
| `schema` | integer | yes | Format version; this document defines 1. |
| `id` | string | yes | Stable identifier, lower case, underscores. |
| `name` | string | yes | Label shown in the protocol list. |
| `version` | string | yes | File version, for the dialog line and the log. |
| `shape` | string | yes | `remote`, `surface` or `keys`. |
| `match` | string array | no | Device description fragments that preselect this protocol by name, §5.3. |
| `channels` | integer | no | Number of channel strips; 0 for a remote. |
| `port` | object | no | The port source and defaults of §4.2. |
| `options` | array | yes | The option presentation entries of §4.6, in display order. |
| `assignment` | object | no | The assignment table of §4.5. |
| `controls` | array | yes | The control entries of §4.3. |
| `feedback` | array | no | The feedback entries of §4.4. |
| `numeric` | object | no | Named numeric encodings of §4.7. |
| `boolean_encodings` | object | no | Named on/off/other output values of §4.8. |
| `extra` | object | no | Protocol-specific data of §4.10. |

A key outside this document is logged and ignored. A file with a `schema`
above the engine's is rejected with a clear message.

### 4.2 Port block

| Key | Type | Meaning |
|---|---|---|
| `source` | string | `device`: the open audio unit's own MIDI ports. `card`: a separate USB card. |
| `match` | object | For `card`: `card_id` and `description` fragments that find the card. |
| `devices` | integer | How many rawmidi devices the controller uses. |
| `direction` | string | `duplex` or `input`. |

The port block declares where the controller lives. It selects the hosting
domain (§2.1). `device` sources run in TCS. `card` sources run in the
owning process of the machine the card sits on — TCS on the TCS host, the
GUI on a remote or standalone GUI host. Which ports are enabled is instance
state, stored per §10, not in the file.

### 4.3 Control entry

| Key | Type | Used by | Meaning |
|---|---|---|---|
| `id` | string | all | Stable name, unique in the file; the assignment row key. |
| `label` | string | all | Text shown in the assignment table. |
| `kind` | string | all | `note`, `cc`, `cc_pair`, `pitch_bend`, `channel_pressure`, `program_change`, `sysex`. |
| `note` | integer | note | Note number, 0–127. |
| `message` | integer | cc, cc_pair, channel_pressure | CC number. For `cc_pair` the MSB controller; the LSB is `message + 32`. |
| `channel` | integer | channel messages | MIDI channel, 1–16. Omitted: any channel. |
| `channel_range` | [int, int] | channel messages | Inclusive channel range the entry covers, instead of one `channel`. |
| `pattern` | string | sysex | Hex bytes with `??` wildcards, starting `f0`, ending `f7`. |
| `value_byte` | integer | sysex | Index of the payload byte carried as the value. |
| `expand` | object | all | `{ "axis": "note" \| "cc" \| "channel" \| "index", "count": n }`. The entry covers `count` consecutive addresses on the axis, starting at `note`, `message` or `channel`. `index` expands without an address change; the instance index feeds `index_nibble` feedback and the `strip` expression variable. |
| `value` | string | value controls | Numeric encoding name from `numeric`. The control fires a value event on every message. |
| `press` | integer | button controls | Velocity or CC threshold: at or above it the control is pressed. Default 64. Below it, and note off, is release. |
| `mode` | string | button controls | `press`: fire the action on press, the engine resolves the state. `momentary`: on while held, off on release. Default `press`. |
| `mode_option` | object | button controls | `{ "key", "value" }`: the control is `momentary` while that option holds that value. |
| `simple` | boolean | all | The control works while `protocol_support` is off. Default false. |
| `action` | string | all | The action of §4.9. |
| `argument` | int, string or object | some actions | A constant, `{ "option": key }` reading an option value, or `{ "expr": text }` evaluated per message, §4.9.1. |

A control carries either `value` or button semantics (`press`/`mode`), not
both. Two expanded controls may not cover one message address; the loader
rejects the overlap.

### 4.4 Feedback entry

| Key | Type | Meaning |
|---|---|---|
| `id` | string | Stable name, unique in the file. |
| `enabled_by` | string | Option key; the entry is active only while that option is on. |
| `kind` | string | `note`, `cc`, `pitch_bend`, `channel_pressure`, `sysex`. |
| `address` | object | `note`, `cc` or `channel`, with optional `expand` and `index_nibble`. `note: "control"` binds one entry per note control of the file, at that control's note. `index_nibble: "high"` puts the expansion index in the high nibble of the value byte. |
| `state` | string | The model state of §4.9.2 the entry carries. |
| `value` | string | Encoding name from `numeric` or `boolean_encodings`. |
| `sync` | boolean | Send the full state after connect. |
| `rate_hz` | number | Send rate for a continuous entry. |
| `period_ms` | number | Send period for a periodic entry, for example the loopback note. |

### 4.5 Assignment table

The dialog offers one action picker per assignable control.

| Key | Type | Meaning |
|---|---|---|
| `enabled_by` | string | Option key; the table is shown only while that option is on. |
| `controls` | string array | The control ids the user can assign, in row order. |
| `choices` | string array | The action names offered, from §4.9. |

An assignment is stored with the owning process under the protocol id and
the control id (§10): TCS settings for a TCS-owned controller, the GUI's
GUI config for a GUI-owned one. The definition file keeps the shipped
default assignment.

### 4.6 Option presentation

Every option is one object. The order of the array is the order on screen.

| Key | Type | Required | Meaning |
|---|---|---|---|
| `key` | string | yes | Stable name, unique in the file; the stored value key. |
| `label` | string | yes | Text next to the control, or the heading text of a `text` entry. |
| `help` | string | no | Tooltip. |
| `form` | string | yes | `checkbox`, `radio`, `listbox`, `text` or `button`. |
| `group` | string | no | Parameter group: `mapping`, `keys`, `encoder`, `surface`, `feedback`. |
| `break` | boolean | no | Start a new presentation row before this entry. |
| `choices` | array | radio, listbox | Each `{ "value", "label" }`. |
| `default` | bool, string or `null` | yes | The value the entry starts with, and the value a reset restores. `null` for `text` and `button`. |
| `requires` | string | no | Option key that must be on for this entry to be available. |
| `maps_to` | string | no | Engine behaviour name from §4.11. |

| Form | `default` | Stored value |
|---|---|---|
| `checkbox` | `true` or `false` | boolean |
| `radio` | one `value` of `choices` | choice string |
| `listbox` | one `value` of `choices` | choice string |
| `text`, `button` | `null` | nothing |

A `radio` or `listbox` default outside its `choices` is rejected at load. A
reset restores every entry to its `default`. Entries pack two per
presentation row: a `break` entry starts a new row, a group change starts
a new row under its group label, a `text` entry always stands alone as a
heading, and the second entry stands in the row's peer stack under its
own label. The choices of a `radio` sit side by side on its row. A
`button` runs its behaviour and stores nothing. `help` is the entry's
tooltip: it rides the entry's label, or the element itself where the
element carries its label (a checkbox, a button).

### 4.7 Numeric encodings

`numeric` maps a name to how a raw value becomes a model value, and back for
feedback.

| Encoding | Kind | Meaning |
|---|---|---|
| `absolute_7bit` | absolute | `v / 127` |
| `absolute_14bit` | absolute | `v / 16383`; `order` is `low_first` (default) or `high_first` |
| `relative_7bit` | relative | 1–63 up, 65–127 down, magnitude as reported |
| `relative_signed_bit` | relative | bit 6 is the direction bit, magnitude in the low bits; `max_step` clamps it |
| `relative_low_nibble` | relative | bit 6 is the direction bit, magnitude in the low nibble |
| `ring_position` | absolute | single-dot position `trunc(pan*5/100 + 6) & 0x0f`; no mode or centre bits |
| `mackie_meter_nibble` | absolute | the meter scale of the Mackie document |
| `ascii` | text | SysEx payload text |
| `constant` | constant | `{ "value": n }`; the same byte every time |

A definition selects an encoding by name. An unknown name is rejected at
load.

### 4.8 Boolean encodings

`boolean_encodings` maps a name to the output values of a state-carrying
entry.

| Key | Value |
|---|---|
| `on` | `{ "kind": "note" \| "cc", "velocity": n }` |
| `off` | the same shape |
| `blink` | optional; a third state |

### 4.9 Action names

The action vocabulary is fixed by the engine.

| Action | Argument | Value |
|---|---|---|
| `none` | — | — |
| `snapshot` | slot 1–8 | — |
| `dim`, `mono`, `talkback`, `speaker_b`, `external_input`, `recall_volume` | — | — |
| `mute_main`, `global_mute`, `global_solo` | — | — |
| `mute_group`, `solo_group`, `fader_group` | group 1–4 | — |
| `cue_main`, `select_cue_main`, `cue_phones`, `mute_phones` | phones slot 1–4 for `cue_phones` | — |
| `encoder_target` | `main`, `phones1`–`phones4`, `none` | — |
| `encoder_target_volume` | — | relative steps |
| `layout_preset` | 1–6 | — |
| `toggle_window` | — | — |
| `strip_volume`, `strip_pan`, `strip_pan_center`, `strip_mute`, `strip_solo`, `strip_select` | strip index | position, steps or — |
| `row_fader` | flat row channel index | position |
| `master_volume` | — | position |
| `master_mute`, `master_solo` | — | — |
| `input_gain` | input index | raw gain |
| `navigate` | `row_up`, `row_down`, `bank_left`, `bank_right`, `channel_left`, `channel_right` | — |
| `trim_mode`, `trim_on`, `trim_off` | — | — |
| `submix_select` | strip index | — |
| `submix_select_index` | output pair index | — |

`select_cue_main` selects the Main Out submix and cues it, in that order.
`row_fader` writes the channel at the flat index: row `idx / 64`, channel
`idx % 64`, rows in input, playback, output order. `submix_select` reads the
output under the strip; `submix_select_index` takes the pair index directly.

An action whose target is absent from the current model is unavailable: the
dialog marks it, and the engine ignores it. `mute_group`, `solo_group`,
`fader_group` and `toggle_window` are unavailable until the model carries
them.

#### 4.9.1 Argument expressions

`{ "expr": text }` is integer arithmetic evaluated per message. Variables:

| Variable | Value |
|---|---|
| `channel` | MIDI channel, 1–16 |
| `note` | note number |
| `cc` | CC number |
| `value` | raw value byte |
| `strip` | expansion index, 0-based |

Operators: `+`, `-`, `*`, `/`, `%`, parentheses, integer literals. Division
truncates toward zero. Example, the simple CC row faders:
`((channel - 1) / 4) * 64 + ((channel - 1) % 4) * 16 + (cc - 102)`.

#### 4.9.2 Feedback states

| State | Value |
|---|---|
| `action_state` | the state of the action bound to the addressed control: a toggle's model value, a snapshot slot's currency, an encoder-target match, a strip mute/solo/select, a submix-select match. A snapshot slot's currency is true while it is the current slot and the mixer is not dirty against it: selected and matching. Any edit that diverges from the slot clears the currency on every executor (TCS, GUI, OSC) through the one shared law |
| `strip.mute`, `strip.solo`, `strip.select`, `strip.rec` | the window strip's state; `strip.rec` is true while the strip's output pair is the selected submix |
| `strip.fader`, `master.fader` | normalized position 0–1 |
| `strip.pan` | pan −64..63 |
| `main.dim`, `main.talkback`, `main.mono`, `main.speaker_b`, `main.mute`, `main.solo`, `main.rude_solo` | Control Room state |
| `nav.trim` | Trim Gains mode |
| `meter` | the strip level in dB, through the meter encoding |
| `lcd` | the 112-byte LCD layout; the `full_lcd` and `send_user_names` behaviours select full or brief layout and user names |
| `loopback` | the loopback-detection note; the engine sends it at `period_ms` and disables the instance when it hears it on the input |

### 4.10 Protocol block

`extra` holds what the protocol needs beyond the general model.

| Key | Shape | Meaning |
|---|---|---|
| `handshake` | string or `null` | `mackie`: the SysEx device query, challenge/response connection handshake and go-offline of the Mackie document. `null`: none. |
| `tables` | object | Tables the protocol document defines, for example the assignable action list. |

An `extra` key the engine does not know is rejected at load.

### 4.11 Engine behaviours

An option with `maps_to` names one behaviour from this table. A definition
rejects a `maps_to` value outside it.

| Behaviour | Effect |
|---|---|
| `protocol_support` | accept the full surface protocol; off leaves the simple CC path |
| `full_lcd` | the eight-name LCD layout; off writes the brief layout |
| `send_user_names` | user channel names in the LCD text |
| `send_level_messages` | meter feedback |
| `peak_hold` | meters follow the held peak |
| `stereo_to_mono` | one strip per channel |
| `submix_any_row` | submix selection from any row |
| `submix_linked` | the remote follows the mixer's submix |
| `background_disable` | suspend input and feedback while unfocused |
| `led_feedback` | drive the key LEDs |
| `encoder_target` | the option value selects the encoder target |
| `encoder_step` | the option value selects the encoder step |
| `encoder_follows_selection` | the encoder changes the selected output |
| `recall_double_press` | a second recall press restores the pre-Dim volume |
| `enable_diag_leds` | the startup indicator on the first LED write |
| `snapshot_blink_store` | blink the snapshot key while a store is pending |

A behaviour that is specific to one protocol is listed as such in that
protocol's document.

## 5. Device discovery

### 5.1 The device lists

Device discovery reads `/proc/asound/cards` and the rawmidi devices under
`/proc/asound/card<N>/`. A card is a USB card when its device path resolves
under a USB bus.

| Class | Definition | Appears in |
|---|---|---|
| Device USB MIDI port | A rawmidi device of a USB card | the controller listbox |
| Unit MIDI port | A rawmidi device of the open audio device's own card | the controller listbox |

A device is identified by card id and rawmidi device index, with a display
string of the form `Card Name — MIDI 1`, for example `Digiface USB — MIDI 1`
or `ARC — MIDI 1`. The display strings are generated at open time.
The stored selection keys each card separately (§10).
Enumeration order across cards never changes a choice.

TCS discovers the unit's own MIDI ports and the USB MIDI ports of its own
host. A remote or standalone GUI discovers the USB MIDI ports of its own
host. The GUI presents the combined, domain-marked list (§2.1).

### 5.2 Feedback output

A controller input arrives on one USB MIDI port. Its feedback leaves on the
same rawmidi device, opened for playback. Each instance has an input enable
and an output enable; control works with the output off.

### 5.3 Protocol preselection

The dialog preselects a protocol for a device by this rule, in order:

| Order | Rule |
|---|---|
| 1 | The stored protocol of the device, when the file still exists. |
| 2 | A shipped file whose file name equals the device's card id, ignoring case and separators. |
| 3 | A file whose `port.match` names the device's card id or a fragment of its description. |
| 4 | A shipped file whose `match` list contains a fragment of the device description. |
| 5 | Mackie Control, when the device is a Fireface unit MIDI port. |
| 6 | The first protocol in the list. |

A preselection is a starting value. The user changes it with the protocol
listbox of §9, and the change is stored per device.

## 6. Where the files live

### 6.1 The Linux convention

Installed, read-only data belongs in the data files directory.

| Path | Basis |
|---|---|
| `/usr/share/totalcontrol` | a build with `--prefix=/usr`, and an RPM package via `%{_datadir}` |
| `/usr/local/share/totalcontrol` | a build with `--prefix=/usr/local` |

The path comes from the build's `datadir`, `$prefix/share`. The program
compiles it in, so it finds its files after a move.

Per-user data belongs in the XDG user data directory.

| Path | Basis |
|---|---|
| `$XDG_DATA_HOME/totalcontrol` | the XDG Base Directory specification |
| `~/.local/share/totalcontrol` | the fallback when `XDG_DATA_HOME` is unset |

The suite uses this path for its TCS-state, TCS settings and GUI config
(`totalcontrol-core/src/workspace.rs`, `data_dir()`).

Two directories are reserved for other data:

| Path | Owner |
|---|---|
| `/etc` | administrator configuration |
| `$XDG_CONFIG_HOME` | settings TCS writes, including `tcs-settings.json` |

### 6.2 Search order

The loader looks for a definition by name; first match wins.

| Order | Location | Purpose |
|---|---|---|
| 1 | `TOTALCONTROL_CONTROLLERS` directory, when set | tests and development |
| 2 | `$XDG_DATA_HOME/totalcontrol/midi-controllers` | user file |
| 3 | `@datadir@/totalcontrol/midi-controllers` | shipped file |
| 4 | the definitions embedded in the binary | a relocated binary without a data directory |

A user file with the same file name as a shipped file overrides it. A user
file with a new name adds a protocol. A malformed user file is reported and
skipped.

### 6.3 Packaging

| Item | Handling |
|---|---|
| Repository path | `data/midi-controllers/*.json` |
| Installed path | `$(datadir)/totalcontrol/midi-controllers/` |
| RPM | `TOTALCONTROL_DATADIR=%{_datadir}` at build; `%{_datadir}/totalcontrol/midi-controllers/*.json` in `%files` |
| Relocated binary | the embedded definitions of §6.2 order 4 |

The dialog line and the debug log show the resolved path.

## 7. Loading

1. List the directories in §6.2 order.
2. Read every definition file name from the first directory that holds it.
3. Parse and validate against §4.
4. Reject a file with an unknown `schema`, a missing required key, an unknown
   action, an unknown behaviour, an unknown state, an unknown encoding, an
   unknown `extra` key, two controls with one `id`, or two controls covering
   one message address.
5. Keep the file name, path and version for the dialog line and the log.
6. Sort the protocols by `name` for the listbox.

A parse error keeps the program running. The protocol is listed as
unavailable with the reason.

## 8. Engine

| Part | Responsibility |
|---|---|
| Discovery | build the device list of §5 |
| Worker | open the rawmidi pair, read bytes, forward to the UI thread |
| Parser | running status, SysEx framing, realtime passthrough |
| Decode | one control message to one `(control id, expansion index, press/release/value)` |
| Dispatch | action plus argument to shared mixer messages |
| Resolve | toggles and momentary actions against the confirmed model |
| Feedback | compute the target state, diff against the last sent, write |
| Sync | full feedback after connect and after a model reset |
| Guard | loopback detection and background suspension |

The engine keeps per-instance state: the device, the protocol, the parser
state, the navigation (surface shape), the encoder target, the last sent
feedback, the pressed set and the debug log ring. Several instances run at
once, one per enabled input port, each with its own protocol. Option values
are shared by every instance of one protocol.

The engine is one implementation, linked into both TCS and the GUI. Each
process instantiates it only for the ports it owns (§2.1).

## 9. Settings dialog

`Options > MIDI` holds the MIDI part. The controller listbox
lists device-domain ports and local ports in one list (§2.1). Every entry
names its domain.
The RME ARC USB never appears in the list.
It runs through the ARC surface configuration, not through a generic controller instance.
The protocol listbox carries only the Mackie Control definition for now.
The `rme_arc_usb` definition never appears as a generic protocol choice.
A stored `rme_arc_usb` generic choice runs no generic instance.
The rows, in order:

| Row | Control | Form |
|---|---|---|
| 1 | Standalone MIDI | checkbox, the unit firmware gate (§2.1); independent of row 2 |
| 2 | Enable MIDI Control | checkbox, the master switch of the MIDI part |
| 3 | Show MIDI debug log | checkbox |
| 4 | Controller tabs `1`–`4` | tab strip at the head of the Controller section, with the slot's `In Use` checkbox |
| 5 | MIDI In | listbox: `None` plus one entry per device of §5.1, for the selected slot |
| 6 | MIDI Out | listbox: `None` plus the same entries, the selected slot's feedback port |
| 7 | Protocol | listbox: the Mackie Control definition, preselected by §5.3, for the selected slot's bound controller |
| 8 | Protocol options | subsection of the Controller section: the presentation of the selected definition, §4.6, when one is loaded |
| 9 | Assignment | the assignment table of §4.5, inside the Protocol options subsection when present |

Each slot is an independent settings page.
Its `In Use` state, MIDI In port, MIDI Out port, protocol, option values and key assignments are stored per slot; selecting another slot recalls that slot's stored rows.
An active slot with MIDI In `None` runs no instance.
An active slot with MIDI Out `None` runs its instance without feedback, and its channel block is not marked as the remote target.
Choosing a MIDI In port already assigned to another slot moves that port to the selected slot, leaving the other slot active with MIDI In `None`.

The Protocol options heading carries a tooltip naming the definition file.
No row shows a file and version line.
`Enable MIDI Control` switches the whole MIDI part and enables the Controller section. With it off the engine opens no
port. The device, protocol and option choices stay stored while it is off.
Every change applies at once. An option with `requires` is grayed out while
the requirement is off.

### 9.1 Channel Layout dialog (channel visibility)

The Channel Layout dialog shows and hides channels. It decides, per
channel, the main Mixer/Matrix visibility and the visibility for every
controller slot.

![Channel Layout dialog](channel-layout-dialog.png)

The dialog (Fireface UC) has this layout:

| Element | Content |
|---|---|
| Title | `Channel Layout: <unit>` |
| Family tabs | Inputs, Playbacks, Outputs |
| List columns | Channel; Name (User); In Use; Remote Controller; Hide; Color |
| Remote Controller cell | The slots the channel is visible to, as `M1, O1, …` (M = MIDI slot, O = OSC slot), or `-` |
| Hide cell | The main hide state of the row's channel, or `-` when shown |
| Right panel heading | `Hide Channel in` |
| Right panel checkboxes | Mixer/Matrix; MIDI Controller 1..4; OSC Controller 1..4 |
| Colour control | `Color (Name Field)` listbox; entries `white (default)`, `grey`, `orange`, `red`, `blue`, `green`, `yellow`, `pink`; `(various)` when the selected channels carry different colours |
| Actions | OK, Cancel |

The checkboxes act on the selected channel. A checked box hides the channel
in that domain. The list reflects the result at once.

The main column hides the channel in the Mixer and in the Matrix view. A
main-hidden channel collapses in the strip row, and no controller sees it.
In TotalControl the main hide state is the GUI's collapsed presentation:
the dialog toggles it locally in the editing GUI. Storing a layout slot
bridges the collapsed set into the served hide state (`0x0030`) in
TCS-state, and recalling a layout applies the served hide state in the
requesting GUI only.
In TotalMix Remote the main column is display-only: that dialog never
writes the main hide state.

The eight controller columns hide the channel from one controller slot.
Slot n reads bit n of the channel's visibility mask. The slot bits
interleave the domains: even bits 0, 2, 4, 6 are MIDI Controller 1..4
and odd bits 1, 3, 5, 7 are OSC Controller 1..4. Bits 8 and 9 carry no
column and stay set.
The reference leaf is `0x31`: a 10-bit mask per channel, default all bits
set. It is never served on the Remote wire. A TotalMix Remote keeps its
own local copy for its local controllers and ignores incoming records for
it.

In TotalControl the mask document is TCS-state, one value per
channel in the served unit's host document. A dialog edit in a
linked GUI publishes the whole document to TCS over the settings
plane, and every linked GUI adopts the published document. TCS
marks the document published on the first publish only. A linked
GUI whose local masks are non-empty seeds TCS exactly once, when
TCS has never published; an empty local document publishes nothing
and never blocks a later seed. A standalone GUI keeps its mask
document in its GUI config and publishes nowhere. The document is
never served as a Remote record: an inbound Remote set of leaf
`0x31` is consumed and dropped.

Masks are stored per channel. A linked pair is edited on its even
representative, and the edit mirrors the mask to the odd sibling,
so a later split keeps the pair's shared mask on both channels.
While the pair is linked the odd sibling reads the representative's
entry. A split pair's channels carry independent masks.

Storage in TotalControl:

| Mask part | Store |
|---|---|
| Main hide state | the editing GUI's workspace view (collapsed presentation); bridged into TCS-state at layout store |
| Controller slot bits (MIDI 1..4, OSC 1..4) | TCS-state per unit when the GUI is linked to TCS; the standalone GUI's GUI config otherwise |

A layout slot holds, per channel, one hide value. A store copies
the current hide values. A recall copies them back in the GUI that
asked. A snapshot does not carry the mask: a recall preserves the
published mask document.

One shared strip filter builds every controller's channel list.
A linked pair is one strip unless stereo-to-mono mapping is on.
A main-hidden channel is in no controller's list: the GUI passes
its collapsed presentation as the main-hidden predicate, and TCS
passes the served hide state. A slot-bound instance then applies
its slot bit: MIDI slot k reads bit 2(k−1) and OSC slot k reads
bit 2(k−1)+1. Navigation, banks and windows count visible
channels only. Feedback uses the same list: a hidden channel
receives no feedback. Instances are bound to slot pages (§2.1):
TCS runs the device-domain pages, and the GUI on each host runs
that host's host-domain pages. The TCS OSC service is not
slot-bound: it runs one listener, so it applies the main hide
state only and keeps wire numbering over the full channel set,
leaving a numbering gap at each hidden channel.

The Colour control assigns the colour of the channel strip.
The choices are `white (default)`, `grey`, `orange`, `red`, `blue`,
`green`, `yellow` and `pink`.
A strip with an assigned colour renders in that colour end to end:
the card takes the colour as its background tint. The channel name
never takes the assigned colour.
`white (default)` renders the strip in the default appearance.
The assigned colour is presentation state of the GUI that paints the
strip. It is stored per channel and family in that GUI's workspace
view. It is not a served mixer property and it is not part of a layout
preset or a snapshot.

The brown name field of a channel under Mackie control is a separate,
dynamic marking. The GUI paints the name field of every channel in the
active surface window in the remote tint while the surface controls it.
The marking is computed from the window membership. It is not stored
and not the assigned colour.
A window a GUI runs counts from that GUI's own instance state. A
window TCS runs (a device-domain surface instance) counts through the
membership TCS serves on the status plane (§8 of the client
specification): TCS publishes the current window of every running
surface instance that is online with an output port open, and the GUI
adopts the union wholesale. The served membership is runtime state:
TCS persists none of it, and a surface that stops or goes offline
leaves the union on the next status. TCS surfaces have no window
focus, so a TCS-run window always counts as foreground; a GUI-run
window counts only while its instance is active (§9).
The assigned colour takes no part in the name field. A channel with
an assigned colour shows the remote tint in the surface window like
every other channel there.

In TotalControl the dialog opens from the Options menu as `Channel Layout`,
below `Remote`. It is one dialog with the three family tabs. The
controller columns of a slot with no enabled instance are shown but
inert.
Edits apply at once and persist per the table above.
OK closes the dialog. Cancel closes it and restores the main hide state,
the slot bits and the assigned colours to their state at open time.

## 10. Persistence

| Data | Where | Why |
|---|---|---|
| Device-domain ports: enable, per-device in/out and protocol, option values, assignments | TCS settings, `$XDG_CONFIG_HOME/totalcontrol/tcs-settings.json` | the device domain runs in TCS (§2.1) |
| Host USB MIDI and ARC USB on the TCS host: enable, per-device in/out and protocol, option values, assignments | that GUI's GUI config | the GUI on that host runs its host domain (§2.1) |
| GUI-owned USB MIDI and ARC USB (a remote or standalone GUI's own host): enable, per-device in/out and protocol, option values, assignments | that GUI's GUI config | that GUI owns its own host's controllers (§2.1) |
| OSC listeners: enable, dialect, ports, feedback destination | TCS settings | OSC is a TCS network service (§2.1) |
| Standalone-MIDI gate | the unit | device word `0x3d43` (UCX, Fireface 802); read back at open and from live mirror words; a scene apply keeps the device value (§2.1) |
| Visibility mask, controller slot bits | TCS-state per unit (host document); a standalone GUI's GUI config | one mask document per unit, published by the editing GUI and adopted by every linked GUI (§9.1) |
| Assigned strip colour, per channel and family | that GUI's workspace view | presentation state (§9.1) |
| Debug log | memory only | a diagnostic |

TCS settings key each device by its card's counting key, the option
values by protocol `id` and option `key`, and the assignments by protocol
`id` and control `id`. The unit's own ports use the stable key `device:<i>`,
so the enable state survives a unit switch; a separate USB card uses
`<card_id>:<i>`.
`device:<i>` counts the unit card's ports only, in rawmidi order.
It never counts a USB card. `<card_id>:<i>` counts that card's ports only.
Each `<i>` is the port's ordinal among that card's ports.
A gap in rawmidi numbering does not change any port's ordinal.
The TCS settings `midi` document carries the device-domain projection
of the one controller document: device-domain pages, their per-slot
option values and assignments, and the legacy device choices keyed by
a device-domain key.
Each GUI config carries that host's host-domain projection: the
host-domain pages, their per-slot values and assignments, and the
legacy choices keyed by a host key.
The GUI presents the union of the two projections.
An edit to a page goes to its owner's store (§2.1).
A page with no input key belongs to neither domain yet and rides in
the host projection as a GUI-side preset.

| Field | Shape |
|---|---|
| `enabled` | boolean |
| `show_log` | boolean |
| `devices` | `{ card_id, midi } → { in: bool, out: bool, protocol: id }` |
| `values` | `{ protocol id } → { option key } → boolean or choice string` |
| `assignments` | `{ protocol id } → { control id } → { action, argument }` |

An option whose `key` leaves a file keeps its stored value until the file
returns. A device that is absent keeps its stored protocol and values. The
legacy `mackie` block is read once and folded into the Mackie device entries
and option values; it is omitted when the file is rewritten.

## 11. Shipped definitions

| File | `id` | `shape` | `match` |
|---|---|---|---|
| `Mackie_MIDI.json` | `mackie_control` | `surface` | `Fireface UC`, `Fireface UCX`, `Babyface` |
| `RME_ARC_USB_MIDI.json` | `rme_arc_usb` | `remote` | `ARC` |

Both files carry a `version`. A shipped file is replaced only by a user file
of the same name. The ARC definition's live-unit verification is open in its
protocol document.

## 12. Adding a controller

1. Capture the device's messages into a protocol document under
   `docs/spec/midi-controllers/`.
2. Write the definition file with the controls, the feedback, the options and
   the `match` list.
3. Add it to `data/midi-controllers/` and to the packaging.
4. Add the document to the `docs/spec/README.md` index.
5. Test with the synthetic byte streams of the document.

No engine change is needed unless the controller needs a new encoding, a new
action, a new state or a new behaviour.

## 13. Open items

| Status | Item |
|---|---|
| open | Whether the TUI gets the controller engine |
| open | The layout text syntax, deferred from schema 1 |
| open | Extender linking: several surface instances forming one fader block |
| open | Validation of the `sysex` control kind against a live SysEx controller |
| open | The record set of a visibility-mask dialog edit on the Remote wire (§9.1). Deciding capture: toggle one controller column for one channel in TotalMix Remote against a host and record the wire set |
| implemented, verification open | DIN bridge forwarding while a controller runs (§2.1): the driver fans DIN input out to every open input substream and merges every triggered output substream (MIDI-SPEC §4). Deciding test: with hardware attached, a DIN keyboard and Mackie surface on one port, a host reader and writer beside the running instance |
| implemented, verification open | Rawmidi port coexistence (§2.1): several clients open substreams of one unit port side by side (MIDI-SPEC §4), so no exclusive capture stands between the engine, the bridge and a DAW. Deciding test: a second-opener open against a DAW-held unit port |
| implemented, verification open | Standalone-MIDI gate forwarding (§2.1): the gate word law for products 6 and 10 is verified in the reference binary (one write site and one read-back site for `0x3d43`, device-owned, default on; §2.1). The echo law — DIN forwards to the host with the gate on and off — is the assumed behaviour; verify on hardware. Deciding test: hardware attached, gate on, a Mackie surface on DIN, a host reader on the unit rawmidi port: the Mackie stream is present on the host port, and a fader move from the surface moves the mixer once (firmware only, no host controller on that port). The UCX II family has no gate in the reference (`0x307c` is refuted there; a device-side word, if any, needs a unit-menu capture, FIREFFACE-UCX-II-PROTOCOL-SPEC.md §10) |

## 14. Code map

| Concern | Source |
|---|---|
| Definition types, validation, decode table | `ui/totalcontrol/totalcontrol-core/src/controllers/map.rs` |
| Argument expressions | `ui/totalcontrol/totalcontrol-core/src/controllers/expr.rs` |
| Loader, search order, embedded fallback | `ui/totalcontrol/totalcontrol-core/src/controllers/load.rs` |
| Device discovery and preselection | `ui/totalcontrol/totalcontrol-core/src/controllers/discover.rs` |
| Decode, dispatch, feedback, handshake | `ui/totalcontrol/totalcontrol-core/src/controllers/engine.rs` |
| Parity tests against the Mackie codec | `ui/totalcontrol/totalcontrol-core/src/controllers/parity.rs` |
| Mackie codec primitives and parity oracle | `ui/totalcontrol/totalcontrol-core/src/controllers/mackie.rs` |
| Shared surface message and group-link kind | `ui/totalcontrol/totalcontrol-core/src/controllers/message.rs` |
| Shared controller strip filter (pair, main-hide, slot bit) | `ui/totalcontrol/totalcontrol-core/src/controllers/strip_filter.rs` |
| RME OSC translator | `ui/totalcontrol/totalcontrol-core/src/controllers/osc_rme.rs` |
| Controller configuration types | `ui/totalcontrol/totalcontrol-core/src/controllers/settings.rs` |
| Rawmidi worker | `ui/totalcontrol/totalcontrol-gui/src/midi.rs` |
| Instances, settings dialog, dispatch wiring | `ui/totalcontrol/totalcontrol-gui/src/app.rs` |
| Settings persistence and migration | `ui/totalcontrol/totalcontrol-gui/src/host_settings.rs` |
| Shipped definitions | `data/midi-controllers/*.json` |