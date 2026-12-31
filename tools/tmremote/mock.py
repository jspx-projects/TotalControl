#!/usr/bin/env python3
"""Mock TotalMix Remote server: HTTP state plus the UDP channel.

Serves a captured state blob over HTTP and answers the UDP session, so the
real Remote client can be run against a controlled state instead of TotalMix
FX.  The state file is re-read when its modification time changes and the
device id follows it, so the client refetches the state on every edit.

Usage:
    tmremote mock --tcp 7109 --udp 7110 --state blob.bin \
        --device "Fireface UCX (1)" --meters meter.bin
"""
from __future__ import annotations

import argparse
import json
import os
import socket
import struct
import threading
import time


class Model:
    def __init__(self, path: str, device: str):
        self.path = path
        self.device = device
        self.blob = b""
        self.records: dict[bytes, bytes] = {}
        self.stamp = 0.0
        self.id = 0
        self.load()

    def load(self) -> None:
        st = os.stat(self.path)
        stamp = st.st_mtime
        if stamp == self.stamp:
            return
        with open(self.path, "rb") as handle:
            blob = handle.read()
        records = {}
        for off in range(0, len(blob) - 7, 8):
            records[blob[off:off + 4]] = blob[off + 4:off + 8]
        changed = stamp != self.stamp
        self.stamp = stamp
        self.blob = blob
        self.records = records
        if changed:
            self.id = (int(stamp * 1000) ^ len(blob)) & 0x7FFFFFFF
        return


def handle_conn(conn: socket.socket, model: Model, log) -> None:
    try:
        conn.settimeout(10.0)
        data = b""
        while True:
            while b"\r\n\r\n" not in data and len(data) < 4096:
                chunk = conn.recv(1024)
                if not chunk:
                    return
                data += chunk
            head, data = data.split(b"\r\n\r\n", 1)
            line = head.split(b"\r\n", 1)[0].decode("latin-1", "replace")
            path = line.split(" ")[1] if " " in line else ""
            log(f"GET {path}")
            model.load()
            if "t=deviceList" in path:
                body = json.dumps([model.device, model.id],
                                  separators=(",", ":")).encode()
            elif path.startswith("/totalmix/"):
                body = model.blob
                log(f"state {len(body)} bytes, {len(model.records)} records, "
                    f"id {model.id}")
            else:
                body = b""
            head = (b"HTTP/1.1 200 OK\r\nContent-length: %d\r\n\r\n"
                    % len(body))
            conn.sendall(head + body)
    except OSError:
        pass
    finally:
        try:
            conn.close()
        except OSError:
            pass


def http_serve(listener: socket.socket, model: Model, log) -> None:
    while True:
        conn, _ = listener.accept()
        threading.Thread(target=handle_conn, args=(conn, model, log),
                         daemon=True).start()


def udp_serve(sock: socket.socket, model: Model, meters: bytes,
              seq: list, log) -> None:
    server_port = sock.getsockname()[1]
    pending: list[bytes] = []
    while True:
        data, peer = sock.recvfrom(65536)
        if len(data) < 8:
            log(f"short datagram {len(data)} from {peer}")
            continue
        # Replies go to the client address at the server port, never to
        # the datagram source port (spec section 2).
        reply = (peer[0], server_port)
        cmd = data[0]
        magic = data[1:4]
        log(f"udp cmd={cmd:02x} len={len(data)} from {peer[0]}:{peer[1]}")
        if cmd == 0x05:
            n = (len(data) - 8) // 8
            records = []
            for i in range(n):
                key = data[8 + 8 * i:12 + 8 * i]
                value = data[12 + 8 * i:16 + 8 * i]
                model.records[key] = value
                records.append((key, value))
            sock.sendto(bytes([0x09]) + magic + data[4:8], reply)
            if records:
                # The delta is drained by the next heartbeat, not echoed
                # immediately (spec section 6.2).
                pending.extend(k + v for k, v in records)
                keys = " ".join(k.hex() for k, _ in records[:8])
                log(f"set {len(records)}: {keys}")
        elif cmd == 0x01:
            if meters:
                sock.sendto(meters, reply)
            if pending:
                seq[0] = (seq[0] + 1) & 0x0FFF
                body = b"".join(pending)
                pending.clear()
                frame = (bytes([0x0B]) + magic + struct.pack("<H", seq[0]) +
                         struct.pack("<H", 8 + len(body)) + body)
                sock.sendto(frame, reply)
        elif cmd == 0x0E:
            log(f"client delta ack {len(data)} bytes")


def main(argv=None) -> None:
    parser = argparse.ArgumentParser(prog="tmremote mock")
    parser.add_argument("--tcp", type=int, default=7109)
    parser.add_argument("--udp", type=int, default=7110)
    parser.add_argument("--state", required=True)
    parser.add_argument("--device", default="Fireface UCX (1)")
    parser.add_argument("--meters")
    args = parser.parse_args(argv)

    meters = b""
    if args.meters and os.path.exists(args.meters):
        with open(args.meters, "rb") as handle:
            meters = handle.read()

    model = Model(args.state, args.device)

    def log(message: str) -> None:
        print(f"{time.time():.3f} {message}", flush=True)

    log(f"state {len(model.blob)} bytes, {len(model.records)} records, "
        f"id {model.id}")

    tcp = socket.socket(socket.AF_INET, socket.SOCK_STREAM)
    tcp.setsockopt(socket.SOL_SOCKET, socket.SO_REUSEADDR, 1)
    tcp.bind(("127.0.0.1", args.tcp))
    tcp.listen(16)
    log(f"http 127.0.0.1:{args.tcp}")

    udp = socket.socket(socket.AF_INET, socket.SOCK_DGRAM)
    udp.bind(("127.0.0.1", args.udp))
    log(f"udp 127.0.0.1:{args.udp}")

    threading.Thread(target=udp_serve,
                     args=(udp, model, meters, [0], log),
                     daemon=True).start()
    http_serve(tcp, model, log)


if __name__ == "__main__":
    main()
