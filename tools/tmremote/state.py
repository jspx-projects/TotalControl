"""TotalMix Remote state blob: parse, diff and describe records."""
from __future__ import annotations

import struct

INPUT, PLAYBACK, OUTPUT, SETTINGS, MIXER, LABELS = 0, 1, 2, 3, 4, 5
SEQUENCE_KEY = bytes.fromhex("000000d0")
NOISE_BLOCKS = {0x50, 0xD0}

CHANNEL_FIELDS = {
    INPUT: {
        0x00: "link", 0x02: "mute", 0x04: "reflevel", 0x05: "gain",
        0x07: "phase", 0x08: "msproc", 0x09: "width", 0x0A: "pfl",
        0x0B: "fxsend", 0x0F: "record", 0x15: "lowcut", 0x1B: "eq1gain",
        0x24: "autolevel", 0x25: "dynamics",
    },
    PLAYBACK: {
        0x02: "mute", 0x07: "phase", 0x08: "msproc", 0x09: "width",
        0x0B: "fxsend", 0x0F: "record",
    },
    OUTPUT: {
        0x02: "mute", 0x11: "talkback", 0x15: "lowcut", 0x25: "dynamics",
    },
}
CELL = {0: "level", 1: "pan", 2: "prop2"}
FADER = {0: "volume", 1: "pan", 2: "prop2"}


def parse(data: bytes) -> dict[bytes, bytes]:
    records = {}
    for off in range(0, len(data) - 7, 8):
        records[data[off:off + 4]] = data[off + 4:off + 8]
    return records


def read(path: str) -> dict[bytes, bytes]:
    with open(path, "rb") as handle:
        return parse(handle.read())


def as_float(raw: bytes) -> float:
    return struct.unpack("<f", raw)[0]


def key_parts(key: bytes):
    prop = key[0] | (key[1] << 8)
    element = key[2] | (key[3] << 8)
    return prop, element


def describe(key: bytes) -> str:
    prop, element = key_parts(key)
    block = (element >> 12) & 0x7
    group = (element >> 15) & 1
    if block in (INPUT, PLAYBACK, OUTPUT):
        name = CHANNEL_FIELDS[block].get(prop)
        channel = (element >> 4) & 0xFF
        if name:
            return f"{['in','pb','out'][block]} {channel:2d} {name}"
    if block == MIXER and element & 0x0200:
        name = FADER.get(prop)
        if name:
            return f"out {element & 0xFF:2d} {name}"
    if block == MIXER and not element & 0x0200:
        name = CELL.get(prop & 0xFF) if prop >> 8 else None
        if name:
            return f"mix {element & 0xFF:2d}->{prop >> 8:2d} {name}"
    return f"prop={prop:#06x} element={element:#06x} group={group}"


def diff(before: dict[bytes, bytes], after: dict[bytes, bytes],
         include_noise: bool = False):
    out = []
    for key in set(before) | set(after):
        if key == SEQUENCE_KEY:
            continue
        if not include_noise and key[3] in NOISE_BLOCKS:
            continue
        if before.get(key) != after.get(key):
            out.append((key, before.get(key), after.get(key)))
    return sorted(out, key=lambda row: (row[0][3], row[0][2], row[0][0] | row[0][1] << 8))


def format_diff(rows):
    for key, before, after in rows:
        def value(raw):
            if raw is None:
                return "-"
            try:
                return f"{as_float(raw):.3f}"
            except struct.error:
                return raw.hex()
        print(f"  {key.hex()} {describe(key):24s} {value(before)} -> {value(after)}")
