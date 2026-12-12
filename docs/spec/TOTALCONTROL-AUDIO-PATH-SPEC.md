# Audio path and host engine

This specification defines how TotalControl Server (TCS) observes and requests
the host audio path: the device rate, the graph rate, the quantum, the period
and the buffer. It owns the authority model, the per-path behaviour and the
audio-path service.

Visible layout and control presentation are in
[`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md). Persisted host values
are in [`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md). The driver
envelope and transport contract are in [`DRIVER-DESIGN.md`](DRIVER-DESIGN.md).
The user-facing explanation is in
[`../TOTALCONTROL-Manual.md`](../TOTALCONTROL-Manual.md).

## 1. Terms

| Term | Meaning |
|---|---|
| Device rate | The rate the unit is clocking: the open PCM rate while a stream runs, else the device state word. |
| Graph rate | The rate the PipeWire graph is running: the open PCM rate while a stream runs, else the conductor force or the graph default. |
| Server rate | The rate `jackd` is running (`-r`). |
| PCM rate | The rate the ALSA playback PCM runs at, from `hw_params`. It is the running truth behind `Graph rate` and `Actual rate`. |
| Quantum | The PipeWire graph cycle in frames. |
| Period | The ALSA `period_size`, or the JACK `-p` period. |
| Buffer | The ALSA `buffer_size`, or the JACK period count multiplied by the period. |
| Desired rate | The rate the user asks TCS to use as the idle/default rate. |
| Desired quantum or period | The value the user asks TCS to use as the default quantum or period. It is always at or above the stability minimum. |
| PCM owner | The process that holds the PCM, read from `owner_pid`. |
| Source | A playback client. A source may carry a requested rate and a latency request on its node. A request is not an authority. |
| Source rate | The rate a source requests in `node.rate`, as a fraction `1/rate`. |
| Latency request | The graph quantum a source suggests in `node.latency`, as a fraction `frames/rate`. There is no `node.quantum` input to PipeWire's decision. |
| Active source | The source TCS follows under the source-rate lock: the newest running source that reports a source rate. This is a TCS policy. PipeWire's selection rule is different (§5.2). |
| Source-rate lock | The opt-in setting that writes the source rate as the graph default and applies a fallback `clock.force-rate` only while a running PCM stays at another rate. |
| Authority | The entity that determines an actual value. |
| Conductor | A PipeWire client that sets `node.force-rate` or `node.force-quantum`, or locks with `node.lock-rate` or `node.lock-quantum`. |
| Allowed rates | The rate list in `clock.allowed-rates` (configured as `default.clock.allowed-rates`). PipeWire snaps a requested or default rate to this list. |
| Driver node | The PipeWire node that clocks a group of linked nodes. PipeWire decides the rate and the quantum per driver node. |
| Running driver | The driver node is in the running state and processing its group. |
| Idle | No PCM owner and no host stream. |
| External clock | The unit is slaved to an external input; the device rate is the external rate. |
| Period floor | The smallest period the driver accepts at a rate: one USB URB, reported by the driver envelope. |
| Buffer minimum | The smallest buffer the driver accepts at a rate, reported by the driver envelope. |
| Ring | The ALSA buffer: `period × period count`. The Pro Audio policy uses 32 periods. |
| Stability minimum | One graph cycle of 1 ms, rounded up to the driver's accepted step: 48, 96 and 192 frames at 48, 96 and 192 kHz. |
| Pitch-safe minimum | Two stability minima, one graph cycle of slack above the 1 ms corner: 96, 192 and 384 frames at 48, 96 and 192 kHz. |
| Audio-path service | The TCS background service that reads path facts and applies the desired values, the source-rate lock, the quantum raise and the scheduling policy. |
| Engine heading | The path label `AUDIO ENGINE · PIPEWIRE`, `AUDIO ENGINE · JACK` or `AUDIO ENGINE · ALSA`. |

## 2. Ownership model

One device rate and one host quantum or period exist at a time. They have one
authority.

- While a PCM owner holds the card or a conductor conducts the graph, that
  owner sets the actual rate and quantum or period.
- TCS reads the actual values and adopts them.
- TCS writes non-forcing defaults and requests.
- A source's `node.rate` is a request. PipeWire applies a request only at a
  recalculation where §5.2 permits a rate change. While the driver node runs,
  PipeWire keeps the current rate and resamples every source at another rate.
  The number of active streams does not decide this. The driver node's state
  decides this.
