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
| Device rate | The rate the unit is clocking, read from the device state word or the open PCM. |
| Graph rate | The rate the PipeWire graph is running. |
| Quantum | The PipeWire graph cycle in frames. |
| Period | The ALSA `period_size`, or the JACK `-p` period. |
| Buffer | The ALSA `buffer_size`, or the JACK period count multiplied by the period. |
| Desired rate | The rate the user asks TCS to use as the idle/default rate. |
| Desired block size | The block size the user asks TCS to use as the default quantum or period. |
| Owner | The process that holds the PCM, or the PipeWire conductor that sets the graph rate or quantum. |
| Authority | The entity that determines an actual value. |
| Conductor | A PipeWire client that sets `node.force-rate` or `node.force-quantum`, or locks with `node.lock-rate` or `node.lock-quantum`. |
| Idle | No PCM owner and no host stream. |
| External clock | The unit is slaved to an external input; the device rate is the external rate. |
| Period floor | The smallest period the driver accepts at a rate: one USB URB, reported by the driver envelope. |
| Buffer minimum | The smallest buffer the driver accepts at a rate, reported by the driver envelope. |
| Stability minimum | The host policy's smallest preferred quantum or period for listening, above the driver floor. |
| Audio-path service | The TCS background service that reads path facts and applies the desired values and scheduling policy. |
| Engine heading | The path label `AUDIO ENGINE · PIPEWIRE`, `AUDIO ENGINE · JACK` or `AUDIO ENGINE · ALSA`. |

## 2. Ownership model

One device rate and one host block exist at a time. They have one authority.

- While an owner holds the PCM or conducts the graph, the owner sets the
  actual rate and block.
- TCS reads the actual values and adopts them.
- TCS writes only non-forcing defaults or requests.
- TCS does not open a PCM stream. It does not open a capture stream.
- TCS does not write `clock.force-rate` or `clock.force-quantum`.
- A client request or lock wins over a TCS default.

The actual values are read from ground truth:

| Value | Source |
|---|---|
| Device rate | Device state word, or `hw_params` of the open PCM |
| Graph rate | PipeWire settings metadata and the graph |
| Graph quantum | PipeWire graph and the PCM period |
| Period and buffer | `hw_params` of the open PCM |
| Owner | PCM `owner_pid`; PipeWire conductor list |
| Driver limits | `ENVELOPE` ioctl |

A value TCS cannot read is reported as unknown. A request that cannot be
confirmed is reported as not applied.

## 3. Authority matrix

| Path | Rate authority | Block authority | TCS writes | TCS displays |
|---|---|---|---|---|
| Idle, PipeWire | graph defaults | graph defaults | `clock.rate` / `clock.quantum` | desired and actual, or unknown |
| Idle, no sound server | none | none | `SET_RATE` for the device rate on the internal clock; the desired block size is stored | device rate; desired block size; guidance |
| PipeWire, no conductor | graph defaults | graph defaults | `clock.rate` / `clock.quantum` | actual rate and quantum |
| PipeWire, conductor | conductor | conductor | defaults only; a conductor force or lock wins | actual, desired, conductor name |
| JACK | `jackd -r` | `jackd -p` and `-n` | nothing while running; `SET_RATE` while idle | actual rate, period, buffer; owner |
| Direct ALSA | DAW `hw_params` | DAW `hw_params` | nothing while running; `SET_RATE` while idle | actual rate, period, buffer; owner |
| External clock | external input | path rules above | no rate write | device rate; graph/DAW mismatch |

A PipeWire graph with no conductor still has a graph authority. TCS's defaults
apply to the next graph start or re-prepare. A conductor's request or lock
takes precedence.

## 4. Desired values

TCS settings own two installation values:

- the desired rate;
- the desired block size.

They are preferences, not guarantees. The actual values always win.

- The desired block size defaults to the stability minimum for the active
  rate.
- A rate change raises a desired block size below the new driver floor or
  stability minimum and reports the new value.
- The desired values persist across a stream release. TCS does not restore an
  older actual rate or quantum after an owner releases.
- The desired rate is used as the idle/default rate. On JACK and direct ALSA
  it is applied through `SET_RATE` only while idle. On PipeWire it is written
  as `clock.rate` only.
- The desired block size is applied as `clock.quantum` on PipeWire. On JACK
  and direct ALSA it is guidance only, because the period belongs to the open
  PCM.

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
- The desired block size is stored and shown as guidance. There is no idle
  period or quantum write, because no PCM exists to carry it.
- Under an external clock, do not write the rate. Display the device rate.

### 5.2 PipeWire

PipeWire has one mode: follow the graph.

- The graph rate is the actual rate. TCS writes `clock.rate` as a default
  only. A conductor's `node.force-rate` or `node.lock-rate` wins.
- The graph quantum is the actual quantum. TCS writes `clock.quantum` as a
  default or request only. A conductor's `node.force-quantum` or
  `node.lock-quantum` wins.
- TCS does not write `clock.force-rate` or `clock.force-quantum`.
- TCS does not open a capture stream and does not bump the quantum to force a
  re-prepare.
- A default change applies at the next graph start or natural re-prepare.
  Until the actual value changes, the UI reports the request as pending and
  names the owner.
- The scheduling policy is applied to the Pro Audio nodes. A policy change
  that cannot reach a running stream is reported as pending until the next
  re-prepare.
- The engine heading is `AUDIO ENGINE · PIPEWIRE`.

### 5.3 JACK

`jackd` owns the PCM.

- The rate is `jackd -r`; the period is `jackd -p`; the period count is
  `jackd -n`.
- TCS reads `hw_params` and reports the actual rate, period and buffer.
- TCS writes nothing while jackd runs. The rate and block controls are
  read-only reports with the owner named.
