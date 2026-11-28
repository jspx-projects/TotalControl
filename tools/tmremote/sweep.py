"""Capture runs: Global OSC channel/matrix sweeps and the 1.96 sweep."""
from __future__ import annotations

import os
import struct
import time

from . import osc, remote, state

GLOBAL_FIELDS = {
    "input": [
        ("mute", 1.0), ("solo", 1.0), ("phase", 1.0), ("msproc", 1.0),
        ("width", 0.62), ("gain", -6.3), ("reflevel", 1), ("fxsend", -12.3),
        ("pfl", 1.0), ("record", 1.0), ("lowcut/enable", 1.0),
        ("eq/band1gain", -3.3), ("dynamics/enable", 1.0),
        ("autolevel/enable", 1.0),
    ],
    "playback": [
        ("mute", 1.0), ("solo", 1.0), ("phase", 1.0), ("msproc", 1.0),
        ("width", 0.62), ("volume", -20.3), ("balpan", -25.0),
        ("fxsend", -12.3), ("record", 1.0), ("lowcut/enable", 1.0),
        ("eq/band1gain", -3.3), ("dynamics/enable", 1.0),
        ("autolevel/enable", 1.0),
    ],
    "output": [
        ("mute", 1.0), ("solo", 1.0), ("volume", -20.3), ("balpan", -25.0),
        ("fxreturn", -12.3), ("talkbacksel", 1.0), ("delay", 5.3),
        ("reflevel", 1), ("crossfeed", -15.3), ("lowcut/enable", 1.0),
        ("eq/band1gain", -3.3), ("dynamics/enable", 1.0),
        ("autolevel/enable", 1.0),
    ],
}

CONTROL_ROOM = [
    ("/controlroom/mainout", 3.0), ("/controlroom/mainoutb", 5.0),
    ("/controlroom/phones1", 7.0), ("/controlroom/mainmono", 1.0),
    ("/controlroom/dimreduction", -12.3), ("/controlroom/dim", 1.0),
    ("/controlroom/recallvolume", -9.3), ("/controlroom/recall", 1.0),
    ("/controlroom/talkchannel", 3.0), ("/controlroom/talkback", 1.0),
    ("/controlroom/cuechan", 5.0), ("/controlroom/externalin", 1.0),
    ("/controlroom/extinchannel", 3.0), ("/controlroom/extingain", -4.3),
    ("/controlroom/linkab", 1.0), ("/controlroom/speakerb", 1.0),
    ("/controlroom/mutefx", 1.0),
]


def fetch(host: str, device: str, path: str):
    data = b""
    for _ in range(6):
        try:
            data = remote.fetch_state(host, device)
        except Exception:
            data = b""
        if len(data) > 1000:
            break
        time.sleep(1.0)
    if not data:
        return {}, {}
    with open(path, "wb") as handle:
        handle.write(data)
    return data, state.parse(data)


def run_global(host: str, device: str, out: str, matrix: bool = False,
               settle: float = 0.9, snapshot: int | None = None):
    os.makedirs(out, exist_ok=True)
    client = osc.Client(host)
    _, base = fetch(host, device, f"{out}/state-000.bin")
    if not base:
        raise RuntimeError("baseline fetch failed")
    batch = 0
    report = []
    previous = base

    def one(label, writes):
        nonlocal batch, previous
        batch += 1
        for address, value, typ in writes:
            client.send(address, value)
            time.sleep(0.04)
        time.sleep(settle)
        _, current = fetch(host, device, f"{out}/state-{batch:03d}.bin")
        changed = state.diff(previous, current) if current else []
        previous = current or previous
        report.append({"label": label, "batch": batch,
                       "writes": writes, "changed": len(changed)})
        print(f"{label}: {len(changed)} records", flush=True)
        return current

    if matrix:
        for field, base_value in (("fader", -20.4), ("balpan", -30.0)):
            for source in range(18):
                one(f"matrix {source} {field}",
                    [(f"/mix/in/{source}/{out_ch}/{field}",
                      base_value - out_ch * 0.05, "f") for out_ch in range(18)])
        one("controlroom", [(a, v, "f") for a, v in CONTROL_ROOM])
    else:
        for ctype, fields in GLOBAL_FIELDS.items():
            for name, value in fields:
                typ = "i" if name == "reflevel" else "f"
                one(f"{ctype} {name}",
                    [(f"/{ctype}/{ch}/{name}", value, typ) for ch in range(18)])

    if snapshot is not None:
        client.send(f"/snapshot/load/{snapshot}", 1.0)
        time.sleep(1.5)
    client.close()
    return report