- The source-rate lock is a follow: while it is enabled, TCS writes the
  source rate as `clock.rate` (the graph default). If a running PCM stays at
  another rate for 300 ms at a stream boundary (a new source-stream serial
  or a suspended-to-running edge), and no node or global force conducts the
  rate, TCS writes `clock.force-rate` as a fallback.
- TCS releases its fallback force when the source rate changes, the source
  stops, the lock is turned off, or a conductor appears. It never clears a
  global force another client wrote.
- The bounded quantum transfer is the deliberate re-prepare: while TCS owns the
  quantum of a running graph, an explicit user change pins the scheduling
  policy, forces the target `clock.force-quantum`, confirms the running
  period from `hw_params`, and releases the force back to its entry value.
- TCS does not hold a playback stream. The bounded quantum transfer opens a
  short capture, confirms the new period, and closes it.
- A conductor's force or lock wins over a TCS default, over the source-rate
  lock and over the quantum picker. A source's latency request participates in
  the quantum decision under §5.2. The smallest latency request wins there.

The actual values are read from ground truth:

| Value | Source |
|---|---|
| Device rate | Device state word, or `hw_params` of the open PCM |
| Graph rate | PipeWire settings metadata and the graph |
| Graph quantum | PipeWire graph and the PCM period |
| Period and buffer | `hw_params` of the open PCM |
| PCM owner | PCM `owner_pid` |
| Source and source rate | PipeWire node list (`media.class`, `info.state`, `node.rate`) |
| Conductor | PipeWire node list (`node.force-rate`, `node.lock-rate`, `node.force-quantum`, `node.lock-quantum`) |
| Driver limits | `ENVELOPE` ioctl |

A value TCS cannot read is reported as unknown. A request that cannot be
confirmed is reported as not applied.

## 3. Authority matrix

| Path | Rate authority | Quantum or period authority | TCS writes | TCS displays |
|---|---|---|---|---|
| Idle, PipeWire | graph defaults | graph defaults | `clock.rate` / `clock.quantum` | desired and actual, or unknown |
| Idle, no sound server | none | none | `SET_RATE` for the device rate on the internal clock; the desired quantum or period is stored | device rate; desired value; guidance |
| PipeWire, source request, no conductor | the incumbent rate while the driver runs; at a permitted recalculation, the largest source request snapped to the allowed rates, else the graph default snapped likewise | §5.2 quantum decision; a TCS change applies idle (§5.2) | `clock.rate` / `clock.quantum`; a fallback `clock.force-rate` while the source-rate lock is on and a running PCM stays elsewhere | actual rate and quantum; source and source rate |
| PipeWire, conductor | conductor | conductor | defaults only; a conductor force or lock wins | actual, desired, conductor name |
| JACK | `jackd -r` (server rate) | `jackd -p` and `-n` | nothing while running; `SET_RATE` while idle | actual rate, period, buffer; owner |
| Direct ALSA | DAW `hw_params` (PCM rate) | DAW `hw_params` | nothing while running; `SET_RATE` while idle | actual rate, period, buffer; owner |
| External clock | external input | path rules above | no rate write | device rate; graph/DAW mismatch |

A PipeWire graph with no conductor still has a graph authority: the scheduler
decision in §5.2, per driver node. TCS's defaults enter that decision as the
fallback rate and quantum. A source that recreates its stream on a track
change requests the new rate. PipeWire applies that request at the next
permitted recalculation: when the driver node is idle or suspended at a stream
start, or a force release restores the rate. While the driver runs, the
request is resampled and the card stays at the incumbent rate until TCS
applies the fallback force. A conductor's force or lock takes precedence over
the defaults and over the source-rate lock. The fallback force is not held
across a source-rate change, so a source can always request its own next rate.

## 4. Desired values

TCS settings own three installation values:

- the desired rate;
- the desired quantum or period;
- the source-rate lock.

They are preferences, not guarantees. The actual values always win.

- The desired quantum or period defaults to 512 frames when the driver
  accepts it at the active rate, else to the stability minimum.
- An explicit user choice may go down to the stability minimum. The
  warnings in §6 cover values below the pitch-safe minimum.
- An automatic rate adoption raises a stored value below the pitch-safe
  minimum at the new rate to that pitch-safe minimum. Automatic adoption
  is an owner takeover, a graph rate change TCS adopts, and a source-rate
  lock follow. The raised value is persisted. The system, not the user,
  made this choice. The system therefore guarantees the safe buffer.
  The `clock.quantum` default is written only while no stream runs (§8).
