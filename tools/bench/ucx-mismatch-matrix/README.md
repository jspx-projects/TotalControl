# UCX startup mismatch matrix

Runs the prepared source/destination matrix against a UCX and checks the
startup card, the TotalControl choice and the post-write state. Each trial:

1. stops TCS;
2. loads the supplied TCS-state into the unit and applies one prepared spec;
3. starts TCS;
4. answers TotalControl for every pending group;
5. checks that the final state is clean.

The script leaves TCS running on the user state after a clean final start.
It writes the unit deliberately. Capture the user scene first. Linux only.
The third argument filters spec names; omit it to run the whole matrix.

```text
cargo build --release --manifest-path tools/bench/ucx-state-prepare/Cargo.toml
cargo build --release -p totaldaemon -p totalcontrol-server \
    --manifest-path ui/totalcontrol/Cargo.toml
tools/bench/ucx-mismatch-matrix/run.sh <state.tcstate> 2
tools/bench/ucx-mismatch-matrix/run.sh <state.tcstate> 2 a_split
```

The state must be the document TCS uses, so the prepared unit and the saved
state disagree in exactly the prepared dimension.

Specs:

| Spec | Purpose |
|---|---|
| `a_split_source_linked_phones` | split source, linked Phones, pan |
| `b_linked_source_split_phones` | linked source, split Phones, two sides |
| `c_split_both_an12` | split source and split AN 1/2 destination |
| `d_spdif_to_adat78` | linked SPDIF source to linked ADAT 7/8 |
| `e_muted_pair` | both linked inputs muted, visible send |
| `f_output_link_adat78_split` | split a non-monitored ADAT output pair |
| `f_output_link_main_refused` | split a Main/Speaker B pair; the monitor protection refuses it, so no card |

`cell.dest` is the server destination: `2 + 2*display_pair + side`. Input
sources use block 0; pass `"block": 1` for playback. Levels are dB.

The matrix does not cover trim/No-Trim state variants, the muted-source skip
with a muted TCS state, Device and Always outcomes, a partial dump, a rejected
write or unit loss.