# 1.96 page-2 controls.  The selected pair is chosen with Client.select.

def _basic(client):
    for address, a, b in (
        ("/2/volume", 0.0, 0.3), ("/2/pan", 0.0, 1.0),
        ("/2/mute", 1.0, None), ("/2/solo", 1.0, None),
        ("/2/stereo", 1.0, None), ("/2/phase", 1.0, None),
        ("/2/width", 0.0, 1.0), ("/2/reverbSend", 0.0, 1.0),
    ):
        client.send(address, a)
        if b is not None:
            client.send(address, b)


def _effects(client):
    pairs = [
        ("/2/lowcutEnable", 1.0, None), ("/2/lowcutFreq", 0.0, 1.0),
        ("/2/lowcutGrade", 0.0, 1.0), ("/2/eqEnable", 1.0, None),
        ("/2/eqType1", 0.0, 1.0), ("/2/eqGain1", 0.0, 1.0),
        ("/2/eqFreq1", 0.0, 1.0), ("/2/eqQ1", 0.0, 1.0),
        ("/2/eqGain2", 0.0, 1.0), ("/2/eqFreq2", 0.0, 1.0),
        ("/2/eqQ2", 0.0, 1.0), ("/2/eqType3", 0.0, 1.0),
        ("/2/eqGain3", 0.0, 1.0), ("/2/eqFreq3", 0.0, 1.0),
        ("/2/eqQ3", 0.0, 1.0), ("/2/compexpEnable", 1.0, None),
        ("/2/compexpGain", 0.0, 1.0), ("/2/compexpAttack", 0.0, 1.0),
        ("/2/compexpRelease", 0.0, 1.0), ("/2/compTrsh", 0.0, 1.0),
        ("/2/compRatio", 0.0, 1.0), ("/2/expTrsh", 0.0, 1.0),
        ("/2/expRatio", 0.0, 1.0), ("/2/alevEnable", 1.0, None),
        ("/2/alevMaxgain", 0.0, 1.0), ("/2/alevHeadroom", 0.0, 1.0),
        ("/2/alevRisetime", 0.0, 1.0), ("/2/recordEnable", 1.0, None),
    ]
    for address, a, b in pairs:
        client.send(address, a)
        if b is not None:
            client.send(address, b)


def _preamp(client, channel):
    client.send("/2/gain", 0.8); client.send("/2/gain", 1.0)
    client.send("/2/gainRight", 0.8); client.send("/2/gainRight", 1.0)
    if channel in (0, 1):
        client.send("/2/phantom", 1.0); client.send("/2/phantom", 0.0)
        client.send("/2/autoset", 1.0); client.send("/2/autoset", 1.0)
    if channel in (2, 3):
        client.send("/2/instrument", 1.0)
        client.send("/2/pad", 1.0)
        client.send("/2/refLevel", 0.0); client.send("/2/refLevel", 1.0)


def _output(client):
    for address, a, b in (
        ("/2/volume", 0.0, 0.3), ("/2/pan", 0.0, 1.0),
        ("/2/mute", 1.0, None), ("/2/solo", 1.0, None),
        ("/2/stereo", 1.0, None), ("/2/phase", 1.0, None),
        ("/2/phaseRight", 1.0, None), ("/2/reverbReturn", 0.0, 0.5),
        ("/2/cue", 1.0, None), ("/2/talkbackSel", 1.0, None),
        ("/2/noTrim", 1.0, None), ("/2/loopback", 1.0, None),
        ("/2/recordEnable", 1.0, None),
    ):
        client.send(address, a)
        if b is not None:
            client.send(address, b)