- While the source-rate lock is on, the picker floor is the pitch-safe
  minimum at the current rate. The lock makes rate following automatic.
  Automatic following and discretionary low buffers do not combine.
- The desired values persist across a stream release. TCS does not restore an
  older actual rate or quantum after an owner releases.
- The desired rate is used as the idle/default rate. On JACK and direct ALSA
  it is applied through `SET_RATE` only while idle. On PipeWire it is written
  as `clock.rate` only.
- The desired quantum or period is applied as `clock.quantum` on PipeWire. On
  JACK and direct ALSA it is guidance only, because the period belongs to the
  open PCM.
- A desired quantum changed while a stream runs is stored only. It applies
  at the next stream start. Under a conductor or on an external path it
  likewise remains a stored default.
- The source-rate lock is off by default. It is an instruction to follow the
  running source, not a stored rate. It writes the source rate as the graph
  default. It writes a global force only when a running PCM stays at another
  rate and no node or global force conducts. It releases that force on the next
  source-rate change, when the source stops, when the lock is turned off, or
  when a conductor appears.
- The `Buffer` picker offers driver-valid values from the stability
  minimum upward. Values below the pitch-safe minimum are offered; the
  pitch warning covers them while pitch is active.

The exact settings field names and file belong to
[`TOTALCONTROL-STATE-SPEC.md`](TOTALCONTROL-STATE-SPEC.md).

## 5. Paths

### 5.1 Idle

An idle path has no PCM owner and no host stream.

**PipeWire**

- Set `clock.rate` and `clock.quantum` as graph defaults.
- Do not open a stream.
- The suspended device may keep its last rate. The next client opens at the
  graph default or at its own request.
- Display the desired values and the last known actual values. Mark an actual
  value unknown when the device has not reported one.
- An application that reads the device rate before opening may see the last
  actual rate. Document this limitation; do not force the device to change.

**JACK and direct ALSA**

- On the internal clock, `SET_RATE` sets the device rate. Its precondition is
  an idle engine and no PCM owner; its postcondition is the state-word
  readback.
- The desired quantum or period is stored and shown as guidance. There is no
  idle period or quantum write, because no PCM exists to carry it.
- Under an external clock, do not write the rate. Display the device rate.

### 5.2 PipeWire

PipeWire has two rate levels: the graph **default** (`clock.rate`) and the
running **graph rate** (the open PCM rate). The quantum has one level, the
graph cycle (`clock.quantum`). The allowed rates are a third input to the
rate decision. The source-rate lock and the quantum transfer are two explicit
exceptions to the default-only rule.

PipeWire recalculates the rate and the quantum per driver node. A settings
change triggers a recalculation. A property change on an active node triggers
a recalculation. Node and link activation changes trigger a recalculation.
`pw-dump` shows the requests, forces and locks a node carries. `pw-dump` does
not show which decision row applied. TCS therefore reads the actual rate and
quantum from the PCM and the settings metadata. TCS never infers authority
from a request alone.

**Rate decision.** The first matching row applies.

| # | Condition | Result |
|---|---|---|
| 1 | Global `clock.force-rate` is non-zero | The forced rate. PipeWire re-prepares the driver (suspend, then resume). A force clears every lock. |
| 2 | A follower node carries `node.force-rate` | The most recently set follower force wins. PipeWire re-prepares the driver. A node force of `0` means the node's source rate. |
| 3 | A force applied earlier is gone and the driver is runnable | Recompute by rows 5–6. This is the restore path on force release. |
| 4 | Any follower carries `node.lock-rate`, or the driver must resume, or no follower runs, or the driver runs | Keep the current rate. |
| 5 | Otherwise | The largest source rate among the followers. If no follower requests a rate, `clock.rate`. |
| 6 | always | Snap the result to the allowed rates. A listed rate applies exactly. An unlisted rate never becomes the graph rate by request or by default. |

Row 4 is the common case under playback. A source rate request never moves a
running graph. The source is resampled to the incumbent rate. A request
applies only in rows 5–6: at a stream start while the driver is idle or
suspended, or on the restore path. A player that recreates its stream per
track presents its request at such a start. A player that keeps one stream
open presents its request while the driver runs. That request is resampled
until a permitted recalculation or a force.

A global force bypasses the allowed-rates snap. A `settings.check-rate` of
`true` rejects a force outside the allowed rates. The upstream default is
`false`. TCS verifies the forced rate from `hw_params` in every case.

