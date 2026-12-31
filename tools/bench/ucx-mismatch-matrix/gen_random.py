#!/usr/bin/env python3
"""Generate seeded random startup-mismatch specs.

Usage:
  gen_random.py <seed> <count> <outdir>

Each spec is a bare JSON array in the ucx-state-prepare schema. The
generator picks one destination pair, one prepared send class and the
link states the send needs, then emits steps in load-safe order:
destination link, source link, cells, mute, trim.

Levels are drawn from the mismatch case matrix: off, -60, -6, 0, +6 dB.
Destinations cover Phones 7/8 (display pair 3), AN 1/2 (display pair 0)
and ADAT 7/8 (display pair 8), each linked or split.
"""

import json
import os
import random
import sys

# Display pairs under test: 3 = Phones 7/8, 0 = AN 1/2, 8 = ADAT 7/8.
# Spec link_output pairs are display pairs (see specs/*.json).
DISPLAY_PAIRS = [3, 0, 8]
LEVELS = [-300.0, -60.0, -6.0, 0.0, 6.0]


def spec_for(rng):
    display_pair = rng.choice(DISPLAY_PAIRS)
    dest_linked = rng.random() < 0.5
    # Server destination of the pair's left side: 2 + 2*display_pair.
    dest = 2 + 2 * display_pair
    steps = [{"link_output": {"pair": display_pair, "on": dest_linked}}]

    kind = rng.choice(["mono", "pair"])
    level = rng.choice(LEVELS)
    pan = rng.choice([-100.0, -30.0, 0.0, 30.0, 100.0]) if dest_linked else 0.0

    if kind == "mono":
        input_pair = rng.randrange(9)
        source = input_pair * 2 + rng.randrange(2)
        steps.append({"link_input": {"pair": input_pair, "on": False}})
        steps.append({"cell": {"source": source, "dest": dest, "level": level, "pan": pan}})
        if not dest_linked:
            right_level = rng.choice(LEVELS)
            steps.append({"cell": {"source": source, "dest": dest + 1,
                                   "level": right_level, "pan": 0.0}})
    else:
        input_pair = rng.randrange(9)
        steps.append({"link_input": {"pair": input_pair, "on": True}})
        even = input_pair * 2
        if dest_linked:
            steps.append({"cell": {"source": even, "dest": dest,
                                   "level": level, "pan": pan}})
            steps.append({"cell": {"source": even + 1, "dest": dest,
                                   "level": level, "pan": pan}})
        else:
            steps.append({"cell": {"source": even, "dest": dest,
                                   "level": level, "pan": 0.0}})
            steps.append({"cell": {"source": even + 1, "dest": dest + 1,
                                   "level": rng.choice(LEVELS), "pan": 0.0}})

    if rng.random() < 0.25:
        channel = rng.randrange(18)
        steps.append({"mute_input": {"channel": channel, "on": True}})
    if rng.random() < 0.25:
        channel = rng.randrange(18)
        steps.append({"trim_input": {"channel": channel,
                                     "db": rng.choice([-12.0, -6.0, -3.0])}})
    if rng.random() < 0.2:
        steps.append({"no_trim": {"output": dest - 2 + rng.randrange(2), "on": True}})
    return steps


def main(argv):
    if len(argv) != 4:
        print(__doc__)
        return 2
    seed = int(argv[1])
    count = int(argv[2])
    outdir = argv[3]
    rng = random.Random(seed)
    os.makedirs(outdir, exist_ok=True)
    for index in range(count):
        spec = spec_for(rng)
        name = f"r{seed}_{index:02d}.json"
        with open(os.path.join(outdir, name), "w") as fh:
            json.dump(spec, fh, indent=1)
            fh.write("\n")
        print(name)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
