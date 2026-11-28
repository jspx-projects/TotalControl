"""Correlate an OSC write log with the Remote 0x0b state deltas.

The sweep writes an address; the Remote server pushes the records that
changed.  This tool prints, for each delta, the delta records and the OSC
writes in the preceding window.  It does not guess a mapping; it gives the
evidence needed to write one.

Usage:
    tmremote correlate OSC.log TRACE.log [OUT.jsonl] [--window 2.0]
"""
from __future__ import annotations

import ast
import json
import sys

from . import remote, state


def read_osc(path: str):
    with open(path, errors="replace") as handle:
        for line in handle:
            parts = line.split(None, 2)
            if len(parts) < 3:
                continue
            try:
                stamp = float(parts[0])
            except ValueError:
                continue
            address = parts[1]
            rest = parts[2].strip()
            try:
                if rest.startswith("("):
                    values = list(ast.literal_eval(rest))
                else:
                    values = [float(rest)]
            except (ValueError, SyntaxError):
                continue
            yield stamp, address, values


def read_deltas(path: str):
    for stamp, _direction, proto, _address, _length, frame in remote.read_trace(path):
        if proto != "udp" or not frame or frame[0] != remote.CMD_DELTA:
            continue
        decoded = remote.decode_frame(frame)
        if stamp is None:
            continue
        yield stamp, decoded["seq"], decoded["records"]


def correlation(osc_path: str, trace_path: str, window: float = 2.0):
    writes = list(read_osc(osc_path))
    for stamp, seq, records in read_deltas(trace_path):
        recent = [w for w in writes if stamp - window <= w[0] <= stamp]
        context = [(w[0], w[1], w[2]) for w in recent
                   if w[1] in ("/1/busInput", "/1/busPlayback", "/1/busOutput",
                               "/setBankStart", "/setOffsetInBank", "/setSubmix")]
        yield {
            "delta_time": stamp,
            "seq": seq,
            "records": [
                {"key": key.hex(), "name": state.describe(key),
                 "value": value}
                for key, value in records
            ],
            "context": [{"time": t, "address": a, "values": v}
                        for t, a, v in context[-4:]],
            "writes": [{"time": t, "address": a, "values": v}
                       for t, a, v in recent],
        }


def main(argv):
    if len(argv) < 3:
        print(__doc__)
        return 2
    osc_path, trace_path = argv[1], argv[2]
    out_path = argv[3] if len(argv) > 3 and not argv[3].startswith("-") else ""
    window = 2.0
    if "--window" in argv:
        window = float(argv[argv.index("--window") + 1])
    rows = list(correlation(osc_path, trace_path, window))
    text = "\n".join(json.dumps(row) for row in rows)
    if out_path:
        with open(out_path, "w") as handle:
            handle.write(text + "\n")
        print(f"{len(rows)} deltas -> {out_path}")
    else:
        print(text)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
