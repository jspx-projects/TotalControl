#!/usr/bin/env python3
"""Generate docs/work/DEVICE-WRITE-INVENTORY.md from the current tables.

Classification is derived from CHANNEL_WRITES and DriverRow::execute in
totalcontrol-server/src/driver_map.rs, plus the explicit manual map below
for fields that never had a CHANNEL_WRITES row (cells, monitor, settings).
Run from anywhere; the repository root is two levels above this file.
"""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
MIXER = ROOT / "ui/totalcontrol/totalcontrol-mixer/src/model.rs"
DMAP = ROOT / "ui/totalcontrol/totalcontrol-server/src/driver_map.rs"
OUT = ROOT / "docs/work/DEVICE-WRITE-INVENTORY.md"

# Fields with no CHANNEL_WRITES row. Path labels describe the live path in
# totalcontrol-server today (verified by reading core_backend.rs call sites
# on 2026-12-09); update this map when a path moves into the funnel.
MANUAL_PATH = {
    "CellLevel": "WriteOp matrix cell",
    "CellPan": "WriteOp matrix cell",
    "CellFlags": "WriteOp matrix cell / solo scope",
    "OutputFaderLevel": "write_record fader column (planned)",
    "OutputFaderBalance": "write_record fader column (planned)",
    "OutputFaderProperty": "host-served fader column",
    "MonitorLevel": "monitor write (bypass)",
    "MonitorMute": "monitor write (bypass)",
    "DimEnabled": "write_monitor_inner (bypass)",
    "DimLevel": "write_monitor_inner (bypass)",
    "RecallLevel": "write_monitor_inner (bypass)",
    "TalkbackSource": "write_monitor_inner (bypass)",
    "TalkbackEnabled": "write_monitor_inner (bypass)",
    "TalkbackDim": "write_monitor_inner (bypass)",
    "ListenbackSource": "write_monitor_inner (bypass)",
    "ListenbackDim": "write_monitor_inner (bypass)",
    "ExternalInputEnabled": "write_monitor_inner (bypass)",
    "ExternalInputSource": "write_monitor_inner (bypass)",
    "ExternalInputGain": "write_monitor_inner (bypass)",
    "MonitorAssignment": "monitor_assignment_law (bypass)",
    "SpeakerBLink": "write_monitor_inner (bypass)",
    "SpeakerB": "write_monitor_inner (bypass)",
    "CueChannel": "monitor_cue_law (bypass)",
    "CueTo": "monitor_cue_law (bypass)",
    "MuteFx": "write_monitor_inner (bypass)",
    "Mono": "write_monitor_inner (bypass)",
    "PflMode": "write_monitor_inner (bypass)",
    "PflExclusive": "solo_pfl_exclusive_set_law (bypass)",
    "SampleRate": "apply_audio (bypass)",
    "ClockSource": "apply_audio (bypass)",
    "Pitch": "apply_audio (bypass)",
    "LineInRef": "apply_audio / reference group (bypass)",
    "LineInRef_58": "apply_audio / reference group (bypass)",
    "LineOutRef": "apply_audio / reference group (bypass)",
    "PhonesRef": "apply_audio / reference group (bypass)",
}
for fx in (
    "ReverbEnabled", "ReverbType", "ReverbPreDelay", "ReverbLowCut",
    "ReverbHighCut", "ReverbAttack", "ReverbHold", "ReverbRelease",
    "ReverbRoomScale", "ReverbTime", "ReverbHighDamp", "ReverbSmoothness",
    "ReverbVolume", "ReverbWidth", "EchoEnabled", "EchoType", "EchoDelay",
    "EchoFeedback", "EchoHighCut", "EchoVolume", "EchoWidth",
):
    MANUAL_PATH[fx] = "write_monitor_inner (bypass)"


def field_ids():
    text = MIXER.read_text()
    body = re.search(r"pub enum FieldId \{(.*?)\n\}", text, re.S).group(1)
    ids = []
    for line in body.splitlines():
        line = line.strip()
        m = re.match(r"^([A-Z][A-Za-z0-9_]*),?$", line)
        if m:
            ids.append(m.group(1))
    return ids


def short(expr):
    expr = expr.strip()
    if expr == "HOST":
        return "host"
    if expr == "NO":
        return "unsupported"
    if expr == "OPEN":
        return "open"
    m = re.match(r"ucx\(0x([0-9a-f]+)\)", expr)
    if m:
        return f"UCX word +0x{m.group(1)}"
    m = re.match(r"DeviceWrite::(\w+)(?: \{ request: ([^}]+) \})?", expr)
    if m:
        return m.group(1) + (f" req {m.group(2).strip()}" if m.group(2) else "")
    return expr


