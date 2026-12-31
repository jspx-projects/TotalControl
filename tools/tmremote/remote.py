"""TotalMix Remote TCP requests and the UDP live channel."""
from __future__ import annotations

import json
import re
import struct
import subprocess
import urllib.parse
import urllib.request

MAGIC = 0x5A
CMD_HEARTBEAT = 0x01
CMD_HANDSHAKE = 0x05
CMD_SET = 0x05
CMD_ACK = 0x0E
CMD_METER = 0x03
CMD_DELTA = 0x0B

TRACE_LINE = re.compile(
    r"(?:([0-9]+\.[0-9]+) )?"
    r"(SENDMSG|RECVMSG|SENDTO|RECVFROM|SEND|RECV) fd=\d+ (udp|tcp) "
    r"(\S+) len=(\d+) hex=([0-9a-fA-F]+)"
)


def device_url(host: str, device: str = "", port: int = 7009) -> str:
    base = f"http://{host}:{port}/"
    if not device:
        return base + "?t=deviceList"
    name = urllib.parse.quote(device.replace(" ", "-"), safe="()-")
    return base + f"totalmix/{name}?t=all"


def fetch_device_list(host: str, port: int = 7009):
    with urllib.request.urlopen(device_url(host, port=port), timeout=5) as reply:
        return json.load(reply)


def fetch_state(host: str, device: str, port: int = 7009) -> bytes:
    with urllib.request.urlopen(device_url(host, device, port), timeout=8) as reply:
        return reply.read()


def header(command: int, nonce: int, sequence: int, body_len: int = 0) -> bytes:
    """One UDP or control header: command, magic, nonce, sequence, length."""
    return (bytes([command, MAGIC])
            + struct.pack("<HHH", nonce, sequence, 8 + body_len))


def set_frame(key: bytes, value: float, sequence: int, nonce: int = 0) -> bytes:
    body = key + struct.pack("<f", value)
    return header(CMD_SET, nonce, sequence, len(body)) + body


def set_frame_raw(key: bytes, value: bytes, sequence: int,
                  nonce: int = 0) -> bytes:
    """A set whose value is four raw bytes, such as a name chunk."""
    assert len(key) == 4 and len(value) == 4
    return header(CMD_SET, nonce, sequence, 8) + key + value


def registration_frame(sequence: int, nonce: int) -> bytes:
    """The handshake: block 3 property 0x1e, element 0xb000, value 0."""
    body = bytes.fromhex("1e0000b0") + struct.pack("<f", 0.0)
    return header(CMD_HANDSHAKE, nonce, sequence, len(body)) + body


def decode_frame(frame: bytes):
    if len(frame) < 8:
        return None
    cmd = frame[0]
    magic = frame[1]
    nonce = struct.unpack_from("<H", frame, 2)[0]
    sequence = struct.unpack_from("<H", frame, 4)[0]
    length = struct.unpack_from("<H", frame, 6)[0]
    out = {"cmd": cmd, "magic": magic, "nonce": nonce,
           "seq": sequence, "len": length}
    if cmd == CMD_SET and len(frame) >= 16:
        out["key"] = frame[8:12]
        out["value"] = struct.unpack_from("<f", frame, 12)[0]
    if cmd == CMD_DELTA:
        count = (min(len(frame), length) - 8) // 8
        out["records"] = [
            (frame[8 + 8 * i:12 + 8 * i],
             struct.unpack_from("<f", frame, 12 + 8 * i)[0])
            for i in range(count)
        ]
    return out


def parse_banks(body: bytes):
    banks = []
    pos = 0
    while pos + 4 <= len(body):
        count = struct.unpack_from("<I", body, pos)[0]
        pos += 4
        slots = [body[pos + 4 * i:pos + 4 * (i + 1)]
                 for i in range(count) if pos + 4 * (i + 1) <= len(body)]
        banks.append((count, slots))
        pos += 4 * count
    return banks


def meter(slot: bytes):
    """Decode one meter word (spec section 6.4).

    Returns (rms_db, peak_db, over): the RMS code is sine-normalised as
    carried, both levels are (code - 2048) * 0.1 dB, and the low byte is
    the over flag.  Code 0x030 in either field is the -200 dB silence
    sentinel.
    """
    word = struct.unpack("<I", slot)[0]
    over = word & 0xFF
    peak_code = (word >> 8) & 0xFFF
    rms_code = (word >> 20) & 0xFFF
    peak_db = (peak_code - 2048) * 0.1
    rms_db = (rms_code - 2048) * 0.1
    return rms_db, peak_db, over


def read_trace(path: str):
    """Yield (timestamp, direction, protocol, address, wire_len, frame)."""
    with open(path, errors="replace") as handle:
        for line in handle:
            match = TRACE_LINE.search(line)
            if not match:
                continue
            stamp, direction, proto, address, length, payload = match.groups()
            if len(payload) % 2:
                payload = payload[:-1]
            yield (float(stamp) if stamp else None, direction, proto,
                   address, int(length), bytes.fromhex(payload))


def read_pcap(path: str):
    """Convert a pcap to the same frame tuples through tshark."""
    fields = ["-e", "frame.time_epoch", "-e", "ip.src", "-e", "udp.srcport",
              "-e", "ip.dst", "-e", "udp.dstport", "-e", "udp.payload"]
    result = subprocess.run(
        ["tshark", "-r", path, "-Y", "udp", "-T", "fields", *fields],
        check=False, capture_output=True, text=True,
    )
    for line in result.stdout.splitlines():
        parts = line.split("\t")
        if len(parts) < 6 or not parts[5]:
            continue
        stamp, src, sport, dst, dport, payload = parts
        payload = payload.replace(":", "")
        if len(payload) % 2:
            payload = payload[:-1]
        direction = "SENDMSG" if dport == "7009" else "RECVMSG"
        address = src if direction == "SENDMSG" else dst
        yield (float(stamp), direction, "udp", address,
               len(payload) // 2, bytes.fromhex(payload))