**Quantum decision.** The first matching row applies.

| # | Condition | Result |
|---|---|---|
| 1 | Global `clock.force-quantum` is non-zero | The forced quantum. PipeWire re-prepares the driver. |
| 2 | A follower node carries `node.force-quantum` | The most recently set follower force wins. PipeWire re-prepares the driver. |
| 3 | A force applied earlier is gone and the driver is runnable | Recompute by row 5. |
| 4 | Any follower carries `node.lock-quantum`, or the driver must resume, or no follower runs | Keep the current quantum. |
| 5 | Otherwise | The smallest latency request among the followers, scaled to the current rate. If no follower requests a latency, `clock.quantum`. Clamp to `clock.min-quantum`–`clock.max-quantum` and to the quantum floor/limit. Round down to a power of two when `clock.power-of-two-quantum` is on and no force applies. |

A non-force quantum change applies at the next graph cycle. A force quantum
re-prepares the driver. PipeWire can change the quantum of a running graph.
TCS policy is stricter (§4): a TCS quantum change while a stream runs is
stored only.

**What clients set.** Each row is the property the client puts on its node.

| Client | Rate property | Quantum property |
|---|---|---|
| Native PipeWire stream | As the application sets it | As the application sets it |
| PipeWire ALSA plugin (pipewire-alsa) | `node.rate` = `1/hw_params rate`, updated when the application's `hw_params` change | `node.latency` from the application's period |
| PipeWire PulseAudio server | `node.rate` = `1/negotiated rate` | `node.latency` from the negotiated buffer attributes |
| PipeWire JACK (`jack_set_sample_rate`, `jack_set_buffer_size`) | `node.force-rate`, or the global `clock.force-rate` | `node.lock-quantum` = `true`, plus `node.force-quantum` or the global `clock.force-quantum` |
| `PIPEWIRE_QUANTUM` environment | `node.force-rate` (a conductor) | `node.force-quantum` (a conductor) |
| `PIPEWIRE_RATE` environment | `node.rate` only | — |

**TCS policy on PipeWire.** These bullets are TCS choices inside the
mechanism above. They are not PipeWire rules.

- TCS writes `clock.rate` and `clock.quantum` as defaults. A conductor's
  `node.force-rate`, `node.lock-rate`, `node.force-quantum` or
  `node.lock-quantum` wins.
- TCS keeps the allowed rates equal to the connected device's rate envelope.
  The packaged PipeWire configuration declares the nine Fireface rates. At
  connect, TCS applies the connected envelope and saves the replaced list.
  TCS restores the saved list on clean exit only while the live list is still
  the list TCS wrote. Without this, `clock.rate` and source requests snap to
  the configured list instead of the device list.
- A global `clock.force-rate` overrides every node force and lock. TCS writes
  it only as the source-rate-lock fallback; it never writes it while a node or
  another global force conducts, and it never clears another client's force.
  TCS clears its fallback force only while the live force still equals the
  value TCS applied.
- The fallback force is necessary only for the opted-in behaviour: moving the
  rate of an already-running graph to the active source's rate. PipeWire's
  own behaviour in that case is resampling, and needs no force. A lone player
  that starts from idle, or recreates its stream per track, gets its rate by
  rows 5–6 with no TCS force. The force re-prepares the driver. That suspends
  and resumes the graph. Every other stream resamples to the forced rate.
  The force is therefore opt-in, off by default, released promptly (§4), and
  applied only at a stream boundary: a new source-stream serial, or a
  suspended-to-running edge of the active source. A mid-stream force
  renegotiates the format under a flowing stream. A source that changes
  rate mid-stream without restarting stays resampled until its next
  boundary.
- The source-rate lock is off by default. While it is on and a running source
  reports a rate, TCS writes that rate as `clock.rate`. If the running PCM
  stays at another rate for 300 ms and no conductor owns the rate, TCS writes
  `clock.force-rate` and confirms the card reached the rate from `hw_params`.
  The force is released when the source rate changes, the source stops, the
  lock is turned off, or a conductor appears. It is not held across a
  source-rate change, so the next source can request its own rate.
- The active source under the lock is the newest running source that reports
  a rate, by PipeWire object serial. PipeWire's row 5 instead takes the
  largest source rate among all followers at a permitted recalculation. The
  two selections differ when several sources play. TCS's selection is the
  policy the user opted into with the lock. §11 records the open decision.
