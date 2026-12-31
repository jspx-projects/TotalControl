# UCX startup mismatch matrix

Runs the prepared source/destination matrix against a UCX and checks the
startup card, the chosen answer and the post-write state. Each trial:

1. stops TCS and restores the supplied TCS-state document as the baseline;
2. loads it into the unit and applies one prepared spec;
3. starts TCS;
4. answers every pending group;
5. checks that the final state is clean (`ok`, no pending group, no `sync_error`);
6. restarts TCS and checks the second start is clean.

A trap on every exit path restores the user state into the unit, puts the
state document and TCS settings back, restarts TCS and checks the final
start. The first failure stops the round.

The script leaves TCS running on the user state after a clean final start.
It writes the unit deliberately. Capture the user scene first. Linux only.
The third argument filters spec names; omit it to run the whole matrix.
Evidence and logs land in a timestamped directory under
`docs/work/bench/data/` unless `UCX_MATRIX_WORKDIR` is set.

Answers: set `ANSWER_CHOICES` to a comma-separated list consumed one per
pending group, for example `ANSWER_CHOICES=device,totalcontrol` or
`ANSWER_CHOICES=always`. The default is `totalcontrol`. Specs live in
`SPECS_DIR` when set, else in `./specs` next to the script. Set
`SKIP_BUILD=1` to skip rebuilding the tools and TCS binaries.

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

The matrix specs do not cover trim/No-Trim state variants or the
muted-source skip with a muted TCS state; those need specs of their own.
Device and Always outcomes run through `ANSWER_CHOICES`. A partial dump, a
rejected write and unit loss are not hardware trials; they belong in server
unit tests.
