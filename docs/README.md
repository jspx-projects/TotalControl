# Documentation

TotalControl has one architecture document, a GUI specification, a state and
settings specification, a shared channel-template schema, one protocol
specification per device, an OSC specification and a user manual.

## Core documents

| Document | Contents |
|---|---|
| [`TOTALCONTROL-ARCHITECTURE.md`](TOTALCONTROL-ARCHITECTURE.md) | runtime layers, TCS device service, data flow, state ownership, driver and latency model |
| [`spec/TOTALCONTROL-GUI-SPEC.md`](spec/TOTALCONTROL-GUI-SPEC.md) | layout, controls, panels, gestures and motion |
| [`spec/TOTALCONTROL-STATE-SPEC.md`](spec/TOTALCONTROL-STATE-SPEC.md) | TCS-state, TCS settings and GUI config ownership, autosave, restore and layout files |
| [`spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md`](spec/TOTALCONTROL-DEVICE-PROFILE-SPEC.md) | profile table, selection, TCS operations, capabilities and scene compatibility |
| [`spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md`](spec/TOTALCONTROL-CHANNEL-TEMPLATE-SPEC.md) | shared channel-template schema, layout configuration, per-device overrides, invariants and preview |
| [`spec/TOTALCONTROL-OSC-SPEC.md`](spec/TOTALCONTROL-OSC-SPEC.md) | OSC 1.96 and Global OSC transport, address spaces, scales and feedback |
| [`TOTALCONTROL-Manual.md`](TOTALCONTROL-Manual.md) | installation, setup, use and troubleshooting |
| [`DEVELOPMENT-TOOLS.md`](DEVELOPMENT-TOOLS.md) | development backends, capture and probe tools |
| [`RELEASING.md`](RELEASING.md) | Fedora release tags, artifact names, provenance manifest and checks |
| [`CONTRIBUTING-NEW-DEVICE.md`](CONTRIBUTING-NEW-DEVICE.md) | minimum device integration, evidence, registration and hardware tests |

## Device protocol specifications

| Document | Device |
|---|---|
| [`spec/FIREFFACE-UCX-PROTOCOL-SPEC.md`](spec/FIREFFACE-UCX-PROTOCOL-SPEC.md) | Fireface UCX |
| [`spec/FIREFFACE-UC-PROTOCOL-SPEC.md`](spec/FIREFFACE-UC-PROTOCOL-SPEC.md) | Fireface UC |
| [`spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md`](spec/BABYFACE-CLASSIC-PROTOCOL-SPEC.md) | Babyface-classic (experimental) |

## Layout reference files

| File | Contents |
|---|---|
| [`examples/gui-layout.json`](examples/gui-layout.json) | Complete starting layout document, written from the built-in defaults by `channel-preview --example` |
| [`schema/gui-layout.schema.json`](schema/gui-layout.schema.json) | JSON Schema for the layout document, including the per-device `devices` overrides |

Both files are generated fixtures, not a second source: the compiled defaults
in `totalcontrol-layout` are authoritative, and the layout tests keep the
example and schema in step with them.

Open questions, capture requests and working notes are kept in
`docs/work/`; raw captures are kept on the NAS at `/media/nas_data/john/Electronica/rme/capture` (see its `MANIFEST.md`).

The specifications are present-tense and describe the current implementation.

## Document layering

The documents are layered, and references point downward only. A device
protocol specification is the lowest level: it describes the device wire
protocol — transports, registers, request and packet formats, meter pages and
init sequences — and nothing about the application. It does not name
TotalControl and does not describe rendering, persistence or host
orchestration.

The higher-level documents (architecture, GUI, state, profile, OSC and the
manual) own the host behaviour and reference down into the protocol specs for
the wire detail. Meter rendering and ballistics belong to the GUI spec, host
settings and scene restore to the state spec, and runtime ownership to the
architecture document. A protocol spec states what the device does; the
higher-level spec states what TotalControl does with it.

The vendor mixer application that drives a device is called the **host
application** throughout the documentation. The term is vendor-agnostic; the
OSC dialects are named by vendor and version (for example `RME 1.96` and
`RME Global`).

RME device manuals are proprietary and are not part of the source
distribution.