- The running quantum is the graph cycle. PipeWire serves it as one or two
  ALSA periods; `hw_params` confirms the relation (period equals the quantum,
  or twice the period equals the quantum). The Pro Audio policy keeps the
  graph on interrupt scheduling.
- The ALSA ring is `period × period count`; the policy uses 32 periods. It
  scales with the quantum, so it does not cap the quantum. The driver's buffer
  minimum and the `buffer > period + headroom` wake rule hold at every accepted
  quantum.
- A source's latency request participates in row 5 of the quantum decision.
  A conductor's force or lock overrules the TCS default. Otherwise TCS owns
  the quantum: the picker offers driver-valid values from the stability
  minimum upward with the lock off, and from the pitch-safe minimum upward
  with the lock on (§4). The default is 512 frames.
- Quantum changes land only while idle. While idle, TCS writes the default,
  pins the scheduling policy, forces the target `clock.force-quantum` to
  activate the graph at the target, confirms the playback and capture
  periods equal the target, and releases the force to its entry value.
  Forcing the target (not a neighbouring bump) builds every follower stage
  for the target quantum. While a stream runs the picker is a report of the
  running quantum; the stored value applies at the next stream start. It
  leaves no persistent quantum force of its own.
- A default change with no stream applies at the next graph start. Until the
  actual value changes, the UI reports the request as pending and names the
  source or conductor.
- The scheduling policy is applied to the Pro Audio nodes. While a PCM runs,
  the pinned period is the running period: the SPA ALSA node keeps its last
  negotiated period as `api.alsa.period-size`, and re-asserting that value
  changes nothing at the next re-prepare. While idle, the pinned period is
  the stored desired quantum raised to the pitch-safe minimum at the idle
  rate. A policy change that cannot reach a running stream is reported as
  pending until the next re-prepare.
- The engine heading is `AUDIO ENGINE · PIPEWIRE`.

### 5.3 JACK

This section is the real `jackd`/`jackdbus` server. The server opens the ALSA
PCM directly (`jackd -d alsa -d hw:<card>`). A DAW on PipeWire's JACK
emulation is not this path. That DAW is a PipeWire client under §5.2, and the
PCM owner comm is `pipewire`.

`jackd` owns the PCM.

- The rate is `jackd -r` (the server rate); the period is `jackd -p`; the
  period count is `jackd -n`. jackd fixes these values at server start for
  the server's lifetime. A JACK client receives the server rate. No client
  sets a graph rate on this path.
- TCS detects this path from the PCM owner comm (`jackd` or `jackdbus`).
- TCS reads `hw_params` and reports the actual rate, period and buffer. The
  `hw_params` values are the truth. TCS does not assume they equal the launch
  arguments.
- TCS writes nothing while jackd runs. TCS writes no PipeWire clock value
  expecting an effect on a card jackd owns. The rate and period controls are
  read-only reports with the owner named.
- While idle, `SET_RATE` may set the device rate.
- Changing the rate or period requires restarting jackd (for `jackdbus`,
  stopping and starting the server with new parameters). The UI and manual
  give the matching command. The desired quantum or period is guidance.
- The engine heading is `AUDIO ENGINE · JACK`.

### 5.4 Direct ALSA

A DAW opens the card directly.

- The rate, period and buffer come from the DAW's `hw_params` (the PCM rate).
- TCS reads and reports them. The controls are read-only with the owner named.
- TCS writes nothing while the DAW holds the PCM.
- While idle, `SET_RATE` may set the device rate.
- The driver rejects a period below the rate floor, a period that is not a
  whole multiple of the interrupt URB, and a buffer below the rate minimum.
  The DAW receives the driver's refusal; TCS reports the actual open state.
- The desired quantum or period is guidance.
- The engine heading is `AUDIO ENGINE · ALSA`.

### 5.5 External clock

The external input is the rate authority.

- TCS does not write the rate.
- The device rate is displayed as the actual rate.
- A graph or DAW at another rate produces a persistent mismatch line naming
  both rates.
- The user matches the DAW or player to the external rate.
- The quantum and period follow the path rules above.

## 6. Driver envelope and stability minimum

The driver envelope is the single source for supported rates, period floor,
period step and buffer minimum. TCS does not recompute them.