def run_196(host: str, device: str, out: str, snapshot: int = 1,
            bind=("0.0.0.0", 9001)):
    os.makedirs(out, exist_ok=True)
    client = osc.Client(host, bind=bind)
    selected = open(f"{out}/selected.log", "w")

    for bus, action in (("busInput", "input"), ("busPlayback", "playback"),
                        ("busOutput", "output")):
        for pair, (bank, offset) in enumerate(osc.pairs(bus)):
            name = client.select(bus, bank, offset)
            selected.write(f"{bus} {bank}/{offset} {name}\n")
            selected.flush()
            print(f"{bus} {bank}/{offset}: {name}", flush=True)
            if action == "input":
                _basic(client)
                if pair < 2:
                    _preamp(client, pair * 2)
                _effects(client)
            elif action == "playback":
                _basic(client)
                client.send("/2/phaseRight", 1.0)
                _effects(client)
            else:
                _output(client)
                _effects(client)
        fetch(host, device, f"{out}/state-{action}.bin")

    client.send("/1/busInput", 1.0)
    client.send("/1/busPlayback", 1.0)
    client.send("/1/busOutput", 1.0)
    client.send("/1/busInput", 1.0)
    for address, a, b in (
        ("/1/globalMute", 1.0, None), ("/1/globalSolo", 1.0, None),
        ("/1/trim", 1.0, None), ("/1/mastervolume", 0.3, None),
        ("/1/mainDim", 1.0, None), ("/1/mainRecall", 1.0, None),
        ("/1/mainSpeakerB", 1.0, None), ("/1/speakerBLinked", 1.0, None),
        ("/1/mainMuteFx", 1.0, None), ("/1/mainMono", 1.0, None),
        ("/1/mainExtIn", 1.0, None), ("/1/mainTalkback", 1.0, None),
    ):
        client.send(address, a)
        if b is not None:
            client.send(address, b)
    for submix in range(9):
        client.send("/setSubmix", float(submix))
    for _ in range(4):
        client.send("/1/track+", 1.0)
    for _ in range(4):
        client.send("/1/track-", 1.0)
    client.send("/1/bank+", 1.0)
    client.send("/1/bank-", 1.0)
    fetch(host, device, f"{out}/state-page1.bin")

    for address, a, b in (
        ("/3/reverbEnable", 1.0, None), ("/3/reverbType", 0.0, 1.0),
        ("/3/reverbPredelay", 0.0, 1.0), ("/3/reverbLowcut", 0.0, 1.0),
        ("/3/reverbHighcut", 0.0, 1.0), ("/3/reverbRoomscale", 0.0, 1.0),
        ("/3/reverbAttack", 0.0, 1.0), ("/3/reverbHold", 0.0, 1.0),
        ("/3/reverbRelease", 0.0, 1.0), ("/3/reverbTime", 0.0, 1.0),
        ("/3/reverbHighdamp", 0.0, 1.0), ("/3/reverbSmooth", 0.0, 1.0),
        ("/3/reverbWidth", 0.0, 1.0), ("/3/reverbVolume", 0.0, 1.0),
        ("/3/echoEnable", 1.0, None), ("/3/echoType", 0.0, 1.0),
        ("/3/echoDelaytime", 0.0, 1.0), ("/3/echoFeedback", 0.0, 1.0),
        ("/3/echoWidth", 0.0, 1.0), ("/3/echoVolume", 0.0, 1.0),
    ):
        client.send(address, a)
        if b is not None:
            client.send(address, b)
    client.send("/3/undo", 1.0)
    client.send("/3/redo", 1.0)
    fetch(host, device, f"{out}/state-page3.bin")

    for n in range(1, 10):
        client.send(f"/4/reqType{n}", 0.5)
        client.send(f"/4/reqGain{n}", 0.5)
        client.send(f"/4/reqFreq{n}", 0.5)
        client.send(f"/4/reqQ{n}", 0.5)
    fetch(host, device, f"{out}/state-page4.bin")

    for n in range(1, 5):
        client.send(f"/3/muteGroups/{n}/1", 1.0)
        client.send(f"/3/soloGroups/{n}/1", 1.0)
        client.send(f"/3/faderGroups/{n}/1", 1.0)
    fetch(host, device, f"{out}/state-groups.bin")

    for n in range(8, 0, -1):
        client.send(f"/3/snapshots/{n}/1", 1.0)
    fetch(host, device, f"{out}/state-snapshots.bin")

    if snapshot:
        client.send(f"/3/snapshots/{snapshot}/1", 1.0)
        time.sleep(1.5)
    selected.close()
    client.close()
