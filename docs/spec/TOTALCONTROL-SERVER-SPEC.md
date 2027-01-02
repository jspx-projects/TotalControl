# TotalControl design

TotalControl is the `totalcontrol` process together with its tray surface. It is
a service that owns at most one Fireface unit, that unit's TCS-state, the TotalControl
settings and the Remote listeners. This document owns the TotalControl lifecycle, the
unit ownership transition, the startup mismatch and the identity TotalControl
advertises to Remote clients.

The Remote wire format is defined in
[`TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](TOTALMIX-REMOTE-PROTOCOL-SPEC.md). The
TCS-state format is defined in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) and
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md). The tray surface
is defined in [`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md).

## 1. Terms

| Term | Meaning |
|---|---|
| TotalControl | The server product: the `totalcontrol` process and its tray surface. The abbreviation TCS survives only in compatibility identifiers (TCS-state, TCS settings, file names). |
| Tray app | The `TotalControl-tray` process: the StatusNotifierItem surface the user sees and clicks. It is an interactive applet, not a daemon. |
| Tray socket | `$XDG_RUNTIME_DIR/totalcontrol-server.sock`, the tray's single-instance socket. Its presence is the tray requirement the server checks. |
| Unit | A Fireface present in the operating system, identified by model and serial. |
| Identity | The model and serial pair of one unit. |
| Unit key | The file-safe model and serial pair that names one unit's TCS-state. |
| Served unit | The unit TotalControl holds and advertises. |
| Candidate | A unit TotalControl may open. |
| Held | TotalControl has an open device handle and a loaded TCS-state for a unit. |
| Present | The unit's card directory exists, its serial matches the held identity, and the held device handle still names the current device node. |
| Advertise | Answer `?t=deviceList` and `?t=all` for the served unit. |
| Session | One Remote client registration on UDP or TCP. |
| Epoch | The generation number that closes every Remote session after a unit change. |
| TCS-state | The per-unit mixer state and host stores TotalControl saves and restores. |
| TCS settings | The global and per-unit operational settings TotalControl owns, including the startup policy. |
| Mismatch | The startup comparison found a difference between the unit's captured state and TCS-state, and TotalControl is waiting for a choice. |
| Last error | The reason the most recent open, switch or release did not reach its postcondition. |

## 2. Ownership

One supervisor owns every TotalControl state transition. The supervisor is the only
writer of the held backend, the served name, the served id, the present flag,
the pending mismatch and the epoch. HTTP, UDP, the tray and the settings
socket read the published state or submit a command to the supervisor. No
listener performs a unit transition.

The supervisor establishes these preconditions from ground truth:

1. The candidate is present and its serial matches the identity TotalControl opens.
2. TCS-state loads and validates, or the default TCS-state is built, before any device write.
3. The unit's pre-connect state is captured before any device write.
4. The full-mixer write, or the chosen device adoption, completes before TotalControl advertises the unit.

A held unit is present only while its card identity matches and its open
handle still names the current device node. A card that was reset or
re-enumerated at the same index is a new device node, so TotalControl releases the old
handle instead of advertising it.

The supervisor confirms the postcondition after every transition. It never
assumes that an open, a switch or a release took effect.

TotalControl works with no GUI process attached. The tray is a TotalControl surface, not a
separate GUI client.