| Transport | Rate band | Period floor | Step | Buffer minimum |
|---|---|---:|---:|---:|
| UC PC / UCX IF5 interrupt | 1x (32–48k) | 16 | 16 | 64 |
| | 2x (64–96k) | 32 | 32 | 128 |
| | 4x (128–192k) | 64 | 64 | 256 |
| UCX IF0 ISO, default `iso_packets=4` | 1x | 24 | — | 192 |
| | 2x | 48 | — | 336 |
| | 4x | 96 | — | 576 |
| UC AP ISO, default | 1x | 24 | — | 96 |
| | 2x | 48 | — | 192 |
| | 4x | 96 | — | 384 |

The **driver floor** is the smallest accepted value. The **stability minimum**
is the host's listening policy above it:

```text
stability_min = ceil(rate / 1000), rounded up to the next valid driver value
```

On the interrupt transport the next valid driver value is a whole step. On
ISO every value at or above the floor is valid, so the value is rounded up to
a whole frame.

Examples:

| Rate | Interrupt floor | Stability minimum | Step-rounded |
|---|---:|---:|---:|
| 48k | 16 | 48 | 48 |
| 96k | 32 | 96 | 96 |
| 192k | 64 | 192 | 192 |

**Ring and quantum.** The ALSA ring is `buffer = period × period count`. The
Pro Audio policy uses 32 periods, so the ring scales with the quantum and holds
no audio of its own beyond the fill. The driver's buffer minimum is
`(nurbs + 2) × URB` (rounded) and the IRQ wake rule needs
`buffer > period + headroom` with `headroom = 2 × period`; 32 periods satisfy
both at every accepted quantum. The ring therefore does not cap the quantum.
The pitch limit is the graph cycle, not the ring: a larger ring only delays a
steady clock offset, it does not give the follower the wake slack it needs.

**Pitch-safe minimum.** The graph follower's wake deadline is about one 1 ms
USB period behind the driver. A quantum equal to that one period is the
zero-slack corner. One further graph cycle of slack is required:

```text
pitch_safe = 2 × stability_min
```

Below it, varispeed can miss follower cycles and silence playback. The picker
offers driver-valid values from the stability minimum upward for an explicit
user choice with the lock off. The pitch-safe minimum is the floor for an
automatic adoption and for picking while the lock is on (§4). It stays a
warning threshold for an explicit choice below it. 512 frames is the
default when nothing is stored. A value stored below the stability minimum
for a new rate is raised to that minimum by an explicit re-choice at the new
rate, and to the pitch-safe minimum by an automatic adoption. While pitch
is active, any value below the pitch-safe minimum carries the warning
"Pitch needs N+ samples at this rate; raise the buffer." A value below the
stability minimum carries the warning "Audio stream can stutter below
N samples." The driver floor remains valid for the driver and for JACK or a
direct-ALSA owner; it is not offered for TCS's PipeWire default.

The driver accepts 32 at 96k on the interrupt transport; that is the floor.
A 96-frame value at 96k is the 1 ms stability minimum, not a driver
requirement. The pitch-safe minimum is 96 at 48k, 192 at 96k and 384 at 192k.
On ISO the floor is higher, and the stability minimum follows the same 1 ms
rule.

## 7. UI contract

The GUI specification owns the layout. This section owns the meaning.

- The engine heading is `AUDIO ENGINE · PIPEWIRE`, `AUDIO ENGINE · JACK` or
  `AUDIO ENGINE · ALSA`.
- The `Rate` row is the desired/default rate. It is editable while the
  clock is internal, no playback stream runs and no node conducts the rate. It
  is a read-only report while a source, a conductor or an external owner sets
  the rate.
- The `Actual rate` row is the actual rate: the open PCM rate while a stream
  runs, else the device readback.
- The `Source` row names the running playback client, or the external owner.
  The `Source rate` row shows the rate the source requests when it reports one.
- The source-rate lock is a checkbox under the `Source` row, labelled `Force
  graph to source rate`, with the tooltip `Only use this when the source is
  not a DAW.` It is editable while PipeWire is present and no node conducts
  the rate; it stays checked but inert when a conductor makes it inoperable.
  It is off by default.
- The buffer row is labelled `Buffer` on every path. It is the desired graph
  quantum (PipeWire) or period (JACK, direct ALSA). The running `Period` and
  the derived `Ring buffer` are shown as their own rows.
- The `Buffer` picker is editable only while idle: no external owner and no
  running stream. It lists driver-valid values from the stability minimum
  upward with the lock off, and from the pitch-safe minimum upward with
  the lock on (§4). While idle a change writes the default and lands it through the
  bounded transfer. While a stream runs the picker reports the running
  quantum; a stored change applies at the next stream start. A conductor's
  value or a source's latency request overrules the TCS default while it runs.
