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
- `prepare_spec` loads the state and applies a JSON list of link, cell and mute
  steps.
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
  {"mute_input": {"channel": 0, "on": true}}
]
```

`cell.dest` is the server destination: `2 + 2*display_pair + side`. Input
sources use block 0; pass `"block": 1` for playback. Levels are dB.