def main():
    ids = field_ids()
    dm = DMAP.read_text()

    rows = {}  # field -> list of (families_expr, ucx, uc)
    for line in dm.splitlines():
        if "ChannelWrite {" not in line or "field: FieldId::" not in line:
            continue
        f = re.search(r"field: FieldId::(\w+)", line).group(1)
        rest = line.split("families:", 1)[1]
        # families ends at the last ", ucx:" on the line
        fam, rest = rest.rsplit(", ucx:", 1)
        ucx_expr, rest = rest.split(", uc:", 1)
        uc_expr = rest.split(", readback:", 1)[0]
        rows.setdefault(f, []).append((fam.strip(), ucx_expr.strip(), uc_expr.strip()))

    arms = set(re.findall(r"\(Family::(\w+), FieldId::(\w+)\)", dm))
    for helper in ("is_input_eq_field", "is_input_dynamics_field"):
        m = re.search(rf"fn {helper}.*?\{{(.*?)\n\}}", dm, re.S)
        for f in re.findall(r"FieldId::(\w+)", m.group(1)):
            arms.add(("Input", f))

    fam_of = {
        "ALL_FAMILIES": ("Input", "Playback", "Output"),
        "INPUT_FAMILY": ("Input",),
        "OUTPUT_FAMILY": ("Output",),
        "INPUT_OUTPUT": ("Input", "Output"),
        "INPUT_PLAYBACK": ("Input", "Playback"),
        "PLAYBACK_OUTPUT": ("Playback", "Output"),
        "PLAYBACK_FAMILY": ("Playback",),
    }

    def families(expr):
        if expr in fam_of:
            return fam_of[expr]
        return tuple(re.findall(r"Family::(\w+)", expr))

    lines = [
        "# Device write inventory",
        "",
        "Generated by `tools/bench/device-write-inventory.py`.",
        "Regenerate after any change to `driver_map.rs` or the `FieldId` registry.",
        "",
        "Path labels:",
        "",
        "- `DriverRow` — executed by `DriverRow::execute` through a `WritePlan`.",
        "- `table only` — a `CHANNEL_WRITES` row exists but no execute arm reaches it;",
        "  the row's address data drives nothing today.",
        "- `bypass` — the live write calls `RmeDevice` directly (see the manual map in",
        "  the generator).",
        "- `host` — no device write; host state only.",
        "",
        "| Field | Families | UCX write | UC write | Path |",
        "|---|---|---|---|---|",
    ]
    counts = {"DriverRow": 0, "table only": 0, "bypass": 0, "host": 0, "planned": 0, "gap": 0}
    for fid in ids:
        if fid not in rows:
            path = MANUAL_PATH.get(fid, "gap: no row and no manual path")
            if "bypass" in path:
                key = "bypass"
            elif "host" in path:
                key = "host"
            elif "WriteOp" in path or "planned" in path:
                key = "planned"
            else:
                key = "gap"
            counts[key] += 1
            lines.append(f"| {fid} | — | — | — | {path} |")
            continue
        fams, ucxs, ucs = set(), set(), set()
        has_arm = False
        all_host = True
        for fam_expr, ucx_expr, uc_expr in rows[fid]:
            for fam in families(fam_expr):
                fams.add(fam)
                if (fam, fid) in arms:
                    has_arm = True
            ucxs.add(short(ucx_expr))
            ucs.add(short(uc_expr))
            if ucx_expr.strip() != "HOST" or uc_expr.strip() != "HOST":
                all_host = False
        if fid == "OutputStripBalance":
            # No DriverRow arm; the live write is the OutputStripLeaf law body
            # (apply_output_dsp -> sync_dsp), which bypasses WritePlan.
            path = "OutputStripLeaf law (bypass)"
            counts["bypass"] += 1
        elif fid == "Link":
            path = "WriteOp link (planned)"
            counts["bypass"] += 1
        elif all_host:
            path = "host only"
            counts["host"] += 1
        elif has_arm:
            path = "DriverRow"
            counts["DriverRow"] += 1
        else:
            path = "table only — no DriverRow arm"
            counts["table only"] += 1
        lines.append(
            f"| {fid} | {', '.join(sorted(fams))} | {'; '.join(sorted(ucxs))} "
            f"| {'; '.join(sorted(ucs))} | {path} |"
        )
    lines += ["", "## Counts", ""]
    lines += [f"- {k}: {v}" for k, v in counts.items()]
    lines.append(f"- total fields: {len(ids)}")
    OUT.write_text("\n".join(lines) + "\n")
    print(f"wrote {OUT} ({len(ids)} fields)")
    for k, v in counts.items():
        print(f"{k}: {v}")


if __name__ == "__main__":
    sys.exit(main())