- The `Latency out` row is `snd_pcm_delay + A(rate)`; while idle the graph
  quantum is the host term. The `Latency in` row is the capture
  `snd_pcm_delay + B(rate)`, and `—` when no capture stream or no measured span
  exists. Each host term is the mean of the last four one-second delay samples
  at the same rate and period: a single sample swings by a whole period with
  the fill cycle and inverts the ordering between buffer settings. The latency
  model and the per-personality tables are in
  [`TOTALCONTROL-GUI-SPEC.md`](TOTALCONTROL-GUI-SPEC.md) §13.
- The group names the source when one exists.
- A value that has not reached its requested state is shown as pending by
  colour or notice. The UI never claims a value applied before the actual
  value confirms it.
- A value below the stability minimum carries the warning line. A value below
  the pitch-safe minimum carries the pitch warning while pitch is active.
- An external-clock mismatch is persistent and names both rates.

## 8. State transitions

| Transition | Precondition | Action | Postcondition |
|---|---|---|---|
| Fresh start | Device open; facts readable | Apply node policy; set idle defaults or `SET_RATE`; no stream | Desired values stored; actual values read back; picker bounds set |
| Owner takeover | A PCM owner or conductor is detected | Stop TCS writes; read the owner's actual values | Owner named; rate and quantum or period reported read-only |
| Owner release | No owner holds the PCM | Reapply the policy and desired defaults; no old-value restore | Actual values confirmed or reported pending |
| Desired rate change | None | Write `clock.rate` default, or `SET_RATE` while idle on the internal clock | Actual rate confirmed, or reported as owner-controlled/pending |
| Desired quantum change | No stream runs | Write `clock.quantum` default, pin the policy, force the target quantum to activate, confirm the running period, release the force | Actual period confirmed, or reported as pending |
| Desired quantum change while running | A stream runs | Store the value only; write nothing to the running graph | Stored default applies at the next stream start |
| Graph rate change | A source, conductor or idle change moves the rate | Adopt the running rate as the desired rate and graph default; raise a stored desired quantum below the new pitch-safe minimum to that minimum (persisted; the `clock.quantum` default is written only while no stream runs); update the policy props for the next re-prepare; no re-prepare is forced | Stored defaults carry the new rate and a safe buffer; the running graph is undisturbed |
| Source lock on | PipeWire is present; a running source reports a rate; no node or global force conducts the rate | Write the source rate as `clock.rate`; apply a fallback force only at a stream boundary and only if the running PCM stays elsewhere for 300 ms | The graph runs at the source rate with no persistent force from a previous rate |
| Source rate change | Lock on; the source reports a new rate | Write the new `clock.rate` default; release the old fallback force; apply a new fallback force only at the next stream boundary and only if the running PCM stays elsewhere for 300 ms | The graph follows the new rate at the next boundary; the previous force is released |
| Source lock off or source stops | Lock off, no running source, or a node or global force conducts the rate | Release the fallback force when TCS applied it | No TCS rate force remains |
| External clock change | Audio stopped or owner present | No rate write; read the device rate | Device rate reported; mismatch line raised if the graph/DAW differs |
| Reconnect | Unit reappears | Run the fresh-start path | The same state as a fresh start |
| Read failure | A source is absent | Report the value as unknown | No value is invented; no write is claimed |

A transition that cannot confirm its postcondition reports the actual value and
does not claim success.

## 9. Audio-path service

TCS owns one audio-path service. It is the only writer of host graph defaults,
the source-rate fallback force, the bounded quantum transfer, `SET_RATE`,
scheduling policy and sink volume.

- It runs on its own thread, off the UI thread.
- It reads the path facts from `hw_params`, `status`, device state, PipeWire
  metadata, the playback-source list and the conductor list.
- It applies the desired defaults and policy.
- It keeps the allowed rates equal to the served device's envelope (§5.2),
  saving the replaced list and restoring it only while the live list is
  still the list TCS wrote.
- It follows the active playback source while the source-rate lock is on:
  it writes the source rate as the graph default and releases only the global
  rate force it wrote. It applies a fallback force only when a running PCM
  stays at another rate for 300 ms and no node or global force conducts.
- It releases its fallback force when the source rate changes, the lock is
  off, the source stops, or a node or global force conducts the rate. It never
  clears a force it did not write.