- While idle, `SET_RATE` may set the device rate.
- Changing the rate or period requires restarting jackd. The UI and manual
  give the matching command. The desired block size is guidance.
- The engine heading is `AUDIO ENGINE · JACK`.

### 5.4 Direct ALSA

A DAW opens the card directly.

- The rate, period and buffer come from the DAW's `hw_params`.
- TCS reads and reports them. The controls are read-only with the owner named.
- TCS writes nothing while the DAW holds the PCM.
- While idle, `SET_RATE` may set the device rate.
- The driver rejects a period below the rate floor, a period that is not a
  whole multiple of the interrupt URB, and a buffer below the rate minimum.
  The DAW receives the driver's refusal; TCS reports the actual open state.
- The desired block size is guidance.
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

The picker offers the driver floor and every valid value above it: whole
multiples of the step on the interrupt transport, every value at or above the
floor on ISO. The stability minimum is the default. A value below the
stability minimum is allowed and carries the warning "Audio stream can stutter
below N samples". A rate change raises an impossible value to the new floor or
step and reports it. The scheduling policy selects a period count that keeps
the buffer at or above the driver minimum.

The driver accepts 32 at 96k on the interrupt transport; that is the floor.
A 96-frame value at 96k is the 1 ms stability minimum, not a driver
requirement. On ISO the floor is higher, and the stability minimum follows the
same 1 ms rule.

## 7. UI contract

The GUI specification owns the layout. This section owns the meaning.

- The engine heading is `AUDIO ENGINE · PIPEWIRE`, `AUDIO ENGINE · JACK` or
  `AUDIO ENGINE · ALSA`.
- The rate row shows the actual rate and the desired rate when they differ.
  The desired value is editable where TCS can apply it as a default or
  `SET_RATE`; it is read-only while an external owner sets the rate.
- The block row is labelled `Quantum` on PipeWire, `Period` on JACK and direct
  ALSA, and paired with `Buffer` where the path reports one.
- The block control writes a non-forcing request on PipeWire. A conductor's
  value wins. The control is a read-only report while JACK or a direct-ALSA
  DAW owns the PCM.
- The group names the owner when one exists.
- A value that has not reached its requested state is shown as pending by
  colour or notice. The UI never claims a value applied before the actual
  value confirms it.
- A value below the stability minimum carries the warning line.
- An external-clock mismatch is persistent and names both rates.

## 8. State transitions

| Transition | Precondition | Action | Postcondition |
|---|---|---|---|
| Fresh start | Device open; facts readable | Apply node policy; set idle defaults or `SET_RATE`; no stream | Desired values stored; actual values read back; picker bounds set |
| Owner takeover | A PCM owner or conductor is detected | Stop TCS writes; read the owner's actual values | Owner named; rate and block reported read-only |
| Owner release | No owner holds the PCM | Reapply the policy and desired defaults; no old-value restore | Actual values confirmed or reported pending |
| Desired rate change | None | Write `clock.rate` default, or `SET_RATE` while idle on the internal clock | Actual rate confirmed, or reported as owner-controlled/pending |
| Desired block change | None | Write `clock.quantum` default on PipeWire | Actual quantum confirmed, or reported as pending/owner-controlled |
| External clock change | Audio stopped or owner present | No rate write; read the device rate | Device rate reported; mismatch line raised if the graph/DAW differs |
| Reconnect | Unit reappears | Run the fresh-start path | The same state as a fresh start |
| Read failure | A source is absent | Report the value as unknown | No value is invented; no write is claimed |

A transition that cannot confirm its postcondition reports the actual value and
does not claim success.

## 9. Audio-path service

TCS owns one audio-path service. It is the only writer of host graph defaults,
`SET_RATE`, scheduling policy and sink volume.

- It runs on its own thread, off the UI thread.
- It reads the path facts from `hw_params`, `status`, device state, PipeWire
  metadata and the conductor list.
- It applies the desired defaults and policy.
- It publishes a latest-value snapshot.
- The settings application and the TotalControl GUI send intents and read the
  snapshot. They do not write PipeWire, ALSA or the device rate directly.
- The service does not open a PCM stream.
- The service applies the policy to the Pro Audio nodes. A running stream that
  cannot be re-prepared receives the policy at the next natural re-prepare.
- A second writer is a defect: two processes must not apply rate, quantum,
  policy or sink volume.

## 10. Relationship to other specifications

| Document | Owns |
|---|---|
| This specification | authority, ownership, per-path behaviour, desired values, stability minimum, engine-service contract |
| `TOTALCONTROL-GUI-SPEC.md` | visible controls, labels, layout and interaction |
| `TOTALCONTROL-STATE-SPEC.md` | persisted desired rate and block size |
| `DRIVER-DESIGN.md` | transport, period floor, buffer minimum and envelope |
| `TOTALCONTROL-SERVER-SPEC.md` | TCS lifecycle and unit ownership |
| `TOTALCONTROL-Manual.md` | user-facing explanation and guidance |

## 11. Open items

- The UC session-word behaviour on an idle `SET_RATE` change is unverified;
  the UCX is verified.
- Whether a `clock.quantum` default changed while a non-locking PipeWire client
  runs applies at the next re-prepare is to be measured.
- Whether a `clock.rate` default changed while the device is suspended is
  visible to a client that reads the device before opening is to be measured.
- The exact settings-socket intent names and snapshot fields are to be
  specified with the implementation.
- The scheduling-policy application point for a running stream is to be
  measured: node property at the next re-prepare or a later natural prepare.
- The 1 ms stability minimum for ISO and for an external clock is to be
  confirmed against the driver envelope.
- The migration of the legacy GUI audio-path service into TCS and the removal
  of its direct writes are implementation work outside this specification.
