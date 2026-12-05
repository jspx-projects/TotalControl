# TotalControl Server design

TD is the `totalcontrol-server` process. It is a service that owns at most one
Fireface unit, that unit's live state and the Remote listeners. This document
owns the TD lifecycle, the unit ownership transition and the identity TD
advertises to Remote clients.

The Remote wire format is defined in
[`TOTALMIX-REMOTE-PROTOCOL-SPEC.md`](TOTALMIX-REMOTE-PROTOCOL-SPEC.md). The
live-state format is defined in
[`TOTALCONTROL-MIXER-STATE-SPEC.md`](TOTALCONTROL-MIXER-STATE-SPEC.md) and
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md). The tray surface
is defined in [`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md).

## 1. Terms

| Term | Meaning |
|---|---|
| TD | The `totalcontrol-server` process. |
| Unit | A Fireface present in the operating system, identified by model and serial. |
| Identity | The model and serial pair of one unit. |
| Served unit | The unit TD holds and advertises. |
| Candidate | A unit TD may open. |
| Held | TD has an open device handle and a loaded live state for a unit. |
| Present | The unit's card directory exists, its serial matches the held identity, and the held device handle still names the current device node. |
| Advertise | Answer `?t=deviceList` and `?t=all` for the served unit. |
| Session | One Remote client registration on UDP or TCP. |
| Epoch | The generation number that closes every Remote session after a unit change. |
| Live state | The per-unit mixer state TD saves and restores. |
| Last error | The reason the most recent open, switch or release did not reach its postcondition. |

## 2. Ownership

One supervisor owns every TD state transition. The supervisor is the only
writer of the held backend, the served name, the served id, the present flag
and the epoch. HTTP, UDP and the settings socket read the published state or
submit a command to the supervisor. No listener performs a unit transition.

The supervisor establishes three preconditions from ground truth:

1. The candidate is present and its serial matches the identity TD opens.
2. The live state loads and validates before any device write.
3. The full-mixer write completes before TD advertises the unit.

A held unit is present only while its card identity matches and its open handle
still names the current device node. A card that was reset or re-enumerated at
the same index is a new device node, so TD releases the old handle instead of
advertising it.

The supervisor confirms the postcondition after every transition. It never
assumes that an open, a switch or a release took effect.

## 3. States

| State | Held unit | Advertise | Settings answer | Tray state |
|---|---|---|---|---|
| `Waiting` | none | no | `ok:false`, no device | `NoDevice` |
| `Opening` | candidate being opened | no | `ok:false`, no device | `Starting` or `NoDevice` |
| `Serving` | held and present | yes, exactly that unit | `ok:true` with the unit | `Running` |
| `Switching` | old held, new being opened | no | `ok:false`, no device | `Starting` |
| `Stopping` | released or being released | no | closing | `Stopping` |

TD remains alive in `Waiting` and `Opening`. A missing unit never terminates
TD. TD exits only on an explicit stop request, an invalid command line, or a
fatal listener setup failure.

`Last error` is carried by `Waiting`, `Opening`, `Serving` and `Switching`. It
is not a separate state.

## 4. Transitions

| From | Event | Precondition | Action | To |
|---|---|---|---|---|
| process start | listeners ready | HTTP and UDP are bound; the settings socket is claimed | enter `Waiting`; start the supervisor | `Waiting` |
| process start | candidate present | the candidate policy selects one present unit | open, load, validate and write the full mixer | `Serving` or `Waiting { last error }` |
| `Waiting` | candidate appears | the candidate policy selects one present unit | open, load, validate and write the full mixer | `Serving` or `Waiting { last error }` |
| `Waiting` | switch request | the requested unit is present and compatible | open, load, validate and write the full mixer | `Serving` or `Waiting { last error }` |
| `Serving` | unit absent | two consecutive presence checks fail | run the release transition | `Waiting` |
| `Serving` | switch request | the old unit is present; the new unit is present | stop advertising; close sessions; open the new unit | `Switching` |
| `Switching` | new unit ready | the new unit is present; the load and write are confirmed | swap the backend, name and id; advertise the new unit | `Serving` |
| `Switching` | open failed | the old unit is present | keep the old backend and resume advertising it | `Serving { last error }` |
| `Switching` | old unit absent | the old unit is absent | continue the incoming open; the new unit becomes the served unit on success | `Serving` or `Waiting { last error }` |
| `Switching` | new unit absent | the new unit is absent before the swap | keep the old unit if it is present | `Serving { last error }` |
| `Waiting`, `Opening`, `Serving`, `Switching` | stop request | the stop flag or a signal is received | enter `Stopping`; close sessions; save a held unit; exit | process exit |

A failed open returns to `Waiting`. A failed switch returns to `Serving` when
the old unit is present. An ownership transition advertises no unit until the
new unit reaches its serving postcondition.

## 5. Candidate selection

In `Waiting`, TD selects one candidate in this order:

1. The last served identity, when that unit is present.
2. The unit named on the command line, when it is present.
3. The unit selected in the tray configuration, when that unit is present.
4. The only compatible unit present.

TD waits when no candidate matches. A unit with an incompatible driver is
never opened. A unit that fails to open or fails state validation is not
retried in a tight loop. TD records `last error` and retries after a presence
change, after a user switch, or after a retry interval.

A user switch request is attempted immediately, even while `Waiting`.

## 6. Advertising and listeners

TD advertises only in `Serving`.

| Request | `Serving` | `Waiting`, `Opening`, `Switching`, `Stopping` |
|---|---|---|
| `?t=deviceList` | the served unit followed by the device-list value | `HTTP 503`, empty body |
| `?t=all` for the served name | the full state | `HTTP 503`, empty body |
| `?t=all` for any other name | `HTTP 404`, empty body | `HTTP 404`, empty body |
| UDP session | open while present | no session |
| settings `get` | `ok:true` with the unit | `ok:false`, no device |

TD sets a new device-list value and a new epoch whenever the served identity
changes. A client that polls `?t=deviceList` sees the new value, fetches the
state and registers again. A client that receives `0x11` returns to the fetch
state before it registers on the new identity.

While no unit is served, the Remote client shows `(offline)`. TD accepts the
next device-list request after it enters `Serving` again.

## 7. Release transition

Every path that leaves `Serving` runs the same release transition:

1. Stop advertising the served identity.
2. Close every Remote session with `0x11`.
3. Save the served unit's live state to its per-unit file.
4. Drop the device handle.
5. Clear the served identity and bump the epoch.

The unit-loss path, the switch path, the stop path and a failed adoption all
use this transition. A path that swaps only the name or the backend leaves
stale state and is a defect.

## 8. Persistence

TD loads the candidate's live state before it writes the unit. It validates
the state against the candidate's profile and rejects the whole state before
any write on a mismatch.

TD saves a unit's live state on the release transition and at the autosave
interval while `Serving`. It never writes a placeholder document over a
unit's file. While `Waiting`, no live-state file is written.

The outgoing unit's file is written before its device handle is released. A
switch writes the outgoing file and the incoming file under their own names.

## 9. Error reporting

A failed open or switch records `last error` and leaves TD alive.

A failed switch while the old unit is present leaves the old unit served and
advertised. The tray shows the failure until the daemon serves the requested
unit.

A failed open from `Waiting` leaves TD in `Waiting`. The settings socket
returns the failure, and the tray shows `NoDevice` with the failure reason.

TD never reports `Connected <unit>` for a unit that is not present. The tray
reads the served model and serial from the settings socket and matches them
against the present units before it shows `Connected`.

## 10. Startup and shutdown

At startup TD prepares the HTTP listener, the UDP socket and the settings
socket. It opens a candidate when one is selected. A bind failure is fatal.
A missing unit is not fatal: TD enters `Waiting` and applies the candidate
policy. An invalid command line is fatal.

A stop request enters `Stopping`. TD stops accepting new requests, runs the
release transition for a held unit, closes the listeners and exits.

## 11. Concurrency

The supervisor serializes every ownership transition. A state request takes
its snapshot under the same lock that publishes the served identity, so a
client cannot receive the new backend under the old name. The state saver
checks that a unit is held before it snapshots the backend, so a placeholder
cannot replace a saved document.

The UDP loop observes the epoch and closes sessions before it applies a
datagram that raced with a transition. The apply worker discards a set that
belongs to an older epoch.