- It adopts a running rate change into the stored defaults and raises the
  stored desired quantum to the new pitch-safe minimum without writing the
  quantum default while a stream runs. It forces no re-prepare for a rate
  change. Quantum changes land only while idle; while a stream runs they are
  stored for the next stream start.
- It publishes the facts the settings application and the TotalControl GUI
  present. They send intents for writes and read the path facts; they do not
  write PipeWire, ALSA or the device rate directly.
- The service does not hold a playback stream. The bounded quantum transfer
  opens a short capture, confirms the period, and closes it.
- The service applies the policy to the Pro Audio nodes. A running stream that
  cannot be re-prepared receives the policy at the next natural re-prepare.
- A second writer is a defect: two processes must not apply rate, quantum,
  policy or sink volume.

## 10. Relationship to other specifications

| Document | Owns |
|---|---|
| This specification | authority, ownership, per-path behaviour, desired values, stability minimum, source-rate lock, engine-service contract |
| `TOTALCONTROL-GUI-SPEC.md` | visible controls, labels, layout and interaction |
| `TOTALCONTROL-STATE-SPEC.md` | persisted desired rate, desired quantum or period and source-rate lock |
| `DRIVER-DESIGN.md` | transport, period floor, buffer minimum and envelope |
| `TOTALCONTROL-SERVER-SPEC.md` | TCS lifecycle and unit ownership |
| `TOTALCONTROL-Manual.md` | user-facing explanation and guidance |

## 11. Open items

- The UC session-word behaviour on an idle `SET_RATE` change is unverified;
  the UCX is verified.
- Whether a `clock.rate` default changed while the device is suspended is
  visible to a client that reads the device before opening is to be measured.
- The scheduling-policy application point for a running stream is to be
  measured: node property at the next re-prepare or a later natural prepare.
- The 1 ms stability minimum for ISO and for an external clock is to be
  confirmed against the driver envelope.
- Verified on the UCX (firmware 49, interrupt transport) with DeaDBeeF: a
  DeaDBeeF track at 44.1 kHz opened the card at 44.1 kHz while `clock.rate`
  remained 96 kHz and `clock.force-rate` was 0. A later track at 96 kHz moved
  the card to 96 kHz the same way. The track applied at a stream start (rate
  decision rows 5–6). The source did not conduct.
- Verified on the same unit with a Firefox 48 kHz stream active: a new
  DeaDBeeF 44.1 kHz track did not move the card. `clock.rate` changed to
  44.1 kHz, the card stayed at 48 kHz, and the card followed only after TCS
  applied `clock.force-rate`. While the driver runs, row 4 keeps the
  incumbent rate. This is the case the source-rate lock's fallback force
  exists for.
- Verified on the UCX with two controlled sources: a 44.1 kHz source joining
  a 48 kHz graph wrote `clock.rate=44100`, the card stayed at 48 kHz for
  300 ms, the fallback force moved it to 44.1 kHz, and stopping the source
  released the force and returned the card to 48 kHz.
- Verified on the UCX that the host scheduling policy applies as separate
  one-key `pw-cli set-param` writes: `disable-tsched=true`, `period-size=192`,
  `period-num=32`, `headroom=384` at 96 kHz. The multi-key object form was
  accepted but did not apply every property.
- The bounded quantum transfer under a running non-conducting stream is to be
  confirmed on the UCX with a playing player after the driver-valid bump fix.
- The migration of the legacy GUI audio-path service into TCS and the removal
  of its direct writes are implementation work outside this specification.
  The legacy GUI stays untouched until TCS is fully verified. TCS and the
  GUI then need a protocol of their own. The GUI moves to that protocol
  after it exists. Two writers run today. The GUI service still writes
  graph defaults, the allowed rates, the scheduling policy, idle
  re-prepares, and unconditional force releases. An unconditional release
  can clear the TCS source-lock fallback force. The TCS server owns the
  source-rate lock, the idle quantum transfer and the allowed-rates
  write. The GUI writes the same allowed-rates list until the migration.
- Conductor and source lists are graph-global. The source-rate lock
  follows the active source from those lists. The kernel PCM owner of
  the served card gates the lock: jackd, a direct-ALSA DAW, or an
  unknown owner inhibit it. A source playing to another sink while the
  served card runs under PipeWire remains the deciding test case.
- Real-jackd and direct-ALSA desk verification (owner takeover, read-only
  reports, idle `SET_RATE`, restart-to-change) remains open. The code and
  this specification agree on the model. No live jackd run has confirmed it
  on the Fireface.
