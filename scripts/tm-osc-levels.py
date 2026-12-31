#!/usr/bin/env python3
"""Log TotalMix FX Global OSC level feedback as `epoch address dB` lines.

Binds the controller port (default 9001) and writes every /level/... message
to a file or stdout in the format tm-osc-map.py and tm-meter-decode.c expect:

    1795960747.792504 /level/in/0 -52.930

Usage:
    tm-osc-levels.py [--port 9001] [--seconds 30] [--out FILE]

Run it on the controller host that TotalMix FX is configured to send to
(OSCRemoteHost / OSCRemotePort in the TotalMix FX OSC settings).
"""
import argparse
import socket
import struct
import sys
import time


def _pad(data):
    n = len(data) % 4
    return data + (b"\x00" * (4 - n) if n else b"")


def _parse_one(data):
    try:
        end = data.index(b"\x00")
        address = data[:end].decode("ascii", "replace")
        off = (end + 4) & ~3
        if off >= len(data) or data[off:off + 1] != b",":
            return address, None
        end = data.index(b"\x00", off)
        tags = data[off + 1:end].decode("ascii", "replace")
        off = (end + 4) & ~3
        if "f" in tags:
            return address, struct.unpack_from(">f", data, off)[0]
        if "i" in tags:
            return address, struct.unpack_from(">i", data, off)[0]
    except (ValueError, struct.error, UnicodeDecodeError):
        pass
    return None, None


def _messages(data):
    if not data.startswith(b"#bundle"):
        return [data]
    out = []
    off = 16
    while off + 4 <= len(data):
        length = struct.unpack_from(">i", data, off)[0]
        off += 4
        out.append(data[off:off + length])
        off += length
    return out


def main(argv=None):
    ap = argparse.ArgumentParser(description=__doc__,
                                 formatter_class=argparse.RawDescriptionHelpFormatter)
    ap.add_argument("--port", type=int, default=9001)
    ap.add_argument("--bind", default="0.0.0.0")
    ap.add_argument("--seconds", type=float, default=30.0)
    ap.add_argument("--out", default="-")
    args = ap.parse_args(argv)

    sock = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    sock.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    sock.bind((args.bind, args.port))
    sock.settimeout(0.5)

    out = sys.stdout if args.out == "-" else open(args.out, "a", buffering=1)
    deadline = time.time() + args.seconds
    try:
        while time.time() < deadline:
            try:
                data, _ = sock.recvfrom(65535)
            except socket.timeout:
                continue
            now = time.time()
            for message in _messages(data):
                address, value = _parse_one(message)
                if address and address.startswith("/level/") and value is not None:
                    out.write(f"{now:.6f} {address} {value:.3f}\n")
    finally:
        if out is not sys.stdout:
            out.close()
    return 0


if __name__ == "__main__":
    sys.exit(main())