The server semantic profile is a derivation from the core profile entry of
the served unit.
The derivation laws are stated in
[`TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](TOTALCONTROL-DEVICE-PROFILE-SPEC.md) §2.
The server holds no second profile table.
The server driver row key is the profile id.
A profile without decoded driver rows fails loudly in projection.
Serving such a unit from TCS waits on its driver row decode.

The tray starts the server lifecycle. Starting the tray starts one TotalControl process
with `--model auto` once; TotalControl then selects the unit and waits in `Waiting` when
no unit is present. A normally started TotalControl process refuses to run without the
tray: it requires the tray's single-instance socket to answer, and fails with that
instruction otherwise. While running it watches that socket and shuts down when the
tray stops answering. No tray means no server. `--no-tray` (or `TOTALCONTROL_NO_TRAY`)
opts out for headless serving. A unit selection starts a stopped server. The tray never restarts an
exited server on its own: a killed or crashed TotalControl stays stopped until the user
acts. Quit sends the stop request, waits for TotalControl to release the unit and close
its listeners, then exits.

The server process owns the same-host GUI for the server's lifetime on this host. On
every new device adoption, TotalControl launches `TotalControl-GUI` as its child with
the local link endpoint (a switch or a replug is a new adoption). While a startup
mismatch question pends it launches the GUI as well, because the GUI presents that
dialog. While no unit is served and no question pends it launches nothing automatically.
The GUI process runs while the server runs: closing its window hides the window, and
the supervisor relaunches its own child with backoff after the child ends or a launch
fails. Launch failures and crashes are reported in a `gui_error` field beside
`sync_error` in the settings answers, for the tray popup to present. The persisted
Show GUI preference (§STATE-SPEC 7.3) governs the window only: off launches the child
minimized, and a pending mismatch always shows the window. The GUI exits when the
server process exits, however it dies. A manually started GUI is a pure client on any
host: it neither starts nor stops the server, and it survives server restarts.
`--no-gui` (or `TOTALCONTROL_NO_GUI`) suppresses the same-host launch for headless
serving.

## 3. States

| State | Held unit | Advertise | Settings answer | Tray state |
|---|---|---|---|---|
| `Waiting` | none | no | `ok:false`, no device | `NoDevice` |
| `Opening` | candidate being opened | no | `ok:false`, no device | `Starting` or `NoDevice` |
| `Mismatch` | held, compared, not confirmed | no | `ok:false` with the pending mismatch | `Mismatch` |
| `Serving` | held and present | yes, exactly that unit | `ok:true` with the unit | `Running` |
| `Switching` | old held, new being opened | no | `ok:false`, no device | `Starting` |
| `Stopping` | released or being released | no | closing | — (Quit exits the tray) |

TotalControl remains alive in `Waiting`, `Opening` and `Mismatch`. A missing unit never
terminates TotalControl. TotalControl exits only on an explicit stop request, an invalid command
line, or a fatal listener setup failure.

`Last error` is carried by `Waiting`, `Opening`, `Mismatch`, `Serving` and
`Switching`. It is not a separate state.

## 4. Transitions

| From | Event | Precondition | Action | To |
|---|---|---|---|---|
| process start | listeners ready | HTTP and UDP are bound; the settings socket is claimed | enter `Waiting`; start the supervisor | `Waiting` |
| process start | candidate present | the candidate policy selects one present unit | open; load or build TCS-state; capture the read-back; compare | `Serving`, `Mismatch` or `Waiting { last error }` |
| `Waiting` | candidate appears | the candidate policy selects one present unit | open; load or build TCS-state; capture the read-back; compare | `Serving`, `Mismatch` or `Waiting { last error }` |
| `Waiting` | switch request | the requested unit is present and compatible | open; load or build TCS-state; capture the read-back; compare | `Serving`, `Mismatch` or `Waiting { last error }` |
| `Opening` | comparison agrees | the chosen state is confirmed | write the unreadable groups; advertise | `Serving` |
| `Opening` | comparison differs | the pending mismatch is published | stop; wait for a choice | `Mismatch` |
| `Mismatch` | use TotalControl | a choice is received | write TCS-state; confirm; save | `Serving` |
| `Mismatch` | use device | a choice is received | adopt the device groups into TCS-state; confirm; save | `Serving` |
| `Mismatch` | unit absent | two consecutive presence checks fail | run the release transition | `Waiting` |
| `Serving` | unit absent | two consecutive presence checks fail | save TCS-state; run the release transition | `Waiting` |
| `Serving` | switch request | the old unit is present; the new unit is present or is the mock unit | stop advertising; close sessions; open the new unit | `Switching` |
| `Switching` | new unit ready | the new unit is present; the load, comparison and write are confirmed | swap the backend, name and id; advertise the new unit | `Serving` |
| `Switching` | open failed | the old unit is present | keep the old backend and resume advertising it | `Serving { last error }` |
| `Switching` | old unit absent | the old unit is absent | continue the incoming open; the new unit becomes the served unit on success | `Serving` or `Waiting { last error }` |
| `Switching` | new unit absent | the new unit is absent before the swap | keep the old unit if it is present | `Serving { last error }` |
| `Waiting`, `Opening`, `Mismatch`, `Serving`, `Switching` | stop request | the stop flag or a signal is received | enter `Stopping`; close sessions; save a held unit; exit | process exit |

A failed open returns to `Waiting`. A failed switch returns to `Serving` when
the old unit is present. An ownership transition advertises no unit until the
new unit reaches its serving postcondition.

## 5. Candidate selection

In `Waiting`, TotalControl selects one candidate in this order:

1. The last served identity, when that unit is present.
2. The unit named on the command line, when it is present.
3. The unit selected in the tray config, when that unit is present.
4. The only compatible unit present.

TotalControl waits when no candidate matches. The mock unit is never autoselected.
A mock unit is served only after an explicit switch request selects it.
A served mock unit stays served until an explicit switch selects a present unit.
Mock state is discarded on every switch away from the mock unit.
Mock state is never persisted to a state file. A unit that fails to open or fails state validation is not
retried in a tight loop. TotalControl records `last error` and retries after a presence
change, after a user switch, or after a retry interval.

A user switch request is attempted immediately, even while `Waiting`.

## 6. Advertising and listeners

TotalControl advertises only in `Serving`.

| Request | `Serving` | `Waiting`, `Opening`, `Mismatch`, `Switching`, `Stopping` |
|---|---|---|
| `?t=deviceList` | the served unit followed by the device-list value | `HTTP 503`, empty body |
| `?t=all` for the served name | the full state | `HTTP 503`, empty body |
| `?t=all` for any other name | `HTTP 404`, empty body | `HTTP 404`, empty body |
| UDP session | open while present | no session |
| settings `get` | `ok:true` with the unit | `ok:false`, no device; a pending mismatch is carried in `Mismatch` |

TotalControl sets a new device-list value and a new epoch whenever the served identity
changes. A client that polls `?t=deviceList` sees the new value, fetches the
state and registers again. A client that receives `0x11` returns to the fetch
state before it registers on the new identity.

While no unit is served, the Remote client shows `(offline)`. TotalControl accepts the
next device-list request after it enters `Serving` again.

The settings socket is `$XDG_RUNTIME_DIR/totalcontrol/settings.sock`. A mock
server, started explicitly with `--core mock`, owns
`settings-mock.sock` instead and marks every answer with
`"simulated": true`, so a mock never answers for the hardware server.

## 7. Release transition

Every path that leaves `Serving` or `Mismatch` runs the same release
transition:

1. Stop advertising the served identity.
2. Close every Remote session with `0x11`.
3. Save the served unit's TCS-state to its per-unit file.
4. Drop the device handle.
5. Clear the served identity, the pending mismatch and bump the epoch.

The unit-loss path, the switch path, the stop path and a failed adoption all
use this transition. A path that swaps only the name or the backend leaves
stale state and is a defect.

## 8. Persistence

TotalControl loads the candidate's TCS-state before it writes the unit. It validates
the state against the candidate's profile and rejects the whole state before
any write on a mismatch. If no TCS-state exists, or the state is invalid, TotalControl
builds the default TCS-state and continues. A load failure of an existing
document aborts the open: the default state is not written to the unit and
the saved file is not replaced.

TotalControl saves a unit's TCS-state on the release transition, at the 60-second
autosave while dirty, after an accepted mismatch choice, and on clean
shutdown. It never writes a placeholder document over a unit's file. While
`Waiting`, no TCS-state file is written. The startup save is skipped while a
startup device write is unconfirmed (the full-mixer write not acknowledged,
or queued writes not drained); the difference stays visible as `sync_error`.

The outgoing unit's file is written before its device handle is released. A
switch writes the outgoing file and loads the incoming file under its own
unit key.

`SIGKILL` cannot run a save. The last successful save is the recovery point.

## 9. Error reporting

A failed open or switch records `last error` and leaves TotalControl alive.

A failed switch while the old unit is present leaves the old unit served and
advertised. The tray shows the failure until TotalControl serves the requested unit.

A failed open from `Waiting` leaves TotalControl in `Waiting`. The settings socket
returns the failure, and the tray shows `NoDevice` with the failure reason.

TotalControl never reports `Connected <unit>` for a unit that is not present. The tray
reads the served model and serial from the settings socket and matches them
against the present units before it shows `Connected`.

A failed TCS-state save is reported to the tray and retried. The state stays
dirty until a write succeeds.

## 10. Startup, mismatch and shutdown

At startup TotalControl prepares the HTTP listener, the UDP socket and the settings
socket before it opens the first candidate. It opens a candidate when one is
selected. A bind failure is fatal. A missing unit is not fatal: TotalControl enters
`Waiting` and applies the candidate policy. An invalid command line is fatal.

The settings listener is claimed before the first candidate is opened. Every
settings request runs on its own thread, so the pending question stays
answerable while the open transition is blocked on it.

The startup comparison captures the unit's pre-connect state before any
device write. It compares that state with TCS-state. On a difference it
publishes the pending mismatch and does not advertise the unit. A first run
or an invalid TCS-state builds the default TCS-state and runs the same
comparison; TotalControl does not write the default before a choice is received.

On a word-dump class the comparison is decoded from the unit's requested
state dump. The channel
and FX group is offered first. The hardware-input mixer-send group is offered
second, after the channel choice establishes the link, trim and No-Trim
predicates. Both groups compare against the typed state and are persisted.
The mixer-send comparison decodes each record to float dB and pan.
A level difference above `0.07 dB` or a pan difference above `0.007`
is a difference. A value at or below `−65 dB` is off and is no
difference. The
mixer group reads the normal and split input-mix record shapes and adopts both
side levels at a split destination. The choice is stored per unit in TotalControl
settings.

Loading TCS-state clamps every mixer send level into its leaf range before
the startup comparison reads TCS-state. The range runs from the off level,
−300 dB, to +6.02 dB. A linked source pair at a split destination carries
the pair-sum offset, so its mixer send levels range to +12.04 dB. Every
mixer send pan clamps into [−1, 1] at the same boundary. The comparison,
the chosen write and the served state therefore carry only in-range
TCS-state values. A saved level outside the range reaches the unit and the
next TCS-state file only in its clamped form.

The monitor assignments, the Speaker B switch, Dim and the output-mute
enable are host-owned runtime state.
They are not startup differences.
The live Speaker B switch is seeded from the unit at capture.
A `0x3d00` capture word seeds the Main assignment pair.
The word carries no Speaker B state.
The live Dim switch and Dim level are seeded from the unit at capture.
The chosen document's monitor state is written by the load.
The load writes the active-pair word with the chosen active monitor pair.
The output-mute enable is a persisted field.
It is seeded from the unit at capture.
The load writes the seeded value back.
The Mono flag keeps its document value under both answers.
The live Mono switch is seeded from the unit at capture.
The input and output pair links take the unit value silently under both
answers.
The reverb and echo blocks take the unit value silently under both
answers.
Retained channel parameters compare like enabled ones.

One startup policy covers both groups.
The policy is `ask` or the host answer.
The host answer writes TCS-state without asking.
Adopting the unit state is a dialog answer only.
It is never a stored policy.
The first undo after startup restores the pre-choice document.
The seeded pre-choice document carries the seed-only adoptions.
Undoing the choice keeps those adoptions.
Each dialog group's answer is its own undo step.
The first undo reverts the mixer answer.
The next undo reverts the channel answer.
Undo and redo replay the full mixer to the device.
A failed chosen load restores the pre-choice document before the error
propagates.

A device-settings class has no state dump and no mixer readback. Its
startup comparison covers the device-settings group only: the input
switches and reference levels, read strictly from the unit before any
write. A failed or short read aborts the open. The unit's startup policy
answers the group without publishing a question. Front-panel gain and
output-level moves queued while TotalControl was closed are adopted into
the loaded state. The options fields (clock, optical, S/PDIF, word clock)
are device-owned: they are read at open and written back, never compared
and never persisted. After the chosen state is applied, the group is
re-read and compared; a remaining difference is reported as `sync_error`,
and a failed re-read counts as an unconfirmed write.

A class with no startup transfer has no state dump, no mixer readback
and no readable device settings. Its startup is a direct load: the loaded
TCS-state (saved, seed or default) is realised by a full-mixer write,
with no startup comparison and no mismatch question. A load failure
aborts the open and leaves the state file untouched. For the
Babyface-classic, the clock-source section is re-applied after the load;
it is the only device setting the classic accepts back.

After the chosen state is applied, TotalControl requests a fresh dump and compares it
again. A remaining difference is reported as `sync_error` in the settings
answer and on the tray status card. TotalControl serves the unit and keeps the difference visible
rather than claiming a silent sync.

A confirmation dump that is incomplete, or that cannot be captured, leaves
the chosen write unconfirmed.
It is reported as `sync_error`.
The startup save is skipped while it is unconfirmed.

A full-mixer write that is not acknowledged is reported as a write failure,
not as a state difference. Capture completion is decided by the class
completion words and by drained-batch stability — two consecutive drained
batches with no new distinct address — never by elapsed time. Elapsed time
only bounds the wait: at 150% of the class receive window the capture
ends incomplete, with no retry. A transport
error ends a capture. A capture whose words do not satisfy the class
completion words is not compared and does not seed the model; the
comparison runs only on a complete dump. With an incomplete dump and no
TCS-state (first run or an invalid file), the open aborts instead of
writing the default state; the retry captures again.

A typed store owns its field. A legacy opaque record for a field that a typed
store owns is not replayed; it cannot override the saved link, cell, monitor
or block-5 value.

A monitor output pair is linked. A saved split of a monitor pair is adopted as
the linked pair rather than refused during the startup load.

### 10.1 Pending-question transport

The settings socket carries the question on `get` and accepts the answer:

```text
{"op":"get"}                       -> {"ok":false,"mismatch":{...}}
{"op":"mismatch","choice":"..."}   -> {"ok":true}
```

`choice` is `totalcontrol`, `device` or `always`. The pending object names the
unit and lists the decoded differences in groups:

```json
{"model":"Fireface UCX","serial":"...","unit":"...",
 "groups":[{"id":"channel_fx","label":"Channel and FX settings","items":["..."]}],
 "error":null,"applying":false}
```

`applying` is true after an answer is accepted and before the chosen state is
served; the presenting GUI disables its choices while it is set. An answer is refused
when no question is pending or while `applying` is true. An answer applies
only to the question generation it was read from; a superseded answer is
refused. The `always` policy is stored by the applying transition after the
answer is accepted, never by the answering request. The tray reads the
question for status. It does not answer.

On the link, a connecting client receives the TCS-state snapshot even
while a question pends.
Deltas are withheld until the answer.
A fresh snapshot follows the answer.

A stop request enters `Stopping`. TotalControl stops accepting new requests, runs the
release transition for a held unit, closes the listeners and exits.

A pending mismatch wait observes the stop request.
The wait clears the pending question and fails the open.

## 11. Concurrency

The supervisor serializes every ownership transition. A state request takes
its snapshot under the same lock that publishes the served identity, so a
client cannot receive the new backend under the old name. The state saver
checks that a unit is held before it snapshots the backend, so a placeholder
cannot replace a saved document.

The settings socket answers a pending-mismatch request while an open is
blocked on the mismatch choice. A switch or open must not block the request
that reads the pending mismatch or submits its answer.

The UDP loop observes the epoch and closes sessions before it applies a
datagram that raced with a transition. The apply worker discards a set that
belongs to an older epoch.

## 12. Implementation status

| Item | Status |
|---|---|
| Product vocabulary and visible names use TotalControl; the TCS abbreviation survives only in compatibility identifiers (TCS-state, TCS settings, file names) | implemented |
| Settings listener before the first open; one thread per request | implemented |
| `Mismatch` state and pending-question transport | implemented |
| Pre-connect capture before any write | implemented |
| Default TCS-state on first run and invalid-state recovery | implemented |
| Per-unit TCS-state path and legacy migration | implemented |
| Per-unit startup policy in TCS settings | implemented |
| Channel and FX startup group | implemented |
| Hardware-input mixer-send startup group | implemented: normal and split record shapes; both split sides adopted |
| Device-settings startup group (device-settings classes) | implemented: switches and references compared; drained front-panel gains adopted; options fields device-owned |
| No-transfer serving (Babyface-classic today) | implemented: direct load, no comparison; clock-source section re-applied (experimental until hardware proof of the server path) |
| One-owner stores: TCS settings, tray config (`keep_in_tray`) and GUI config (`.tcgui`); `host-settings.json` is not read | implemented (STATE-SPEC §9, §11) |
| Save TCS-state on the 60-second interval, release, switch and clean shutdown | implemented |
