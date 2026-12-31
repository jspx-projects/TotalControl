# UCX state prepare

Bench tool for the startup mismatch trials. It loads a TCS-state document into
the unit and applies one prepared difference through the real server action
path. The tool leaves the unit in the prepared state, so the mismatch card can
be reproduced from a clean TCS start.

```text
cargo build --release
./target/release/ucx-state-prepare prepare_state <state.tcstate> <backup.json> <case> [card]
./target/release/ucx-state-prepare prepare_spec <state.tcstate> <backup.json> <spec.json> [card]
./target/release/ucx-state-prepare restore_state <state.tcstate> [card]
```

- `prepare_state` loads the state and applies one named case.
- `prepare_spec` loads the state and applies a JSON list of link, cell, mute,
  trim and no-trim steps. The whole spec is parsed and validated before the
  unit is opened; a malformed spec exits 2 without touching hardware.
- `restore_state` loads the state and writes it back with no prepared
  difference. This is the restore path for the trials.

Bench tool: it writes the unit deliberately. Capture the user scene and the
typed state first, leave the unit on the user state, and run one Fireface at a
time. The card defaults to 2; pass the actual card.

Spec shape:

```json
[
  {"link_input": {"pair": 0, "on": false}},
  {"link_output": {"pair": 3, "on": true}},
  {"cell": {"source": 0, "dest": 8, "level": -6.0, "pan": 30.0}},
  {"mute_input": {"channel": 0, "on": true}},
  {"trim_input": {"channel": 0, "db": -6.0}},
  {"no_trim": {"output": 6, "on": true}}
]
```

`cell.dest` is the server destination: `2 + 2*display_pair + side`. Input
sources use block 0; pass `"block": 1` for playback. Levels are dB. Ranges:
source and channel 0..=17, dest 2..=19, pair 0..=8, level -300..=6 dB, pan
-100..=100, trim -65..=0 dB. A prepared dump that is incomplete fails the
tool instead of reporting a prepared state.

This committed tool is canonical. Older local copies under `docs/work/bench/`
take different positional arguments and are retired; do not use them.
